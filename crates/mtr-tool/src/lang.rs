//! `mtr lang`: localisation dictionaries (`data/lang/*.dct`) and glyph lists (`*.chars`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::Subcommand;
use mtr_formats::hog::Hog;
use mtr_formats::lang::{parse_chars, Cell, Dct, Localisation, KIND_INT, KIND_STRING};
use mtr_formats::sx::SxScript;

use crate::common::{collect_ext, read_file};

#[derive(Subcommand)]
pub enum LangCmd {
    /// List every slot of a .dct (hash, probe distance, text, attribute row)
    List {
        file: PathBuf,
        /// StringIDs_<PLATFORM>.dct, to show each entry's ID
        #[arg(long)]
        ids: Option<PathBuf>,
    },
    /// Look up string IDs (case-insensitive) in an install: `mtr lang get <game> LevelName_a1_egypt`
    Get {
        game: PathBuf,
        ids: Vec<String>,
        /// Language file stem
        #[arg(long, default_value = "ENGLISH_WIN32")]
        lang: String,
    },
    /// Parse every .dct and .chars under a directory and report problems
    Scan { dir: PathBuf },
}

pub fn run(cmd: LangCmd) -> Result<()> {
    match cmd {
        LangCmd::List { file, ids } => list(&file, ids.as_deref()),
        LangCmd::Get { game, ids, lang } => get(&game, &ids, &lang),
        LangCmd::Scan { dir } => scan(&dir),
    }
}

fn load(path: &Path) -> Result<Dct> {
    Dct::parse(&read_file(path)?).with_context(|| format!("parsing {}", path.display()))
}

/// Show control characters (button glyphs, newlines) as escapes.
fn escape(s: &str) -> String {
    s.chars()
        .map(|c| {
            if (c as u32) < 0x20 {
                format!("\\x{:02x}", c as u32)
            } else {
                c.to_string()
            }
        })
        .collect()
}

fn cell(c: &Cell) -> String {
    match c {
        Cell::Int(v) => v.to_string(),
        Cell::Str(s) => format!("{s:?}"),
        Cell::Raw(v) => format!("raw 0x{v:08x}"),
    }
}

fn list(file: &Path, ids: Option<&Path>) -> Result<()> {
    let dct = load(file)?;
    let ids = ids.map(load).transpose()?;
    println!(
        "{} slots, {} entries, {} tables, rows {}",
        dct.slots.len(),
        dct.entries().count(),
        dct.tables.len(),
        if dct.rows_present {
            "present"
        } else {
            "left out"
        }
    );
    for t in &dct.tables {
        let cols: Vec<String> = t
            .columns
            .iter()
            .map(|c| format!("{} ({})", c.name, c.kind))
            .collect();
        println!(
            "table {:?}: {} rows × {} bytes, columns {}",
            t.name,
            t.row_count,
            t.row_size,
            cols.join(", ")
        );
    }
    for (i, e) in dct.entries() {
        let id = ids
            .as_ref()
            .and_then(|d| d.lookup(e.hash))
            .map(|x| x.text.as_str())
            .unwrap_or("");
        let row = dct
            .row(e)
            .map(|(_, r)| {
                let cells: Vec<String> = r.iter().map(cell).collect();
                format!("  [{}]", cells.join(", "))
            })
            .unwrap_or_default();
        println!(
            "{i:>5} {:08x} +{} {id:<36} {:?}{row}",
            e.hash,
            dct.probe_distance(i).unwrap_or(0),
            escape(&e.text)
        );
    }
    Ok(())
}

fn lang_dir(game: &Path) -> PathBuf {
    let d = game.join("data").join("lang");
    if d.is_dir() {
        d
    } else {
        game.to_path_buf()
    }
}

fn get(game: &Path, wanted: &[String], lang: &str) -> Result<()> {
    let dir = lang_dir(game);
    let platform = lang.rsplit('_').next().unwrap_or("WIN32");
    let ids = load(&dir.join(format!("StringIDs_{platform}.dct")))?;
    let text = load(&dir.join(format!("{lang}.dct")))?;
    let loc = Localisation::new(&ids, text);
    for id in wanted {
        match loc.entry(id) {
            Some(e) => {
                let row = loc
                    .text
                    .row(e)
                    .map(|(_, r)| {
                        let cells: Vec<String> = r.iter().map(cell).collect();
                        format!("  [{}]", cells.join(", "))
                    })
                    .unwrap_or_default();
                println!("{id}: {:?}{row}", escape(&e.text))
            }
            None => println!("{id}: (not found)"),
        }
    }
    Ok(())
}

