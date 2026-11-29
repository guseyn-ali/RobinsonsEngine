use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use mtr_formats::hog::Hog;

#[derive(Parser)]
#[command(name = "mtr", about = "Inspect Meet the Robinsons game data")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Work with .hog archives
    Hog {
        #[command(subcommand)]
        cmd: HogCmd,
    },
    /// Work with .dbl chunk bundles
    Dbl {
        #[command(subcommand)]
        cmd: DblCmd,
    },
    /// Work with textures (dbl chunk 0x82)
    Tex {
        #[command(subcommand)]
        cmd: TexCmd,
    },
}

#[derive(Subcommand)]
enum TexCmd {
    /// List textures in a .dbl
    List { file: PathBuf },
    /// Decode textures in a .dbl to PNG files
    Export {
        file: PathBuf,
        #[arg(short, long, default_value = "extracted")]
        out: PathBuf,
    },
    /// Check every texture under a directory: formats, sizes, bounds
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
enum DblCmd {
    /// List the chunks in a bundle
    List { file: PathBuf },
    /// Write each chunk's data to <out>/<index>_<kind>.bin
    Extract {
        file: PathBuf,
        #[arg(short, long, default_value = "extracted")]
        out: PathBuf,
    },
    /// Parse every .dbl under a directory and summarise chunk types
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
enum HogCmd {
    /// List the files in an archive
    List { archive: PathBuf },
    /// Extract every file (or only the named ones) into a directory
    Extract {
        archive: PathBuf,
        #[arg(short, long, default_value = "extracted")]
        out: PathBuf,
        /// Only extract these entry names (case-insensitive)
        names: Vec<String>,
    },
}

fn open_hog(path: &Path) -> Result<Hog<BufReader<File>>> {
    let f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    Hog::open(BufReader::new(f)).with_context(|| format!("parsing {}", path.display()))
}

/// Turns an archive entry name into a relative path that cannot escape `out`.
fn safe_relative(name: &str) -> Result<PathBuf> {
    let p = PathBuf::from(name.replace('\\', "/"));
    if p.components().any(|c| !matches!(c, Component::Normal(_))) {
        bail!("refusing unsafe entry name {name:?}");
    }
    Ok(p)
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Hog { cmd: HogCmd::List { archive } } => {
            let hog = open_hog(&archive)?;
            let h = &hog.header;
            println!(
                "{}: {} files, alignment {:#x}, hashes {:08x}/{:08x}",
                archive.display(),
                hog.entries.len(),
                h.alignment,
                h.hash_0c,
                h.hash_18
            );
            for e in &hog.entries {
                println!("{:>10}  {:#010x}  {:08x}  {}", e.size, e.offset, e.hash, e.name);
            }
        }
        Cmd::Hog { cmd: HogCmd::Extract { archive, out, names } } => {
            let mut hog = open_hog(&archive)?;
            let wanted: Vec<_> = hog
                .entries
                .iter()
                .filter(|e| names.is_empty() || names.iter().any(|n| n.eq_ignore_ascii_case(&e.name)))
                .cloned()
                .collect();
            if wanted.is_empty() {
                bail!("no matching entries");
            }
            for e in &wanted {
                let dest = out.join(safe_relative(&e.name)?);
                if let Some(dir) = dest.parent() {
                    fs::create_dir_all(dir)?;
                }
                fs::write(&dest, hog.read(e)?).with_context(|| format!("writing {}", dest.display()))?;
            }
            println!("extracted {} files to {}", wanted.len(), out.display());
        }
        Cmd::Dbl { cmd } => dbl_cmd(cmd)?,
        Cmd::Tex { cmd } => tex_cmd(cmd)?,
    }
    Ok(())
}

const TEXTURE_CHUNK: u16 = 0x82;

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<()> {
    let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(rgba)?;
    Ok(())
}

/// A file-system-safe PNG name for a texture.
fn png_name(chunk: usize, t: &mtr_formats::texture::TextureInfo) -> String {
    let base = t.name.rsplit(['\\', '/']).next().unwrap_or("").trim_end_matches(".tga");
    let clean: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    format!("{chunk:02}_{:03}_{clean}.png", t.index)
}

fn tex_cmd(cmd: TexCmd) -> Result<()> {
    use mtr_formats::dbl::Dbl;
    use mtr_formats::texture::{TexFormat, TextureSet};
    use std::collections::BTreeMap;

    match cmd {
        TexCmd::List { file } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes)?;
            for (ci, c) in dbl.chunks.iter().enumerate().filter(|(_, c)| c.kind == TEXTURE_CHUNK) {
                let set = TextureSet::parse(c.data)?;
                println!("chunk {ci}: {} textures ({})", set.textures.len(), set.source_path);
                for t in &set.textures {
                    println!(
                        "  {:>3}  {:<10}  {:>4}x{:<4}  px@{:#08x}  pal@{:#08x} ({:>3})  {}",
                        t.index,
                        format!("{:?}", t.format),
                        t.width,
                        t.height,
                        t.pixel_offset,
                        t.palette_offset,
                        t.palette_len,
                        t.name
                    );
                }
            }
        }
        TexCmd::Export { file, out } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes)?;
            fs::create_dir_all(&out)?;
            let (mut ok, mut failed) = (0, 0);
            for (ci, c) in dbl.chunks.iter().enumerate().filter(|(_, c)| c.kind == TEXTURE_CHUNK) {
                let set = TextureSet::parse(c.data)?;
                for t in &set.textures {
                    match set.decode_rgba(t) {
                        Ok(rgba) => {
                            write_png(&out.join(png_name(ci, t)), t.width, t.height, &rgba)?;
                            ok += 1;
                        }
                        Err(e) => {
                            eprintln!("skip: {e}");
                            failed += 1;
                        }
                    }
                }
            }
            println!("wrote {ok} PNGs to {} ({failed} skipped)", out.display());
        }
        TexCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();
            let mut formats: BTreeMap<u32, (usize, String)> = BTreeMap::new();
            let (mut total, mut decoded, mut sets, mut animated) = (0usize, 0usize, 0usize, 0usize);
            let mut problems = Vec::new();
            for f in &files {
                let bytes = read_file(f)?;
                let dbl = Dbl::parse(&bytes)?;
                for c in dbl.chunks.iter().filter(|c| c.kind == TEXTURE_CHUNK) {
                    sets += 1;
                    let set = match TextureSet::parse(c.data) {
                        Ok(s) => s,
                        Err(e) => {
                            problems.push(format!("{}: {e}", f.display()));
                            continue;
                        }
                    };
                    for t in &set.textures {
                        total += 1;
                        let entry = formats.entry(t.raw_format).or_insert((0, String::new()));
                        entry.0 += 1;
                        if entry.1.is_empty() {
                            let rel = f.strip_prefix(&dir).unwrap_or(f).display();
                            entry.1 = format!("{rel} #{} {}x{} {}", t.index, t.width, t.height, t.name);
                        }
                        if t.is_animated() {
                            animated += 1;
                            continue;
                        }
                        if matches!(t.format, TexFormat::Unknown(_)) {
                            continue;
                        }
                        match set.decode_rgba(t) {
                            Ok(_) => decoded += 1,
                            Err(e) => problems.push(format!("{}: {e}", f.display())),
                        }
                    }
                }
            }
            println!(
                "{sets} texture sets, {total} textures, {decoded} decoded, {animated} animated (no inline pixels), {} problems",
                problems.len()
            );
            println!("\nformat   count  example");
            for (fmt, (n, ex)) in &formats {
                println!("{fmt:#06x}  {n:>6}  [{:?}] {ex}", TexFormat::from_raw(*fmt));
            }
            for p in problems.iter().take(20) {
                println!("  PROBLEM {p}");
            }
        }
    }
    Ok(())
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("reading {}", path.display()))
}

