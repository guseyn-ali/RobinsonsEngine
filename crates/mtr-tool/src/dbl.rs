use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use mtr_formats::dbl::Dbl;

use crate::common::{collect_dbls, read_file};
use crate::DblCmd;

/// Printable ASCII strings of at least 4 characters, for a quick look at a chunk.
fn first_string(data: &[u8]) -> Option<String> {
    data.split(|&b| !(0x20..0x7F).contains(&b))
        .find(|s| s.len() >= 4)
        .map(|s| String::from_utf8_lossy(s).into_owned())
}

pub fn run(cmd: DblCmd) -> Result<()> {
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
            println!(
                "{:>3}  {:>10}  kind    ver  flg  {:>9}  {:>9}  first string",
                "#", "offset", "size", "trimmed"
            );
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

            println!(
                "{} files, {} parsed, {} failed",
                files.len(),
                files.len() - failures.len(),
                failures.len()
            );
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
