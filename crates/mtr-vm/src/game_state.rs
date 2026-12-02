//! Persistent cross-level game state: inventory, missions, persistent data
//! (global, per-world, world-specific), and collectibles.

use std::collections::{BTreeMap, BTreeSet};

use mtr_formats::tables::{InventoryEntry, MissionFile};

use crate::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissionStatus {
    NotStarted,
    Active,
    Completed,
}

/// Cross-level game state owned by `WorldHost` and preserved across level transitions.
#[derive(Debug, Clone, Default)]
pub struct GameState {
    /// Lowercase item name -> `(display_name, count)`.
    pub inventory: BTreeMap<String, (String, i32)>,
    /// Lowercase mission/task name -> status.
    pub missions: BTreeMap<String, MissionStatus>,
    /// Completed task names (lowercase).
    pub completed_tasks: BTreeSet<String>,
    /// Global persistent key/value store (`SetPersistentGlobalData` / `GetPersistentGlobalData`).
    pub persistent_global: BTreeMap<String, Value>,
    /// Per-world persistent store (`(world_lower, category_lower, key_lower)` -> `Value`).
    pub persistent_world: BTreeMap<(String, String, String), Value>,
    /// World-specific indexed persistent store (`(world_lower, cat_lower, key_lower, index)` -> `Value`).
    pub persistent_world_specific: BTreeMap<(String, String, String, i32), Value>,
    /// Collected collectibles per world (`world_lower` -> set of lowercase collectible names).
    pub collectibles: BTreeMap<String, BTreeSet<String>>,
    /// Item definitions loaded from `inventoryInfo.sca` (lowercase key).
    pub item_defs: BTreeMap<String, InventoryEntry>,
    /// Mission definitions loaded from `mission.hog` (lowercase world name).
    pub mission_defs: BTreeMap<String, MissionFile>,
    /// Currently selected gadget `typeCC` ("cg", "hg", "disa", "scan") or inventory id.
    pub selected_gadget: Option<String>,
    /// True once `CBallUpgrade` has been unlocked (`cb1` -> `cb2`).
    pub cball_upgraded: bool,
}