/// Printable ASCII strings of at least 4 characters, for a quick look at a chunk.
fn first_string(data: &[u8]) -> Option<String> {
    data.split(|&b| !(0x20..0x7F).contains(&b))
        .find(|s| s.len() >= 4)
        .map(|s| String::from_utf8_lossy(s).into_owned())
}

fn collect_dbls(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            collect_dbls(&path, out)?;
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dbl")) {
            out.push(path);
        }
    }
    Ok(())
}

fn dbl_cmd(cmd: DblCmd) -> Result<()> {
    use mtr_formats::dbl::Dbl;
    use std::collections::{BTreeMap, BTreeSet};

    match cmd {
        DblCmd::List { file } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes).with_context(|| format!("parsing {}", file.display()))?;
            let h = &dbl.header;
            println!(
                "{}: platform {}, {} chunks, max chunk {:#x}",
                file.display(),
                dbl.platform_str(),
                h.chunk_count,
                h.max_chunk_size
            );
            println!("{:>3}  {:>10}  kind    ver  flg  {:>9}  {:>9}  first string", "#", "offset", "size", "trimmed");
            for (i, c) in dbl.chunks.iter().enumerate() {
                println!(
                    "{:>3}  {:#010x}  {:#06x}  {:>3}  {:>3}  {:>9}  {:>9}  {}",
                    i,
                    c.offset,
                    c.kind,
                    c.version,
                    c.flags,
                    c.data.len(),
                    c.trimmed().len(),
                    first_string(c.data).unwrap_or_default()
                );
            }
        }
        DblCmd::Extract { file, out } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes).with_context(|| format!("parsing {}", file.display()))?;
            fs::create_dir_all(&out)?;
            for (i, c) in dbl.chunks.iter().enumerate() {
                fs::write(out.join(format!("{i:03}_{:04x}.bin", c.kind)), c.trimmed())?;
            }
            println!("extracted {} chunks to {}", dbl.chunks.len(), out.display());
        }
        DblCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();

            #[derive(Default)]
            struct Stats {
                count: usize,
                bytes: u64,
                flags: BTreeSet<u16>,
                versions: BTreeSet<u16>,
                tags: BTreeSet<String>,
                example: Option<PathBuf>,
            }
            let mut kinds: BTreeMap<u16, Stats> = BTreeMap::new();
            let mut platforms: BTreeMap<String, usize> = BTreeMap::new();
            let mut failures = Vec::new();
            let mut max_mismatch = 0;

            for f in &files {
                let bytes = read_file(f)?;
                match Dbl::parse(&bytes) {
                    Ok(dbl) => {
                        *platforms.entry(dbl.platform_str()).or_default() += 1;
                        let max = dbl.chunks.iter().map(|c| c.data.len()).max().unwrap_or(0);
                        if max as u32 != dbl.header.max_chunk_size {
                            max_mismatch += 1;
                        }
                        for c in &dbl.chunks {
                            let s = kinds.entry(c.kind).or_default();
                            s.count += 1;
                            s.bytes += c.data.len() as u64;
                            s.flags.insert(c.flags);
                            s.versions.insert(c.version);
                            s.tags.insert(c.tag.clone());
                            s.example.get_or_insert_with(|| f.clone());
                        }
                    }
                    Err(e) => failures.push(format!("{}: {e}", f.display())),
                }
            }

            println!("{} files, {} parsed, {} failed", files.len(), files.len() - failures.len(), failures.len());
            println!("platforms: {platforms:?}");
            println!("files where header max_chunk_size != largest chunk: {max_mismatch}");
            for f in &failures {
                println!("  FAIL {f}");
            }
            println!("\n kind    count      total MB  versions  flags      tags      example");
            for (kind, s) in &kinds {
                let example = s
                    .example
                    .as_ref()
                    .and_then(|p| p.strip_prefix(&dir).ok())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                println!(
                    "{kind:#06x}  {:>6}  {:>12.2}  {:<8}  {:<9}  {:<8}  {example}",
                    s.count,
                    s.bytes as f64 / 1_048_576.0,
                    format!("{:x?}", s.versions),
                    format!("{:?}", s.flags),
                    format!("{:?}", s.tags),
                );
            }
        }
    }
    Ok(())
}
