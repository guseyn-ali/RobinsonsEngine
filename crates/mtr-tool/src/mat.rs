use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;

use crate::common::{collect_dbls, load_scene, read_file};
use crate::MatCmd;

pub fn run(cmd: MatCmd) -> Result<()> {
    match cmd {
        MatCmd::List { file } => {
            let bytes = read_file(&file)?;
            let s = load_scene(&bytes)?;
            let tex_name = |i: u16| {
                s.textures
                    .as_ref()
                    .and_then(|t| t.textures.get(i as usize))
                    .map_or("<missing>".to_string(), |t| t.name.clone())
            };
            for (i, m) in s.materials.iter().enumerate() {
                if m.layers.is_empty() {
                    println!("{i:>4}  (none)");
                }
                for (k, l) in m.layers.iter().enumerate() {
                    println!(
                        "{:>4}{} tex {:>3}  flags {:02x} {:02x?}  colour {:08x}  {:<32}  {}",
                        if k == 0 { i.to_string() } else { String::new() },
                        if k == 0 { " " } else { "+" },
                        l.texture,
                        l.flags_03,
                        l.flags_04,
                        l.color,
                        l.name,
                        tex_name(l.texture)
                    );
                }
            }
        }
        MatCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();
            let (mut n_files, mut n_mats, mut n_groups) = (0usize, 0usize, 0usize);
            let (mut lists_checked, mut lists_match) = (0usize, 0usize);
            let mut layer_counts: BTreeMap<usize, usize> = BTreeMap::new();
            let mut group_flags: BTreeMap<(u32, u32), usize> = BTreeMap::new();
            let mut problems: Vec<String> = Vec::new();
            for f in &files {
                let bytes = read_file(f)?;
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                let s = match load_scene(&bytes) {
                    Ok(s) => s,
                    Err(e) => {
                        problems.push(format!("{rel}: {e:#}"));
                        continue;
                    }
                };
                if s.materials.is_empty() && s.meshes.is_empty() {
                    continue;
                }
                n_files += 1;
                if s.texture_sets > 1 {
                    problems.push(format!("{rel}: {} texture sets", s.texture_sets));
                }
                let tex_count = s.textures.as_ref().map_or(0, |t| t.textures.len());
                n_mats += s.materials.len();
                for (i, m) in s.materials.iter().enumerate() {
                    *layer_counts.entry(m.layers.len()).or_default() += 1;
                    for l in &m.layers {
                        if l.texture as usize >= tex_count {
                            problems.push(format!(
                                "{rel}: material {i} uses texture {} of {tex_count}",
                                l.texture
                            ));
                        }
                    }
                }
                if s.meshes.len() != s.model_lists.len() {
                    problems.push(format!(
                        "{rel}: {} mesh chunks but {} 0x29 chunks",
                        s.meshes.len(),
                        s.model_lists.len()
                    ));
                }
                for (models, lists) in s.meshes.iter().zip(&s.model_lists) {
                    if models.len() != lists.len() {
                        problems.push(format!(
                            "{rel}: {} models but {} material lists",
                            models.len(),
                            lists.len()
                        ));
                        continue;
                    }
                    for (mi, (m, list)) in models.iter().zip(lists).enumerate() {
                        let mut used = BTreeSet::new();
                        for p in &m.parts {
                            for g in &p.groups {
                                n_groups += 1;
                                *group_flags.entry((g.flags, g.unknown_04)).or_default() += 1;
                                if g.material as usize >= s.materials.len() {
                                    problems.push(format!(
                                        "{rel}: model {mi} group uses material {} of {}",
                                        g.material,
                                        s.materials.len()
                                    ));
                                }
                                // 0x29 lists the textures of every layer of the model's materials.
                                if let Some(mat) = s.materials.get(g.material as usize) {
                                    used.extend(mat.layers.iter().map(|l| l.texture as u32));
                                }
                            }
                        }
                        lists_checked += 1;
                        if used == list.iter().copied().collect::<BTreeSet<_>>() {
                            lists_match += 1;
                        } else if problems.len() < 200 {
                            problems.push(format!(
                                "{rel}: model {mi} {:?} groups use {used:?}, 0x29 says {list:?}",
                                m.name
                            ));
                        }
                    }
                }
            }
            println!(
                "{n_files} files with materials or meshes, {n_mats} materials, {n_groups} groups"
            );
            println!("layers per material: {layer_counts:?}");
            println!("0x29 texture lists matching the groups' material textures: {lists_match} of {lists_checked}");
            println!(
                "group (flags, +0x04): {}",
                group_flags
                    .iter()
                    .map(|((a, b), n)| format!("({a:#x},{b}):{n}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            // List mismatches are informational (0x29 uses its own numbering); the rest are errors.
            let (lists, errors): (Vec<_>, Vec<_>) =
                problems.iter().partition(|p| p.contains("0x29 says"));
            println!(
                "{} errors, {} 0x29 list mismatches (first 200 kept)",
                errors.len(),
                lists.len()
            );
            for p in errors.iter().take(15) {
                println!("  ERROR {p}");
            }
            let (empty, other): (Vec<&String>, Vec<&String>) = lists
                .iter()
                .copied()
                .partition(|p| p.contains("groups use {}"));
            println!("  {} from models with no geometry; others:", empty.len());
            for p in other.iter().take(10) {
                println!("  list  {p}");
            }
        }
    }
    Ok(())
}
