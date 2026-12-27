//! Game data tables from `data/` and `data/{collect,mission,scanner}.hog`:
//!
//! - `inventoryInfo/inventoryInfo.sca`: `[kind:id]` INI sections (items, weapons,
//!   mission items, scanner objects).
//! - `scannerMissionInfo/scannerMissionInfo.sca`: `[SetId]` INI sections with
//!   `reward`, `dialogKey`, and repeated `scanItem` keys.
//! - `transmogrifierInfo/transmogrifierInfo.sca`: `[bprint:id]` INI sections with
//!   `inventoryitem`, `blueprintdbl`, `itemdbl`, and resource costs (`metal`, `org`, ...).
//! - `collect.hog` -> `COLLECTIBLES.COL`: `[id]` INI sections (`type`, `rarity`,
//!   `unlocktype`, `unlockdatastr`, `unlockdataint`).
//! - `mission.hog` -> `*.MISSION`: top-level `name=`/`description=` followed by
//!   `[task_id]` sections (`main`/`sub`/`talkto`/`missionitem` bare flags + `key=value`).
//! - `scanner.hog` -> `SCANNER.SCA`: `[object]` INI sections (`displayname`, `text`,
//!   `weakness`, `metal`, `org`).
//! - `tables/SurfType.tbl`: `name:static|dynamic` lines (`#` comments).
//! - `tables/SurfSurf.tbd`: `~surfA:surfB` blocks with indented `key value` lines.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum TableError {
    #[error("line {line}: unclosed section header {text:?}")]
    UnclosedSection { line: usize, text: String },
    #[error("line {line}: malformed surface line {text:?}")]
    BadSurfaceLine { line: usize, text: String },
}

/// One `[name]` section from an INI-like table, preserving repeated keys and bare flags.
#[derive(Debug, Clone, Default)]
pub struct IniSection {
    pub name: String,
    pub pairs: Vec<(String, String)>,
    pub flags: Vec<String>,
}

impl IniSection {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    pub fn get_all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        self.pairs
            .iter()
            .filter(move |(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    pub fn has_flag(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f.eq_ignore_ascii_case(flag))
    }
}

/// Parsed INI-like text file with optional top-level `key=value` pairs before the first `[section]`.
#[derive(Debug, Clone, Default)]
pub struct IniTable {
    pub top_pairs: Vec<(String, String)>,
    pub sections: Vec<IniSection>,
}

impl IniTable {
    pub fn parse(text: &str) -> Result<Self, TableError> {
        let mut out = Self::default();
        let mut cur: Option<IniSection> = None;

        for (idx, raw) in text.lines().enumerate() {
            let line_no = idx + 1;
            let s = raw.trim();
            if s.is_empty() || s.starts_with('#') || s.starts_with(';') || s.starts_with("//") {
                continue;
            }
            if s.starts_with('[') {
                if !s.ends_with(']') {
                    return Err(TableError::UnclosedSection {
                        line: line_no,
                        text: s.to_string(),
                    });
                }
                if let Some(prev) = cur.take() {
                    out.sections.push(prev);
                }
                cur = Some(IniSection {
                    name: s[1..s.len() - 1].trim().to_string(),
                    ..Default::default()
                });
                continue;
            }
            if let Some((k, v)) = s.split_once('=') {
                let pair = (k.trim().to_string(), v.trim().to_string());
                if let Some(sec) = cur.as_mut() {
                    sec.pairs.push(pair);
                } else {
                    out.top_pairs.push(pair);
                }
            } else if let Some(sec) = cur.as_mut() {
                sec.flags.push(s.to_string());
            }
        }
        if let Some(prev) = cur {
            out.sections.push(prev);
        }
        Ok(out)
    }

