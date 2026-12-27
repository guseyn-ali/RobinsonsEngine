//! Persistent cross-level game state: inventory, missions, persistent data
//! (global, per-world, world-specific), and collectibles.

use std::collections::{BTreeMap, BTreeSet};

use mtr_formats::tables::{BlueprintEntry, InventoryEntry, MissionFile, MissionTask};

use crate::Value;

/// Event produced when a mission task completes (via `talkto` or `inventoryupdate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissionEvent {
    pub section: String,
    pub name: String,
    pub earned_item: String,
    pub cutscene: Option<String>,
    /// Messages the engine sends to every actor: `(message, data)`; `None` data = `0`.
    pub broadcasts: Vec<(String, Option<String>)>,
}

/// `cutscene\fy_004.cut`, `cutscene/fy_004.cut` or `fy_004` -> `fy_004`.
fn bare_cutscene(name: &str) -> String {
    let lower = name.trim().replace('\\', "/").to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or_default();
    base.strip_suffix(".cut").unwrap_or(base).to_owned()
}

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
    /// Blueprint recipes loaded from `transmogrifierInfo.sca`.
    pub blueprints: Vec<BlueprintEntry>,
    /// Currently selected gadget `typeCC` ("cg", "hg", "disa", "scan") or inventory id.
    pub selected_gadget: Option<String>,
    /// True once `CBallUpgrade` has been unlocked (`cb1` -> `cb2`).
    pub cball_upgraded: bool,
    /// Worlds met so far; a world's id (`GetCurrentWorldID`) is its place here plus 1.
    pub worlds: Vec<String>,
    /// The world the player was in before this one (`SwitchLevel "previous"`).
    pub previous_world: Option<String>,
}

impl GameState {
    /// `GetCurrentWorldID`: a number that stays the same for `world` all game and is never 0
    /// (Wilbur.exe treats a zero `MainLevelID` as unset). The game's own numbers are not known.
    pub fn world_id(&mut self, world: &str) -> i32 {
        let w = world.trim().to_ascii_lowercase();
        let i = self.worlds.iter().position(|x| *x == w);
        (i.unwrap_or_else(|| {
            self.worlds.push(w);
            self.worlds.len() - 1
        }) + 1) as i32
    }

    /// The level a `SwitchLevel` name means (Wilbur.exe 0x525b67): `main` / `mainlevel` is the
    /// world whose id is in `MainLevelID`, `previous` / `previouslevel` the last one.
    ///
    /// 🔍 With no `MainLevelID` (a level started on its own) the port uses the world the
    /// current mission file belongs to.
    pub fn resolve_level(&self, name: &str, world: &str) -> String {
        match name.trim().to_ascii_lowercase().as_str() {
            "main" | "mainlevel" => {
                let id = self.persistent_int("MainLevelID");
                usize::try_from(id - 1)
                    .ok()
                    .and_then(|i| self.worlds.get(i).cloned())
                    .or_else(|| self.mission_world_key(world))
            }
            "previous" | "previouslevel" => self.previous_world.clone(),
            _ => None,
        }
        .unwrap_or_else(|| name.to_owned())
    }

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

    pub fn load_blueprints(&mut self, blueprints: Vec<BlueprintEntry>) {
        self.blueprints = blueprints;
    }

    // ---- Inventory ----

