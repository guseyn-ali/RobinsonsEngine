//! `mtr vis`: visibility regions, chunks `0x68` / `0x69`.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::dbl::Dbl;
use mtr_formats::node::{parse_nodes, Node};
use mtr_formats::visibility::{Visibility, CHUNK_REGIONS, CHUNK_TREE};

use crate::common::collect_dbls;

#[derive(Subcommand)]
pub(crate) enum VisCmd {
    /// List a level's regions, what each one sees and the scene nodes in it
    List { file: PathBuf },
    /// Parse every .dbl under a directory and check regions against the scene
    Scan { dir: PathBuf },
}

pub(crate) fn run(cmd: VisCmd) -> Result<()> {
    match cmd {
        VisCmd::List { file } => list(&file),
        VisCmd::Scan { dir } => scan(&dir),
    }
}

/// The level's regions and scene nodes, or `None` without a `0x69` chunk.
fn load(dbl: &Dbl) -> Result<Option<(Visibility, Vec<Node>)>> {
    let find = |k: u16| dbl.chunks.iter().find(|c| c.kind == k).map(|c| c.data);
    let Some(regions) = find(CHUNK_REGIONS) else {
        return Ok(None);
    };
    let tree = find(CHUNK_TREE).context("0x69 without 0x68")?;
    let nodes = parse_nodes(find(0x60).context("0x69 without 0x60")?)?;
    Ok(Some((
        Visibility::parse(regions, tree, nodes.len())?,
        nodes,
    )))
}

fn list(file: &Path) -> Result<()> {
    let bytes = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let Some((vis, nodes)) = load(&Dbl::parse(&bytes)?)? else {
        println!("no visibility regions (chunk 0x69)");
        return Ok(());
    };
    for (i, r) in vis.regions.iter().enumerate() {
        println!("{i:3} {} {:.1?}..{:.1?}", r.name, r.min, r.max);
        let sees: Vec<&str> = r
            .sees
            .iter()
            .map(|&s| vis.regions[s as usize].name.as_str())
            .collect();
        println!("      sees {}", sees.join(", "));
        let held: Vec<&str> = nodes
            .iter()
            .zip(&vis.node_region)
            .filter(|(_, r)| **r == Some(i as u32))
            .map(|(n, _)| n.name.as_str())
            .collect();
        println!("      {} nodes: {}", held.len(), held.join(", "));
    }
    Ok(())
}

fn scan(dir: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect_dbls(dir, &mut files)?;
    files.sort();
    let (mut levels, mut regions, mut placed, mut total) = (0, 0, 0, 0);
    let mut problems = Vec::new();
    for path in &files {
        let Ok(bytes) = fs::read(path) else { continue };
        let Ok(dbl) = Dbl::parse(&bytes) else {
            continue;
        };
        let (vis, nodes) = match load(&dbl) {
            Ok(Some(x)) => x,
            Ok(None) => continue,
            Err(e) => {
                problems.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        levels += 1;
        regions += vis.regions.len();
        total += nodes.len();
        placed += vis.node_region.iter().flatten().count();
        let mut bad = |what: String| problems.push(format!("{}: {what}", path.display()));
        if vis.regions.last().map(|r| r.name.as_str()) != Some("_REST_OF_WORLD_") {
            bad("last region is not _REST_OF_WORLD_".into());
        }
        for (i, r) in vis.regions.iter().enumerate() {
            if r.sees.contains(&(i as u32)) {
                bad(format!("{} lists itself", r.name));
            }
            if i + 1 == vis.regions.len() {
                continue;
            }
            // The turned box must fill the level-space bounds exactly.
            for a in 0..3 {
                let half: f32 = (0..3)
                    .map(|l| r.rotation[l][a].abs() * r.local_max[l])
                    .sum();
                let (lo, hi) = (r.centre[a] - half, r.centre[a] + half);
                if (lo - r.min[a]).abs() > 0.05 || (hi - r.max[a]).abs() > 0.05 {
                    bad(format!("{} box and bounds differ on axis {a}", r.name));
                }
            }
        }
    }
    println!(
        "{levels} levels, {regions} regions, {placed} of {total} nodes in one; {} problems",
        problems.len()
    );
    for p in problems.iter().take(20) {
        println!("  {p}");
    }
    Ok(())
}
