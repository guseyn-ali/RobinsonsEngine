//! Survey enemy AI scripts, `.AP` parameters, and `weapons.lib` records (`mtr ai survey`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use mtr_formats::ap::ApFile;
use mtr_formats::sx::SxScript;
use mtr_formats::sx_ops::{disassemble, Operand};
use mtr_formats::varlib::VarLib;

use crate::AiCmd;

const TARGET_SCRIPTS: &[&str] = &[
    "antsmall.sx",
    "armyant.sx",
    "sentry.sx",
    "hoplight.sx",
    "zumzat.sx",
    "bug.sx",
    "spike.sx",
    "robotscrewball.sx",
];

pub fn run(cmd: AiCmd) -> Result<()> {
    match cmd {
        AiCmd::Survey { dir, script } => cmd_survey(&dir, script.as_deref()),
    }
}

fn cmd_survey(game_dir: &Path, filter: Option<&str>) -> Result<()> {
    let scripts_dir = game_dir.join("data/scripts");
    let worlds_dir = game_dir.join("data_dx/Worlds");
    let weapons_path = game_dir.join("data/var/weapons/weapons.lib");

    let varlib = if weapons_path.is_file() {
        let bytes = fs::read(&weapons_path)
            .with_context(|| format!("reading {}", weapons_path.display()))?;
        Some(VarLib::parse(&bytes).context("parsing weapons.lib")?)
    } else {
        None
    };

    // Index all .AP placements across worlds by lowercase script basename.
    let mut ap_by_script: BTreeMap<String, ApStats> = BTreeMap::new();
    if worlds_dir.is_dir() {
        for ent in fs::read_dir(&worlds_dir)? {
            let ent = ent?;
            let path = ent.path();
            if !path.is_dir() {
                continue;
            }
            let level = ent.file_name().to_string_lossy().to_string();
            let ap_path = path.join(format!("{level}.AP"));
            if !ap_path.is_file() {
                continue;
            }
            let text = fs::read_to_string(&ap_path)
                .with_context(|| format!("reading {}", ap_path.display()))?;
            let Ok(ap) = ApFile::parse(&text) else {
                continue;
            };
            for sec in &ap.sections {
                // Direct `ai=...` as well as spawner sub-keys (`st1/ai=...`, `st2/ai=...`, etc.).
                for (k, v) in &sec.entries {
                    let kl = k.to_ascii_lowercase();
                    if kl == "ai" || kl.ends_with("/ai") {
                        let key = Path::new(v)
                            .file_name()
                            .map(|f| f.to_string_lossy().to_ascii_lowercase())
                            .unwrap_or_else(|| v.to_ascii_lowercase());
                        let prefix = kl.strip_suffix("ai").unwrap_or("");
                        let entry = ap_by_script.entry(key).or_default();
                        *entry.levels.entry(level.clone()).or_default() += 1;
                        entry.total += 1;
                        for (pk, pv) in &sec.entries {
                            let pkl = pk.to_ascii_lowercase();
                            let ai_prefix = format!("{prefix}ai/");
                            if pkl.starts_with(&ai_prefix) {
                                let short = pk[prefix.len()..].to_string();
                                entry.params.entry(short).or_default().push(pv.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    let list: Vec<String> = match filter {
        Some(f) => vec![f.to_string()],
        None => TARGET_SCRIPTS.iter().map(|s| (*s).to_string()).collect(),
    };

    for name in list {
        let Some(path) = find_script(&scripts_dir, &name) else {
            println!("=== {name} (not found in {}) ===", scripts_dir.display());
            continue;
        };
        let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        let sx = SxScript::parse(&bytes).with_context(|| format!("parsing {}", path.display()))?;
        let key = name.to_ascii_lowercase();
        let ap = ap_by_script.get(&key);
        print_script_survey(&name, &sx, ap, varlib.as_ref());
    }

    Ok(())
}

#[derive(Default)]
struct ApStats {
    total: usize,
    levels: BTreeMap<String, usize>,
    params: BTreeMap<String, Vec<String>>,
}

fn find_script(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.is_file() {
        return Some(exact);
    }
    let want = name.to_ascii_lowercase();
    fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        e.file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case(&want)
            .then(|| e.path())
    })
}

fn is_ai_native(name: &str) -> bool {
    name.starts_with("Ai")
        || name.starts_with("UseNavMesh_")
        || name.starts_with("NavMeshFollower_")
}

fn print_script_survey(
    name: &str,
    sx: &SxScript,
    ap: Option<&ApStats>,
    varlib: Option<&VarLib>,
) {
    println!("============================================================");
    println!("SCRIPT: {name}");
    if let Some(ap) = ap {
        let lvls: Vec<String> = ap
            .levels
            .iter()
            .map(|(l, c)| format!("{l}={c}"))
            .collect();
        println!("Placements: {} ({})", ap.total, lvls.join(", "));
    } else {
        println!("Placements: 0");
    }

    // 1. States & handlers
    let mut states = BTreeSet::new();
    let mut handlers = Vec::new();
    let mut other_fns = Vec::new();
    for f in &sx.functions {
        if let Some(st) = f.name.strip_suffix("__Enter") {
            states.insert(st.to_string());
        } else if f.name.starts_with("Handle_") || f.name.starts_with("HandleD_") {
            handlers.push(f.name.clone());
        } else if !f.name.contains("__") {
            other_fns.push(f.name.clone());
        }
    }
    if !states.is_empty() {
        let s: Vec<&str> = states.iter().map(String::as_str).collect();
        println!("States (*__Enter): {}", s.join(", "));
    }
    println!("Top-level fns ({}): {}", other_fns.len(), other_fns.join(", "));
    println!("Handlers ({}): {}", handlers.len(), handlers.join(", "));

    // 2. Native calls & weapons
    let dis = disassemble(sx);
    let mut native_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut added_weapons: BTreeSet<String> = BTreeSet::new();
    let mut recent_strs: Vec<String> = Vec::new();

    for f in &dis {
        let Ok(insns) = &f.result else { continue };
        recent_strs.clear();
        for insn in insns {
            match insn.operand {
                Operand::Str(idx) => {
                    if let Some(s) = sx.strings.get(idx as usize) {
                        recent_strs.push(s.clone());
                        if recent_strs.len() > 8 {
                            recent_strs.remove(0);
                        }
                    }
                }
                Operand::ExtCall(idx) => {
                    if let Some(nat) = sx.natives.get(idx as usize) {
                        *native_counts.entry(nat.name.clone()).or_default() += 1;
                        if nat.name == "AiwAddWeapon" {
                            if let Some(w) = recent_strs.last() {
                                added_weapons.insert(w.clone());
                            }
                        }
                    }
                    recent_strs.clear();
                }
                _ => {}
            }
        }
    }

    let ai_natives: Vec<String> = native_counts
        .iter()
        .filter(|(n, _)| is_ai_native(n))
        .map(|(n, c)| format!("{n}({c})"))
        .collect();
    println!("AI/Nav natives ({}): {}", ai_natives.len(), ai_natives.join(", "));

    // 3. Weapons & weapons.lib resolution
    if added_weapons.is_empty() {
        println!("Weapons (AiwAddWeapon): none");
    } else {
        println!("Weapons (AiwAddWeapon): {}", added_weapons.iter().cloned().collect::<Vec<_>>().join(", "));
        if let Some(vl) = varlib {
            for w in &added_weapons {
                let rec = vl
                    .find_by_class_name("weapon", w)
                    .or_else(|| vl.records.iter().find(|r| r.get_str("name").is_some_and(|n| n.eq_ignore_ascii_case(w))));
                if let Some(r) = rec {
                    let proj_name = r.get_str("projectile").unwrap_or("");
                    let proj = (!proj_name.is_empty())
                        .then(|| {
                            vl.find_by_class_name("proj", proj_name)
                                .or_else(|| vl.records.iter().find(|p| p.get_str("name").is_some_and(|n| n.eq_ignore_ascii_case(proj_name))))
                        })
                        .flatten();
                    let rof = r.get_f32("rateOfFire").unwrap_or(0.0);
                    let speed = proj.and_then(|p| p.get_f32("launchSpeed")).unwrap_or(0.0);
                    let fuse = proj
                        .and_then(|p| p.get_f32("fuse").or_else(|| p.get_f32("duration")))
                        .unwrap_or(0.0);
                    let dmg = proj.and_then(|p| p.get_f32("damage")).unwrap_or(0.0);
                    let rad = proj.and_then(|p| p.get_f32("damageRadius")).unwrap_or(0.0);
                    let snd = r.get_str("sound").unwrap_or("");
                    println!(
                        "  -> {w}: {} (proj={proj_name}, rof={rof}, speed={speed}, fuse={fuse}, dmg={dmg}, rad={rad}, snd={snd:?})",
                        r.path
                    );
                } else {
                    println!("  -> {w}: NOT FOUND in weapons.lib");
                }
            }
        }
    }

    // 4. .AP ai/* parameters
    if let Some(ap) = ap {
        if !ap.params.is_empty() {
            println!(".AP ai/* parameters ({} keys):", ap.params.len());
            for (k, vals) in &ap.params {
                println!("  {k} ({}): {}", vals.len(), summarize_values(vals));
            }
        }
    }
}

fn summarize_values(vals: &[String]) -> String {
    let nums: Option<Vec<f64>> = vals.iter().map(|v| v.trim().parse::<f64>().ok()).collect();
    if let Some(nums) = nums {
        let min = nums.iter().copied().fold(f64::INFINITY, f64::min);
        let max = nums.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if (min - max).abs() < 1e-9 {
            return format!("{min}");
        }
        return format!("{min}..{max}");
    }
    let uniq: BTreeSet<&str> = vals.iter().map(String::as_str).collect();
    let sample: Vec<&str> = uniq.iter().copied().take(6).collect();
    if uniq.len() > 6 {
        format!("{} (+{} more)", sample.join(", "), uniq.len() - 6)
    } else {
        sample.join(", ")
    }
}