fn scan(dir: &Path) -> Result<()> {
    let mut dcts = Vec::new();
    collect_ext(dir, "dct", &mut dcts)?;
    dcts.sort();
    let mut chars_files = Vec::new();
    collect_ext(dir, "chars", &mut chars_files)?;
    chars_files.sort();
    if dcts.is_empty() {
        bail!("no .dct files under {}", dir.display());
    }

    let mut problems: Vec<String> = Vec::new();
    let mut parsed: BTreeMap<String, Dct> = BTreeMap::new();
    let (mut entries, mut linked, mut rows, mut max_probe) = (0usize, 0usize, 0usize, 0usize);
    let mut kinds: BTreeMap<u32, usize> = BTreeMap::new();
    let mut unk: BTreeSet<(u32, u32, u32, u32)> = BTreeSet::new();
    let mut per_file = Vec::new();

    for f in &dcts {
        let rel = f.strip_prefix(dir).unwrap_or(f).display().to_string();
        let stem = f
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dct = match load(f) {
            Ok(d) => d,
            Err(e) => {
                problems.push(format!("{rel}: {e:#}"));
                continue;
            }
        };
        unk.insert((dct.unk_04, dct.unk_08, dct.unk_0c, dct.unk_14));
        let mut seen = HashSet::new();
        let mut row_refs: HashMap<(u16, u16), usize> = HashMap::new();
        for (i, e) in dct.entries() {
            entries += 1;
            if !seen.insert(e.hash) {
                problems.push(format!("{rel}: slot {i} duplicate hash {:08x}", e.hash));
            }
            // Every entry must be reachable by probing from its home slot.
            if dct.lookup(e.hash).map(|x| x as *const _) != Some(e as *const _) {
                problems.push(format!("{rel}: slot {i} hash {:08x} not reachable", e.hash));
            }
            max_probe = max_probe.max(dct.probe_distance(i).unwrap_or(0));
            if e.has_link {
                linked += 1;
            }
            if dct.rows_present && e.has_link {
                match e.link {
                    Some(l) if l.count == 1 && (l.table as usize) < dct.tables.len() => {
                        if dct.row(e).is_none() {
                            problems.push(format!("{rel}: slot {i} row {} out of range", l.row));
                        }
                        *row_refs.entry((l.table, l.row)).or_default() += 1;
                    }
                    other => problems.push(format!("{rel}: slot {i} odd link {other:?}")),
                }
            }
        }
        for (ti, t) in dct.tables.iter().enumerate() {
            if t.row_size as usize != 4 * t.columns.len() {
                problems.push(format!(
                    "{rel}: table {:?} row size {} != 4 × {} columns",
                    t.name,
                    t.row_size,
                    t.columns.len()
                ));
            }
            for c in &t.columns {
                *kinds.entry(c.kind).or_default() += 1;
                if c.kind != KIND_INT && c.kind != KIND_STRING {
                    problems.push(format!(
                        "{rel}: column {:?} unknown kind {}",
                        c.name, c.kind
                    ));
                }
            }
            if dct.rows_present {
                rows += t.rows.len();
                for r in 0..t.row_count as u16 {
                    let n = row_refs.get(&(ti as u16, r)).copied().unwrap_or(0);
                    if n != 1 {
                        problems.push(format!("{rel}: table {ti} row {r} linked {n} times"));
                    }
                }
            }
        }
        per_file.push(format!(
            "{rel}: {} slots, {} entries, {} linked, {} tables, rows {}",
            dct.slots.len(),
            dct.entries().count(),
            dct.entries().filter(|(_, e)| e.has_link).count(),
            dct.tables.len(),
            if dct.rows_present {
                "present"
            } else {
                "left out"
            }
        ));
        parsed.insert(stem, dct);
    }

    // Join every language file to the StringIDs file of its platform.
    let mut joined = 0usize;
    let mut glyph_texts: BTreeMap<String, BTreeSet<char>> = BTreeMap::new();
    let mut id_sets: Vec<HashMap<String, u32>> = Vec::new();
    for (stem, ids) in parsed.iter().filter(|(s, _)| s.starts_with("StringIDs_")) {
        let platform = &stem["StringIDs_".len()..];
        let mut lower: HashMap<String, u32> = HashMap::new();
        for (i, e) in ids.entries() {
            if let Some(prev) = lower.insert(e.text.to_ascii_lowercase(), e.hash) {
                problems.push(format!(
                    "{stem}: slot {i} ID {:?} also has hash {prev:08x}",
                    e.text
                ));
            }
        }
        id_sets.push(lower);
        for (lstem, text) in parsed
            .iter()
            .filter(|(s, _)| s.ends_with(&format!("_{platform}")) && !s.starts_with("StringIDs_"))
        {
            joined += 1;
            if text.slots.len() != ids.slots.len()
                || text
                    .slots
                    .iter()
                    .zip(&ids.slots)
                    .any(|(a, b)| a.as_ref().map(|e| e.hash) != b.as_ref().map(|e| e.hash))
            {
                problems.push(format!("{lstem}: hash table differs from {stem}"));
            }
            let set = glyph_texts.entry(lstem.clone()).or_default();
            for (_, e) in text.entries() {
                set.extend(e.text.chars());
            }
        }
    }

    // Every character a language uses must be in its `_all.chars` list.
    let mut glyph_lists = 0usize;
    for f in &chars_files {
        let rel = f.strip_prefix(dir).unwrap_or(f).display().to_string();
        let list = match read_file(f).and_then(|b| Ok(parse_chars(&b)?)) {
            Ok(l) => l,
            Err(e) => {
                problems.push(format!("{rel}: {e:#}"));
                continue;
            }
        };
        glyph_lists += 1;
        let stem = f
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(lang) = stem.strip_suffix("_all") else {
            continue;
        };
        let have: HashSet<char> = list.into_iter().collect();
        match glyph_texts.get(lang) {
            Some(used) => {
                let missing: String = used
                    .iter()
                    .filter(|c| **c != '\n' && **c != '\r' && **c != '\t' && **c != ' ')
                    .filter(|c| !have.contains(c))
                    .collect();
                if !missing.is_empty() {
                    problems.push(format!("{rel}: text uses glyphs not listed: {missing:?}"));
                }
            }
            None => problems.push(format!("{rel}: no {lang}.dct to check against")),
        }
    }

    // How much of the game's data refers to string IDs.
    let is_id = |s: &str| {
        let l = s.to_ascii_lowercase();
        id_sets.iter().any(|m| m.contains_key(&l))
    };
    let root = if dir.ends_with("lang") {
        dir.parent().and_then(|p| p.parent()).unwrap_or(dir)
    } else {
        dir
    };
    let wdb = root.join("data").join("WorldDatabase.txt");
    let (mut names, mut names_ok) = (0usize, 0usize);
    let mut unresolved = Vec::new();
    if let Ok(text) = std::fs::read_to_string(&wdb) {
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let v = v.trim();
                if k.trim().eq_ignore_ascii_case("displayname") && !v.starts_with('%') {
                    names += 1;
                    if is_id(v) {
                        names_ok += 1;
                    } else {
                        unresolved.push(v.to_string());
                    }
                }
            }
        }
    }
    let mut sx_files = Vec::new();
    let _ = collect_ext(root, "sx", &mut sx_files);
    let (mut sx_strings, mut sx_ids, mut sx_unique) = (0usize, 0usize, HashSet::new());
    for f in &sx_files {
        if let Ok(s) = read_file(f).and_then(|b| Ok(SxScript::parse(&b)?)) {
            for st in &s.strings {
                sx_strings += 1;
                if is_id(st) {
                    sx_ids += 1;
                    sx_unique.insert(st.to_ascii_lowercase());
                }
            }
        }
    }

    // Voice-line keys name streamed clips: data_dx/stream/<language>.hog has <KEY>.OGG.
    let mut voice = Vec::new();
    for (stem, text) in parsed.iter().filter(|(s, _)| !s.starts_with("StringIDs_")) {
        let language = stem.split('_').next().unwrap_or("").to_ascii_lowercase();
        let hog_path = root
            .join("data_dx")
            .join("stream")
            .join(format!("{language}.hog"));
        let Ok(file) = std::fs::File::open(&hog_path) else {
            continue;
        };
        let hog = match Hog::open(std::io::BufReader::new(file)) {
            Ok(h) => h,
            Err(e) => {
                problems.push(format!("{}: {e}", hog_path.display()));
                continue;
            }
        };
        let clips: HashSet<String> = hog
            .entries
            .iter()
            .map(|e| e.name.to_ascii_lowercase())
            .collect();
        let (mut keys, mut found, mut missing) = (0usize, 0usize, Vec::new());
        for t in text.tables.iter().filter(|t| t.name == "SubTitle") {
            let Some(kc) = t.columns.iter().position(|c| c.name == "key") else {
                continue;
            };
            for row in &t.rows {
                if let Some(Cell::Str(k)) = row.get(kc) {
                    keys += 1;
                    if clips.contains(&format!("{}.ogg", k.to_ascii_lowercase())) {
                        found += 1;
                    } else {
                        missing.push(k.clone());
                    }
                }
            }
        }
        voice.push(format!(
            "{stem}: {found}/{keys} voice keys in {language}.hog{}",
            if missing.is_empty() {
                String::new()
            } else {
                format!(" (missing: {})", missing.join(", "))
            }
        ));
    }

    println!(
        "lang scan: {} .dct files, {} entries, {} linked, {} attribute rows, max probe {}",
        dcts.len(),
        entries,
        linked,
        rows,
        max_probe
    );
    println!(
        "  {} language files joined to StringIDs; {} .chars files; column kinds {:?}",
        joined, glyph_lists, kinds
    );
    println!("  header unknowns (0x04, 0x08, 0x0c, 0x14) seen: {unk:x?}");
    for f in &per_file {
        println!("  {f}");
    }
    for v in &voice {
        println!("  {v}");
    }
    println!("  WorldDatabase displaynames: {names_ok}/{names} are string IDs");
    if !unresolved.is_empty() {
        println!("    not in the dictionaries: {}", unresolved.join(", "));
    }
    println!(
        "  .sx string constants that are string IDs: {sx_ids} of {sx_strings} ({} distinct IDs, {} scripts)",
        sx_unique.len(),
        sx_files.len()
    );
    println!("  problems: {}", problems.len());
    for p in problems.iter().take(20) {
        println!("    {p}");
    }
    Ok(())
}
