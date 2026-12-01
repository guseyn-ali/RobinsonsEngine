use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::campath::{
    dist, parse_polylines_chunk, parse_splines_chunk, PathSpline, SPLINE_PERIODIC,
};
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
                    "  {:<32} deg={} {:3} ctrl pts {:2} spans{}",
                    s.name,
                    s.degree,
                    s.control_points.len(),
                    s.span_knots().len().saturating_sub(1),
                    if s.is_periodic() { " periodic" } else { "" }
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
    let mut pair = PairStats::default();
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
        for sp in &splines_here {
            if sp.flags & !SPLINE_PERIODIC != 0 {
                println!(
                    "ERROR {}: {} has unknown flags {:#x}",
                    path.display(),
                    sp.name,
                    sp.flags
                );
                problems += 1;
            }
            if sp.domain().is_none() {
                println!(
                    "ERROR {}: {} is not a valid B-spline",
                    path.display(),
                    sp.name
                );
                problems += 1;
            }
            if let Some(poly) = polys_by_name.get(&sp.name) {
                pair.add(sp, poly);
            }
        }
    }

    println!(
        "{poly_chunks} 0x203 chunks ({total_polys} polylines), {spline_chunks} 0x210 chunks ({total_splines} splines), {problems} problems"
    );
    pair.print();
    if problems > 0 {
        anyhow::bail!("{problems} problems found");
    }
    Ok(())
}

/// How a `0x203` polyline relates to the `0x210` spline of the same name.
#[derive(Default)]
struct PairStats {
    pairs: usize,
    periodic: usize,
    /// Cubic pairs whose polyline has `3 * spans + 1` points (`+ 3` for periodic curves).
    layout_ok: usize,
    other_degree: Vec<String>,
    layout_bad: Vec<String>,
    ends: usize,
    ends_exact: usize,
    ends_max: f32,
    closing_ok: usize,
    handles: usize,
    handles_rule: usize,
    handles_rule_curves: usize,
}

impl PairStats {
    fn add(&mut self, sp: &PathSpline, poly: &[[f32; 3]]) {
        self.pairs += 1;
        if sp.degree != 3 {
            self.other_degree
                .push(format!("{} (degree {})", sp.name, sp.degree));
            return;
        }
        let knots = sp.span_knots();
        let spans = knots.len().saturating_sub(1);
        // Periodic curves carry one extra span that returns to the start point.
        let extra = usize::from(sp.is_periodic());
        self.periodic += extra;
        if spans == 0 || poly.len() != 3 * (spans + extra) + 1 {
            self.layout_bad.push(format!(
                "{} ({} points, {} spans)",
                sp.name,
                poly.len(),
                spans
            ));
            return;
        }
        self.layout_ok += 1;
        for (i, &u) in knots.iter().enumerate() {
            let d = dist(poly[3 * i], sp.eval_u(u));
            self.ends += 1;
            self.ends_max = self.ends_max.max(d);
            if d < 1e-3 {
                self.ends_exact += 1;
            }
        }
        if extra == 1 && dist(poly[0], poly[poly.len() - 1]) < 1e-4 {
            self.closing_ok += 1;
        }
        // Handle rule (a guess that fits most of the data): handles are a third of the chord
        // long, pointing along the neighbouring span ends' difference (clamped at the ends).
        let q: Vec<[f32; 3]> = poly.iter().step_by(3).copied().collect();
        let last = q.len() as isize - 1;
        let at = |i: isize| q[i.clamp(0, last) as usize];
        let dir = |i: isize| norm(sub(at(i + 1), at(i - 1)));
        let mut all = true;
        for k in 0..q.len() - 1 {
            let third = dist(q[k], q[k + 1]) / 3.0;
            let h1 = add(q[k], dir(k as isize), third);
            let h2 = add(q[k + 1], dir(k as isize + 1), -third);
            for (h, p) in [(h1, poly[3 * k + 1]), (h2, poly[3 * k + 2])] {
                self.handles += 1;
                if dist(h, p) < 2e-3 {
                    self.handles_rule += 1;
                } else {
                    all = false;
                }
            }
        }
        self.handles_rule_curves += usize::from(all);
    }

    fn print(&self) {
        println!(
            "{} 0x203/0x210 pairs by name ({} periodic); cubic with 3*spans+1 polyline points: {}; span-end points on the B-spline (<1 mm): {}/{} (max {:.5} m); periodic polylines closed: {}/{}",
            self.pairs,
            self.periodic,
            self.layout_ok,
            self.ends_exact,
            self.ends,
            self.ends_max,
            self.closing_ok,
            self.periodic
        );
        println!(
            "handle rule (chord/3 along neighbour difference): {}/{} handles, {}/{} curves exact",
            self.handles_rule, self.handles, self.handles_rule_curves, self.layout_ok
        );
        if !self.other_degree.is_empty() {
            println!("not cubic (not compared): {}", self.other_degree.join(", "));
        }
        if !self.layout_bad.is_empty() {
            println!("other point counts: {}", self.layout_bad.join(", "));
        }
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f32; 3], b: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s]
}

fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l > 1e-9 {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        [0.0; 3]
    }
}
