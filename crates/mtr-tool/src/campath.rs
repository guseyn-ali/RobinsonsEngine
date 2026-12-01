use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::campath::{parse_polylines_chunk, parse_splines_chunk};
use mtr_formats::dbl::Dbl;

use crate::common::collect_dbls;

#[derive(Subcommand)]
pub(crate) enum CampathCmd {
    /// List 0x203 polylines and 0x210 splines in a .dbl file
    List { file: PathBuf },
    /// Scan every .dbl under a directory for 0x203 and 0x210 camera paths
    Scan { dir: PathBuf },
}

pub(crate) fn run(cmd: CampathCmd) -> Result<()> {
    match cmd {
        CampathCmd::List { file } => list(&file),
        CampathCmd::Scan { dir } => scan(&dir),
    }
}

fn list(file: &Path) -> Result<()> {
    let bytes = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let dbl = Dbl::parse(&bytes).with_context(|| format!("parsing {}", file.display()))?;
    for (idx, ch) in dbl.chunks.iter().enumerate() {
        if ch.kind == 0x0203 {
            let paths = parse_polylines_chunk(ch.trimmed())?;
            println!("chunk {idx} (0x203): {} polylines", paths.len());
            for p in &paths {
                let first = p.points.first().copied().unwrap_or([0.0; 3]);
                println!(
                    "  {:<32} {:3} pts  start=[{:.2}, {:.2}, {:.2}]",
                    p.name,
                    p.points.len(),
                    first[0],
                    first[1],
                    first[2]
                );
            }
        } else if ch.kind == 0x0210 {
            let splines = parse_splines_chunk(ch.trimmed())?;
            println!("chunk {idx} (0x210): {} splines", splines.len());
            for s in &splines {
                println!(
                    "  {:<32} deg={} {:3} ctrl pts",
                    s.name,
                    s.degree,
                    s.control_points.len()
                );
            }
        }
    }
    Ok(())
}

fn scan(dir: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect_dbls(dir, &mut files)?;
    files.sort();
    let mut poly_chunks = 0usize;
    let mut spline_chunks = 0usize;
    let mut total_polys = 0usize;
    let mut total_splines = 0usize;
    let mut problems = 0usize;

    for path in &files {
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                println!("ERROR {}: {e}", path.display());
                problems += 1;
                continue;
            }
        };
        let dbl = match Dbl::parse(&bytes) {
            Ok(d) => d,
            Err(_) => continue,
        };
        for (idx, ch) in dbl.chunks.iter().enumerate() {
            if ch.kind == 0x0203 {
                poly_chunks += 1;
                match parse_polylines_chunk(ch.trimmed()) {
                    Ok(ps) => total_polys += ps.len(),
                    Err(e) => {
                        println!("ERROR {} chunk {idx} (0x203): {e}", path.display());
                        problems += 1;
                    }
                }
            } else if ch.kind == 0x0210 {
                spline_chunks += 1;
                match parse_splines_chunk(ch.trimmed()) {
                    Ok(ss) => total_splines += ss.len(),
                    Err(e) => {
                        println!("ERROR {} chunk {idx} (0x210): {e}", path.display());
                        problems += 1;
                    }
                }
            }
        }
    }

    println!(
        "{poly_chunks} 0x203 chunks ({total_polys} polylines), {spline_chunks} 0x210 chunks ({total_splines} splines), {problems} problems"
    );
    if problems > 0 {
        anyhow::bail!("{problems} problems found");
    }
    Ok(())
}
