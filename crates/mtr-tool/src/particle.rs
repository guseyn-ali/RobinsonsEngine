use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::ap::ApFile;
use mtr_formats::dbl::Dbl;
use mtr_formats::light::{parse_locators, LOCATOR_CHUNK};
use mtr_formats::node::parse_nodes;
use mtr_formats::particle::{is_particle_chunk, parse_bundle};
use mtr_formats::worlddb::WorldDatabase;

use crate::common::collect_dbls;

#[derive(Subcommand)]
pub enum ParticleCmd {
    /// Survey particle chunks, name strings, and cross-references across .dbl files
    Survey { dir: PathBuf },
    /// List particle systems, effects, and emitters in one .dbl file
    List { file: PathBuf },
    /// Parse every particle chunk under a directory, accounting for every byte
    Scan { dir: PathBuf },
    /// Check how every level places particle emitters (0x60 nodes, 0x201 locators, .AP, WorldDatabase)
    Place { dir: PathBuf },
}

fn is_particle_kind(kind: u16, version: u16) -> bool {
    version == 10 && matches!(kind, 0x64..=0x6D | 0x84..=0x8C)
}

fn is_name_kind(kind: u16) -> bool {
    matches!(kind, 0x84 | 0x85 | 0x88 | 0x8A | 0x8B | 0x8C)
}

