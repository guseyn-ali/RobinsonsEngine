//! CLI subcommands for `0x0284` navmesh chunks (`mtr navmesh list|scan`).

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use mtr_formats::dbl::Dbl;
use mtr_formats::navmesh::{NavMeshChunk, CHUNK_NAVMESH};

use crate::common::collect_ext;
use crate::NavmeshCmd;

pub fn run(cmd: NavmeshCmd) -> Result<()> {
    match cmd {
        NavmeshCmd::List { file } => cmd_list(&file),
        NavmeshCmd::Scan { dir } => cmd_scan(&dir),
    }
}

fn cmd_list(file: &Path) -> Result<()> {
    let bytes = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let dbl = Dbl::parse(&bytes).context("parsing DBL")?;
    let mut count = 0usize;
    for (idx, ch) in dbl.chunks.iter().enumerate() {
        if ch.kind != CHUNK_NAVMESH {
            continue;
        }
        let nm = NavMeshChunk::parse(ch.data)
            .with_context(|| format!("parsing 0x0284 chunk #{idx}"))?;
        println!(
            "chunk #{idx:3}: tris={:4} verts={:4} nodes={:3} bytes={}/{} sphere=({:.1}, {:.1}, {:.1}, r={:.1})",
            nm.tris.len(),
            nm.verts.len(),
            nm.tree_nodes,
            nm.bytes_accounted,
            ch.data.len(),
            nm.sphere[0],
            nm.sphere[1],
            nm.sphere[2],
            nm.sphere[3],
        );
        count += 1;
    }
    println!("{count} navmesh chunks in {}", file.display());
    Ok(())
}

fn cmd_scan(dir: &Path) -> Result<()> {
    let mut dbls = Vec::new();
    collect_ext(dir, "dbl", &mut dbls)?;
    dbls.sort();

    let mut files_with = 0usize;
    let mut chunks = 0usize;
    let mut total_tris = 0usize;
    let mut total_verts = 0usize;
    let mut total_bytes = 0usize;
    let mut total_accounted = 0usize;
    let mut problems = 0usize;

    for path in &dbls {
        let Ok(bytes) = fs::read(path) else { continue };
        let Ok(dbl) = Dbl::parse(&bytes) else { continue };
        let mut had = false;
        for (idx, ch) in dbl.chunks.iter().enumerate() {
            if ch.kind != CHUNK_NAVMESH {
                continue;
            }
            had = true;
            chunks += 1;
            total_bytes += ch.data.len();
            match NavMeshChunk::parse(ch.data) {
                Ok(nm) => {
                    total_tris += nm.tris.len();
                    total_verts += nm.verts.len();
                    total_accounted += nm.bytes_accounted;
                }
                Err(e) => {
                    problems += 1;
                    if problems <= 20 {
                        eprintln!("PROBLEM {} chunk #{idx}: {e}", path.display());
                    }
                }
            }
        }
        if had {
            files_with += 1;
        }
    }

    println!(
        "{files_with} files, {chunks} 0x0284 chunks, {total_tris} tris, {total_verts} verts, {total_accounted}/{total_bytes} bytes accounted, {problems} problems"
    );
    Ok(())
}
