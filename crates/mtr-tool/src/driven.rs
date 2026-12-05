//! `mtr driven`: driven-key animation chunks `0x98` / `0x99` / `0x9A`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::dbl::Dbl;
use mtr_formats::driven::{self, mat_mul, DrivenAnim};
use mtr_formats::node::{parse_nodes, Node};

use crate::common::collect_dbls;

#[derive(Subcommand)]
pub(crate) enum DrivenCmd {
    /// List a level's drivers and what each one animates
    List { file: PathBuf },
    /// Parse every .dbl under a directory and check driven nodes against the scene
    Scan { dir: PathBuf },
}

pub(crate) fn run(cmd: DrivenCmd) -> Result<()> {
    match cmd {
        DrivenCmd::List { file } => list(&file),
        DrivenCmd::Scan { dir } => scan(&dir),
    }
}

/// The level's driven animation and scene nodes, or `None` without a `0x98` chunk.
fn load(dbl: &Dbl) -> Result<Option<(DrivenAnim, Vec<Node>)>> {
    let find = |k: u16| dbl.chunks.iter().find(|c| c.kind == k).map(|c| c.data);
    let Some(nodes) = find(driven::CHUNK_NODES) else {
        return Ok(None);
    };
    let anim = DrivenAnim::parse(
        Some(nodes),
        find(driven::CHUNK_CURVES),
        find(driven::CHUNK_DRIVERS),
    )?;
    let scene = find(0x60).map(parse_nodes).transpose()?.unwrap_or_default();
    Ok(Some((anim, scene)))
}

fn list(file: &Path) -> Result<()> {
    let bytes = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let dbl = Dbl::parse(&bytes)?;
    let Some((anim, scene)) = load(&dbl)? else {
        println!("no driven animation (chunk 0x98)");
        return Ok(());
    };
    let name = |i: u32| {
        scene
            .get(i as usize)
            .map(|n| n.name.as_str())
            .unwrap_or("?")
    };
    println!(
        "{} drivers, {} animated nodes, {} curves",
        anim.drivers.len(),
        anim.nodes.len(),
        anim.curves.len()
    );
    let mut by_driver: BTreeMap<u32, Vec<&driven::DrivenNode>> = BTreeMap::new();
    for n in &anim.nodes {
        let mut ds: Vec<u32> = n.channels.iter().map(|c| c.driver).collect();
        ds.dedup();
        for d in ds {
            by_driver.entry(d).or_default().push(n);
        }
    }
    for (i, d) in anim.drivers.iter().enumerate() {
        let nodes = by_driver.get(&(i as u32)).map(Vec::as_slice).unwrap_or(&[]);
        let range = anim
            .nodes
            .iter()
            .flat_map(|n| n.channels.iter().filter(|c| c.driver == i as u32))
            .filter_map(|c| anim.curves.get(c.curve as usize))
            .flat_map(|c| c.keys.iter().map(|k| k.time))
            .fold((f32::MAX, f32::MIN), |(lo, hi), t| (lo.min(t), hi.max(t)));
        print!("{i:4} {:<12} {:3} nodes", d.attribute(), nodes.len());
        if range.0 <= range.1 {
            print!("  keys {:.1}..{:.1}", range.0, range.1);
        }
        let mut parents: Vec<&str> = nodes.iter().map(|n| name(n.parent)).collect();
        parents.dedup();
        println!("  under {}", parents.join(", "));
    }
    Ok(())
}

fn scan(dir: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect_dbls(dir, &mut files)?;
    files.sort();
    let (mut levels, mut nodes, mut curves, mut drivers, mut keys) = (0, 0, 0, 0, 0);
    let (mut rest_ok, mut rest_off) = (0usize, 0usize);
    let mut problems = Vec::new();
    for path in &files {
        let Ok(bytes) = fs::read(path) else { continue };
        let Ok(dbl) = Dbl::parse(&bytes) else {
            continue;
        };
        let (anim, scene) = match load(&dbl) {
            Ok(Some(x)) => x,
            Ok(None) => continue,
            Err(e) => {
                problems.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        levels += 1;
        nodes += anim.nodes.len();
        curves += anim.curves.len();
        drivers += anim.drivers.len();
        keys += anim.curves.iter().map(|c| c.keys.len()).sum::<usize>();
        for (i, c) in anim.curves.iter().enumerate() {
            if c.keys.windows(2).any(|w| w[1].time < w[0].time) {
                problems.push(format!("{}: curve {i} keys out of order", path.display()));
            }
        }
        for (i, n) in anim.nodes.iter().enumerate() {
            let (Some(parent), Some(node)) =
                (scene.get(n.parent as usize), scene.get(n.node as usize))
            else {
                problems.push(format!(
                    "{}: node record {i} bad node index",
                    path.display()
                ));
                continue;
            };
            for c in &n.channels {
                if c.driver as usize >= anim.drivers.len() || c.curve as usize >= anim.curves.len()
                {
                    problems.push(format!(
                        "{}: node record {i} channel points past the tables",
                        path.display()
                    ));
                }
            }
            // The rest pose placed under the parent should land on the node's own matrix.
            let world = mat_mul(&n.rest().matrix(), &parent.transform);
            let err = (0..4)
                .flat_map(|r| (0..4).map(move |c| (r, c)))
                .map(|(r, c)| (world[r][c] - node.transform[r][c]).abs())
                .fold(0.0f32, f32::max);
            let scale = n.translate.iter().fold(1.0f32, |m, v| m.max(v.abs()));
            if err <= 2e-3 * scale.max(1.0) + 0.02 {
                rest_ok += 1;
            } else {
                rest_off += 1;
            }
        }
    }
    println!(
        "{levels} levels with driven animation: {drivers} drivers, {nodes} animated nodes, {curves} curves, {keys} keys"
    );
    println!(
        "rest pose x parent = node matrix: {rest_ok} of {} ({rest_off} differ: not a parse problem, see docs/formats.md)",
        rest_ok + rest_off
    );
    println!("{} problems", problems.len());
    for p in problems.iter().take(20) {
        println!("  {p}");
    }
    if !problems.is_empty() {
        anyhow::bail!("{} problems found", problems.len());
    }
    Ok(())
}
