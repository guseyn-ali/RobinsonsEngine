use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::Subcommand;
use mtr_formats::ap::ApFile;
use mtr_formats::campath::parse_polylines_chunk;
use mtr_formats::dbl::Dbl;
use mtr_formats::node::parse_nodes;
use mtr_formats::sx::SxScript;
use mtr_formats::sx_ops::disassemble;

use crate::common::{collect_dbls, collect_ext};

#[derive(Subcommand)]
pub(crate) enum CameraCmd {
    /// Survey camera volumes, named camera actors, paths, and camera/path natives across the install
    Survey { dir: PathBuf },
}

pub(crate) fn run(cmd: CameraCmd) -> Result<()> {
    match cmd {
        CameraCmd::Survey { dir } => survey(&dir),
    }
}

fn survey(dir: &Path) -> Result<()> {
    let mut dbl_files = Vec::new();
    collect_dbls(dir, &mut dbl_files)?;
    dbl_files.sort();

    let mut vol_per_level: BTreeMap<String, usize> = BTreeMap::new();
    let mut vol_total = 0usize;
    let mut vol_key_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut vol_num_ranges: BTreeMap<String, (f32, f32, usize)> = BTreeMap::new();
    let mut vol_bool_counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();

    let mut cam_actors: Vec<(String, String, String, String, bool)> = Vec::new();
    let mut cam_actor_scripts: BTreeMap<String, usize> = BTreeMap::new();

    // Path name -> (level, point_count)
    let mut all_paths: Vec<(String, String, usize)> = Vec::new();
    let mut ap_path_refs: BTreeMap<String, Vec<(String, String, String)>> = BTreeMap::new();

    let world_dbls: Vec<PathBuf> = dbl_files
        .into_iter()
        .filter(|p| {
            p.to_string_lossy()
                .to_ascii_lowercase()
                .contains("/worlds/")
        })
        .collect();

    for dbl_path in &world_dbls {
        let lvl = dbl_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bytes = fs::read(dbl_path)?;
        let dbl = Dbl::parse(&bytes)?;

        let mut node_names: BTreeSet<String> = BTreeSet::new();
        let mut path_names_here: Vec<String> = Vec::new();
        for ch in &dbl.chunks {
            if ch.kind == 0x0060 {
                if let Ok(nodes) = parse_nodes(ch.trimmed()) {
                    for n in nodes {
                        node_names.insert(n.name.to_ascii_lowercase());
                    }
                }
            } else if ch.kind == 0x0203 {
                if let Ok(polys) = parse_polylines_chunk(ch.trimmed()) {
                    for p in polys {
                        path_names_here.push(p.name.clone());
                        all_paths.push((lvl.clone(), p.name, p.points.len()));
                    }
                }
            }
        }

        // Find matching .AP file
        let ap_path = dbl_path.with_extension("AP");
        let ap_path = if ap_path.is_file() {
            Some(ap_path)
        } else {
            dbl_path.parent().and_then(|dir| {
                fs::read_dir(dir)
                    .ok()?
                    .flatten()
                    .map(|e| e.path())
                    .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ap")))
            })
        };
        let Some(ap_path) = ap_path else {
            continue;
        };
        let ap_text = fs::read_to_string(&ap_path)?;
        let ap = ApFile::parse(&ap_text)?;

        for sec in &ap.sections {
            let ai = sec.script().unwrap_or("");
            let cls = sec.class().unwrap_or("");
            let ai_low = ai.to_ascii_lowercase();
            let name_low = sec.name.to_ascii_lowercase();

            if ai_low == "cameravolume.sx" {
                vol_total += 1;
                *vol_per_level.entry(lvl.clone()).or_default() += 1;
                for (k, v) in &sec.entries {
                    *vol_key_counts.entry(k.clone()).or_default() += 1;
                    if v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false") {
                        let ent = vol_bool_counts.entry(k.clone()).or_default();
                        if v.eq_ignore_ascii_case("true") {
                            ent.0 += 1;
                        } else {
                            ent.1 += 1;
                        }
                    } else if let Ok(num) = v.parse::<f32>() {
                        let ent = vol_num_ranges.entry(k.clone()).or_insert((num, num, 0));
                        ent.0 = ent.0.min(num);
                        ent.1 = ent.1.max(num);
                        ent.2 += 1;
                    }
                }
            } else if name_low.contains("cam")
                || ai_low.contains("cam")
                || cls.to_ascii_lowercase().contains("cam")
            {
                let has_node = node_names.contains(&name_low);
                *cam_actor_scripts
                    .entry(if ai.is_empty() {
                        format!("class:{cls}")
                    } else {
                        ai.to_string()
                    })
                    .or_default() += 1;
                cam_actors.push((
                    lvl.clone(),
                    sec.name.clone(),
                    cls.to_string(),
                    ai.to_string(),
                    has_node,
                ));
            }

            // Check if any .AP parameter value matches a path name in this level.
            for (k, v) in &sec.entries {
                for pn in &path_names_here {
                    if v.eq_ignore_ascii_case(pn) {
                        ap_path_refs.entry(pn.clone()).or_default().push((
                            lvl.clone(),
                            sec.name.clone(),
                            k.clone(),
                        ));
                    }
                }
            }
        }
    }

    println!(
        "=== Camera volumes (cameravolume.sx): {vol_total} across {} levels ===",
        vol_per_level.len()
    );
    for (lvl, cnt) in &vol_per_level {
        println!("  {lvl:<28} {cnt}");
    }
    println!("\nCamera volume .AP key distribution:");
    for k in [
        "ai/distance",
        "ai/distance_enable",
        "ai/pitch",
        "ai/pitch_enable",
        "ai/speed_threshhold",
        "ai/speed_threshhold_enable",
        "ai/sticky",
        "player_included",
        "ai/strMsgEnter",
        "ai/strMsgExit",
    ] {
        let cnt = vol_key_counts.get(k).copied().unwrap_or(0);
        if let Some((lo, hi, n)) = vol_num_ranges.get(k) {
            println!("  {k:<28} count={cnt:3}  range=[{lo:.2}, {hi:.2}] (n={n})");
        } else if let Some((t, f)) = vol_bool_counts.get(k) {
            println!("  {k:<28} count={cnt:3}  true={t}, false={f}");
        } else {
            println!("  {k:<28} count={cnt:3}");
        }
    }

    let with_node = cam_actors.iter().filter(|x| x.4).count();
    println!(
        "\n=== Named camera actors (non-volume): {} total ({with_node} have 0x60 scene node) ===",
        cam_actors.len()
    );
    for (script, cnt) in &cam_actor_scripts {
        println!("  {script:<32} {cnt}");
    }
    println!("  Sample named camera actors:");
    for (lvl, name, cls, ai, has_node) in cam_actors.iter().take(25) {
        println!("    {lvl:<24} {name:<28} class={cls:<12} ai={ai:<24} node={has_node}");
    }

    println!(
        "\n=== Camera/actor paths (0x203/0x210): {} paths across levels ({} referenced in .AP) ===",
        all_paths.len(),
        ap_path_refs.len()
    );
    for (pn, refs) in ap_path_refs.iter().take(25) {
        let sample = &refs[0];
        println!(
            "  {pn:<32} ({} refs, e.g. {} -> {} [{}])",
            refs.len(),
            sample.0,
            sample.1,
            sample.2
        );
    }

    // Survey .sx scripts for Camera / Cam / Path natives and path string literals
    let mut sx_files = Vec::new();
    collect_ext(dir, "sx", &mut sx_files)?;
    sx_files.sort();
    let mut native_stats: BTreeMap<String, (usize, usize, i32)> = BTreeMap::new();
    let mut sx_path_refs = 0usize;
    let path_set: BTreeSet<String> = all_paths
        .iter()
        .map(|(_, p, _)| p.to_ascii_lowercase())
        .collect();

    for sx_path in &sx_files {
        let bytes = fs::read(sx_path)?;
        let Ok(sx) = SxScript::parse(&bytes) else {
            continue;
        };
        let mut seen_in_file = BTreeSet::new();
        for n in &sx.natives {
            let nl = n.name.to_ascii_lowercase();
            if nl.contains("camera") || nl.contains("cam") || nl.contains("path") {
                seen_in_file.insert((n.name.clone(), n.stack_delta));
            }
        }
        // Count call_ext occurrences per native
        for func in disassemble(&sx) {
            let Ok(instrs) = &func.result else {
                continue;
            };
            for ins in instrs {
                if ins.opcode == 0x28 {
                    let Some(&idx) = ins.raw.get(1) else {
                        continue;
                    };
                    if let Some(n) = sx.natives.get(idx as usize) {
                        let nl = n.name.to_ascii_lowercase();
                        if nl.contains("camera") || nl.contains("cam") || nl.contains("path") {
                            let e =
                                native_stats
                                    .entry(n.name.clone())
                                    .or_insert((0, 0, n.stack_delta));
                            e.0 += 1;
                        }
                    }
                }
            }
        }
        for (name, _) in seen_in_file {
            if let Some(e) = native_stats.get_mut(&name) {
                e.1 += 1;
            }
        }
        for s in &sx.strings {
            if path_set.contains(&s.to_ascii_lowercase()) {
                sx_path_refs += 1;
            }
        }
    }

    println!(
        "\n=== Camera / Path natives ({} distinct, {sx_path_refs} path string refs in .sx) ===",
        native_stats.len()
    );
    for (name, (calls, scripts, delta)) in &native_stats {
        println!("  {name:<40} calls={calls:4}  scripts={scripts:3}  delta={delta:+2}");
    }

    Ok(())
}
