use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::dbl::Dbl;
use mtr_formats::light::{parse_lights, parse_locators, LightKind, LIGHT_CHUNK, LOCATOR_CHUNK};

#[derive(Subcommand)]
pub enum LightCmd {
    /// List lights (0x200) and locators (0x201) in a .dbl
    List { file: PathBuf },
    /// Parse every 0x200 and 0x201 chunk under a directory and report problems
    Scan { dir: PathBuf },
}

fn collect_dbls(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            collect_dbls(&path, out)?;
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dbl"))
        {
            out.push(path);
        }
    }
    Ok(())
}

pub fn run(cmd: LightCmd) -> Result<()> {
    match cmd {
        LightCmd::List { file } => {
            let bytes = fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
            let dbl = Dbl::parse(&bytes)?;
            for (ci, c) in dbl
                .chunks
                .iter()
                .enumerate()
                .filter(|(_, c)| c.kind == LIGHT_CHUNK)
            {
                let lights = parse_lights(c.data)?;
                println!("chunk {ci} (0x200): {} lights", lights.len());
                for (i, l) in lights.iter().enumerate() {
                    let kind = match l.kind {
                        LightKind::Point => "point".to_string(),
                        LightKind::Directional => "dir  ".to_string(),
                        LightKind::Ambient => "amb  ".to_string(),
                        LightKind::Unknown(v) => format!("?({v})"),
                    };
                    let [x, y, z] = l.position;
                    let [dx, dy, dz] = l.direction;
                    let [r, g, b, a] = l.color;
                    println!(
                        "  {i:>3}  {kind}  {:<24}  pos ({x:>8.2}, {y:>8.2}, {z:>8.2})  dir ({dx:>6.3}, {dy:>6.3}, {dz:>6.3})  rgb ({r:.3}, {g:.3}, {b:.3}, a={a:.1})  p68={:.2} p78={:.2} p7c={:.2}",
                        l.name, l.params[2], l.params[6], l.params[7]
                    );
                }
            }
            for (ci, c) in dbl
                .chunks
                .iter()
                .enumerate()
                .filter(|(_, c)| c.kind == LOCATOR_CHUNK)
            {
                let locs = parse_locators(c.data)?;
                println!("chunk {ci} (0x201): {} locators", locs.len());
                for (i, loc) in locs.iter().enumerate() {
                    let [x, y, z] = loc.position;
                    println!(
                        "  {i:>3}  {:<32}  pos ({x:>8.2}, {y:>8.2}, {z:>8.2})",
                        loc.name
                    );
                }
            }
        }
        LightCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();
            let (mut light_chunks, mut lights_total, mut loc_chunks, mut locs_total) =
                (0usize, 0usize, 0usize, 0usize);
            let mut kinds: BTreeMap<u32, usize> = BTreeMap::new();
            let mut problems = Vec::new();
            for f in &files {
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                let bytes = fs::read(f).with_context(|| format!("reading {}", f.display()))?;
                let dbl = Dbl::parse(&bytes)?;
                for c in &dbl.chunks {
                    match c.kind {
                        LIGHT_CHUNK => {
                            light_chunks += 1;
                            match parse_lights(c.data) {
                                Ok(lights) => {
                                    lights_total += lights.len();
                                    for (i, l) in lights.iter().enumerate() {
                                        *kinds.entry(l.kind.raw()).or_default() += 1;
                                        if let LightKind::Unknown(v) = l.kind {
                                            problems.push(format!(
                                                "{rel}: light {i} {:?} has unknown kind {v}",
                                                l.name
                                            ));
                                        }
                                        if l.color != l.color2 {
                                            problems.push(format!(
                                                "{rel}: light {i} {:?} color != color2",
                                                l.name
                                            ));
                                        }
                                        if l.position != l.position2 {
                                            problems.push(format!(
                                                "{rel}: light {i} {:?} position != position2",
                                                l.name
                                            ));
                                        }
                                        let [dx, dy, dz] = l.direction;
                                        let len = (dx * dx + dy * dy + dz * dz).sqrt();
                                        if (len - 1.0).abs() > 1e-3 {
                                            problems.push(format!(
                                                "{rel}: light {i} {:?} direction length {len:.4}",
                                                l.name
                                            ));
                                        }
                                    }
                                }
                                Err(e) => problems.push(format!("{rel} 0x200: {e}")),
                            }
                        }
                        LOCATOR_CHUNK => {
                            loc_chunks += 1;
                            match parse_locators(c.data) {
                                Ok(locs) => locs_total += locs.len(),
                                Err(e) => problems.push(format!("{rel} 0x201: {e}")),
                            }
                        }
                        _ => {}
                    }
                }
            }
            println!(
                "{light_chunks} 0x200 chunks ({lights_total} lights), {loc_chunks} 0x201 chunks ({locs_total} locators), {} problems",
                problems.len()
            );
            println!(
                "light kinds: {}",
                kinds
                    .iter()
                    .map(|(k, n)| format!("{k}:{n}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            for p in problems.iter().take(20) {
                println!("  PROBLEM {p}");
            }
        }
    }
    Ok(())
}
