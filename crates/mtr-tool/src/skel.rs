use std::collections::BTreeMap;

use anyhow::Result;
use mtr_formats::{dbl::Dbl, skeleton::parse_skeleton};

use crate::common::{collect_dbls, read_file, SKINNED_MESH_CHUNK};
use crate::SkelCmd;

pub fn run(cmd: SkelCmd) -> Result<()> {
    match cmd {
        SkelCmd::List { file } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes)?;
            for (ci, c) in dbl
                .chunks
                .iter()
                .enumerate()
                .filter(|(_, c)| c.kind == SKINNED_MESH_CHUNK)
            {
                let Some(bones) = parse_skeleton(c.data)? else {
                    println!("chunk {ci}: no skeleton");
                    continue;
                };
                println!("chunk {ci}: {} bones", bones.len());
                // Depth = number of parent hops to record 0 (guarding against cycles).
                for (i, b) in bones.iter().enumerate() {
                    let (mut depth, mut p) = (0, i);
                    while p != 0 && depth < bones.len() {
                        p = bones[p].parent as usize;
                        depth += 1;
                    }
                    let [x, y, z] = b.position();
                    println!(
                        "  {i:>3} {:indent$}{:<16} grp {:>2} {}  pos ({x:>7.3}, {y:>7.3}, {z:>7.3})",
                        "",
                        b.name,
                        b.group,
                        if b.percent[0] > 0 { format!("{:>3}%", b.percent[0]) } else { "    ".into() },
                        indent = depth * 2
                    );
                }
            }
        }
        SkelCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();
            let mut palette_entries = 0usize;
            let (mut chunks, mut with, mut bones_total, mut max_err, mut worst) =
                (0, 0, 0, 0f32, String::new());
            let mut sizes: BTreeMap<usize, usize> = BTreeMap::new();
            let mut problems = Vec::new();
            for f in &files {
                let bytes = read_file(f)?;
                let dbl = Dbl::parse(&bytes)?;
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                for c in dbl.chunks.iter().filter(|c| c.kind == SKINNED_MESH_CHUNK) {
                    chunks += 1;
                    match parse_skeleton(c.data) {
                        Ok(None) => {}
                        Ok(Some(bones)) => {
                            with += 1;
                            bones_total += bones.len();
                            // Every bone palette entry must name a bone of this skeleton.
                            if let Ok(models) = mtr_formats::mesh::parse_models(c.data) {
                                for p in models.iter().flat_map(|m| &m.parts) {
                                    for &b in p.palettes.iter().flatten() {
                                        palette_entries += 1;
                                        if b as usize >= bones.len() {
                                            problems.push(format!(
                                                "{rel}: palette names bone {b} of {}",
                                                bones.len()
                                            ));
                                        }
                                    }
                                }
                            }
                            *sizes.entry(bones.len() / 50 * 50).or_default() += 1;
                            for b in &bones {
                                // How far bind × inverse_bind is from identity.
                                let mut err = 0f32;
                                for i in 0..4 {
                                    for j in 0..4 {
                                        let v: f32 = (0..4)
                                            .map(|k| b.bind[i][k] * b.inverse_bind[k][j])
                                            .sum();
                                        err = err.max((v - if i == j { 1.0 } else { 0.0 }).abs());
                                    }
                                }
                                if err > max_err {
                                    max_err = err;
                                    worst = format!("{rel} {:?}", b.name);
                                }
                            }
                        }
                        Err(e) => problems.push(format!("{rel}: {e}")),
                    }
                }
            }
            println!(
                "{chunks} 0x23 chunks, {with} with skeletons, {bones_total} bones, \
                 {palette_entries} palette entries checked, {} problems",
                problems.len()
            );
            println!("bone counts (bucketed by 50): {sizes:?}");
            println!("largest |bind × inverse_bind − I|: {max_err:.4} ({worst})");
            for p in problems.iter().take(15) {
                println!("  PROBLEM {p}");
            }
        }
    }
    Ok(())
}
