use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::dbl::Dbl;

use crate::common::collect_dbls;

#[derive(Subcommand)]
pub enum ParticleCmd {
    /// Survey particle chunks, name strings, and cross-references across .dbl files
    Survey { dir: PathBuf },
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

fn parse_name_table(data: &[u8]) -> Vec<String> {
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
    }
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
                    names_by_kind.insert(c.kind, parse_name_table(c.data));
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

        // Cross-references: 0x64 -> 0x66, 0x66 -> 0x65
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