    /// Adds `count` of `item`. Gadget pickups name their item in short (`chargeglove`); they
    /// are stored under the inventory name missions ask for.
    /// 🔍 Matched by name; the exe's own pickup-to-weapon table wasn't found.
    pub fn add_inventory(&mut self, item: &str, count: i32) {
        let item = match item.trim().to_ascii_lowercase().as_str() {
            "chargeglove" => "weapon:chargeGlove1",
            "disassembler" => "weapon:disassembler1",
            "havocglove" => "weapon:havoc2",
            "scanner" => "weapon:scannerSweep",
            _ => item,
        };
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

    /// Maps a level name to the `mission.hog` world key that owns its mission file.
    pub fn mission_world_key(&self, world: &str) -> Option<String> {
        let w = world.trim().to_ascii_lowercase();
        if self.mission_defs.contains_key(&w) {
            return Some(w);
        }
        if w.starts_with("a1_robinson") && self.mission_defs.contains_key("a1_robinson") {
            return Some("a1_robinson".into());
        }
        if w.starts_with("a1_subbasement") && self.mission_defs.contains_key("a1_subbasement") {
            return Some("a1_subbasement".into());
        }
        if w.starts_with("a2_") && self.mission_defs.contains_key("a2_robinson") {
            return Some("a2_robinson".into());
        }
        if w.starts_with("a3_") && self.mission_defs.contains_key("a3_robinson") {
            return Some("a3_robinson".into());
        }
        None
    }

    /// Checks whether a mission requirement (`pd:...` persistent global or inventory item) is met.
    pub fn has_requirement(&self, req: &str, count: i32) -> bool {
        let req = req.trim();
        if req.is_empty() {
            return true;
        }
        let lower = req.to_ascii_lowercase();
        if lower.starts_with("pd:") {
            let val = self
                .persistent_global
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&lower))
                .map(|(_, v)| v.as_i32())
                .unwrap_or(0);
            if count <= 1 {
                val != 0
            } else {
                val >= count
            }
        } else {
            let need = count.max(1);
            if self.get_inventory(req) >= need {
                return true;
            }
            // Also check bare name when a prefix like `weapon:` / `inventory:` / `mission:` is used.
            if let Some((_, bare)) = req.split_once(':') {
                if self.get_inventory(bare) >= need {
                    return true;
                }
            }
            false
        }
    }

    /// Grants a mission reward once (Wilbur.exe 0x4267c0): a `pd:` flag is set to 1 only
    /// while it is 0, any other item is added (1) only while none is held.
    pub fn grant_reward(&mut self, item: &str) {
        let item = item.trim();
        if item.is_empty() {
            return;
        }
        if item.to_ascii_lowercase().starts_with("pd:") {
            if self.persistent_int(item) == 0 {
                self.set_persistent(item, Value::Int(1));
            }
        } else if self.get_inventory(item) == 0 {
            self.add_inventory(item, 1);
        }
    }

    /// Persistent global as an int, matching keys case-insensitively.
    pub fn persistent_int(&self, key: &str) -> i32 {
        self.persistent_global
            .get(key)
            .or_else(|| {
                self.persistent_global
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v)
            })
            .map_or(0, Value::as_i32)
    }

    /// Sets a persistent global, keeping the casing of an existing key.
    pub fn set_persistent(&mut self, key: &str, val: Value) {
        let k = self
            .persistent_global
            .keys()
            .find(|k| k.eq_ignore_ascii_case(key))
            .cloned()
            .unwrap_or_else(|| key.to_owned());
        self.persistent_global.insert(k, val);
    }

    fn task_key(world_key: &str, idx: usize, task: &MissionTask) -> String {
        format!("{world_key}:{idx}:{}", task.section.to_ascii_lowercase())
    }

    fn is_task_completed(&self, world_key: &str, idx: usize, task: &MissionTask) -> bool {
        let key = Self::task_key(world_key, idx, task);
        if self.completed_tasks.contains(&key) {
            return true;
        }
        if !task.earned_item.is_empty() && self.has_requirement(&task.earned_item, 1) {
            return true;
        }
        false
    }

    fn is_task_unlocked(&self, world_key: &str, idx: usize, task: &MissionTask) -> bool {
        if self.is_task_completed(world_key, idx, task) {
            return false;
        }
        task.required_item.is_empty() || self.has_requirement(&task.required_item, 1)
    }

    /// Evaluates all `inventoryupdate` / item-condition tasks for `world` to a fixed point.
    pub fn evaluate_missions(&mut self, world: &str) -> Vec<MissionEvent> {
        let Some(wkey) = self.mission_world_key(world) else {
            return Vec::new();
        };
        let tasks = match self.mission_defs.get(&wkey) {
            Some(mf) => mf.tasks.clone(),
            None => return Vec::new(),
        };
        let mut events = Vec::new();
        loop {
            let mut progressed = false;
            for (idx, task) in tasks.iter().enumerate() {
                // Wilbur.exe 0x428720: only tasks flagged `inventoryupdate` complete here.
                if task.is_talk_to
                    || !task.is_inventory_update
                    || task.required_items_to_complete.is_empty()
                {
                    continue;
                }
                if !self.is_task_unlocked(&wkey, idx, task) {
                    continue;
                }
                let all_met = task
                    .required_items_to_complete
                    .iter()
                    .enumerate()
                    .all(|(i, req)| {
                        let cnt = task.required_item_counts.get(i).copied().unwrap_or(1);
                        self.has_requirement(req, cnt)
                    });
                if all_met {
                    let key = Self::task_key(&wkey, idx, task);
                    self.completed_tasks.insert(key);
                    self.missions
                        .insert(task.section.to_ascii_lowercase(), MissionStatus::Completed);
                    self.grant_reward(&task.earned_item);
                    // The exe plays only `endcutscene` here (task +0x34) and then sends
                    // "<first 6 chars of its name>_go" to every actor.
                    let mut broadcasts = Vec::new();
                    if task.earned_item.eq_ignore_ascii_case("pd:ingredientfound") {
                        broadcasts.push((
                            "SwitchLevel".to_owned(),
                            Some("a2_altfuture_warehouse2".to_owned()),
                        ));
                    }
                    let cut = (!task.end_cutscene.trim().is_empty()).then(|| {
                        let bare = bare_cutscene(&task.end_cutscene);
                        let six: String = bare.chars().take(6).collect();
                        broadcasts.push((format!("{six}_go"), None));
                        task.end_cutscene.clone()
                    });
                    events.push(MissionEvent {
                        section: task.section.clone(),
                        name: task.name.clone(),
                        earned_item: task.earned_item.clone(),
                        cutscene: cut,
                        broadcasts,
                    });
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        events
    }

    /// Completes the first active `talkto` task owned by `mission_name` in `world`, if any.
    pub fn talk_to_npc(&mut self, world: &str, mission_name: &str) -> Option<MissionEvent> {
        let wkey = self.mission_world_key(world)?;
        let tasks = self.mission_defs.get(&wkey)?.tasks.clone();
        for (idx, task) in tasks.iter().enumerate() {
            if !task.is_talk_to {
                continue;
            }
            let matches_npc = task.owner.eq_ignore_ascii_case(mission_name)
                || task.report_to.eq_ignore_ascii_case(mission_name);
            if !matches_npc || !self.is_task_unlocked(&wkey, idx, task) {
                continue;
            }
            let key = Self::task_key(&wkey, idx, task);
            self.completed_tasks.insert(key);
            self.missions
                .insert(task.section.to_ascii_lowercase(), MissionStatus::Completed);
            self.grant_reward(&task.earned_item);
            if !task.earned_item_after_talk.is_empty()
                && !task
                    .earned_item_after_talk
                    .eq_ignore_ascii_case(&task.earned_item)
            {
                self.grant_reward(&task.earned_item_after_talk);
            }
            let cut = if !task.cutscene.is_empty() {
                Some(task.cutscene.clone())
            } else if !task.end_cutscene.is_empty() {
                Some(task.end_cutscene.clone())
            } else {
                None
            };
            return Some(MissionEvent {
                section: task.section.clone(),
                name: task.name.clone(),
                earned_item: task.earned_item.clone(),
                cutscene: cut,
                broadcasts: Vec::new(),
            });
        }
        None
    }

    /// Whether talking to this NPC starts Gaston's cannon challenge: his `pd:cannonstart` talk
    /// is behind Wilbur and the course isn't finished. Wilbur.exe (0x42fe92) starts it after
    /// every talk with him, also when the task is already done, which is how the player tries
    /// again. 🔍 Stopping once the course is finished is the port's choice.
    pub fn starts_cannon_challenge(&self, world: &str, mission_name: &str) -> bool {
        let Some(wkey) = self.mission_world_key(world) else {
            return false;
        };
        self.persistent_int("pd:ccComplete") == 0
            && self.mission_defs.get(&wkey).is_some_and(|m| {
                m.tasks.iter().enumerate().any(|(idx, t)| {
                    t.is_talk_to
                        && t.owner.eq_ignore_ascii_case(mission_name)
                        && t.earned_item.eq_ignore_ascii_case("pd:cannonstart")
                        && self.is_task_completed(&wkey, idx, t)
                })
            })
    }

    /// `MissionTaskComplete()` (Wilbur.exe 0x4293c0). Completes the first active task in file
    /// order that is a `sub`/`side` task, or a `main` task with `submissions=0`, grants its
    /// two items once, then runs the exe's hard-coded story steps. Returns `None` when no task
    /// is active.
    ///
    /// 🔍 "Active" is the port's "requireditem held and not done": the exe keeps an explicit
    /// state (0 / 1 / 13), and its task-start method is behind SecuROM. The second granted
    /// item is taken to be `earneditemaftertalk` (the code between the two grants is too).
    pub fn mission_task_complete(&mut self, world: &str) -> Option<MissionEvent> {
        let wkey = self.mission_world_key(world)?;
        let tasks = self.mission_defs.get(&wkey)?.tasks.clone();
        let (idx, task) = tasks.iter().enumerate().find(|(idx, t)| {
            (t.is_sub || t.is_side || (t.is_main && t.submissions == 0))
                && self.is_task_unlocked(&wkey, *idx, t)
        })?;
        self.completed_tasks
            .insert(Self::task_key(&wkey, idx, task));
        self.missions
            .insert(task.section.to_ascii_lowercase(), MissionStatus::Completed);
        self.grant_reward(&task.earned_item);
        self.grant_reward(&task.earned_item_after_talk);

        let mut broadcasts = Vec::new();
        let weapon_glove = "weapon:chargeGlove1";
        if self.persistent_int("pd:zumzatStart") > 0 && !self.has_inventory(weapon_glove) {
            self.add_inventory(weapon_glove, 1);
        }
        if self.persistent_int("pd:getgloveStart") == 1 && !self.has_inventory(weapon_glove) {
            broadcasts.push(("chargeballglove_go".to_owned(), None));
        }
        if bare_cutscene(&task.cutscene) == "lz_001" {
            for m in ["organic", "synthetic", "metallic"] {
                self.add_inventory(m, 10);
            }
        }
        if bare_cutscene(&task.end_cutscene) == "bl_002" {
            self.set_persistent("pd:auntbillyLeave", Value::Int(1));
        }
        if self.get_inventory("bprint:housekey") > 0 {
            for (m, n) in [("organic", 2), ("synthetic", 10), ("metallic", 8)] {
                self.add_inventory(m, n);
            }
            if !self.has_inventory("weapon:disassembler1") {
                self.add_inventory("weapon:disassembler1", 1);
            }
        }
        // 🔍 The exe asks the *inventory* for "pd:gathered10"; whether its inventory ever
        // holds `pd:` items is unread (the grant helper sends them to persistent data).
        if self.get_inventory("pd:gathered10") > 0 {
            for m in ["organic", "synthetic", "metallic"] {
                let n = self.get_inventory(m);
                self.remove_inventory(m, n);
            }
            if !self.has_inventory("weapon:scannerSweep") {
                self.add_inventory("weapon:scannerSweep", 1);
            }
        }
        Some(MissionEvent {
            section: task.section.clone(),
            name: task.name.clone(),
            earned_item: task.earned_item.clone(),
            cutscene: None,
            broadcasts,
        })
    }

    /// Returns whether `mission_name` currently has an active `talkto` mission task.
    pub fn npc_has_active_talk(&self, world: &str, mission_name: &str) -> bool {
        let Some(wkey) = self.mission_world_key(world) else {
            return false;
        };
        let Some(mf) = self.mission_defs.get(&wkey) else {
            return false;
        };
        mf.tasks.iter().enumerate().any(|(idx, task)| {
            task.is_talk_to
                && (task.owner.eq_ignore_ascii_case(mission_name)
                    || task.report_to.eq_ignore_ascii_case(mission_name))
                && self.is_task_unlocked(&wkey, idx, task)
        })
    }

    /// Queries an NPC's mission state for `GetMissionState`: 1 = active task, 2 = completed, 0 = none.
    pub fn npc_mission_state(&self, world: &str, mission_name: &str) -> i32 {
        let explicit = self.mission_state(mission_name);
        if explicit != 0 {
            return explicit;
        }
        let Some(wkey) = self.mission_world_key(world) else {
            return 0;
        };
        let Some(mf) = self.mission_defs.get(&wkey) else {
            return 0;
        };
        let mut any_completed = false;
        for (idx, task) in mf.tasks.iter().enumerate() {
            let matches_npc = task.owner.eq_ignore_ascii_case(mission_name)
                || task.report_to.eq_ignore_ascii_case(mission_name);
            if !matches_npc {
                continue;
            }
            if self.is_task_unlocked(&wkey, idx, task) {
                return 1;
            }
            if self.is_task_completed(&wkey, idx, task) {
                any_completed = true;
            }
        }
        if any_completed {
            2
        } else {
            0
        }
    }

    /// Crafts the next owned, uncrafted Transmogrifier blueprint (story `bprint:` recipes first).
    /// Returns `Ok((blueprint_id, crafted_item))` on success, `Err(Some(missing))` if owned but
    /// short on materials, or `Err(None)` if no uncrafted blueprints are owned.
    pub fn craft_next_blueprint(&mut self) -> Result<(String, String), Option<String>> {
        let mut candidates: Vec<&BlueprintEntry> = self
            .blueprints
            .iter()
            .filter(|bp| {
                !bp.inventory_item.is_empty()
                    && self.has_inventory(&bp.id)
                    && !self.has_inventory(&bp.inventory_item)
            })
            .collect();
        // Prioritize story blueprints (`bprint:...`, `b:remote`) before upgrades/cheats.
        candidates.sort_by_key(|bp| {
            let lower = bp.id.to_ascii_lowercase();
            if lower.starts_with("bprint:") || lower == "b:remote" {
                0
            } else {
                1
            }
        });
        let mut first_shortage: Option<String> = None;
        for bp in candidates {
            let have_metal = self.get_inventory("metallic");
            let have_synth = self.get_inventory("synthetic");
            let have_org = self.get_inventory("organic");
            let missing_extra: Vec<&str> = bp
                .extra_items
                .iter()
                .filter(|item| !self.has_requirement(item, 1))
                .map(String::as_str)
                .collect();
            if have_metal >= bp.metal
                && have_synth >= bp.synth
                && have_org >= bp.org
                && missing_extra.is_empty()
            {
                let id = bp.id.clone();
                let out = bp.inventory_item.clone();
                let (m, s, o) = (bp.metal, bp.synth, bp.org);
                let extras = bp.extra_items.clone();
                if m > 0 {
                    self.remove_inventory("metallic", m);
                }
                if s > 0 {
                    self.remove_inventory("synthetic", s);
                }
                if o > 0 {
                    self.remove_inventory("organic", o);
                }
                for ex in extras {
                    self.remove_inventory(&ex, 1);
                }
                self.add_inventory(&out, 1);
                return Ok((id, out));
            } else if first_shortage.is_none() {
                first_shortage = Some(format!(
                    "{} needs metallic {have_metal}/{}, synthetic {have_synth}/{}, organic {have_org}/{}{}",
                    bp.id,
                    bp.metal,
                    bp.synth,
                    bp.org,
                    if missing_extra.is_empty() {
                        String::new()
                    } else {
                        format!(", missing {:?}", missing_extra)
                    }
                ));
            }
        }
        Err(first_shortage)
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

    #[test]
    fn switch_level_names_resolve_to_worlds() {
        let mut gs = GameState::new();
        let hub = gs.world_id("A1_Hub");
        assert_ne!(hub, gs.world_id("a1_yard"));
        assert_eq!(gs.world_id("a1_hub"), hub);
        assert_eq!(gs.resolve_level("Main", "a1_yard"), "Main");
        gs.set_persistent("MainLevelID", Value::Int(hub));
        assert_eq!(gs.resolve_level("Main", "a1_yard"), "a1_hub");
        gs.previous_world = Some("a1_yard".into());
        assert_eq!(gs.resolve_level("previous", "a1_hub"), "a1_yard");
        assert_eq!(gs.resolve_level("a1_egypt", "a1_hub"), "a1_egypt");
    }

    #[test]
    fn talking_to_gaston_starts_the_cannons_until_the_course_is_done() {
        let mut gs = GameState::new();
        let mf = mtr_formats::tables::parse_mission_file(
            "name=a1_robinson\n\
             [s1]\nsub\nowner=gaston\ntalkto\nearneditem=pd:cannonstart\n\
             [s2]\nsub\nowner=lazlo\ntalkto\nearneditem=pd:other\n",
        )
        .unwrap();
        gs.load_mission_defs(vec![mf]);
        assert!(!gs.starts_cannon_challenge("a1_robinson", "gaston"));
        gs.talk_to_npc("a1_robinson", "gaston").unwrap();
        assert!(!gs.npc_has_active_talk("a1_robinson", "gaston"));
        assert!(gs.starts_cannon_challenge("a1_robinson", "gaston"));
        assert!(!gs.starts_cannon_challenge("a1_robinson", "lazlo"));
        gs.set_persistent("pd:ccComplete", Value::Int(1));
        assert!(!gs.starts_cannon_challenge("a1_robinson", "gaston"));
    }

    #[test]
    fn mission_chain_talk_craft_and_scan_progress_end_to_end() {
        let mut gs = GameState::new();
        let mf = mtr_formats::tables::parse_mission_file(
            "name=a1_robinson\n\
             [main0]\nmain\nowner=franny\nrequireditemtocomplete=pd:scanned\nearneditem=pd:done\nendcutscene=fy_004\ninventoryupdate\n\
             [sub0]\nsub\nowner=franny\ntalkto\ncutscene=fy_001\nearneditem=pd:started\n\
             [sub1]\nsub\nowner=lazlo\ntalkto\nrequireditem=pd:started\ncutscene=lz_001\nearneditem=bprint:scanner\n\
             [sub2]\nsub\nrequireditem=bprint:scanner\nrequireditemtocomplete=organic,metallic\nrequireditemcount=2,3\nearneditem=pd:gathered\ninventoryupdate\n\
             [sub3]\nsub\nrequireditem=pd:gathered\nrequireditemtocomplete=s:SO_Keypad\nearneditem=pd:scanned\ninventoryupdate\n",
        )
        .unwrap();
        gs.load_mission_defs(vec![mf]);
        let bps = mtr_formats::tables::parse_transmogrifier_info(
            "[bprint:scanner]\ninventoryitem=weapon:scannerSweep\nmetal=3\norg=2\nsynth=0\n",
        )
        .unwrap();
        gs.load_blueprints(bps);

        assert!(gs.npc_has_active_talk("a1_robinson", "franny"));
        assert!(!gs.npc_has_active_talk("a1_robinson", "lazlo"));
        assert_eq!(gs.npc_mission_state("a1_robinson", "franny"), 1);

        let ev0 = gs.talk_to_npc("a1_robinson", "franny").unwrap();
        assert_eq!(ev0.earned_item, "pd:started");
        assert_eq!(ev0.cutscene.as_deref(), Some("fy_001"));
        assert!(gs.npc_has_active_talk("a1_robinson", "lazlo"));

        let ev1 = gs.talk_to_npc("a1_robinson", "lazlo").unwrap();
        assert_eq!(ev1.earned_item, "bprint:scanner");
        assert!(gs.has_inventory("bprint:scanner"));
        // Not enough materials yet.
        assert!(matches!(gs.craft_next_blueprint(), Err(Some(_))));

        gs.add_inventory("organic", 2);
        gs.add_inventory("metallic", 3);
        let evs = gs.evaluate_missions("a1_robinson");
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].earned_item, "pd:gathered");

        let (bp, crafted) = gs.craft_next_blueprint().unwrap();
        assert_eq!(bp, "bprint:scanner");
        assert_eq!(crafted, "weapon:scannerSweep");
        assert_eq!(gs.get_inventory("metallic"), 0);
        assert_eq!(gs.get_inventory("organic"), 0);

        gs.add_inventory("s:SO_Keypad", 1);
        let evs = gs.evaluate_missions("a1_robinson");
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0].earned_item, "pd:scanned");
        assert_eq!(evs[1].earned_item, "pd:done");
        assert_eq!(evs[1].cutscene.as_deref(), Some("fy_004"));
    }

    fn load(gs: &mut GameState, text: &str) {
        gs.load_mission_defs(vec![mtr_formats::tables::parse_mission_file(text).unwrap()]);
    }

    #[test]
    fn rewards_are_granted_once() {
        let mut gs = GameState::new();
        gs.add_inventory("bprint:scanner", 1);
        gs.grant_reward("bprint:scanner");
        assert_eq!(gs.get_inventory("bprint:scanner"), 1);
        gs.set_persistent("pd:x", Value::Int(5));
        gs.grant_reward("PD:X");
        assert_eq!(gs.persistent_int("pd:x"), 5);
        gs.grant_reward("pd:y");
        assert_eq!(gs.persistent_int("pd:y"), 1);
    }

    #[test]
    fn inventory_completion_follows_the_exe_rules() {
        let mut gs = GameState::new();
        load(
            &mut gs,
            "name=a2_robinson\n\
             [a]\nsub\nrequireditemtocomplete=pd:a\nearneditem=pd:a_done\ncutscene=zz_009\n\
             [b]\nsub\ninventoryupdate\nrequireditemtocomplete=pd:b\nearneditem=pd:ingredientfound\nendcutscene=cutscene\\fy_004.cut\n",
        );
        gs.set_persistent("pd:a", Value::Int(1));
        gs.set_persistent("pd:b", Value::Int(1));
        let evs = gs.evaluate_missions("a2_robinson");
        // [a] has no `inventoryupdate` flag, so only [b] completes.
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].section, "b");
        assert_eq!(evs[0].cutscene.as_deref(), Some("cutscene\\fy_004.cut"));
        assert_eq!(
            evs[0].broadcasts,
            vec![
                (
                    "SwitchLevel".to_owned(),
                    Some("a2_altfuture_warehouse2".to_owned())
                ),
                ("fy_004_go".to_owned(), None),
            ]
        );
    }

    #[test]
    fn mission_task_complete_takes_the_first_active_task_and_runs_story_steps() {
        let mut gs = GameState::new();
        load(
            &mut gs,
            "name=a1_robinson\n\
             [m]\nmain\nsubmissions=2\nearneditem=pd:m\n\
             [s0]\nsub\nrequireditem=pd:never\nearneditem=pd:s0\n\
             [s1]\nsub\ntalkto\ncutscene=lz_001\nearneditem=bprint:scanner\nearneditemaftertalk=pd:after\n",
        );
        let ev = gs.mission_task_complete("a1_robinson").unwrap();
        // [m] has submissions and [s0] isn't unlocked, so [s1] completes.
        assert_eq!(ev.section, "s1");
        assert_eq!(gs.get_inventory("bprint:scanner"), 1);
        assert_eq!(gs.persistent_int("pd:after"), 1);
        for m in ["organic", "synthetic", "metallic"] {
            assert_eq!(gs.get_inventory(m), 10);
        }
        assert!(gs.mission_task_complete("a1_robinson").is_none());

        gs.set_persistent("pd:getgloveStart", Value::Int(1));
        gs.add_inventory("bprint:housekey", 1);
        gs.set_persistent("pd:never", Value::Int(1));
        let ev = gs.mission_task_complete("a1_robinson").unwrap();
        assert_eq!(ev.section, "s0");
        assert_eq!(ev.broadcasts, vec![("chargeballglove_go".to_owned(), None)]);
        assert_eq!(gs.get_inventory("organic"), 12);
        assert_eq!(gs.get_inventory("synthetic"), 20);
        assert_eq!(gs.get_inventory("metallic"), 18);
        assert!(gs.has_inventory("weapon:disassembler1"));
    }
}