    pub fn top_get(&self, key: &str) -> Option<&str> {
        self.top_pairs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

/// Entry from `inventoryInfo.sca`.
#[derive(Debug, Clone)]
pub struct InventoryEntry {
    pub section: String,
    pub kind: String,
    pub id: String,
    pub name: String,
    pub desc: String,
    pub weakness: String,
    pub dbl: String,
    pub level: String,
    pub scanner_name: String,
}

pub fn parse_inventory_info(text: &str) -> Result<Vec<InventoryEntry>, TableError> {
    let ini = IniTable::parse(text)?;
    Ok(ini
        .sections
        .into_iter()
        .map(|s| {
            let (kind, id) = s
                .name
                .split_once(':')
                .map(|(k, i)| (k.to_string(), i.to_string()))
                .unwrap_or_else(|| (String::new(), s.name.clone()));
            InventoryEntry {
                kind,
                id,
                name: s.get("name").unwrap_or("").to_string(),
                desc: s.get("desc").unwrap_or("").to_string(),
                weakness: s.get("weakness").unwrap_or("").to_string(),
                dbl: s.get("dbl").unwrap_or("").to_string(),
                level: s.get("level").unwrap_or("").to_string(),
                scanner_name: s.get("scannername").unwrap_or("").to_string(),
                section: s.name,
            }
        })
        .collect())
}

/// Entry from `scannerMissionInfo.sca`.
#[derive(Debug, Clone)]
pub struct ScannerMission {
    pub id: String,
    pub reward: String,
    pub dialog_key: String,
    pub scan_items: Vec<String>,
}

pub fn parse_scanner_missions(text: &str) -> Result<Vec<ScannerMission>, TableError> {
    let ini = IniTable::parse(text)?;
    Ok(ini
        .sections
        .into_iter()
        .map(|s| ScannerMission {
            reward: s.get("reward").unwrap_or("").to_string(),
            dialog_key: s.get("dialogKey").unwrap_or("").to_string(),
            scan_items: s
                .get_all("scanItem")
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .collect(),
            id: s.name,
        })
        .collect())
}

/// Entry from `transmogrifierInfo.sca`.
#[derive(Debug, Clone)]
pub struct BlueprintEntry {
    pub id: String,
    pub inventory_item: String,
    pub blueprint_dbl: String,
    pub item_dbl: String,
    pub description: String,
    pub metal: i32,
    pub synth: i32,
    pub org: i32,
    pub rare: i32,
    pub extra_items: Vec<String>,
}

pub fn parse_transmogrifier_info(text: &str) -> Result<Vec<BlueprintEntry>, TableError> {
    let ini = IniTable::parse(text)?;
    Ok(ini
        .sections
        .into_iter()
        .map(|s| {
            let extra_items = s
                .pairs
                .iter()
                .filter(|(k, v)| {
                    let kl = k.to_ascii_lowercase();
                    kl.starts_with("item")
                        && kl[4..].chars().all(|c| c.is_ascii_digit())
                        && !kl[4..].is_empty()
                        && !v.trim().is_empty()
                })
                .map(|(_, v)| v.trim().to_string())
                .collect();
            BlueprintEntry {
                inventory_item: s.get("inventoryitem").unwrap_or("").to_string(),
                blueprint_dbl: s.get("blueprintdbl").unwrap_or("").to_string(),
                item_dbl: s.get("itemdbl").unwrap_or("").to_string(),
                description: s.get("description").unwrap_or("").to_string(),
                metal: s.get("metal").and_then(|v| v.parse().ok()).unwrap_or(0),
                synth: s.get("synth").and_then(|v| v.parse().ok()).unwrap_or(0),
                org: s.get("org").and_then(|v| v.parse().ok()).unwrap_or(0),
                rare: s.get("rare").and_then(|v| v.parse().ok()).unwrap_or(0),
                extra_items,
                id: s.name,
            }
        })
        .collect())
}

/// Entry from `COLLECTIBLES.COL` (`collect.hog`).
#[derive(Debug, Clone)]
pub struct CollectibleEntry {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub rarity: u32,
    pub unlock_type: String,
    pub unlock_data_str: String,
}

pub fn parse_collectibles(text: &str) -> Result<Vec<CollectibleEntry>, TableError> {
    let ini = IniTable::parse(text)?;
    Ok(ini
        .sections
        .into_iter()
        .map(|s| CollectibleEntry {
            id: s.get("id").unwrap_or(&s.name).to_string(),
            name: s.get("name").unwrap_or("").to_string(),
            kind: s.get("type").unwrap_or("").to_string(),
            rarity: s.get("rarity").and_then(|v| v.parse().ok()).unwrap_or(0),
            unlock_type: s.get("unlocktype").unwrap_or("").to_string(),
            unlock_data_str: s.get("unlockdatastr").unwrap_or("").to_string(),
        })
        .collect())
}

/// Task entry from `*.MISSION` (`mission.hog`).
#[derive(Debug, Clone)]
pub struct MissionTask {
    pub section: String,
    pub id: i32,
    pub name: String,
    pub owner: String,
    pub report_to: String,
    pub is_main: bool,
    pub is_sub: bool,
    /// `side` flag (Wilbur.exe stores type 3; `main` = 1, `sub` = 2).
    pub is_side: bool,
    pub is_talk_to: bool,
    /// `submissions=N`: a main task with N > 0 is started by `StartMission`; one with 0 can
    /// be completed by `MissionTaskComplete` (Wilbur.exe 0x427150 / 0x4293c0).
    pub submissions: i32,
    pub is_inventory_update: bool,
    pub level_name: String,
    pub say_ext: String,
    pub required_item: String,
    pub required_items_to_complete: Vec<String>,
    pub required_item_counts: Vec<i32>,
    pub earned_item: String,
    pub earned_item_after_talk: String,
    pub cutscene: String,
    pub end_cutscene: String,
}

/// Parsed `*.MISSION` file.
#[derive(Debug, Clone)]
pub struct MissionFile {
    pub world_name: String,
    pub description: String,
    pub tasks: Vec<MissionTask>,
}

pub fn parse_mission_file(text: &str) -> Result<MissionFile, TableError> {
    let ini = IniTable::parse(text)?;
    let world_name = ini.top_get("name").unwrap_or("").to_string();
    let description = ini.top_get("description").unwrap_or("").to_string();
    let tasks = ini
        .sections
        .into_iter()
        .map(|s| {
            let required_items_to_complete: Vec<String> = s
                .get("requireditemtocomplete")
                .unwrap_or("")
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .collect();
            let required_item_counts: Vec<i32> = s
                .get("requireditemcount")
                .unwrap_or("")
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| v.parse().unwrap_or(1))
                .collect();
            MissionTask {
                id: s.get("id").and_then(|v| v.parse().ok()).unwrap_or(-1),
                name: s.get("name").unwrap_or("").to_string(),
                owner: s.get("owner").unwrap_or("").to_string(),
                report_to: s.get("reportto").unwrap_or("").to_string(),
                is_main: s.has_flag("main"),
                is_sub: s.has_flag("sub"),
                is_side: s.has_flag("side"),
                is_talk_to: s.has_flag("talkto"),
                submissions: s
                    .get("submissions")
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0),
                is_inventory_update: s.has_flag("inventoryupdate"),
                level_name: s.get("levelname").unwrap_or("").to_string(),
                say_ext: s.get("sayext").unwrap_or("").to_string(),
                required_item: s.get("requireditem").unwrap_or("").to_string(),
                required_items_to_complete,
                required_item_counts,
                earned_item: s.get("earneditem").unwrap_or("").to_string(),
                earned_item_after_talk: s.get("earneditemaftertalk").unwrap_or("").to_string(),
                cutscene: s.get("cutscene").unwrap_or("").to_string(),
                end_cutscene: s.get("endcutscene").unwrap_or("").to_string(),
                section: s.name,
            }
        })
        .collect();
    Ok(MissionFile {
        world_name,
        description,
        tasks,
    })
}

/// Entry from `SCANNER.SCA` (`scanner.hog`).
#[derive(Debug, Clone)]
pub struct ScannerEntry {
    pub object: String,
    pub display_name: String,
    pub text: String,
    pub weakness: String,
}

pub fn parse_scanner_table(text: &str) -> Result<Vec<ScannerEntry>, TableError> {
    let ini = IniTable::parse(text)?;
    Ok(ini
        .sections
        .into_iter()
        .map(|s| ScannerEntry {
            object: s.get("object").unwrap_or(&s.name).to_string(),
            display_name: s.get("displayname").unwrap_or("").to_string(),
            text: s.get("text").unwrap_or("").to_string(),
            weakness: s.get("weakness").unwrap_or("").to_string(),
        })
        .collect())
}

/// Entry from `tables/SurfType.tbl`.
#[derive(Debug, Clone)]
pub struct SurfTypeEntry {
    pub name: String,
    pub kind: String,
}

pub fn parse_surf_types(text: &str) -> Result<Vec<SurfTypeEntry>, TableError> {
    let mut out = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let s = raw.trim();
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        let Some((name, kind)) = s.split_once(':') else {
            return Err(TableError::BadSurfaceLine {
                line: idx + 1,
                text: s.to_string(),
            });
        };
        out.push(SurfTypeEntry {
            name: name.trim().to_string(),
            kind: kind.trim().to_string(),
        });
    }
    Ok(out)
}