fn read_u16(b: &[u8], off: usize) -> Option<u16> {
    b.get(off..off + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_cstr(b: &[u8], off: usize) -> String {
    let slice = match b.get(off..) {
        Some(s) => s,
        None => return String::new(),
    };
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

fn parse_name_table_raw(data: &[u8]) -> Vec<String> {
    let Some(count) = read_u16(data, 0) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        let Some(off) = read_u32(data, 4 + i * 4) else {
            break;
        };
        out.push(read_cstr(data, off as usize));
    }
    out
}

fn parse_var_records(data: &[u8]) -> Vec<&[u8]> {
    let Some(count) = read_u16(data, 0) else {
        return Vec::new();
    };
    let mut offs = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        let Some(off) = read_u32(data, 4 + i * 4) else {
            break;
        };
        offs.push(off as usize);
    }
    let mut out = Vec::with_capacity(offs.len());
    for i in 0..offs.len() {
        let start = offs[i];
        let end = offs
            .get(i + 1)
            .copied()
            .unwrap_or(data.len())
            .min(data.len());
        if start <= end {
            out.push(&data[start..end]);
        }
    }
    out
}

pub fn run(cmd: ParticleCmd) -> Result<()> {
    match cmd {
        ParticleCmd::Survey { dir } => survey(&dir),
        ParticleCmd::List { file } => list(&file),
        ParticleCmd::Scan { dir } => scan(&dir),
        ParticleCmd::Place { dir } => place(&dir),
    }
}

fn list(file: &PathBuf) -> Result<()> {
    let bytes = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let dbl = Dbl::parse(&bytes)?;
    let bundle = parse_bundle(&dbl)?;

    println!(
        "{}: {} systems (0x64), {} effects (0x66), {} emitters (0x65), {} 0x6A, {} 0x6C, {} 0x6D",
        file.display(),
        bundle.systems.len(),
        bundle.effects.len(),
        bundle.emitters.len(),
        bundle.records_6a.len(),
        bundle.records_6c.len(),
        bundle.records_6d.len()
    );

    if !bundle.systems.is_empty() {
        println!("\nSystems (0x64):");
        for (i, s) in bundle.systems.iter().enumerate() {
            let fx = bundle
                .effects
                .get(s.effect_index as usize)
                .map(|e| e.name.as_str())
                .unwrap_or("OUT_OF_RANGE");
            println!(
                "  [{i:>2}] {:<28} -> effect[{}] {} (flags=0x{:08x})",
                s.name, s.effect_index, fx, s.flags
            );
        }
    }

    if !bundle.effects.is_empty() {
        println!("\nEffects (0x66):");
        for (i, fx) in bundle.effects.iter().enumerate() {
            let parts: Vec<String> = fx
                .entries
                .iter()
                .map(|e| {
                    let em = bundle
                        .emitters
                        .get(e.emitter_index as usize)
                        .map(|m| m.name.as_str())
                        .unwrap_or("OUT_OF_RANGE");
                    format!("{em} (delay={:.2}, dur={:.2})", e.delay, e.duration)
                })
                .collect();
            println!("  [{i:>2}] {:<28} -> [{}]", fx.name, parts.join(", "));
        }
    }

    if !bundle.emitters.is_empty() {
        println!("\nEmitters (0x65):");
        for (i, em) in bundle.emitters.iter().enumerate() {
            println!("  [{i:>2}] {:<28} (extra={})", em.name, em.extra.len());
        }
    }

    Ok(())
}

fn scan(dir: &PathBuf) -> Result<()> {
    let mut files = Vec::new();
    collect_dbls(dir, &mut files)?;
    files.sort();

    let mut particle_files = 0usize;
    let mut total_chunks = 0usize;
    let mut total_bytes = 0usize;
    let mut header_bytes = 0usize;
    let mut record_bytes = 0usize;
    let mut padding_bytes = 0usize;
    let mut unexplained_bytes = 0usize;
    let mut systems_total = 0usize;
    let mut effects_total = 0usize;
    let mut emitters_total = 0usize;
    let mut rec_6a_total = 0usize;
    let mut rec_6c_total = 0usize;
    let mut rec_6d_total = 0usize;
    let mut problems: Vec<String> = Vec::new();

    for f in &files {
        let rel = f.strip_prefix(dir).unwrap_or(f).display().to_string();
        let bytes = fs::read(f).with_context(|| format!("reading {}", f.display()))?;
        let dbl = match Dbl::parse(&bytes) {
            Ok(d) => d,
            Err(e) => {
                problems.push(format!("{rel}: Dbl::parse: {e}"));
                continue;
            }
        };
        let pchunk_count = dbl.chunks.iter().filter(|c| is_particle_chunk(c)).count();
        if pchunk_count == 0 {
            continue;
        }
        particle_files += 1;

        match parse_bundle(&dbl) {
            Ok(bundle) => {
                total_chunks += bundle.stats.len();
                for st in &bundle.stats {
                    total_bytes += st.total_bytes;
                    header_bytes += st.header_bytes;
                    record_bytes += st.record_bytes;
                    padding_bytes += st.padding_bytes;
                    unexplained_bytes += st.unexplained_bytes;
                    if st.unexplained_bytes > 0 {
                        problems.push(format!(
                            "{rel} chunk 0x{:04x}: {} unexplained bytes",
                            st.kind, st.unexplained_bytes
                        ));
                    }
                    if st.header_bytes + st.record_bytes + st.padding_bytes + st.unexplained_bytes
                        != st.total_bytes
                    {
                        problems.push(format!("{rel} chunk 0x{:04x}: byte sum mismatch", st.kind));
                    }
                }
                for (i, s) in bundle.systems.iter().enumerate() {
                    if (s.effect_index as usize) >= bundle.effects.len() {
                        problems.push(format!(
                            "{rel} 0x64[{i}] {}: effect_index {} >= {}",
                            s.name,
                            s.effect_index,
                            bundle.effects.len()
                        ));
                    }
                }
                for (i, fx) in bundle.effects.iter().enumerate() {
                    for (j, e) in fx.entries.iter().enumerate() {
                        if (e.emitter_index as usize) >= bundle.emitters.len() {
                            problems.push(format!(
                                "{rel} 0x66[{i}].entries[{j}] {}: emitter_index {} >= {}",
                                fx.name,
                                e.emitter_index,
                                bundle.emitters.len()
                            ));
                        }
                    }
                }
                for (i, r) in bundle.records_6c.iter().enumerate() {
                    if (r.ref_6a_index as usize) >= bundle.records_6a.len() {
                        problems.push(format!(
                            "{rel} 0x6c[{i}] {}: ref_6a_index {} >= {}",
                            r.name,
                            r.ref_6a_index,
                            bundle.records_6a.len()
                        ));
                    }
                }
                systems_total += bundle.systems.len();
                effects_total += bundle.effects.len();
                emitters_total += bundle.emitters.len();
                rec_6a_total += bundle.records_6a.len();
                rec_6c_total += bundle.records_6c.len();
                rec_6d_total += bundle.records_6d.len();
            }
            Err(e) => problems.push(format!("{rel}: {e}")),
        }
    }

    let accounted = header_bytes + record_bytes + padding_bytes;
    println!(
        "{particle_files} particle files, {total_chunks} chunks, {accounted}/{total_bytes} bytes accounted for (header={header_bytes}, records={record_bytes}, padding={padding_bytes}, unexplained={unexplained_bytes}), {} problems",
        problems.len()
    );
    println!(
        "records: {systems_total} systems (0x64), {effects_total} effects (0x66), {emitters_total} emitters (0x65), {rec_6a_total} 0x6A, {rec_6c_total} 0x6C, {rec_6d_total} 0x6D"
    );
    for p in problems.iter().take(20) {
        println!("  PROBLEM: {p}");
    }
    Ok(())
}

fn survey(dir: &PathBuf) -> Result<()> {
    let mut files = Vec::new();
    collect_dbls(dir, &mut files)?;
    files.sort();

    let mut kind_totals: BTreeMap<u16, (usize, usize, usize)> = BTreeMap::new(); // (files, records, bytes)
    let mut particle_files = 0usize;

    for f in &files {
        let rel = f.strip_prefix(dir).unwrap_or(f).display().to_string();
        let bytes = fs::read(f).with_context(|| format!("reading {}", f.display()))?;
        let dbl = Dbl::parse(&bytes)?;

        let has_particle = dbl
            .chunks
            .iter()
            .any(|c| is_particle_kind(c.kind, c.version));
        if !has_particle {
            continue;
        }
        particle_files += 1;
        println!(
            "=== {rel} ({} bytes, {} chunks) ===",
            bytes.len(),
            dbl.chunks.len()
        );

        let mut names_by_kind: BTreeMap<u16, Vec<String>> = BTreeMap::new();
        let mut chunks_by_kind: BTreeMap<u16, &[u8]> = BTreeMap::new();

        for c in &dbl.chunks {
            if is_particle_kind(c.kind, c.version) {
                chunks_by_kind.insert(c.kind, c.data);
                if is_name_kind(c.kind) {
                    names_by_kind.insert(c.kind, parse_name_table_raw(c.data));
                }
            }
        }

        for c in &dbl.chunks {
            let count = if is_particle_kind(c.kind, c.version) {
                read_u16(c.data, 0).unwrap_or(0) as usize
            } else if c.kind == 0x82 {
                read_u32(c.data, 0).unwrap_or(0) as usize
            } else {
                0
            };
            let table_type = if is_particle_kind(c.kind, c.version) {
                read_u16(c.data, 2).unwrap_or(0)
            } else {
                0
            };
            println!(
                "  chunk 0x{:04x} ver={} flags={:<2} size={:<6} count={:<4} table_type={}",
                c.kind,
                c.version,
                c.flags,
                c.data.len(),
                count,
                table_type
            );
            if is_particle_kind(c.kind, c.version) {
                let entry = kind_totals.entry(c.kind).or_insert((0, 0, 0));
                entry.0 += 1;
                entry.1 += count;
                entry.2 += c.data.len();
            }
        }

        for (nk, names) in &names_by_kind {
            println!("  names 0x{nk:04x} ({}):", names.len());
            for (i, n) in names.iter().enumerate() {
                println!("    [{i:>3}] {n}");
            }
        }

        if let Some(c64) = chunks_by_kind.get(&0x64) {
            let cnt = read_u16(c64, 0).unwrap_or(0) as usize;
            let stride = read_u32(c64, 4).unwrap_or(0) as usize;
            let n64 = names_by_kind.get(&0x84);
            let n66 = names_by_kind.get(&0x85);
            println!("  xref 0x64 -> 0x66 ({cnt} records, stride {stride}):");
            for i in 0..cnt {
                let off = 8 + i * stride;
                if let Some(rec) = c64.get(off..off + stride) {
                    let fx_idx = read_u16(rec, 4).unwrap_or(u16::MAX) as usize;
                    let src_name = n64
                        .and_then(|v| v.get(i))
                        .map(|s| s.as_str())
                        .unwrap_or("?");
                    let dst_name = n66
                        .and_then(|v| v.get(fx_idx))
                        .map(|s| s.as_str())
                        .unwrap_or("OUT_OF_RANGE");
                    println!("    0x64[{i:>2}] {src_name:<28} -> 0x66[{fx_idx:>2}] {dst_name}");
                }
            }
        }

        if let Some(c66) = chunks_by_kind.get(&0x66) {
            let recs = parse_var_records(c66);
            let n66 = names_by_kind.get(&0x85);
            let n65 = names_by_kind.get(&0x88);
            println!("  xref 0x66 -> 0x65 ({} records):", recs.len());
            for (i, rec) in recs.iter().enumerate() {
                let sub_cnt = read_u32(rec, 8).unwrap_or(0) as usize;
                let fx_name = n66
                    .and_then(|v| v.get(i))
                    .map(|s| s.as_str())
                    .unwrap_or("?");
                let mut targets = Vec::with_capacity(sub_cnt);
                for s in 0..sub_cnt {
                    if let Some(em_idx) = read_u32(rec, 12 + s * 20) {
                        let em_name = n65
                            .and_then(|v| v.get(em_idx as usize))
                            .map(|s| s.as_str())
                            .unwrap_or("OUT_OF_RANGE");
                        targets.push(format!("0x65[{em_idx}] {em_name}"));
                    }
                }
                println!("    0x66[{i:>2}] {fx_name:<28} -> [{}]", targets.join(", "));
            }
        }
    }

    println!("\n=== Summary: {particle_files} particle files ===");
    println!("kind    files  records     bytes");
    for (k, (fc, rc, bc)) in &kind_totals {
        println!("0x{k:04x}  {fc:>5}  {rc:>7}  {bc:>8}");
    }
    Ok(())
}

fn load_particle_names(path: &Path) -> Result<(HashSet<String>, HashSet<String>)> {
    if !path.is_file() {
        return Ok((HashSet::new(), HashSet::new()));
    }
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let dbl = Dbl::parse(&bytes)?;
    let bundle = parse_bundle(&dbl)?;
    let sys = bundle
        .systems
        .into_iter()
        .map(|s| s.name.to_ascii_lowercase())
        .collect();
    let fx = bundle
        .effects
        .into_iter()
        .map(|e| e.name.to_ascii_lowercase())
        .collect();
    Ok((sys, fx))
}

fn place(game_dir: &Path) -> Result<()> {
    let wdb_path = game_dir.join("data/WorldDatabase.txt");
    let wdb = if wdb_path.is_file() {
        let text = fs::read_to_string(&wdb_path)
            .with_context(|| format!("reading {}", wdb_path.display()))?;
        Some(WorldDatabase::parse(&text))
    } else {
        None
    };

    let pdir = game_dir.join("data_dx/particles");
    let (univ_sys, univ_fx) = load_particle_names(&pdir.join("universal.dbl"))?;

    let worlds_dir = game_dir.join("data_dx/Worlds");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&worlds_dir)
        .with_context(|| format!("reading {}", worlds_dir.display()))?
        .filter_map(|e| e.ok().map(|d| d.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();

    let mut total_ap_emitters = 0usize;
    let mut total_pos_resolved = 0usize;
    let mut total_def_resolved = 0usize;
    let mut total_both_resolved = 0usize;
    let mut unresolved_list: Vec<String> = Vec::new();

    for dir in &dirs {
        let level = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let dbl_path = dir.join(format!("{level}.DBL"));
        let ap_path = dir.join(format!("{level}.AP"));
        if !dbl_path.is_file() {
            continue;
        }

        let dbl_bytes = fs::read(&dbl_path)?;
        let dbl = Dbl::parse(&dbl_bytes)?;
        let mut node_names: HashSet<String> = HashSet::new();
        let mut loc_names: HashSet<String> = HashSet::new();
        for c in &dbl.chunks {
            if c.kind == 0x0060 {
                if let Ok(nodes) = parse_nodes(c.data) {
                    for n in nodes {
                        node_names.insert(n.name.to_ascii_lowercase());
                    }
                }
            } else if c.kind == LOCATOR_CHUNK {
                if let Ok(locs) = parse_locators(c.data) {
                    for l in locs {
                        loc_names.insert(l.name.to_ascii_lowercase());
                    }
                }
            }
        }

        // Gather particle definitions: <level>.dbl + universal.dbl + WorldDatabase particlesN
        let mut sys_names = univ_sys.clone();
        let mut fx_names = univ_fx.clone();
        let (lsys, lfx) = load_particle_names(&pdir.join(format!("{level}.dbl")))?;
        sys_names.extend(lsys);
        fx_names.extend(lfx);

        let mut extra_files = Vec::new();
        if let Some(ref db) = wdb {
            for idx in 1..=8 {
                let key = format!("particles{idx}");
                if let Some(val) = db.get(level, &key) {
                    let fname = format!("{}.dbl", val.trim().to_ascii_lowercase());
                    let ep = pdir.join(&fname);
                    if ep.is_file() {
                        let (es, ef) = load_particle_names(&ep)?;
                        sys_names.extend(es);
                        fx_names.extend(ef);
                    }
                    extra_files.push(val.trim().to_string());
                }
            }
        }

        let maxp = wdb
            .as_ref()
            .and_then(|db| db.get(level, "maxparticles"))
            .unwrap_or("-");

        let mut ap_count = 0usize;
        let mut pos_ok = 0usize;
        let mut def_ok = 0usize;
        let mut both_ok = 0usize;
        let mut level_unresolved = Vec::new();

        if ap_path.is_file() {
            let ap_text = fs::read_to_string(&ap_path)?;
            let ap = ApFile::parse(&ap_text)?;
            for sec in &ap.sections {
                if let Some(em_name) = sec.get("emitter_name") {
                    let em_trim = em_name.trim();
                    if em_trim.is_empty() || em_trim.eq_ignore_ascii_case("none") {
                        continue;
                    }
                    ap_count += 1;
                    let key = sec.name.to_ascii_lowercase();
                    let has_pos = node_names.contains(&key) || loc_names.contains(&key);
                    let em_low = em_trim.to_ascii_lowercase();
                    let has_def = sys_names.contains(&em_low) || fx_names.contains(&em_low);
                    if has_pos {
                        pos_ok += 1;
                    }
                    if has_def {
                        def_ok += 1;
                    }
                    if has_pos && has_def {
                        both_ok += 1;
                    } else {
                        let why = match (has_pos, has_def) {
                            (false, true) => "no 0x60/0x201 pos",
                            (true, false) => "no 0x64/0x66 def",
                            (false, false) => "no pos & no def",
                            _ => "",
                        };
                        level_unresolved.push(format!("{} -> {} ({why})", sec.name, em_trim));
                    }
                }
            }
        }

        total_ap_emitters += ap_count;
        total_pos_resolved += pos_ok;
        total_def_resolved += def_ok;
        total_both_resolved += both_ok;
        for u in &level_unresolved {
            unresolved_list.push(format!("{level}: {u}"));
        }

        let extras = if extra_files.is_empty() {
            String::new()
        } else {
            format!(" [{}]", extra_files.join(", "))
        };
        println!(
            "{level:<26} max={maxp:<5} pos={pos_ok:>2}/{ap_count:<2} def={def_ok:>2}/{ap_count:<2} both={both_ok:>2}/{ap_count:<2}{extras}"
        );
    }

    println!(
        "\nTotal: pos={total_pos_resolved}/{total_ap_emitters}, def={total_def_resolved}/{total_ap_emitters}, both={total_both_resolved}/{total_ap_emitters}"
    );
    if !unresolved_list.is_empty() {
        println!("\nUnresolved ({}):", unresolved_list.len());
        for u in &unresolved_list {
            println!("  {u}");
        }
    }
    Ok(())
}
