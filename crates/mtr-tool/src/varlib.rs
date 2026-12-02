//! `mtr varlib` subcommands: `list` (one VLIB file) and `scan` (whole install).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::varlib::VarLib;

use crate::common::collect_ext;

#[derive(Subcommand)]
pub enum VarlibCmd {
    /// List records and fields in a VLIB file (e.g. weapons.lib)
    List { file: PathBuf },
    /// Print typed player gadget/weapon definitions from weapons.lib
    Weapons { file: PathBuf },
    /// Scan all .lib (VLIB) files in a game install
    Scan { root: PathBuf },
}

pub fn run(cmd: VarlibCmd) -> Result<()> {
    match cmd {
        VarlibCmd::List { file } => cmd_list(&file),
        VarlibCmd::Weapons { file } => cmd_weapons(&file),
        VarlibCmd::Scan { root } => cmd_scan(&root),
    }
}

fn cmd_weapons(path: &Path) -> Result<()> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let lib = VarLib::parse(&data)?;
    let defs = lib.player_weapons();
    println!("{} player weapon definitions from {}:", defs.len(), path.display());
    for w in defs {
        println!(
            "  {:<16} ({}) cc={} proj={} rof={:.2}s speed={:.1}m/s fuse={:.2}s range={:.1}m dmg={:.1} rad={:.1}m bounces={} sfx=({},{},{}) fx=({},{}) msg={}",
            w.id, w.display_name, w.type_cc, w.projectile, w.rate_of_fire, w.speed, w.fuse, w.range,
            w.damage, w.damage_radius, w.max_bounces, w.fire_sound, w.live_sound, w.impact_sound,
            w.live_particle, w.impact_particle, w.impact_message
        );
    }
    Ok(())
}

fn cmd_list(path: &Path) -> Result<()> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let lib = VarLib::parse(&data)?;
    println!(
        "{}: version={:#x}, {} records, {} keys, {}/{} bytes accounted",
        path.display(),
        lib.version,
        lib.records.len(),
        lib.keys.len(),
        lib.bytes_accounted,
        data.len()
    );
    for (i, r) in lib.records.iter().enumerate() {
        let name = r.get_str("name").unwrap_or("-");
        let class = r.get_str("class").unwrap_or("-");
        println!("  [{i:3}] {:36} class={:<12} name={} ({} fields)", r.path, class, name, r.fields.len());
    }
    Ok(())
}

fn cmd_scan(root: &Path) -> Result<()> {
    let mut libs = Vec::new();
    collect_ext(root, "lib", &mut libs)?;

    let mut parsed = 0usize;
    let mut total_records = 0usize;
    let mut total_fields = 0usize;
    let mut accounted_bytes = 0usize;
    let mut total_bytes = 0usize;
    let mut problems = Vec::new();

    for path in &libs {
        let data = match std::fs::read(path) {
            Ok(d) => d,
            Err(e) => {
                problems.push(format!("{}: read error: {e}", path.display()));
                continue;
            }
        };
        if !data.starts_with(b"VLIB") {
            continue;
        }
        total_bytes += data.len();
        match VarLib::parse(&data) {
            Ok(lib) => {
                parsed += 1;
                total_records += lib.records.len();
                total_fields += lib.records.iter().map(|r| r.fields.len()).sum::<usize>();
                accounted_bytes += lib.bytes_accounted;
            }
            Err(e) => problems.push(format!("{}: {e}", path.display())),
        }
    }

    println!(
        "{parsed} VLIB files, {total_records} records, {total_fields} fields, {accounted_bytes}/{total_bytes} bytes accounted, {} problems",
        problems.len()
    );
    for p in problems.iter().take(20) {
        println!("  PROBLEM: {p}");
    }
    Ok(())
}
