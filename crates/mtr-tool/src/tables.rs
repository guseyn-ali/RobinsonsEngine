use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::ap::ApFile;
use mtr_formats::hog::Hog;
use mtr_formats::sx::SxScript;
use mtr_formats::tables::{
    parse_collectibles, parse_inventory_info, parse_mission_file, parse_scanner_missions,
    parse_scanner_table, parse_surf_surf, parse_surf_types, parse_transmogrifier_info,
};
use mtr_formats::worlddb::WorldDatabase;

#[derive(Subcommand)]
pub enum TablesCmd {
    /// List entries in a game data table (.sca, .col, .mission, .tbl, .tbd, or .hog)
    List { file: PathBuf },
    /// Parse all data tables under the game install, report problems, and cross-reference .sx/.AP
    Scan { dir: PathBuf },
}

pub fn run(cmd: TablesCmd) -> Result<()> {
    match cmd {
        TablesCmd::List { file } => list(&file),
        TablesCmd::Scan { dir } => scan(&dir),
    }
}

fn list(file: &Path) -> Result<()> {
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "hog" {
        let mut hog = Hog::open(
            fs::File::open(file).with_context(|| format!("reading {}", file.display()))?,
        )?;
        let entries = hog.entries.clone();
        for entry in &entries {
            let bytes = hog.read(entry)?;
            let text = String::from_utf8_lossy(&bytes);
            println!("=== {} ({} bytes) ===", entry.name, bytes.len());
            list_text(&entry.name, &text)?;
        }
        return Ok(());
    }
    let bytes = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    list_text(name, &text)
}

fn list_text(name: &str, text: &str) -> Result<()> {
    let low = name.to_ascii_lowercase();
    if low.contains("inventoryinfo") {
        let items = parse_inventory_info(text)?;
        println!("{} inventory entries:", items.len());
        for it in &items {
            println!("  [{}:{}] name={} dbl={}", it.kind, it.id, it.name, it.dbl);
        }
    } else if low.contains("scannermissioninfo") {
        let ms = parse_scanner_missions(text)?;
        println!("{} scanner mission sets:", ms.len());
        for m in &ms {
            println!(
                "  [{}] reward={} items={}",
                m.id,
                m.reward,
                m.scan_items.len()
            );
        }
    } else if low.contains("transmogrifierinfo") {
        let bps = parse_transmogrifier_info(text)?;
        println!("{} blueprints:", bps.len());
        for b in &bps {
            println!("  [{}] item={} dbl={}", b.id, b.inventory_item, b.item_dbl);
        }
    } else if low.ends_with(".col") {
        let cols = parse_collectibles(text)?;
        let non_empty = cols.iter().filter(|c| !c.kind.is_empty()).count();
        println!("{} collectible slots ({} populated)", cols.len(), non_empty);
        for c in cols.iter().filter(|c| !c.kind.is_empty()).take(30) {
            println!(
                "  {} ({}, rarity={}, unlock={})",
                c.id, c.kind, c.rarity, c.unlock_type
            );
        }
    } else if low.ends_with(".mission") {
        let mf = parse_mission_file(text)?;
        println!("world={} ({} tasks):", mf.world_name, mf.tasks.len());
        for t in &mf.tasks {
            let kind = if t.is_main {
                "main"
            } else if t.is_sub {
                "sub"
            } else {
                "task"
            };
            println!(
                "  [{}] id={} ({kind}) name={} earned={}",
                t.section, t.id, t.name, t.earned_item
            );
        }
    } else if low == "scanner.sca" {
        let sc = parse_scanner_table(text)?;
        let non_empty = sc.iter().filter(|s| !s.display_name.is_empty()).count();
        println!("{} scanner slots ({} populated)", sc.len(), non_empty);
    } else if low.ends_with(".tbl") {
        let st = parse_surf_types(text)?;
        println!("{} surface types:", st.len());
        for e in &st {
            println!("  {}: {}", e.name, e.kind);
        }
    } else if low.ends_with(".tbd") {
        let ss = parse_surf_surf(text)?;
        println!("{} surface-surface pairs", ss.len());
    } else {
        println!("{} lines", text.lines().count());
    }
    Ok(())
}