impl GameState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load_item_defs(&mut self, entries: Vec<InventoryEntry>) {
        for e in entries {
            self.item_defs
                .insert(e.section.to_ascii_lowercase(), e.clone());
            self.item_defs.insert(e.id.to_ascii_lowercase(), e);
        }
    }

    pub fn load_mission_defs(&mut self, files: Vec<MissionFile>) {
        for mf in files {
            if !mf.world_name.is_empty() {
                self.mission_defs
                    .insert(mf.world_name.to_ascii_lowercase(), mf);
            }
        }
    }

    // ---- Inventory ----

    pub fn add_inventory(&mut self, item: &str, count: i32) {
        let key = item.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        let entry = self
            .inventory
            .entry(key)
            .or_insert_with(|| (item.trim().to_string(), 0));
        entry.1 = (entry.1 + count).max(0);
        if entry.1 == 0 {
            let k = item.trim().to_ascii_lowercase();
            self.inventory.remove(&k);
        }
    }

    pub fn remove_inventory(&mut self, item: &str, count: i32) {
        self.add_inventory(item, -count.abs());
    }

    pub fn get_inventory(&self, item: &str) -> i32 {
        let key = item.trim().to_ascii_lowercase();
        self.inventory.get(&key).map_or(0, |(_, c)| *c)
    }

    pub fn has_inventory(&self, item: &str) -> bool {
        self.get_inventory(item) > 0
    }

    pub fn has_gadget(&self, id: &str) -> bool {
        self.has_inventory(id) || self.has_inventory(&format!("weapon:{id}"))
    }

    pub fn list_inventory(&self) -> Vec<(&str, i32)> {
        self.inventory
            .values()
            .map(|(name, c)| (name.as_str(), *c))
            .collect()
    }

    // ---- Missions ----

    pub fn start_mission(&mut self, name: &str) {
        let key = name.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        self.missions.entry(key).or_insert(MissionStatus::Active);
    }

    pub fn complete_task(&mut self, task: &str) {
        let key = task.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        self.completed_tasks.insert(key.clone());
        self.missions.insert(key, MissionStatus::Completed);
    }

    pub fn mission_state(&self, name: &str) -> i32 {
        let key = name.trim().to_ascii_lowercase();
        match self.missions.get(&key) {
            Some(MissionStatus::Completed) => 2,
            Some(MissionStatus::Active) => 1,
            _ => i32::from(self.completed_tasks.contains(&key)),
        }
    }

    // ---- Persistent World / World-Specific ----

    pub fn set_world_data(&mut self, world: &str, category: &str, key: &str, val: Value) {
        self.persistent_world.insert(
            (
                world.to_ascii_lowercase(),
                category.to_ascii_lowercase(),
                key.to_ascii_lowercase(),
            ),
            val,
        );
    }

    pub fn get_world_data(&self, world: &str, category: &str, key: &str) -> Option<&Value> {
        self.persistent_world.get(&(
            world.to_ascii_lowercase(),
            category.to_ascii_lowercase(),
            key.to_ascii_lowercase(),
        ))
    }

    pub fn set_world_specific(
        &mut self,
        world: &str,
        category: &str,
        key: &str,
        index: i32,
        val: Value,
    ) {
        self.persistent_world_specific.insert(
            (
                world.to_ascii_lowercase(),
                category.to_ascii_lowercase(),
                key.to_ascii_lowercase(),
                index,
            ),
            val,
        );
    }

    pub fn get_world_specific(
        &self,
        world: &str,
        category: &str,
        key: &str,
        index: i32,
    ) -> Option<&Value> {
        self.persistent_world_specific.get(&(
            world.to_ascii_lowercase(),
            category.to_ascii_lowercase(),
            key.to_ascii_lowercase(),
            index,
        ))
    }

    // ---- Collectibles ----

    pub fn reward_collectible(&mut self, world: &str, name: &str) {
        let key = name.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        self.collectibles
            .entry(world.to_ascii_lowercase())
            .or_default()
            .insert(key);
    }

    pub fn is_collectible_collected(&self, name: &str) -> bool {
        let key = name.trim().to_ascii_lowercase();
        self.collectibles.values().any(|s| s.contains(&key))
    }

    pub fn total_collectibles(&self) -> usize {
        self.collectibles.values().map(BTreeSet::len).sum()
    }

    // ---- Summary & Dump ----

    pub fn summary_line(&self) -> String {
        format!(
            "game_state: items={}, missions={} (tasks={}), globals={}, world_data={}, collectibles={}",
            self.inventory.len(),
            self.missions.len(),
            self.completed_tasks.len(),
            self.persistent_global.len(),
            self.persistent_world.len() + self.persistent_world_specific.len(),
            self.total_collectibles(),
        )
    }

    pub fn dump(&self) -> String {
        let mut lines = vec![self.summary_line()];
        if !self.inventory.is_empty() {
            let items: Vec<String> = self
                .inventory
                .values()
                .map(|(n, c)| format!("{n}={c}"))
                .collect();
            lines.push(format!("  inventory: {}", items.join(", ")));
        }
        if !self.missions.is_empty() || !self.completed_tasks.is_empty() {
            let ms: Vec<String> = self
                .missions
                .iter()
                .map(|(k, v)| format!("{k}:{v:?}"))
                .collect();
            lines.push(format!("  missions: {}", ms.join(", ")));
        }
        if !self.persistent_global.is_empty() {
            let gs: Vec<String> = self
                .persistent_global
                .iter()
                .map(|(k, v)| format!("{k}={v:?}"))
                .collect();
            lines.push(format!("  globals: {}", gs.join(", ")));
        }
        if !self.persistent_world.is_empty() {
            let ws: Vec<String> = self
                .persistent_world
                .iter()
                .map(|((w, c, k), v)| format!("{w}/{c}/{k}={v:?}"))
                .collect();
            lines.push(format!("  world_data: {}", ws.join(", ")));
        }
        if !self.collectibles.is_empty() {
            let cs: Vec<String> = self
                .collectibles
                .iter()
                .map(|(w, s)| format!("{w}:{}", s.len()))
                .collect();
            lines.push(format!("  collectibles: {}", cs.join(", ")));
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_add_remove_and_case_insensitive_lookup() {
        let mut gs = GameState::new();
        gs.add_inventory("TP_wroom", 1);
        assert!(gs.has_inventory("tp_wroom"));
        assert_eq!(gs.get_inventory("TP_WROOM"), 1);
        gs.add_inventory("TP_wroom", 2);
        assert_eq!(gs.get_inventory("tp_wroom"), 3);
        gs.remove_inventory("TP_wroom", 3);
        assert!(!gs.has_inventory("tp_wroom"));
        assert_eq!(gs.list_inventory().len(), 0);
    }

    #[test]
    fn missions_world_data_and_collectibles_round_trip() {
        let mut gs = GameState::new();
        gs.start_mission("a1_robinson");
        assert_eq!(gs.mission_state("a1_robinson"), 1);
        gs.complete_task("mainzero");
        assert_eq!(gs.mission_state("mainzero"), 2);

        gs.set_world_data(
            "a1_robinson",
            "AS_PersistantState",
            "teleporter_Wilbur",
            Value::Int(1),
        );
        assert_eq!(
            gs.get_world_data("a1_robinson", "as_persistantstate", "teleporter_wilbur")
                .map(Value::as_i32),
            Some(1)
        );

        gs.set_world_specific("a1_robinson", "movies", "cb2", 0, Value::Int(1));
        assert_eq!(
            gs.get_world_specific("a1_robinson", "movies", "cb2", 0)
                .map(Value::as_i32),
            Some(1)
        );

        gs.reward_collectible("a1_robinson", "AF_ArmyAnt");
        assert!(gs.is_collectible_collected("af_armyant"));
        assert_eq!(gs.total_collectibles(), 1);
    }
}