/// Block from `tables/SurfSurf.tbd`.
#[derive(Debug, Clone)]
pub struct SurfSurfBlock {
    pub pair: String,
    pub props: Vec<(String, String)>,
}

pub fn parse_surf_surf(text: &str) -> Result<Vec<SurfSurfBlock>, TableError> {
    let mut out = Vec::new();
    let mut cur: Option<SurfSurfBlock> = None;
    for raw in text.lines() {
        let s = raw.trim();
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        if let Some(rest) = s.strip_prefix('~') {
            if let Some(prev) = cur.take() {
                out.push(prev);
            }
            cur = Some(SurfSurfBlock {
                pair: rest.trim().to_string(),
                props: Vec::new(),
            });
        } else if let Some(block) = cur.as_mut() {
            let mut parts = s.splitn(2, char::is_whitespace);
            let k = parts.next().unwrap_or("").trim().to_string();
            let v = parts.next().unwrap_or("").trim().to_string();
            block.props.push((k, v));
        }
    }
    if let Some(prev) = cur {
        out.push(prev);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_inventory_and_scanner_missions() {
        let inv =
            "[weapon:glove]\nname=Glove\ndbl=glove.dbl\n[mission:teeth]\nname=Teeth\nlevel=a1\n";
        let entries = parse_inventory_info(inv).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].kind, "weapon");
        assert_eq!(entries[0].id, "glove");
        assert_eq!(entries[1].level, "a1");

        let sm = "[SetA]\nreward=R1\ndialogKey=k\nscanItem=A\nscanItem=B\n";
        let missions = parse_scanner_missions(sm).unwrap();
        assert_eq!(missions.len(), 1);
        assert_eq!(missions[0].scan_items, vec!["A", "B"]);
    }

    #[test]
    fn parses_synthetic_mission_collectible_and_surfaces() {
        let m = "name=w1\ndescription=d1\n[task0]\nname=t0\nmain\nid=0\nearneditem=itemA\n";
        let mf = parse_mission_file(m).unwrap();
        assert_eq!(mf.world_name, "w1");
        assert_eq!(mf.tasks.len(), 1);
        assert!(mf.tasks[0].is_main);
        assert_eq!(mf.tasks[0].earned_item, "itemA");

        let col = "[c1]\nid=c1\nrarity=3\ntype=Figure\n";
        let cols = parse_collectibles(col).unwrap();
        assert_eq!(cols[0].rarity, 3);

        let st = "# comment\ndefault:dynamic\nfence:static\n";
        assert_eq!(parse_surf_types(st).unwrap().len(), 2);

        let ss = "~COMMON:COMMON\n\tcog 1.0\n\tcor 0.0\n";
        let blocks = parse_surf_surf(ss).unwrap();
        assert_eq!(blocks[0].pair, "COMMON:COMMON");
        assert_eq!(blocks[0].props.len(), 2);
    }

    #[test]
    fn rejects_unclosed_section_and_bad_surf() {
        assert!(IniTable::parse("[unclosed\n").is_err());
        assert!(parse_surf_types("badline\n").is_err());
    }
}
