use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::campath::{max_dist_to_polyline, parse_polylines_chunk, parse_splines_chunk};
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
    let mut matched_pairs = 0usize;
    let mut bsp_errs = Vec::new();
    let mut bez_errs = Vec::new();
    let mut cat_errs = Vec::new();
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
        let mut polys_by_name: HashMap<String, Vec<[f32; 3]>> = HashMap::new();
        let mut splines_here = Vec::new();
        for (idx, ch) in dbl.chunks.iter().enumerate() {
            if ch.kind == 0x0203 {
                poly_chunks += 1;
                match parse_polylines_chunk(ch.trimmed()) {
                    Ok(ps) => {
                        total_polys += ps.len();
                        for p in ps {
                            polys_by_name.insert(p.name.clone(), p.points);
                        }
                    }
                    Err(e) => {
                        println!("ERROR {} chunk {idx} (0x203): {e}", path.display());
                        problems += 1;
                    }
                }
            } else if ch.kind == 0x0210 {
                spline_chunks += 1;
                match parse_splines_chunk(ch.trimmed()) {
                    Ok(ss) => {
                        total_splines += ss.len();
                        splines_here.extend(ss);
                    }
                    Err(e) => {
                        println!("ERROR {} chunk {idx} (0x210): {e}", path.display());
                        problems += 1;
                    }
                }
            }
        }
        for sp in splines_here {
            if let Some(poly) = polys_by_name.get(&sp.name) {
                matched_pairs += 1;
                let ts: Vec<f32> = (0..=64).map(|k| k as f32 / 64.0).collect();
                let s_bsp: Vec<[f32; 3]> = ts.iter().map(|&t| sp.eval(t)).collect();
                let s_bez: Vec<[f32; 3]> = ts.iter().map(|&t| sp.eval_bezier(t)).collect();
                let s_cat: Vec<[f32; 3]> = ts.iter().map(|&t| sp.eval_catmull_rom(t)).collect();
                bsp_errs.push(max_dist_to_polyline(&s_bsp, poly));
                bez_errs.push(max_dist_to_polyline(&s_bez, poly));
                cat_errs.push(max_dist_to_polyline(&s_cat, poly));
            }
        }
    }

    let stats = |v: &mut Vec<f32>| -> (f32, f32, f32) {
        if v.is_empty() {
            return (0.0, 0.0, 0.0);
        }
        v.sort_by(|a, b| a.total_cmp(b));
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        let median = v[v.len() / 2];
        let max = *v.last().unwrap_or(&0.0);
        (mean, median, max)
    };
    let (bm, bmed, bmax) = stats(&mut bsp_errs);
    let (zm, zmed, zmax) = stats(&mut bez_errs);
    let (cm, cmed, cmax) = stats(&mut cat_errs);

    println!(
        "{poly_chunks} 0x203 chunks ({total_polys} polylines), {spline_chunks} 0x210 chunks ({total_splines} splines), {matched_pairs} paired; bspline mean={bm:.4}m med={bmed:.4}m max={bmax:.4}m | bezier mean={zm:.4}m med={zmed:.4}m max={zmax:.4}m | catmull mean={cm:.4}m med={cmed:.4}m max={cmax:.4}m; {problems} problems"
    );
    if problems > 0 {
        anyhow::bail!("{problems} problems found");
    }
    Ok(())
}
