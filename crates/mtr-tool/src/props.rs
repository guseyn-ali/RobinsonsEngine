use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::Result;
use clap::Subcommand;
use mtr_formats::dbl::Dbl;
use mtr_formats::props::PropsChunk;

use crate::common::{collect_dbls, read_file};

const PROPS_CHUNK: u16 = 0x209;

#[derive(Subcommand)]
pub enum PropsCmd {
    /// List 0x209 per-model properties in one .dbl file
    List { file: PathBuf },
    /// Scan all .dbl files under a directory for 0x209 properties
    Scan { dir: PathBuf },
}

fn classify_val(v: &str) -> &'static str {
    if v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false") {
        "bool"
    } else if v.parse::<i64>().is_ok() {
        "int"
    } else if v.parse::<f64>().is_ok() {
        "float"
    } else {
        "string"
    }
}

pub fn run(cmd: PropsCmd) -> Result<()> {
    match cmd {
        PropsCmd::List { file } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes)?;
            let mut found = false;
            for chunk in dbl.chunks.iter().filter(|c| c.kind == PROPS_CHUNK) {
                found = true;
                let parsed = PropsChunk::parse(chunk.trimmed())?;
                println!("{} records:", parsed.records.len());
                for rec in &parsed.records {
                    let pairs: Vec<String> = rec
                        .entries
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect();
                    println!("  instance #{}: {}", rec.instance_index, pairs.join(", "));
                }
            }
            if !found {
                println!("no 0x209 chunks in {}", file.display());
            }
        }
        PropsCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();

            let mut chunks = 0usize;
            let mut records = 0usize;
            let mut key_counts: BTreeMap<String, (usize, BTreeSet<&'static str>)> = BTreeMap::new();
            let mut problems = Vec::new();

            for f in &files {
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                let bytes = read_file(f)?;
                let Ok(dbl) = Dbl::parse(&bytes) else {
                    continue;
                };
                for c in dbl.chunks.iter().filter(|c| c.kind == PROPS_CHUNK) {
                    chunks += 1;
                    match PropsChunk::parse(c.trimmed()) {
                        Ok(parsed) => {
                            records += parsed.records.len();
                            for rec in &parsed.records {
                                let inst_entry = key_counts
                                    .entry("instance_index".into())
                                    .or_insert_with(|| (0, BTreeSet::new()));
                                inst_entry.0 += 1;
                                inst_entry.1.insert("int");
                                for (k, v) in &rec.entries {
                                    let entry = key_counts
                                        .entry(k.clone())
                                        .or_insert_with(|| (0, BTreeSet::new()));
                                    entry.0 += 1;
                                    entry.1.insert(classify_val(v));
                                }
                            }
                        }
                        Err(e) => problems.push(format!("{rel}: {e}")),
                    }
                }
            }

            println!(
                "{chunks} 0x209 chunks, {records} records, {} distinct keys, {} problems",
                key_counts.len(),
                problems.len()
            );
            for (k, (count, types)) in &key_counts {
                let ts: Vec<&str> = types.iter().copied().collect();
                println!("  {k:36} {count:5}  [{}]", ts.join(", "));
            }
            for p in problems.iter().take(20) {
                println!("  PROBLEM {p}");
            }
        }
    }
    Ok(())
}