fn scan(dir: &Path) -> Result<()> {
    let data = if dir.join("data").is_dir() {
        dir.join("data")
    } else {
        dir.to_path_buf()
    };

    let mut problems: Vec<String> = Vec::new();
    let mut inv_ids: BTreeSet<String> = BTreeSet::new();
    let mut mission_tasks: BTreeSet<String> = BTreeSet::new();

    // 1. inventoryInfo.sca
    let inv_count = match fs::read(data.join("inventoryInfo/inventoryInfo.sca")) {
        Ok(b) => match parse_inventory_info(&String::from_utf8_lossy(&b)) {
            Ok(v) => {
                for e in &v {
                    inv_ids.insert(e.section.to_ascii_lowercase());
                    inv_ids.insert(e.id.to_ascii_lowercase());
                }
                v.len()
            }
            Err(e) => {
                problems.push(format!("inventoryInfo.sca: {e}"));
                0
            }
        },
        Err(e) => {
            problems.push(format!("inventoryInfo.sca: {e}"));
            0
        }
    };

    // 2. scannerMissionInfo.sca
    let sm_count = match fs::read(data.join("scannerMissionInfo/scannerMissionInfo.sca")) {
        Ok(b) => match parse_scanner_missions(&String::from_utf8_lossy(&b)) {
            Ok(v) => v.len(),
            Err(e) => {
                problems.push(format!("scannerMissionInfo.sca: {e}"));
                0
            }
        },
        Err(e) => {
            problems.push(format!("scannerMissionInfo.sca: {e}"));
            0
        }
    };

    // 3. transmogrifierInfo.sca
    let bp_count = match fs::read(data.join("transmogrifierInfo/transmogrifierInfo.sca")) {
        Ok(b) => match parse_transmogrifier_info(&String::from_utf8_lossy(&b)) {
            Ok(v) => {
                for b in &v {
                    inv_ids.insert(b.id.to_ascii_lowercase());
                    if !b.inventory_item.is_empty() {
                        inv_ids.insert(b.inventory_item.to_ascii_lowercase());
                    }
                }
                v.len()
            }
            Err(e) => {
                problems.push(format!("transmogrifierInfo.sca: {e}"));
                0
            }
        },
        Err(e) => {
            problems.push(format!("transmogrifierInfo.sca: {e}"));
            0
        }
    };

    // 4. collect.hog
    let (col_total, col_pop) = match fs::File::open(data.join("collect.hog"))
        .and_then(|f| Hog::open(f).map_err(std::io::Error::other))
    {
        Ok(mut hog) => {
            let mut tot = 0usize;
            let mut pop = 0usize;
            let entries = hog.entries.clone();
            for entry in &entries {
                match hog.read(entry) {
                    Ok(bytes) => match parse_collectibles(&String::from_utf8_lossy(&bytes)) {
                        Ok(v) => {
                            tot += v.len();
                            pop += v.iter().filter(|c| !c.kind.is_empty()).count();
                        }
                        Err(e) => problems.push(format!("collect.hog/{}: {e}", entry.name)),
                    },
                    Err(e) => problems.push(format!("collect.hog/{}: {e}", entry.name)),
                }
            }
            (tot, pop)
        }
        Err(e) => {
            problems.push(format!("collect.hog: {e}"));
            (0, 0)
        }
    };

    // 5. mission.hog
    let (mission_files, mission_task_count) = match fs::File::open(data.join("mission.hog"))
        .and_then(|f| Hog::open(f).map_err(std::io::Error::other))
    {
        Ok(mut hog) => {
            let mut files = 0usize;
            let mut tasks = 0usize;
            let entries = hog.entries.clone();
            for entry in &entries {
                match hog.read(entry) {
                    Ok(bytes) => match parse_mission_file(&String::from_utf8_lossy(&bytes)) {
                        Ok(mf) => {
                            files += 1;
                            tasks += mf.tasks.len();
                            if !mf.world_name.is_empty() {
                                mission_tasks.insert(mf.world_name.to_ascii_lowercase());
                            }
                            for t in &mf.tasks {
                                mission_tasks.insert(t.section.to_ascii_lowercase());
                                if !t.name.is_empty() {
                                    mission_tasks.insert(t.name.to_ascii_lowercase());
                                }
                            }
                        }
                        Err(e) => problems.push(format!("mission.hog/{}: {e}", entry.name)),
                    },
                    Err(e) => problems.push(format!("mission.hog/{}: {e}", entry.name)),
                }
            }
            (files, tasks)
        }
        Err(e) => {
            problems.push(format!("mission.hog: {e}"));
            (0, 0)
        }
    };

    // 6. scanner.hog
    let (scan_total, scan_pop) = match fs::File::open(data.join("scanner.hog"))
        .and_then(|f| Hog::open(f).map_err(std::io::Error::other))
    {
        Ok(mut hog) => {
            let mut tot = 0usize;
            let mut pop = 0usize;
            let entries = hog.entries.clone();
            for entry in &entries {
                match hog.read(entry) {
                    Ok(bytes) => match parse_scanner_table(&String::from_utf8_lossy(&bytes)) {
                        Ok(v) => {
                            tot += v.len();
                            pop += v.iter().filter(|s| !s.display_name.is_empty()).count();
                        }
                        Err(e) => problems.push(format!("scanner.hog/{}: {e}", entry.name)),
                    },
                    Err(e) => problems.push(format!("scanner.hog/{}: {e}", entry.name)),
                }
            }
            (tot, pop)
        }
        Err(e) => {
            problems.push(format!("scanner.hog: {e}"));
            (0, 0)
        }
    };

    // 7. tables/SurfType.tbl & SurfSurf.tbd
    let surf_types = match fs::read(data.join("tables/SurfType.tbl")) {
        Ok(b) => match parse_surf_types(&String::from_utf8_lossy(&b)) {
            Ok(v) => v.len(),
            Err(e) => {
                problems.push(format!("SurfType.tbl: {e}"));
                0
            }
        },
        Err(e) => {
            problems.push(format!("SurfType.tbl: {e}"));
            0
        }
    };
    let surf_pairs = match fs::read(data.join("tables/SurfSurf.tbd")) {
        Ok(b) => match parse_surf_surf(&String::from_utf8_lossy(&b)) {
            Ok(v) => v.len(),
            Err(e) => {
                problems.push(format!("SurfSurf.tbd: {e}"));
                0
            }
        },
        Err(e) => {
            problems.push(format!("SurfSurf.tbd: {e}"));
            0
        }
    };

    // 8. WorldDatabase.txt, playerdb.txt, trackdb.txt
    let wdb_levels = fs::read_to_string(data.join("WorldDatabase.txt"))
        .map(|t| {
            let db = WorldDatabase::parse(&t);
            t.lines()
                .filter(|l| {
                    let s = l.trim();
                    s.starts_with('[') && s.ends_with(']') && db.has_level(&s[1..s.len() - 1])
                })
                .count()
        })
        .unwrap_or_else(|e| {
            problems.push(format!("WorldDatabase.txt: {e}"));
            0
        });
    let playerdb_ok = fs::read(data.join("playerdb.txt")).is_ok();
    let trackdb_ok = fs::read(data.join("trackdb.txt")).is_ok();
    if !playerdb_ok {
        problems.push("playerdb.txt: missing".into());
    }
    if !trackdb_ok {
        problems.push("trackdb.txt: missing".into());
    }

    // Cross-reference .AP inventoryName keys against inventoryInfo/transmogrifierInfo
    let mut ap_inv_names: BTreeMap<String, usize> = BTreeMap::new();
    let worlds_dir = dir.join("data_dx/Worlds");
    if let Ok(entries) = fs::read_dir(&worlds_dir) {
        for ent in entries.flatten() {
            let lvl = ent.file_name().to_string_lossy().to_string();
            let ap_path = ent.path().join(format!("{lvl}.AP"));
            if let Ok(text) = fs::read_to_string(&ap_path) {
                if let Ok(ap) = ApFile::parse(&text) {
                    for sec in &ap.sections {
                        for (k, v) in &sec.entries {
                            if k.to_ascii_lowercase().contains("inventoryname") {
                                let val = v.trim();
                                if !val.is_empty() {
                                    *ap_inv_names.entry(val.to_string()).or_insert(0) += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Check .sx script string tables for inventory/mission references
    let mut sx_inv_found = 0usize;
    let mut sx_mission_found = 0usize;
    let scripts_dir = data.join("scripts");
    if let Ok(entries) = fs::read_dir(&scripts_dir) {
        for ent in entries.flatten() {
            let p = ent.path();
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sx")) {
                if let Ok(bytes) = fs::read(&p) {
                    if let Ok(sx) = SxScript::parse(&bytes) {
                        for s in &sx.strings {
                            let low = s.to_ascii_lowercase();
                            if inv_ids.contains(&low) {
                                sx_inv_found += 1;
                            }
                            if mission_tasks.contains(&low) {
                                sx_mission_found += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    let ap_resolved = ap_inv_names
        .keys()
        .filter(|k| inv_ids.contains(&k.to_ascii_lowercase()))
        .count();
    let ap_unresolved: Vec<&String> = ap_inv_names
        .keys()
        .filter(|k| !inv_ids.contains(&k.to_ascii_lowercase()))
        .collect();

    println!(
        "tables: inv={inv_count}, scanner_missions={sm_count}, blueprints={bp_count}, collectibles={col_pop}/{col_total}, missions={mission_files} ({mission_task_count} tasks), scanner={scan_pop}/{scan_total}, surfs={surf_types}+{surf_pairs}, worlddb={wdb_levels}, {} problems",
        problems.len()
    );
    println!(
        "xref: .AP inventoryName {ap_resolved}/{} resolved in tables (unresolved: {:?}); .sx string matches: inv={sx_inv_found}, mission={sx_mission_found}",
        ap_inv_names.len(),
        ap_unresolved
    );
    for p in problems.iter().take(20) {
        println!("  PROBLEM: {p}");
    }
    Ok(())
}
