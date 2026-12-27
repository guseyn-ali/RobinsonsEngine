//! Optional `.sx` script runtime for levels (`--scripts`), driven by `<level>.AP`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use mtr_formats::ap::ApFile;
use mtr_formats::sx::SxScript;
use mtr_vm::{HostAction, ScriptWorld, Value, WorldHost};

use crate::cutscene::CutscenePlayer;
use crate::{cast, music, scene};

/// Distance between an enemy and Wilbur that counts as touching (`AipLastEnemyCollisionTime`),
/// in metres. Guess.
const AI_CONTACT_DISTANCE: f32 = 0.85;
/// Radius used to push walking enemies out of walls, in metres. Guess.
const AI_BODY_RADIUS: f32 = 0.45;
/// Actors and Wilbur only block each other when their feet are less than this far apart
/// vertically, in metres. Guess.
const BODY_BLOCK_HEIGHT: f32 = 1.5;
/// Speed at which an enemy above the floor drops onto it, in m/s. Guess.
const AI_FALL_SPEED: f32 = 9.8;
/// How far below a falling actor the port looks for a floor to land on.
const AI_FALL_SEARCH: f32 = 60.0;
/// After an enemy hit, Wilbur can't be hurt again for this long (seconds). His scripts only
/// call `SetInvulnerable` on respawn, so the game must do this in engine code. Guess.
const PLAYER_HIT_COOLDOWN: f32 = 1.0;

#[derive(Debug, Clone)]
pub enum PendingSfx {
    Play {
        name: String,
        pos: Option<[f32; 3]>,
    },
    Speak {
        actor: String,
        line: String,
        pos: Option<[f32; 3]>,
    },
    Stop(String),
    StopAll,
    SetVolume(String, f32),
}

#[derive(Debug, Clone)]
pub enum PendingParticle {
    SpawnEffect {
        name: String,
        pos: [f32; 3],
    },
    CreateEmitter {
        handle: u32,
        name: String,
        pos: [f32; 3],
        lod_override: Option<f32>,
        actor_name: Option<String>,
    },
    SetActive {
        handle: u32,
        active: bool,
    },
    SetPosition {
        handle: u32,
        pos: [f32; 3],
    },
    Kill {
        handle: u32,
    },
}

pub enum PendingAiAttack {
    Projectile {
        owner: u32,
        origin: [f32; 3],
        dir: [f32; 3],
        weapon: String,
    },
    Aoe {
        owner: u32,
        pos: [f32; 3],
        radius: f32,
        damage: f32,
        hit_reaction: i32,
        particle: String,
        sound: String,
    },
}

#[derive(Debug, Clone)]
pub struct TriggerVolume {
    pub handle: u32,
    pub name: String,
    pub script: String,
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub inside: bool,
    pub is_warp: bool,
    pub initially_off: bool,
    /// Where a moving actor has taken the box from where the level put it.
    pub moved: [f32; 3],
}

/// A placed object whose script reacts to being stood on (`Handle_ActorOn` /
/// `Handle_ActorOff`: pressure plates, elevators, dropping platforms, `MoveToOffset`, the
/// Dig Dug portal). The engine tells it when Wilbur steps on and off.
#[derive(Debug, Clone)]
pub struct StandSurface {
    pub handle: u32,
    pub name: String,
    /// `0x60` scene node, so the box follows the object when a script moves it.
    pub node: Option<usize>,
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub on: bool,
}

impl StandSurface {
    /// 🔍 Guess: the game presumably asks which object Wilbur's ground contact belongs to.
    /// Plates sit in recesses with no collision of their own (`a1_egypt`
    /// `R1_PressurePlate_2`: the floor under it is lower than its mesh), so test the feet
    /// against the object's box instead, a little wider and taller.
    pub fn holds(&self, feet: [f32; 3], offset: [f32; 3]) -> bool {
        const SIDE: f32 = 0.1;
        const BELOW: f32 = 1.0;
        const ABOVE: f32 = 0.5;
        let lo = |i: usize| self.min[i] + offset[i];
        let hi = |i: usize| self.max[i] + offset[i];
        feet[0] >= lo(0) - SIDE
            && feet[0] <= hi(0) + SIDE
            && feet[2] >= lo(2) - SIDE
            && feet[2] <= hi(2) + SIDE
            && feet[1] >= lo(1) - BELOW
            && feet[1] <= hi(1) + ABOVE
    }
}

impl TriggerVolume {
    /// True when an upright body of this radius at `p` overlaps the volume. Some volumes are
    /// smaller than the gap a body keeps from the prop they sit on (`a1_subbasement`
    /// `Snd_AccessDTrig` is 0.5 m wide, on a hand reader by a wall).
    pub fn touches(&self, p: [f32; 3], radius: f32) -> bool {
        let p: [f32; 3] = std::array::from_fn(|i| p[i] - self.moved[i]);
        let dx = p[0] - p[0].clamp(self.min[0], self.max[0]);
        let dz = p[2] - p[2].clamp(self.min[2], self.max[2]);
        (self.min[1]..=self.max[1]).contains(&p[1]) && dx * dx + dz * dz <= radius * radius
    }
}

/// Pickups a `spawnPickups` command asked for, waiting for their models.
struct PendingPickups {
    who: String,
    model: String,
    ptype: String,
    item: Option<String>,
    amount: i32,
    magnetize: bool,
    pos: [f32; 3],
    count: usize,
}

pub struct ScriptRuntime {
    pub world: ScriptWorld,
    pub host: WorldHost,
    pub trigger_boxes: Vec<TriggerVolume>,
    pub stand_surfaces: Vec<StandSurface>,
    /// Bottom centres of the pushed props, so a statue pushed onto a pressure plate holds it
    /// down (a1_egypt `PUSHPULL_STATUE` on `R4_PressurePlate_1` opens `R4_Door1`).
    pub pushable_feet: Vec<[f32; 3]>,
    pub hidden_actors: HashSet<String>,
    pub node_index_by_name: HashMap<String, usize>,
    /// The other nodes of a mesh the exporter split by visibility zone: same node name, and
    /// model names that differ only in their `(Vis …)` ending (a1_egypt's sand sheets).
    node_parts: HashMap<usize, Vec<usize>>,
    pub node_hidden: Vec<bool>,
    /// Nodes hidden since the level loaded. They still collide (`R4_CollisionToggle1` is
    /// an invisible wall); ones a script hides later don't.
    never_shown: Vec<bool>,
    /// `node_hidden` as the level loads.
    starts_hidden: Vec<bool>,
    /// The nodes of the two act skies, for levels that have both, and the one shown.
    act_skies: Option<[Vec<usize>; 2]>,
    act_sky_shown: usize,
    /// Last visibility the driven-key animation gave a node (absent: visible).
    driven_visible: HashMap<usize, bool>,
    pub node_collision_off: Vec<bool>,
    pub collision_node_tris: Vec<(usize, Vec<[[f32; 3]; 3]>)>,
    pub node_base_pos: Vec<[f32; 3]>,
    pub node_moved: BTreeMap<usize, crate::collide::NodeXform>,
    pub dirty_hidden_nodes: Vec<usize>,
    pub dirty_moved_nodes: Vec<usize>,
    pub dirty_collision: bool,
    /// `0x280` collision slots switched off by `DisableCollisionLayer` (`collisiontoggle.sx`).
    collision_layers_off: Vec<u32>,
    /// `collision_layers_off` changed since `layer_objects` was built.
    layers_changed: bool,
    /// The level's collision objects without the switched-off layers; `None` while all are on.
    layer_objects: Option<Vec<mtr_formats::collision::CollisionObject>>,
    /// Collision changed while there was no play world to rebuild (e.g. the props made
    /// solid at load time): the first play frame must rebuild it.
    play_world_stale: bool,
    /// The level's driven-key animation (`TriggerAnimatedInstance`).
    pub driven: Option<crate::driven::DrivenPlayer>,
    /// Prop collision changed while the collision overlay was hidden: upload it when shown.
    overlay_stale: bool,
    pub player_delta: [f32; 3],
    /// The node whose motion is in `player_delta`.
    carried_by: Option<usize>,
    pub actions_logged: usize,
    pub on_screen_events: Vec<String>,
    pub pending_warp: Option<(String, Option<String>)>,
    /// Came from another level and hasn't yet checked for a teleporter arrival.
    arrival_due: bool,
    pub player_health: f32,
    pub player_max_health: f32,
    pub checkpoint_pos: Option<[f32; 3]>,
    checkpoint_yaw: Option<f32>,
    /// Wilbur died in the last step: he comes back at the end of the next one, once the
    /// scripts have heard `ManDown`.
    respawn_due: bool,
    /// Characters as placed: (node, position, facing).
    cast_placed: Vec<(String, [f32; 3], f32)>,
    /// Sounds each actor's script has started, to stop when it is made anew.
    sounds_of: HashMap<u32, HashSet<String>>,
    /// Nodes `InstanceSetAlpha` has faded.
    node_alpha: HashMap<usize, f32>,
    pub spawn_pos: [f32; 3],
    pub pending_respawn: Option<[f32; 3]>,
    pub pending_respawn_yaw: Option<f32>,
    pub pending_cutscene: Option<String>,
    /// Where the last cutscene left Wilbur (`CutscenePlayer::main_character_end`), for play
    /// to move him there.
    pub cutscene_player_end: Option<([f32; 3], f32)>,
    pending_pickups: Vec<PendingPickups>,
    /// Models enemy shots have flown as so far, and those still to load.
    shot_models: HashSet<String>,
    pending_shot_models: Vec<String>,
    /// Placed and spawner-made `pickup.sx` actors waiting for their model: (actor, name, model, position).
    pending_script_pickups: Vec<(u32, String, String, [f32; 3])>,
    pub pending_music: Option<(String, bool, f32, f32)>,
    pub pending_sfx: Vec<PendingSfx>,
    pub pending_particles: Vec<PendingParticle>,
    pub pending_cam: Vec<crate::gamecam::CameraEvent>,
    pub pending_cast: Vec<(String, String)>,
    pub pending_ai_attacks: Vec<PendingAiAttack>,
    pub pending_spawned_actors: Vec<(u32, String, String, String, [f32; 3], f32)>,
    /// Motions for actors whose model isn't loaded yet: (motion, start time, `StartMotion`
    /// flag word, or `None` for `StartAction`).
    pending_motions: HashMap<String, (String, f32, Option<u32>)>,
    /// `data/` of the game install, for loading animation scripts.
    data_dir: PathBuf,
    /// Per animation script (`.AP` `anim1`, lower-case): action -> the motion its function
    /// starts (`sx_ops::action_start_motions`). Stands in for running the anim scripts.
    anim_tables: HashMap<String, HashMap<String, String>>,
    /// What each `pathfollowercam.sx` camera's Init set up (target actor or point, time),
    /// used when it is activated.
    path_cam_setup: HashMap<u32, PathCamSetup>,
    last_general_cam: Option<([f32; 3], [f32; 3])>,
    last_warp_point: Option<String>,
    /// Debug key `L`: count Wilbur as standing inside this trigger for the given seconds, so
    /// trigger scripts that poll `TriggerBox_ActorCount` see him there.
    forced_inside: Option<(u32, f32)>,
    logged_once: HashSet<String>,
    triggers_uploaded: bool,
    collision_world: std::sync::Arc<crate::collide::CollisionWorld>,
}

fn find_script_case_insensitive(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    let lower = name.to_ascii_lowercase();
    let entries = std::fs::read_dir(dir).ok()?;
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().to_ascii_lowercase() == lower {
            return Some(e.path());
        }
    }
    None
}

/// The nodes of each act's sky, if the level has both.
fn act_skies(scene: &scene::Scene) -> Option<[Vec<usize>; 2]> {
    if !scene.node_positions.iter().any(|n| n.0 == "a2_1") {
        return None;
    }
    Some([0, 1].map(|act| {
        (scene.node_positions.iter().enumerate())
            .filter(|(_, n)| scene::act_sky(&n.0) == Some(act))
            .map(|(i, _)| i)
            .collect()
    }))
}

/// Whether a script motion repeats, judged by its name.
fn motion_loops(motion: &str) -> bool {
    let name = motion.to_ascii_lowercase();
    ["stance", "idle", "loop"].iter().any(|w| name.contains(w))
}

fn find_cast_mut<'a>(
    cast: &'a mut [cast::CastMember],
    handle: u32,
    name: &str,
) -> Option<&'a mut cast::CastMember> {
    if let Some(i) = cast.iter().position(|m| m.actor_handle == Some(handle)) {
        return Some(&mut cast[i]);
    }
    cast.iter_mut()
        .find(|m| m.actor_handle.is_none() && m.node.eq_ignore_ascii_case(name))
}

impl ScriptRuntime {
    /// Loads `<level>.sx`, `avatars/wilbur.sx`, and every `<level>.AP` `ai=` script + parameters.
    pub fn load_level(
        file: &Path,
        scene: &scene::Scene,
        cast: &[cast::CastMember],
    ) -> Option<Self> {
        let root = music::game_root(file)?;
        let stem = file.file_stem()?.to_string_lossy().into_owned();
        let scripts_dir = root.join("data/scripts");
        let mut world = ScriptWorld::default();
        let mut host = WorldHost::new(&stem);
        // Load game data tables for missions, inventory, and Transmogrifier blueprints.
        if let Ok(f) = std::fs::File::open(root.join("data/mission.hog")) {
            if let Ok(mut hog) = mtr_formats::hog::Hog::open(f) {
                let mut mfiles = Vec::new();
                let entries = hog.entries.clone();
                for entry in &entries {
                    if let Ok(slice) = hog.read(entry) {
                        let text = String::from_utf8_lossy(&slice);
                        if let Ok(mf) = mtr_formats::tables::parse_mission_file(&text) {
                            mfiles.push(mf);
                        }
                    }
                }
                host.game_state.load_mission_defs(mfiles);
            }
        }
        if let Ok(text) = std::fs::read_to_string(root.join("data/inventoryInfo/inventoryInfo.sca"))
        {
            if let Ok(entries) = mtr_formats::tables::parse_inventory_info(&text) {
                host.game_state.load_item_defs(entries);
            }
        }
        if let Ok(text) =
            std::fs::read_to_string(root.join("data/transmogrifierInfo/transmogrifierInfo.sca"))
        {
            if let Ok(bps) = mtr_formats::tables::parse_transmogrifier_info(&text) {
                host.game_state.load_blueprints(bps);
            }
        }
        let mut driven = None;
        if let Ok(dbl_bytes) = std::fs::read(file) {
            if let Ok(dbl) = mtr_formats::dbl::Dbl::parse(&dbl_bytes) {
                driven = crate::driven::DrivenPlayer::load(&dbl);
                if let Some(d) = &driven {
                    println!("scripts: driven animation, {} drivers", d.driver_count());
                }
                let splines: Vec<_> = dbl
                    .chunks
                    .iter()
                    .filter(|c| c.kind == 0x0210)
                    .filter_map(|c| mtr_formats::campath::parse_splines_chunk(c.trimmed()).ok())
                    .flatten()
                    .collect();
                host.load_paths(splines);
            }
        }
        let mut sx_cache: HashMap<PathBuf, SxScript> = HashMap::new();

        let mut node_pos: HashMap<String, [f32; 3]> = HashMap::new();
        let mut node_index_by_name: HashMap<String, usize> = HashMap::new();
        let mut node_base_pos = Vec::with_capacity(scene.node_positions.len());
        for (ni, (name, pos, _)) in scene.node_positions.iter().enumerate() {
            let lower = name.to_ascii_lowercase();
            node_pos.insert(lower.clone(), *pos);
            node_index_by_name.entry(lower).or_insert(ni);
            node_base_pos.push(*pos);
        }
        let mut node_parts: HashMap<usize, Vec<usize>> = HashMap::new();
        let shape = |ni: usize| {
            let model: &str = scene.node_models.get(ni).map_or("", |m| m);
            model.split_once("(Vis ").map(|(shape, _)| shape.to_owned())
        };
        for (ni, (name, pos, _)) in scene.node_positions.iter().enumerate() {
            let first = node_index_by_name[&name.to_ascii_lowercase()];
            let same = first != ni && scene.node_positions[first].1 == *pos;
            if same && shape(ni).is_some() && shape(ni) == shape(first) {
                node_parts.entry(first).or_default().push(ni);
            }
        }
        for c in cast {
            node_pos.entry(c.node.to_ascii_lowercase()).or_insert(c.pos);
        }

        // 1. Level script (<stem>.sx)
        if let Some(p) = find_script_case_insensitive(&scripts_dir, &format!("{stem}.sx")) {
            if let Ok(bytes) = std::fs::read(&p) {
                if let Ok(sx) = SxScript::parse(&bytes) {
                    let h = world.spawn(&stem, &sx);
                    host.register_actor(h, &stem, [0.0, 0.0, 0.0]);
                    sx_cache.insert(p, sx);
                }
            }
        }

        // 2. Player avatar script (data/avatars/wilbur.sx)
        let avatar_sx = root.join("data/avatars/wilbur.sx");
        if let Ok(bytes) = std::fs::read(&avatar_sx) {
            if let Ok(sx) = SxScript::parse(&bytes) {
                let pos = node_pos.get("start_position").copied().unwrap_or([0.0; 3]);
                let h = world.spawn("player", &sx);
                host.register_actor(h, "player", pos);
                host.set_avatar(h);
            }
        }

        let mut node_bounds: HashMap<String, ([f32; 3], [f32; 3])> = HashMap::new();
        for (name, lo, hi) in &scene.node_bounds {
            node_bounds.insert(name.to_ascii_lowercase(), (*lo, *hi));
        }

        // 3. All placed objects from <level>.AP
        let ap_path = file.with_extension("AP");
        let mut ap_count = 0usize;
        let mut trigger_boxes = Vec::new();
        let mut script_pickups = Vec::new();
        let mut stand_surfaces = Vec::new();
        // Objects with no script still carry engine components (interactables, command blocks).
        let mut unscripted: Vec<(String, Vec<(String, String)>)> = Vec::new();
        if let Ok(ap_text) = std::fs::read_to_string(&ap_path) {
            if let Ok(ap) = ApFile::parse(&ap_text) {
                for sec in &ap.sections {
                    // Without an `ai`, the animation script is the actor's only one and runs by
                    // itself (43 actors: Gaston's meatball cannons, soda boxes, hoops, a foreman).
                    let anim = sec.get("anim1").map(str::trim).filter(|a| !a.is_empty());
                    let (dir, script_name) = match (sec.script(), anim) {
                        (Some(ai), _) => (scripts_dir.clone(), ai),
                        (None, Some(anim)) => {
                            let (folder, file) =
                                anim.rsplit_once(['\\', '/']).unwrap_or(("", anim));
                            (
                                scripts_dir.with_file_name(folder.to_ascii_lowercase()),
                                file,
                            )
                        }
                        (None, None) => {
                            unscripted.push((sec.name.clone(), sec.entries.clone()));
                            continue;
                        }
                    };
                    let Some(p) = find_script_case_insensitive(&dir, script_name) else {
                        if sec.script().is_none() {
                            unscripted.push((sec.name.clone(), sec.entries.clone()));
                        }
                        continue;
                    };
                    if !sx_cache.contains_key(&p) {
                        if let Ok(bytes) = std::fs::read(&p) {
                            if let Ok(sx) = SxScript::parse(&bytes) {
                                sx_cache.insert(p.clone(), sx);
                            }
                        }
                    }
                    let Some(sx) = sx_cache.get(&p) else {
                        continue;
                    };
                    let pos = node_pos
                        .get(&sec.name.to_ascii_lowercase())
                        .copied()
                        .unwrap_or([0.0; 3]);
                    let h = world.spawn(&sec.name, sx);
                    host.register_actor(h, &sec.name, pos);
                    host.load_ap_section(h, &sec.entries);
                    ap_count += 1;
                    // Placed pickups; `take_spawned_pickups` drops those the scene has already.
                    if script_name.eq_ignore_ascii_case("pickup.sx") {
                        if let Some(model) = sec.get("model_name") {
                            script_pickups.push((
                                h,
                                sec.name.clone(),
                                model.trim().to_owned(),
                                pos,
                            ));
                        }
                    }

                    let lower = sec.name.to_ascii_lowercase();
                    if sx.functions.iter().any(|f| f.name == "Handle_ActorOn") {
                        if let Some(&(min, max)) = node_bounds.get(&lower) {
                            stand_surfaces.push(StandSurface {
                                handle: h,
                                name: sec.name.clone(),
                                node: node_index_by_name.get(&lower).copied(),
                                min,
                                max,
                                on: false,
                            });
                        }
                    }

                    let is_trig = sec
                        .class()
                        .is_some_and(|c| c.eq_ignore_ascii_case("triggerbox"))
                        || script_name.to_ascii_lowercase().contains("trigger");
                    if is_trig {
                        let (mut min, mut max) = node_bounds
                            .get(&sec.name.to_ascii_lowercase())
                            .copied()
                            .unwrap_or((
                                [pos[0] - 1.5, pos[1] - 1.5, pos[2] - 1.5],
                                [pos[0] + 1.5, pos[1] + 1.5, pos[2] + 1.5],
                            ));
                        // Ensure non-degenerate AABB (some placeholder nodes have small/flat boxes).
                        for i in 0..3 {
                            if (max[i] - min[i]).abs() < 0.5 {
                                min[i] = pos[i] - 1.5;
                                max[i] = pos[i] + 1.5;
                            }
                        }
                        let initially_off = sec
                            .get("ai/initialState")
                            .is_some_and(|v| v.eq_ignore_ascii_case("off"));
                        trigger_boxes.push(TriggerVolume {
                            handle: h,
                            name: sec.name.clone(),
                            script: script_name.to_owned(),
                            min,
                            max,
                            inside: false,
                            is_warp: script_name.eq_ignore_ascii_case("warptrigger.sx")
                                || script_name.eq_ignore_ascii_case("switchlevel.sx"),
                            initially_off,
                            moved: [0.0; 3],
                        });
                    }
                }
            }
        }

        // Objects that are stood on (plates, elevators, dropping platforms) are solid: the
        // level collision (0x280) leaves out moving objects, like swinging doors below.
        let mut collision_actors: HashSet<String> = stand_surfaces
            .iter()
            .map(|s: &StandSurface| s.name.to_ascii_lowercase())
            .collect();
        if let Ok(ap_text) = std::fs::read_to_string(&ap_path) {
            if let Ok(ap) = ApFile::parse(&ap_text) {
                for sec in &ap.sections {
                    // Swinging doors block until they swing open (swingingDoor.sx rotates
                    // the door; the level collision 0x280 has no door).
                    if sec.entries.iter().any(|(k, v)| {
                        k.eq_ignore_ascii_case("ai")
                            && v.trim().eq_ignore_ascii_case("swingingDoor.sx")
                    }) {
                        collision_actors.insert(sec.name.to_ascii_lowercase());
                    }
                    for (k, v) in &sec.entries {
                        let kl = k.to_ascii_lowercase();
                        if kl.ends_with("/commandtype")
                            && (v.trim().eq_ignore_ascii_case("collisionoff")
                                || v.trim().eq_ignore_ascii_case("collisionon"))
                        {
                            collision_actors.insert(sec.name.to_ascii_lowercase());
                            let inst_key = kl.replace("/commandtype", "/instancename");
                            if let Some((_, inst)) = sec
                                .entries
                                .iter()
                                .find(|(ik, _)| ik.to_ascii_lowercase() == inst_key)
                            {
                                collision_actors.insert(inst.trim().to_ascii_lowercase());
                            }
                        }
                    }
                }
            }
        }
        let mut collision_node_tris = scene.prop_node_tris.clone();
        let mut added_other_collision = false;
        for (ni, tris) in &scene.other_node_tris {
            if let Some((name, _, _)) = scene.node_positions.get(*ni) {
                // Driven pieces are solid and their collision follows the animation: the
                // a1_egypt breakable floors have no level collision under them, so they are
                // what Wilbur stands on until they fall.
                let driven_piece = driven
                    .as_ref()
                    .is_some_and(|d| d.animated_nodes().any(|n| n == *ni));
                if driven_piece || collision_actors.contains(&name.to_ascii_lowercase()) {
                    collision_node_tris.push((*ni, tris.clone()));
                    added_other_collision = true;
                }
            }
        }

        // 4. Register remaining scene nodes & cast as non-scripted actors.
        let mut next_static = 100_000u32;
        for (name, pos, _) in &scene.node_positions {
            if !host.name_to_handle.contains_key(&name.to_ascii_lowercase()) {
                host.register_actor(next_static, name, *pos);
                next_static += 1;
            }
        }
        for c in cast {
            if !host
                .name_to_handle
                .contains_key(&c.node.to_ascii_lowercase())
            {
                host.register_actor(next_static, &c.node, c.pos);
                next_static += 1;
            }
        }

        for (name, entries) in &unscripted {
            let key = name.to_ascii_lowercase();
            let h = match host.name_to_handle.get(&key) {
                Some(&h) => h,
                None => {
                    let pos = node_pos.get(&key).copied().unwrap_or([0.0; 3]);
                    host.register_actor(next_static, name, pos);
                    next_static += 1;
                    next_static - 1
                }
            };
            host.load_ap_section(h, entries);
        }

        if world.instances.is_empty() {
            println!("scripts: none found for {stem}");
            return None;
        }
        // Placed objects start facing their node's yaw, so world-yaw natives
        // (`ActorGetRotationY`, `RotateToYVel`, side vectors) see the real orientation.
        // Cast characters keep yaw 0: their `rot` is already an absolute facing.
        let cast_nodes: HashSet<String> =
            cast.iter().map(|c| c.node.to_ascii_lowercase()).collect();
        for (name, _, yaw) in &scene.node_positions {
            let lower = name.to_ascii_lowercase();
            if cast_nodes.contains(&lower) {
                continue;
            }
            if let Some(a) = host
                .name_to_handle
                .get(&lower)
                .copied()
                .and_then(|h| host.actors.get_mut(&h))
            {
                a.base_yaw = *yaw;
                a.facing = [yaw.sin(), 0.0, yaw.cos()];
            }
        }
        host.remember_placed();
        let initial = host.run_initial_commands();
        println!(
            "scripts: ran {initial} initialcmd blocks; {} interactables ({} enabled)",
            host.interactables.len(),
            host.interactables.values().filter(|i| i.usable()).count()
        );

        println!(
            "scripts: {} instances ({ap_count} from .AP, {} triggers, {} distinct .sx), {} actors registered",
            world.instances.len(),
            trigger_boxes.len(),
            sx_cache.len(),
            host.actors.len()
        );

        let spawn_pos = scene
            .node_positions
            .iter()
            .filter_map(|(n, pos, _)| scene::spawn_rank(n).map(|r| (r, *pos)))
            .min_by_key(|(r, _)| *r)
            .map(|(_, p)| p)
            .unwrap_or([0.0; 3]);
        let weapons_path = root.join("data/var/weapons/weapons.lib");
        if let Ok(bytes) = std::fs::read(&weapons_path) {
            if let Ok(vl) = mtr_formats::varlib::VarLib::parse(&bytes) {
                host.weapon_lib = Some(vl);
            }
        }
        for (k, p) in &node_pos {
            host.named_points.insert(k.clone(), *p);
        }
        if let Ok(bytes) = std::fs::read(file) {
            if let Ok(dbl) = mtr_formats::dbl::Dbl::parse(&bytes) {
                for ch in &dbl.chunks {
                    // Teleport targets such as a1_robinson `yard_loc` are locators, not nodes.
                    if ch.kind == mtr_formats::light::LOCATOR_CHUNK {
                        for l in mtr_formats::light::parse_locators(ch.data).unwrap_or_default() {
                            host.named_points
                                .entry(l.name.to_ascii_lowercase())
                                .or_insert(l.position);
                        }
                    }
                    if ch.kind == mtr_formats::navmesh::CHUNK_NAVMESH {
                        if let Ok(nm) = mtr_formats::navmesh::NavMeshChunk::parse(ch.data) {
                            host.nav_world.chunks.push(nm);
                        }
                    }
                }
            }
        }
        let los_world = std::sync::Arc::new(crate::collide::CollisionWorld::new(
            &scene.collision_objects,
        ));
        let collision_world = los_world.clone();
        let ground_world = los_world.clone();
        host.set_los_checker(move |from, to| {
            los_world
                .ray(glam::Vec3::from(from), glam::Vec3::from(to))
                .is_none()
        });
        // `GetGroundHeightBelowPointExclude` casts 1000 m straight down (Wilbur.exe 0x53fc7e).
        host.set_ground_checker(move |p| {
            let from = glam::Vec3::from(p);
            ground_world
                .ray(from, from - glam::Vec3::Y * 1000.0)
                .map(|t| p[1] - t)
        });

        Some(Self {
            world,
            host,
            trigger_boxes,
            stand_surfaces,
            pushable_feet: Vec::new(),
            hidden_actors: HashSet::new(),
            node_index_by_name,
            node_parts,
            node_hidden: scene.starts_hidden.clone(),
            never_shown: scene.starts_hidden.clone(),
            starts_hidden: scene.starts_hidden.clone(),
            act_skies: act_skies(scene),
            act_sky_shown: 0,
            driven_visible: HashMap::new(),
            node_collision_off: vec![false; scene.node_positions.len()],
            collision_node_tris,
            node_base_pos,
            node_moved: BTreeMap::new(),
            dirty_hidden_nodes: Vec::new(),
            dirty_moved_nodes: Vec::new(),
            dirty_collision: added_other_collision,
            collision_layers_off: Vec::new(),
            layers_changed: false,
            layer_objects: None,
            play_world_stale: false,
            driven,
            overlay_stale: false,
            player_delta: [0.0; 3],
            carried_by: None,
            actions_logged: 0,
            on_screen_events: Vec::new(),
            pending_warp: None,
            arrival_due: false,
            player_health: 100.0,
            player_max_health: 100.0,
            checkpoint_pos: None,
            checkpoint_yaw: None,
            respawn_due: false,
            cast_placed: (cast.iter())
                .map(|c| (c.node.clone(), c.pos, c.facing))
                .collect(),
            sounds_of: HashMap::new(),
            node_alpha: HashMap::new(),
            spawn_pos,
            pending_respawn: None,
            pending_respawn_yaw: None,
            pending_cutscene: None,
            cutscene_player_end: None,
            pending_pickups: Vec::new(),
            shot_models: HashSet::new(),
            pending_shot_models: Vec::new(),
            pending_script_pickups: script_pickups,
            pending_music: None,
            pending_sfx: Vec::new(),
            pending_particles: Vec::new(),
            pending_cam: Vec::new(),
            pending_cast: Vec::new(),
            pending_ai_attacks: Vec::new(),
            pending_spawned_actors: Vec::new(),
            pending_motions: HashMap::new(),
            data_dir: root.join("data"),
            anim_tables: HashMap::new(),
            path_cam_setup: HashMap::new(),
            last_general_cam: None,
            last_warp_point: None,
            forced_inside: None,
            logged_once: HashSet::new(),
            triggers_uploaded: false,
            collision_world,
        })
    }

    pub fn step(&mut self, dt: f32, player_pos: Option<[f32; 3]>, cast: &mut [cast::CastMember]) {
        self.arrive_by_teleporter();
        let respawn = self.respawn_due;
        let cutscene_queued = self.pending_cutscene.is_some()
            || (self.host.pending_actions.iter())
                .any(|a| matches!(a, HostAction::PlayCutScene { .. }));
        if !self.host.cutscene_playing && !cutscene_queued {
            for msg in std::mem::take(&mut self.host.after_cutscene) {
                println!("scripts: broadcast {msg}");
                self.world.send_to_all(0, msg, Value::Int(0));
            }
        }
        if let Some(pos) = player_pos {
            let avatar = self.host.avatar_handle;
            if let Some(a) = self.host.actors.get_mut(&avatar) {
                a.position = pos;
            }
            let forced = self.forced_inside.map(|(h, _)| h);
            if let Some((_, left)) = self.forced_inside.as_mut() {
                *left -= dt;
                if *left <= 0.0 {
                    self.forced_inside = None;
                }
            }
            let mut ride = false;
            // The dead don't trip anything on their way back.
            let awake = if respawn { 0 } else { self.trigger_boxes.len() };
            for t in &mut self.trigger_boxes[..awake] {
                // 🔍 The game presumably tests Wilbur's body, not his feet: some volumes float
                // above the floor (a1_robinson `teleporter_Wilbur` node at y 1.05, feet at
                // 0.16), so a feet-only test never fires them. Also test a point 0.8 m up.
                let torso = [pos[0], pos[1] + 0.8, pos[2]];
                let r = crate::player::RADIUS;
                let now_inside =
                    t.touches(pos, r) || t.touches(torso, r) || forced == Some(t.handle);
                if now_inside {
                    self.host.trigger_occupants.insert(t.handle, vec![avatar]);
                } else {
                    self.host.trigger_occupants.remove(&t.handle);
                }
                if now_inside && !t.inside {
                    t.inside = true;
                    println!("scripts: trigger ENTER {} ({})", t.name, t.script);
                    ride |= trigger_sends(&self.host, t.handle, "HamsterStart");
                    if t.script.eq_ignore_ascii_case("cameravolume.sx") {
                        let (dist, pitch, speed_t, sticky) = self
                            .host
                            .actors
                            .get(&t.handle)
                            .map(|a| {
                                let p = &a.params;
                                let flag = |k: &str| {
                                    p.get(k).is_some_and(|v| {
                                        v.as_str().eq_ignore_ascii_case("true") || v.as_i32() != 0
                                    })
                                };
                                let num =
                                    |k: &str| p.get(k).and_then(|v| v.as_str().parse::<f32>().ok());
                                let d = flag("ai/distance_enable")
                                    .then(|| num("ai/distance"))
                                    .flatten();
                                let pt = flag("ai/pitch_enable").then(|| num("ai/pitch")).flatten();
                                let sp = flag("ai/speed_threshhold_enable")
                                    .then(|| num("ai/speed_threshhold"))
                                    .flatten();
                                (d, pt, sp, flag("ai/sticky"))
                            })
                            .unwrap_or((None, None, None, false));
                        println!(
                            "camvol: enter {} (dist={dist:?}, pitch={pitch:?}deg, sticky={sticky})",
                            t.name
                        );
                        self.pending_cam
                            .push(crate::gamecam::CameraEvent::VolumeEnter {
                                name: t.name.clone(),
                                distance: dist,
                                pitch_deg: pitch,
                                speed_threshold: speed_t,
                                sticky,
                            });
                    }
                    self.world.send_to_actor(
                        t.handle,
                        t.handle,
                        "ActorEntered".into(),
                        Value::Handle(avatar),
                    );
                } else if !now_inside && t.inside {
                    t.inside = false;
                    println!("scripts: trigger EXIT {} ({})", t.name, t.script);
                    if t.script.eq_ignore_ascii_case("cameravolume.sx") {
                        println!("camvol: exit {}", t.name);
                        self.pending_cam
                            .push(crate::gamecam::CameraEvent::VolumeExit {
                                name: t.name.clone(),
                            });
                    }
                    self.world.send_to_actor(
                        t.handle,
                        t.handle,
                        "ActorExited".into(),
                        Value::Handle(avatar),
                    );
                }
            }
            if ride {
                self.skip_hamster_ride();
            }
            for s in &mut self.stand_surfaces {
                let offset = s
                    .node
                    .and_then(|ni| self.node_moved.get(&ni))
                    .map_or([0.0; 3], |(base, cur, _)| {
                        [cur[0] - base[0], cur[1] - base[1], cur[2] - base[2]]
                    });
                let on =
                    s.holds(pos, offset) || self.pushable_feet.iter().any(|&f| s.holds(f, offset));
                if on != s.on {
                    s.on = on;
                    let msg = if on { "ActorOn" } else { "ActorOff" };
                    println!("scripts: {msg} {}", s.name);
                    self.world
                        .send_to_actor(s.handle, avatar, msg.into(), Value::Handle(avatar));
                }
            }
        }

        self.host.advance(dt);
        let faults = self.world.step_all(dt, 50_000, &mut self.host);
        for f in faults {
            let key = format!("fault:{f}");
            if self.logged_once.insert(key) {
                eprintln!("scripts: {f}");
            }
        }
        let actions = self.host.apply_to_world(&mut self.world);
        self.step_ai_terrain_collision(dt, player_pos, cast);
        self.step_driven(dt);
        self.pick_act_sky();
        for action in actions {
            match action {
                HostAction::ActorHidden { actor, hidden } => {
                    if let Some(a) = self.host.actors.get(&actor) {
                        if hidden {
                            self.hidden_actors.insert(a.name.clone());
                        } else {
                            self.hidden_actors.remove(&a.name);
                        }
                        for ni in self.nodes_named(&a.name) {
                            if let Some(slot) = self.node_hidden.get_mut(ni) {
                                if *slot != hidden {
                                    *slot = hidden;
                                    self.never_shown[ni] = false;
                                    self.dirty_hidden_nodes.push(ni);
                                    self.dirty_collision = true;
                                }
                            }
                        }
                        if let Some(m) = cast
                            .iter_mut()
                            .find(|m| m.node.eq_ignore_ascii_case(&a.name))
                        {
                            m.hidden = hidden;
                        }
                        self.log_once(
                            format!("hide:{}:{hidden}", a.name),
                            format!("scripts: ActorHide({}, {hidden})", a.name),
                        );
                    }
                }
                HostAction::InstanceAlpha { actor, alpha } => {
                    if let Some(a) = self.host.actors.get(&actor) {
                        for ni in self.nodes_named(&a.name) {
                            if self.node_alpha.insert(ni, alpha) != Some(alpha) {
                                self.dirty_moved_nodes.push(ni);
                            }
                        }
                    }
                }
                HostAction::ResetAnimationDrivers { node } => {
                    if let Some(d) = self.driven.as_mut() {
                        let drivers = d.drivers_in(&node);
                        println!("scripts: {node}: {} drivers back to 0", drivers.len());
                        d.reset_drivers(&drivers);
                    }
                }
                HostAction::ActorCollision { actor, enabled } => {
                    if let Some(a) = self.host.actors.get(&actor) {
                        for ni in self.nodes_named(&a.name) {
                            if let Some(slot) = self.node_collision_off.get_mut(ni) {
                                *slot = !enabled;
                            }
                            self.dirty_collision = true;
                        }
                        self.log_once(
                            format!("col:{}:{}", a.name, enabled),
                            format!("scripts: collision({}, {enabled})", a.name),
                        );
                    }
                }
                HostAction::ActorActive { .. } => {}
                HostAction::ActorMoved { actor, position } => {
                    if let Some(from) = self.host.placed(actor).map(|a| a.position) {
                        for t in (self.trigger_boxes.iter_mut()).filter(|t| t.handle == actor) {
                            t.moved = std::array::from_fn(|i| position[i] - from[i]);
                        }
                    }
                    if let Some(a) = self.host.actors.get(&actor) {
                        for ni in self.nodes_named(&a.name) {
                            let base = self.node_base_pos.get(ni).copied().unwrap_or(position);
                            let prev = self.node_moved.get(&ni).map(|m| m.1).unwrap_or(base);
                            let rot = self.node_moved.get(&ni).map(|m| m.2).unwrap_or([0.0; 3]);
                            if let Some(ppos) = player_pos {
                                let feet = glam::Vec3::from(ppos);
                                let at = (base, prev, rot);
                                let carried = (self.collision_node_tris.iter()).any(|(n, tris)| {
                                    *n == ni && crate::collide::stands_on(tris, &at, feet)
                                });
                                // One at a time: a lift's floor, fan and glass move together.
                                if carried && *self.carried_by.get_or_insert(ni) == ni {
                                    self.player_delta[0] += position[0] - prev[0];
                                    self.player_delta[1] += position[1] - prev[1];
                                    self.player_delta[2] += position[2] - prev[2];
                                }
                            }
                            self.node_moved.insert(ni, (base, position, rot));
                            self.dirty_moved_nodes.push(ni);
                            self.dirty_collision = true;
                        }
                        let name = a.name.clone();
                        self.log_once(
                            format!("move:{name}"),
                            format!("scripts: {name} starts moving"),
                        );
                        let Some(a) = self.host.actors.get(&actor) else {
                            continue;
                        };
                        if let Some(m) = find_cast_mut(cast, actor, &a.name) {
                            m.pos = position;
                        }
                    }
                }
                HostAction::ActorRotated { actor, rot } => {
                    if let Some(a) = self.host.actors.get(&actor) {
                        for ni in self.nodes_named(&a.name) {
                            let base = self.node_base_pos.get(ni).copied().unwrap_or(a.position);
                            let cur = self.node_moved.get(&ni).map(|m| m.1).unwrap_or(base);
                            self.node_moved.insert(ni, (base, cur, rot));
                            self.dirty_moved_nodes.push(ni);
                            self.dirty_collision = true;
                        }
                        if let Some(m) = find_cast_mut(cast, actor, &a.name) {
                            m.facing = rot[1];
                        }
                    }
                }
                HostAction::PlaySfx { caller, name } => {
                    self.sounds_of
                        .entry(caller)
                        .or_default()
                        .insert(name.clone());
                    let pos = self.host.actors.get(&caller).map(|a| a.position);
                    self.pending_sfx.push(PendingSfx::Play {
                        name: name.clone(),
                        pos,
                    });
                    if !name.trim().is_empty() {
                        self.log_once(format!("sfx:{name}"), format!("scripts: PlaySfx({name:?})"));
                    }
                }
                HostAction::StopSfx { name, .. } => {
                    self.pending_sfx.push(PendingSfx::Stop(name.clone()));
                    if !name.trim().is_empty() {
                        self.log_once(
                            format!("stopsfx:{name}"),
                            format!("scripts: SfxStop({name:?})"),
                        );
                    }
                }
                HostAction::SetSfxVolume { name, volume } => {
                    self.pending_sfx.push(PendingSfx::SetVolume(name, volume));
                }
                HostAction::CollisionLayer { layer, on } => {
                    let was_off = self.collision_layers_off.contains(&layer);
                    if on == was_off {
                        if on {
                            self.collision_layers_off.retain(|&l| l != layer);
                        } else {
                            self.collision_layers_off.push(layer);
                        }
                        self.layers_changed = true;
                        self.dirty_collision = true;
                    }
                    self.log_once(
                        format!("collayer:{layer}:{on}"),
                        format!(
                            "scripts: collision layer {layer} {}",
                            if on { "on" } else { "off" }
                        ),
                    );
                }
                HostAction::StopAllSfx => {
                    self.pending_sfx.push(PendingSfx::StopAll);
                }
                HostAction::TriggerAnimatedInstance {
                    instance,
                    driver,
                    duration,
                    start,
                    end,
                    start_end_times,
                    kind,
                    action,
                    reset,
                    immediate,
                    ..
                } => {
                    let node = self
                        .node_index_by_name
                        .get(&instance.to_ascii_lowercase())
                        .map(|&n| n as u32);
                    if let Some(d) = self.driven.as_mut() {
                        let line = d.trigger(
                            &instance,
                            node,
                            &driver,
                            duration,
                            start_end_times.then_some((start, end)),
                            &kind,
                            &action,
                            reset,
                            immediate,
                        );
                        if !(reset && !immediate && action.eq_ignore_ascii_case("start")) {
                            self.log_once(
                                format!("animinst:{instance}:{driver}:{reset}"),
                                format!("scripts: TriggerAnimatedInstance {line}"),
                            );
                        }
                    }
                }
                HostAction::PlayCutScene { name } => {
                    self.log_once(
                        format!("cutscene:{name}"),
                        format!("scripts: PlayCutScene({name:?})"),
                    );
                    self.pending_cutscene = Some(name);
                }
                HostAction::ParticleEffectCreate { name, pos } => {
                    self.pending_particles
                        .push(PendingParticle::SpawnEffect { name, pos });
                }
                HostAction::ParticleEmitterCreate {
                    handle,
                    name,
                    pos,
                    lod_override,
                    actor_name,
                } => {
                    self.pending_particles.push(PendingParticle::CreateEmitter {
                        handle,
                        name,
                        pos,
                        lod_override,
                        actor_name,
                    });
                }
                HostAction::ParticleEmitterActive { handle, active } => {
                    self.pending_particles
                        .push(PendingParticle::SetActive { handle, active });
                }
                HostAction::ParticleEmitterSetPosition { handle, pos } => {
                    self.pending_particles
                        .push(PendingParticle::SetPosition { handle, pos });
                }
                HostAction::ParticleEmitterKill { handle } => {
                    self.pending_particles
                        .push(PendingParticle::Kill { handle });
                }
                HostAction::Speak { actor, line } => {
                    let (who, pos) = self
                        .host
                        .actors
                        .get(&actor)
                        .map(|a| (a.name.clone(), Some(a.position)))
                        .unwrap_or_else(|| ("actor".to_string(), None));
                    self.pending_sfx.push(PendingSfx::Speak {
                        actor: who.clone(),
                        line: line.clone(),
                        pos,
                    });
                    self.log_once(
                        format!("speak:{who}:{line}"),
                        format!("scripts: Speak({who}, {line:?})"),
                    );
                }
                HostAction::StartAction { actor, action } => {
                    let who = self
                        .host
                        .actors
                        .get(&actor)
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| "actor".into());
                    // Play the motion the actor's anim script starts for this action, else
                    // the one registered for it (`RegisterActionAnim`), and let the action run
                    // for that clip's length.
                    let motion = self
                        .anim_motion(actor, &action)
                        .or_else(|| {
                            self.host
                                .actors
                                .get(&actor)
                                .and_then(|a| a.action_anims.get(&action.to_ascii_lowercase()))
                                .map(|(_, m)| m.clone())
                        })
                        .unwrap_or_else(|| action.clone());
                    let mut applied = false;
                    if let Some(m) = find_cast_mut(cast, actor, &who) {
                        if let Some(secs) = m.clip_seconds(&motion) {
                            self.host.set_action_length(actor, &action, secs);
                        }
                        m.start_motion(&motion, self.host.time, None);
                        applied = true;
                    }
                    if !applied {
                        self.pending_motions
                            .insert(who.to_ascii_lowercase(), (motion, self.host.time, None));
                    }
                    self.log_once(
                        format!("action:{who}:{action}"),
                        format!("scripts: StartAction({who}, {action:?})"),
                    );
                }
                HostAction::StartMotion {
                    actor,
                    motion,
                    flags,
                } => {
                    let who = self
                        .host
                        .actors
                        .get(&actor)
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| "actor".into());
                    let mut applied = false;
                    if let Some(m) = find_cast_mut(cast, actor, &who) {
                        if let Some(secs) = m.clip_seconds(&motion) {
                            self.host.set_motion_length(actor, flags, secs);
                        }
                        // Loops on flag bit 6, blends out on bit 2 (Wilbur.exe 0xf9a640).
                        m.start_motion(&motion, self.host.time, Some(flags));
                        applied = true;
                    }
                    if !applied {
                        self.pending_motions.insert(
                            who.to_ascii_lowercase(),
                            (motion.clone(), self.host.time, Some(flags)),
                        );
                    }
                    let ml = motion.to_ascii_lowercase();
                    if ml.contains("open") || ml.contains("close") || ml.contains("slam") {
                        if let Some(&ni) = self.node_index_by_name.get(&who.to_ascii_lowercase()) {
                            if let Some(slot) = self.node_collision_off.get_mut(ni) {
                                *slot = ml.contains("open");
                            }
                            if let Some(m) = cast.iter().find(|m| m.node.eq_ignore_ascii_case(&who))
                            {
                                let posed = m.posed(self.host.time);
                                let tris: Vec<[[f32; 3]; 3]> = posed
                                    .iter()
                                    .flat_map(|b| {
                                        b.as_chunks::<3>()
                                            .0
                                            .iter()
                                            .map(|t| [t[0].position, t[1].position, t[2].position])
                                    })
                                    .collect();
                                if !tris.is_empty() {
                                    self.collision_node_tris.retain(|(idx, _)| *idx != ni);
                                    self.collision_node_tris.push((ni, tris));
                                }
                            }
                            self.dirty_collision = true;
                        }
                    }
                    self.log_once(
                        format!("motion:{who}:{motion}"),
                        format!("scripts: StartMotion({who}, {motion:?}, flags {flags:#x})"),
                    );
                }
                HostAction::LoadMotion { actor, mdb_path } => {
                    let who = self
                        .host
                        .actors
                        .get(&actor)
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| "actor".into());
                    if !cast.iter().any(|m| m.node.eq_ignore_ascii_case(&who)) {
                        self.pending_cast.push((who.clone(), mdb_path.clone()));
                    }
                    self.log_once(
                        format!("loadmotion:{who}:{mdb_path}"),
                        format!("scripts: ActorLoadMotion({who}, {mdb_path:?})"),
                    );
                }
                HostAction::SetWarpPoint { warp_name } => {
                    println!("scripts: SetLevelWarpPoint({warp_name:?})");
                    self.last_warp_point = Some(warp_name);
                }
                HostAction::SwitchLevel { level } => {
                    println!("scripts: SwitchLevel({level:?})");
                    let level = self
                        .host
                        .game_state
                        .resolve_level(&level, &self.host.world_name);
                    if level.trim().eq_ignore_ascii_case("ChargeBall") {
                        self.skip_chargeball();
                        continue;
                    }
                    self.pending_warp = Some((level, self.last_warp_point.take()));
                }
                HostAction::HealthChanged {
                    actor,
                    health,
                    max_health,
                } => {
                    if actor == self.host.avatar_handle {
                        self.player_health = health;
                        self.player_max_health = max_health;
                        println!("scripts: Wilbur HP {health:.0}/{max_health:.0}");
                    }
                }
                HostAction::ActorDied { actor } => {
                    if actor == self.host.avatar_handle {
                        self.kill_avatar();
                    }
                }
                HostAction::SetCheckpoint { pos, yaw } => {
                    self.checkpoint_yaw = yaw;
                    println!("scripts: checkpoint set at {pos:.2?}");
                    self.checkpoint_pos = Some(pos);
                }
                HostAction::SpawnPickups {
                    actor,
                    position,
                    model,
                    pickup_type,
                    item,
                    amount,
                    magnetize,
                    count,
                } => {
                    let who = self
                        .host
                        .actors
                        .get(&actor)
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| "actor".into());
                    self.pending_pickups.push(PendingPickups {
                        who,
                        model,
                        ptype: pickup_type,
                        item,
                        amount,
                        magnetize,
                        pos: position,
                        count,
                    });
                }
                HostAction::ChangeMusic {
                    track,
                    looped,
                    fade_out,
                    fade_in,
                    ..
                } => {
                    self.pending_music = Some((track, looped, fade_out, fade_in));
                }
                HostAction::TeleportAvatar { pos, yaw } => {
                    println!(
                        "scripts: Teleporter_TeleportActor -> [{:.2}, {:.2}, {:.2}]",
                        pos[0], pos[1], pos[2]
                    );
                    self.pending_respawn = Some(pos);
                    self.pending_respawn_yaw = Some(yaw);
                }
                HostAction::SetPathCam {
                    caller,
                    target_actor,
                    target_point,
                    time_active,
                    ..
                } => {
                    let setup = self.path_cam_setup.entry(caller).or_default();
                    if let Some(t) = target_actor {
                        setup.target_actor = Some(t);
                        setup.target_point = None;
                    }
                    if target_point.is_some() {
                        setup.target_point = target_point;
                        setup.target_actor = None;
                    }
                    if time_active.is_some() {
                        setup.time_active = time_active;
                    }
                }
                HostAction::ActivatePathCam { actor } => {
                    self.activate_path_cam(actor);
                }
                HostAction::DeactivatePathCam { actor } => {
                    let name = self.host.actors.get(&actor).map(|a| a.name.clone());
                    println!("pathcam: {} off", name.as_deref().unwrap_or("?"));
                    self.pending_cam
                        .push(crate::gamecam::CameraEvent::PathCamClear);
                }
                HostAction::SetMainCamera { name } => {
                    println!("cam: SetMainCameraByName({name:?})");
                    let node_pose = self
                        .host
                        .actors
                        .values()
                        .find(|a| a.name.eq_ignore_ascii_case(&name))
                        .map(|a| {
                            let eye = a.position;
                            let fwd = a.facing;
                            (eye, [eye[0] + fwd[0], eye[1] + fwd[1], eye[2] + fwd[2]])
                        });
                    self.pending_cam
                        .push(crate::gamecam::CameraEvent::SetMainCamera { name, node_pose });
                }
                HostAction::SetGeneralCam { eye, target } => {
                    // Some level scripts (a2_prometheus.sx) set it every frame as Wilbur moves;
                    // log the first call and then only a change of target.
                    if self.last_general_cam.is_none_or(|(_, t)| t != target) {
                        self.last_general_cam = Some((eye, target));
                        println!(
                            "cam: SetGeneralCamPositionAndTarget(eye={eye:.2?}, target={target:.2?})"
                        );
                    }
                    self.pending_cam
                        .push(crate::gamecam::CameraEvent::SetGeneralCam { eye, target });
                }
                HostAction::SetBossCamTarget { target } => {
                    let pos = self.host.actors.get(&target).map(|a| a.position);
                    println!("cam: CameraSetBossCamTarget(handle={target}, pos={pos:.2?})");
                    self.pending_cam
                        .push(crate::gamecam::CameraEvent::SetBossCamTargetPos(pos));
                }
                HostAction::SetBossCamDistance { distance } => {
                    println!("cam: CameraSetBossCamSourceDistance({distance:.2})");
                    self.pending_cam
                        .push(crate::gamecam::CameraEvent::SetBossCamDistance(distance));
                }
                HostAction::CameraShake {
                    duration,
                    amplitude,
                    frequency,
                    axes,
                } => {
                    println!(
                        "cam: CameraShake(dur={duration:.2}s, amp={amplitude:.2}, freq={frequency:.1}, axes={axes:.0?})"
                    );
                    self.pending_cam.push(crate::gamecam::CameraEvent::Shake {
                        duration,
                        amplitude,
                        frequency,
                        axes,
                    });
                }
                HostAction::AiWeaponFire {
                    owner,
                    origin,
                    dir,
                    weapon,
                } => {
                    self.pending_ai_attacks.push(PendingAiAttack::Projectile {
                        owner,
                        origin,
                        dir,
                        weapon,
                    });
                }
                HostAction::AiAoe {
                    owner,
                    pos,
                    radius,
                    damage,
                    hit_reaction,
                    particle,
                    sound,
                } => {
                    self.pending_ai_attacks.push(PendingAiAttack::Aoe {
                        owner,
                        pos,
                        radius,
                        damage,
                        hit_reaction,
                        particle,
                        sound,
                    });
                }
                HostAction::SpawnScriptActor {
                    handle,
                    name,
                    ai_script,
                    mdb_path,
                    pos,
                    yaw,
                } => {
                    self.pending_spawned_actors
                        .push((handle, name, ai_script, mdb_path, pos, yaw));
                }
                _ => {}
            }
        }
        if respawn {
            self.back_to_checkpoint(cast);
        }
    }

    /// The motion an AI actor's animation script (`.AP` `anim1`) starts for `action`, read
    /// statically from the script's per-action function. Not used for Wilbur.
    fn anim_motion(&mut self, actor: u32, action: &str) -> Option<String> {
        if actor == self.host.avatar_handle {
            return None;
        }
        let anim = self
            .host
            .actors
            .get(&actor)?
            .params
            .get("anim1")
            .map(Value::as_str)?
            .replace('\\', "/")
            .to_ascii_lowercase();
        if anim.is_empty() {
            return None;
        }
        if !self.anim_tables.contains_key(&anim) {
            let mut table = HashMap::new();
            let path = self.data_dir.join(&anim);
            let path = path
                .parent()
                .zip(path.file_name())
                .and_then(|(dir, f)| find_script_case_insensitive(dir, &f.to_string_lossy()));
            if let Some(sx) = path
                .and_then(|p| std::fs::read(p).ok())
                .and_then(|b| SxScript::parse(&b).ok())
            {
                for (f, m) in mtr_formats::sx_ops::action_start_motions(&sx) {
                    table.insert(f.to_ascii_lowercase(), m);
                }
            }
            self.anim_tables.insert(anim.clone(), table);
        }
        self.anim_tables
            .get(&anim)?
            .get(&action.to_ascii_lowercase())
            .cloned()
    }

    /// Build the camera for an activated `pathfollowercam.sx` actor from its `.AP` keys and
    /// what its Init set up.
    fn activate_path_cam(&mut self, actor: u32) {
        let Some(a) = self.host.actors.get(&actor) else {
            return;
        };
        let name = a.name.clone();
        let text = |k: &str| a.params.get(k).map(|v| v.as_str()).unwrap_or_default();
        let num = |k: &str| text(k).trim().parse::<f32>().ok();
        let setup = self.path_cam_setup.get(&actor).cloned().unwrap_or_default();
        // a1_egypt's `R3_Camera1`/`2` name targets (`R3_Cam1target1`, `R3_Cam2target1`) that
        // the level doesn't have; the script then aims at the origin. Look at Wilbur instead
        // (guessed: what the game does with a missing target is unknown).
        let target_name = text("path_target_actor").trim().to_ascii_lowercase();
        let target_missing =
            !target_name.is_empty() && !self.host.name_to_handle.contains_key(&target_name);
        let setup = if target_missing {
            PathCamSetup {
                target_point: None,
                target_actor: None,
                ..setup
            }
        } else {
            setup
        };
        let target_point = setup.target_point.or_else(|| {
            setup
                .target_actor
                .filter(|&h| h != 0 && h != self.host.avatar_handle)
                .and_then(|h| self.host.actors.get(&h).map(|t| t.position))
        });
        let rig = if text("cam_radio_id").trim() == "1" {
            let path_name = text("path_name");
            let Some(spline) = self
                .host
                .paths
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(&path_name))
                .cloned()
            else {
                println!("pathcam: {name} names path {path_name:?}, which this level lacks");
                return;
            };
            let speed = num("path_speed").unwrap_or(0.0);
            let end_delay = num("path_end_delay").unwrap_or(0.0);
            println!(
                "pathcam: {name} on -> rides {} at {speed} m/s, end delay {end_delay} s, target {target_point:.2?}",
                spline.name
            );
            crate::gamecam::CamRig::Path {
                spline,
                speed,
                end_delay,
            }
        } else {
            println!(
                "pathcam: {name} on -> stationary at {:.2?} for {:?} s, target {target_point:.2?}",
                a.position, setup.time_active
            );
            crate::gamecam::CamRig::Fixed(a.position)
        };
        let cutscene = text("ai/iscutscene").trim().eq_ignore_ascii_case("true");
        self.pending_cam
            .push(crate::gamecam::CameraEvent::PathCamStart {
                rig,
                target_point,
                time_active: setup.time_active,
                owner: Some(actor),
                cutscene,
            });
    }

    /// A path camera's shot is over: `pathfollowercam.sx` `Handle_EndPathFollowerCam` then
    /// sends its `ai/stopMsg` (a1_egypt `R5_Camera1` -> `Go_Controller_Set43`, the head roll).
    pub fn end_path_cam(&mut self, actor: u32) {
        let name = self.host.actors.get(&actor).map(|a| a.name.clone());
        println!("pathcam: {} ended", name.as_deref().unwrap_or("?"));
        self.world
            .send_to_actor(actor, actor, "EndPathFollowerCam".into(), Value::Int(0));
    }

    fn step_ai_terrain_collision(
        &mut self,
        dt: f32,
        player_pos: Option<[f32; 3]>,
        cast: &mut [cast::CastMember],
    ) {
        let av = self.host.avatar_handle;
        let now = self.host.time;
        for (&h, actor) in &mut self.host.actors {
            if h == 0 || h == av || actor.dead || !actor.ai.terrain_collisions {
                continue;
            }
            if let Some(ppos) = player_pos {
                let dx = actor.position[0] - ppos[0];
                let dy = actor.position[1] - ppos[1];
                let dz = actor.position[2] - ppos[2];
                let touching =
                    dx * dx + dy * dy + dz * dz < AI_CONTACT_DISTANCE * AI_CONTACT_DISTANCE;
                // Count a touch once, when it starts. Scripts treat every change of
                // `AipLastEnemyCollisionTime` as a new collision: stamping it on every frame of
                // overlap made the ant restart its charge (or re-hit with `antsidespin`) every frame.
                if touching && !actor.ai.touching_enemy {
                    actor.ai.last_enemy_collision_time = now;
                    actor.ai.last_collision_time = now;
                }
                actor.ai.touching_enemy = touching;
            }
            // Thrown, falling or knocked back: velocity moves the actor until it lands. With no
            // floor below it stays put rather than leaving the level (the port's choice).
            let by_velocity = actor.active
                && actor.ground_follower
                && (actor.velocity_controller || !actor.on_ground() || actor.script_vel[1] > 0.0);
            let below = by_velocity
                .then(|| {
                    let pos = glam::Vec3::from(actor.position);
                    self.collision_world.floor(pos, 0.5, AI_FALL_SEARCH)
                })
                .flatten();
            if let Some((fy, _)) = below {
                actor.step_velocity(dt, fy);
            } else if !actor.ai.navmesh_active && actor.ai.move_forward_speed.abs() <= 1e-4 {
                continue;
            }
            let pos = glam::Vec3::from(actor.position);
            let pushed = self
                .collision_world
                .push_out(pos + glam::Vec3::Y * 0.5, AI_BODY_RADIUS);
            let moved_xz = (pushed.x - pos.x).powi(2) + (pushed.z - pos.z).powi(2);
            if moved_xz > 1e-4 {
                actor.position[0] = pushed.x;
                actor.position[2] = pushed.z;
                actor.ai.last_collision_time = now;
            }
            let near_floor = below.is_none().then(|| {
                let pos = glam::Vec3::from(actor.position);
                self.collision_world.floor(pos, 1.2, 2.5)
            });
            if let Some((fy, _)) = near_floor.flatten() {
                if actor.position[1] > fy + 0.05 {
                    actor.position[1] = (actor.position[1] - AI_FALL_SPEED * dt).max(fy);
                } else {
                    actor.position[1] = fy;
                }
            }
            if let Some(m) = find_cast_mut(cast, h, &actor.name) {
                m.pos = actor.position;
            }
        }
        self.separate_bodies(player_pos, cast);
    }

    /// Actors with solid bodies: live, visible actors whose script drives an AI body
    /// (`AiState::has_body`) with terrain collision on, with their positions.
    fn solid_bodies(&self) -> Vec<(u32, [f32; 3])> {
        let av = self.host.avatar_handle;
        self.host
            .actors
            .iter()
            .filter(|&(&h, a)| {
                h != 0
                    && h != av
                    && !a.dead
                    && !a.hidden
                    && a.ai.has_body
                    && a.ai.terrain_collisions
            })
            .map(|(&h, a)| (h, a.position))
            .collect()
    }

    /// Keeps solid AI bodies (upright cylinders of `AI_BODY_RADIUS`) out of each other and out
    /// of Wilbur. Two overlapping actors each move half the overlap; an actor overlapping
    /// Wilbur moves all of it (Wilbur is pushed separately by `push_out_of_bodies`).
    fn separate_bodies(&mut self, player_pos: Option<[f32; 3]>, cast: &mut [cast::CastMember]) {
        let bodies = self.solid_bodies();
        let mut shift = vec![[0.0f32; 2]; bodies.len()];
        for i in 0..bodies.len() {
            let pi = bodies[i].1;
            for j in i + 1..bodies.len() {
                if let Some(d) = horizontal_overlap(pi, bodies[j].1, 2.0 * AI_BODY_RADIUS) {
                    shift[i][0] += d[0] * 0.5;
                    shift[i][1] += d[1] * 0.5;
                    shift[j][0] -= d[0] * 0.5;
                    shift[j][1] -= d[1] * 0.5;
                }
            }
            if let Some(pp) = player_pos {
                let min = AI_BODY_RADIUS + crate::player::RADIUS;
                if let Some(d) = horizontal_overlap(pi, pp, min) {
                    shift[i][0] += d[0];
                    shift[i][1] += d[1];
                }
            }
        }
        for ((h, pos), d) in bodies.into_iter().zip(shift) {
            if d == [0.0, 0.0] {
                continue;
            }
            // Don't push a body through a wall while separating it.
            let moved = glam::Vec3::new(pos[0] + d[0], pos[1], pos[2] + d[1]);
            let walled = self
                .collision_world
                .push_out(moved + glam::Vec3::Y * 0.5, AI_BODY_RADIUS);
            let Some(actor) = self.host.actors.get_mut(&h) else {
                continue;
            };
            actor.position[0] = walled.x;
            actor.position[2] = walled.z;
            let name = actor.name.clone();
            let p = actor.position;
            if let Some(m) = find_cast_mut(cast, h, &name) {
                m.pos = p;
            }
        }
    }

    /// Wilbur's position pushed horizontally out of every solid AI body, so he can't walk
    /// through enemies.
    pub fn push_out_of_bodies(&self, pos: glam::Vec3) -> glam::Vec3 {
        let mut p = pos.to_array();
        let min = AI_BODY_RADIUS + crate::player::RADIUS;
        for (_, body) in self.solid_bodies() {
            if let Some(d) = horizontal_overlap(p, body, min) {
                p[0] += d[0];
                p[2] += d[1];
            }
        }
        glam::Vec3::from(p)
    }

    fn log_once(&mut self, key: String, msg: String) {
        if self.logged_once.insert(key) {
            self.actions_logged += 1;
            if self.on_screen_events.len() >= 8 {
                self.on_screen_events.remove(0);
            }
            self.on_screen_events.push(msg.clone());
            println!("{msg}");
        }
    }

    fn kill_avatar(&mut self) {
        if std::mem::replace(&mut self.respawn_due, true) {
            return;
        }
        let av = self.host.avatar_handle;
        self.world.send_to_all(av, "ManDown".into(), Value::Int(0));
        self.host.perception_actor_died(av);
    }

    /// The node a script's instance name means, with the parts it was split into.
    fn nodes_named(&self, name: &str) -> Vec<usize> {
        let Some(&first) = self.node_index_by_name.get(&name.to_ascii_lowercase()) else {
            return Vec::new();
        };
        let mut nodes = vec![first];
        nodes.extend(self.node_parts.get(&first).into_iter().flatten());
        nodes
    }

    /// Brings Wilbur back at the last checkpoint with everything he has yet to get past as the
    /// level placed it: the sand low, the floors whole, the triggers armed. The engine makes
    /// those objects anew (Wilbur.exe `0x5bc930`).
    fn back_to_checkpoint(&mut self, cast: &mut [cast::CastMember]) {
        let dest = self.checkpoint_pos.unwrap_or(self.spawn_pos);
        let reset = self.host.reset_to_checkpoint();
        for &h in &reset {
            let Some(a) = self.host.actors.get(&h) else {
                continue;
            };
            let name = a.name.clone();
            let param = |k: &str| (a.params.get(k)).map_or_else(String::new, |v| v.as_str());
            let (instance, driver) = (param("ai/instancename"), param("ai/driver_name"));
            self.hidden_actors.remove(&name);
            for ni in self.nodes_named(&name) {
                self.node_hidden[ni] = self.starts_hidden[ni];
                self.never_shown[ni] = self.starts_hidden[ni];
                self.node_collision_off[ni] = false;
                self.dirty_hidden_nodes.push(ni);
                if let Some((base, cur, rot)) = self.node_moved.get_mut(&ni) {
                    *cur = *base;
                    *rot = [0.0; 3];
                    self.dirty_moved_nodes.push(ni);
                }
            }
            // 🔍 Guess: what an `animatedinstancecontrol.sx` had set going starts over with it.
            // Levels mostly do it themselves (`ResetAnimationDrivers`, `FinishedRespawn`), but a
            // floor they forget would leave no way across.
            let node = self.node_index_by_name.get(&instance.to_ascii_lowercase());
            if let (Some(&ni), Some(d)) = (node, self.driven.as_mut()) {
                let ni = Some(ni as u32);
                d.trigger(&instance, ni, &driver, 0.0, None, "", "", true, true);
            }
            for t in self.trigger_boxes.iter_mut().filter(|t| t.handle == h) {
                t.moved = [0.0; 3];
                t.inside = false;
            }
            for s in self.stand_surfaces.iter_mut().filter(|s| s.handle == h) {
                s.on = false;
            }
            for sound in self.sounds_of.remove(&h).into_iter().flatten() {
                self.pending_sfx.push(PendingSfx::Stop(sound));
            }
            let placed = (self.cast_placed.iter()).find(|(n, ..)| n.eq_ignore_ascii_case(&name));
            if let (Some((_, pos, facing)), Some(m)) = (placed, find_cast_mut(cast, h, &name)) {
                m.pos = *pos;
                m.facing = *facing;
                m.hidden = false;
            }
            self.world.restart(h);
        }
        self.dirty_collision = true;
        (self.world.queue).retain(|m| m.target.is_none_or(|t| !reset.contains(&t)));
        (self.host).run_initial_commands_of(|h| reset.contains(&h));
        let av = self.host.avatar_handle;
        (self.world).send_to_all(av, "CheckpointResetComplete".into(), Value::Int(0));
        // Once he is back the engine says so (`0x5461d3`): Room 5 of a1_egypt mends its floor on
        // it, and guards forget him.
        (self.world).send_to_all(av, "FinishedRespawn".into(), Value::Handle(av));
        self.pending_cam
            .push(crate::gamecam::CameraEvent::PathCamClear);
        println!(
            "scripts: Wilbur died -> respawning at {dest:.2?}, {} objects reset",
            reset.len()
        );
        self.player_health = self.player_max_health;
        if let Some(a) = self.host.actors.get_mut(&av) {
            a.health = a.max_health;
            a.position = dest;
        }
        self.pending_respawn = Some(dest);
        self.pending_respawn_yaw = self.checkpoint_yaw;
        self.respawn_due = false;
    }

    pub fn take_new_cast(
        &mut self,
        root: &Path,
        scene: &scene::Scene,
        cast: &mut Vec<cast::CastMember>,
    ) -> bool {
        let mut added = false;
        if !self.pending_spawned_actors.is_empty() {
            let scripts_dir = root.join("data/scripts");
            let spawned = std::mem::take(&mut self.pending_spawned_actors);
            for (handle, name, ai_script, mdb_path, pos, yaw) in spawned {
                let ai_file = Path::new(&ai_script.replace('\\', "/"))
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_else(|| ai_script.clone());
                if let Some(p) = find_script_case_insensitive(&scripts_dir, &ai_file) {
                    if let Ok(bytes) = std::fs::read(&p) {
                        if let Ok(sx) = SxScript::parse(&bytes) {
                            self.world.spawn_with_handle(handle, &name, &sx);
                            if let Some(inst) = self.world.instances.last_mut() {
                                let _ = inst.step(0.0, 4096, &mut self.host);
                            }
                        }
                    }
                }
                if ai_file.eq_ignore_ascii_case("pickup.sx") {
                    self.pending_script_pickups
                        .push((handle, name, mdb_path, pos));
                    continue;
                }
                let already_in_cast = cast.iter().any(|m| {
                    m.actor_handle == Some(handle)
                        || (m.actor_handle.is_none() && m.node.eq_ignore_ascii_case(&name))
                });
                if !mdb_path.is_empty() && !already_in_cast {
                    let norm_mdb = mdb_path.replace('\\', "/");
                    let model_param = self
                        .host
                        .actors
                        .get(&handle)
                        .and_then(|a| a.params.get("model_name"))
                        .map(Value::as_str)
                        .unwrap_or_default()
                        .replace('\\', "/");
                    let model_path = if !model_param.is_empty() {
                        model_param
                    } else {
                        Path::new(&norm_mdb)
                            .with_extension("dbl")
                            .to_string_lossy()
                            .to_string()
                    };
                    if let Some(mut member) =
                        cast::load_prop_member(root, &name, &model_path, &norm_mdb, pos, yaw)
                    {
                        member.actor_handle = Some(handle);
                        cast.push(member);
                        added = true;
                    }
                }
            }
        }
        if self.pending_cast.is_empty() {
            return added;
        }
        for (who, mdb_path) in self.pending_cast.drain(..) {
            if cast.iter().any(|m| m.node.eq_ignore_ascii_case(&who)) {
                continue;
            }
            let Some(ph) = scene
                .placeholders
                .iter()
                .find(|p| p.node.eq_ignore_ascii_case(&who))
            else {
                continue;
            };
            let facing = scene
                .node_positions
                .iter()
                .find(|(n, _, _)| n.eq_ignore_ascii_case(&who))
                .map(|(_, _, f)| *f)
                .unwrap_or(0.0);
            let ap_model = self
                .host
                .actors
                .values()
                .find(|a| a.name.eq_ignore_ascii_case(&who))
                .and_then(|a| a.params.get("model_name"))
                .map(|v| v.as_str())
                .filter(|s| !s.is_empty());
            let model_path = ap_model.as_deref().unwrap_or(&ph.model);
            if let Some(mut member) =
                cast::load_prop_member(root, &ph.node, model_path, &mdb_path, ph.pos, facing)
            {
                if let Some((motion, t0, flags)) =
                    self.pending_motions.remove(&who.to_ascii_lowercase())
                {
                    // `StartAction` has no flag word: loop idle-like clips by name.
                    if member.start_motion(&motion, t0, flags) && flags.is_none() {
                        member.looping = motion_loops(&motion);
                    }
                }
                if let Some(&ni) = self.node_index_by_name.get(&who.to_ascii_lowercase()) {
                    let posed = member.posed(self.host.time);
                    let tris: Vec<[[f32; 3]; 3]> = posed
                        .iter()
                        .flat_map(|b| {
                            b.as_chunks::<3>()
                                .0
                                .iter()
                                .map(|t| [t[0].position, t[1].position, t[2].position])
                        })
                        .collect();
                    if !tris.is_empty() {
                        self.collision_node_tris.retain(|(idx, _)| *idx != ni);
                        self.collision_node_tris.push((ni, tris));
                        self.dirty_collision = true;
                    }
                }
                println!(
                    "scripts: loaded prop anim {} ({} -> {})",
                    who, model_path, mdb_path
                );
                cast.push(member);
                added = true;
            }
        }
        added
    }

    pub fn take_spawned_pickups(
        &mut self,
        root: &Path,
        pickups: &mut Vec<crate::pickups::Pickup>,
    ) -> bool {
        let mut added = false;
        for model in self.pending_shot_models.drain(..) {
            added |= crate::pickups::add_shot_models(root, &model, pickups);
        }
        for (handle, name, model, pos) in self.pending_script_pickups.drain(..) {
            let dead = self.host.actors.get(&handle).is_none_or(|a| a.dead);
            if dead || pickups.iter().any(|p| p.node.eq_ignore_ascii_case(&name)) {
                continue;
            }
            match crate::pickups::spawn_pickup(root, &name, &model, "", pos, 0.0) {
                Some(mut pk) => {
                    println!("scripts: spawned pickup {name} ({model}) at {pos:.2?}");
                    pk.actor = Some(handle);
                    pickups.push(pk);
                    added = true;
                }
                None => println!("scripts: spawned pickup {name}: no model {model:?}"),
            }
        }
        for spec in self.pending_pickups.drain(..) {
            let PendingPickups {
                who,
                model,
                ptype,
                item,
                amount,
                magnetize,
                pos,
                count,
            } = spec;
            let mut spawned = 0usize;
            for i in 0..count {
                let angle = (i as f32) * std::f32::consts::TAU / (count.max(1) as f32);
                let r = if count > 1 { 0.8 } else { 0.0 };
                let p = [
                    pos[0] + r * angle.cos(),
                    pos[1] + 0.5,
                    pos[2] + r * angle.sin(),
                ];
                if let Some(mut pk) = crate::pickups::spawn_pickup(
                    root,
                    &format!("{who}_pickup_{i}"),
                    &model,
                    &ptype,
                    p,
                    i as f32 * 0.7,
                ) {
                    if let Some(item) = &item {
                        pk.kind = item.to_ascii_lowercase();
                    }
                    pk.amount = amount;
                    if magnetize {
                        pk.magnetize();
                    }
                    pickups.push(pk);
                    spawned += 1;
                    added = true;
                }
            }
            if spawned > 0 {
                println!(
                    "scripts: SpawnPickups({who}) -> {spawned}x {ptype} ({model}) at [{:.2}, {:.2}, {:.2}]",
                    pos[0], pos[1], pos[2]
                );
            }
        }
        added
    }

    pub fn sync_scene(
        &mut self,
        renderer: &mut crate::gpu::Renderer,
        scene: &scene::Scene,
        play: Option<&mut crate::play::Play>,
    ) {
        if !self.triggers_uploaded {
            self.triggers_uploaded = true;
            let boxes: Vec<([f32; 3], [f32; 3], [f32; 4])> = self
                .trigger_boxes
                .iter()
                .map(|t| {
                    let s = t.script.to_ascii_lowercase();
                    let n = t.name.to_ascii_lowercase();
                    let color = if t.is_warp {
                        [0.0, 0.9, 1.0, 0.30]
                    } else if s.contains("damagetrigger") || n.contains("death_plane") {
                        [1.0, 0.15, 0.15, 0.30]
                    } else if s.contains("checkpoint") {
                        [0.2, 0.95, 0.25, 0.30]
                    } else if s.contains("camera") {
                        [1.0, 0.85, 0.1, 0.30]
                    } else {
                        [0.9, 0.2, 0.9, 0.25]
                    };
                    (t.min, t.max, color)
                })
                .collect();
            renderer.set_trigger_volumes(&boxes);
        }
        for ni in self.dirty_hidden_nodes.drain(..) {
            let hidden = self.node_hidden.get(ni).copied().unwrap_or(false);
            renderer.set_node_hidden(ni, hidden);
        }
        for ni in self.dirty_moved_nodes.drain(..) {
            let alpha = self.node_alpha.get(&ni).copied();
            if let Some(alpha) = alpha {
                renderer.set_node_alpha(ni, alpha);
            }
            if let Some(&(base, cur, rot)) = self.node_moved.get(&ni) {
                renderer.set_node_transform(ni, scene, base, cur, rot);
            } else if alpha.is_some() {
                renderer.set_node_transform(ni, scene, [0.0; 3], [0.0; 3], [0.0; 3]);
            }
        }
        let delta = std::mem::take(&mut self.player_delta);
        self.carried_by = None;
        let moved_list: Vec<(usize, crate::collide::NodeXform)> = self
            .node_moved
            .iter()
            .map(|(&ni, &xform)| (ni, xform))
            .collect();
        let disabled: Vec<bool> = self
            .node_hidden
            .iter()
            .zip(&self.never_shown)
            .zip(&self.node_collision_off)
            .map(|((&h, &never), &c)| (h && !never) || c)
            .collect();
        // The overlay mesh is debug-only and costly to rebuild every frame a door moves.
        if self.dirty_collision || self.overlay_stale {
            if renderer.show_collision {
                self.overlay_stale = false;
                renderer.set_prop_collision(&self.collision_node_tris, &disabled, &moved_list);
            } else {
                self.overlay_stale = true;
            }
        }
        if let Some(p) = play {
            self.pushable_feet = p
                .world
                .pushables
                .iter()
                .map(|b| (b.center - glam::Vec3::Y * b.half_extents.y).to_array())
                .collect();
            if let Some(respawn) = self.pending_respawn.take() {
                p.player.pos = glam::Vec3::from(respawn);
                if let Some(yaw) = self.pending_respawn_yaw.take() {
                    p.player.facing = yaw;
                }
                p.player.vel_y = 0.0;
                p.player.settle(&p.world);
            } else if delta != [0.0; 3] && p.player.on_ground {
                p.player.pos += glam::Vec3::from(delta);
            }
            if self.dirty_collision || self.play_world_stale {
                self.dirty_collision = false;
                self.play_world_stale = false;
                // Pushed props live in the world's moving triangles: keep them out of the
                // static rebuild and carry them (and the sidle zones) over.
                let mut disabled = disabled;
                for b in &p.world.pushables {
                    if b.node >= disabled.len() {
                        disabled.resize(b.node + 1, false);
                    }
                    disabled[b.node] = true;
                }
                if std::mem::take(&mut self.layers_changed) {
                    self.layer_objects = (!self.collision_layers_off.is_empty()).then(|| {
                        scene
                            .collision_objects
                            .iter()
                            .filter(|o| !self.collision_layers_off.contains(&(o.slot as u32)))
                            .cloned()
                            .collect()
                    });
                }
                let objects = self
                    .layer_objects
                    .as_deref()
                    .unwrap_or(&scene.collision_objects);
                let mut world = crate::collide::CollisionWorld::with_node_props(
                    objects,
                    &self.collision_node_tris,
                    &disabled,
                    &moved_list,
                );
                world.carry_traversal_from(&p.world);
                p.world = world;
            }
        } else if self.dirty_collision {
            self.dirty_collision = false;
            self.play_world_stale = true;
        }
    }

    /// Shows the sky of the act being played (`pd:actNumber`; see [`scene::act_sky`]).
    fn pick_act_sky(&mut self) {
        let Some(skies) = &self.act_skies else {
            return;
        };
        let act = (self.host.game_state.persistent_global.iter())
            .find(|(k, _)| k.eq_ignore_ascii_case("pd:actNumber"))
            .map_or(0, |(_, v)| v.as_i32());
        let show = usize::from(act == 1);
        if show == self.act_sky_shown {
            return;
        }
        self.act_sky_shown = show;
        for (k, nodes) in skies.iter().enumerate() {
            for &ni in nodes {
                self.node_hidden[ni] = k != show;
                self.dirty_hidden_nodes.push(ni);
            }
        }
    }

    /// Advances driven-key animation and moves/hides the nodes it drives (triggers from this
    /// frame's actions show next frame).
    fn step_driven(&mut self, dt: f32) {
        let Some(d) = self.driven.as_mut() else {
            return;
        };
        d.step(dt);
        for p in d.take_poses() {
            self.node_moved.insert(p.node, (p.base, p.cur, p.rot));
            self.dirty_moved_nodes.push(p.node);
            if self.collision_node_tris.iter().any(|(n, _)| *n == p.node) {
                self.dirty_collision = true;
            }
            // Only a change counts: most curves move a node and say nothing about showing it.
            let was = self.driven_visible.insert(p.node, p.visible);
            if was.unwrap_or(true) != p.visible {
                if let Some(slot) = self.node_hidden.get_mut(p.node) {
                    *slot = !p.visible;
                    self.never_shown[p.node] = false;
                    self.dirty_hidden_nodes.push(p.node);
                }
            }
        }
    }

    /// Resolves a `SwitchLevel` target name (e.g. `"A1_subbasement"`) to `<game>/data_dx/Worlds/<level>/<level>.DBL`.
    pub fn resolve_level_dbl(current_file: &Path, level_name: &str) -> Option<PathBuf> {
        let root = music::game_root(current_file)?;
        let worlds_dir = root.join("data_dx/Worlds");
        let target_lower = level_name.trim().to_ascii_lowercase();
        let entries = std::fs::read_dir(&worlds_dir).ok()?;
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().to_ascii_lowercase() == target_lower {
                let dir = entry.path();
                if let Ok(files) = std::fs::read_dir(&dir) {
                    for f in files.flatten() {
                        let name = f.file_name().to_string_lossy().to_ascii_lowercase();
                        if name == format!("{target_lower}.dbl") {
                            return Some(f.path());
                        }
                    }
                }
            }
        }
        None
    }

    /// Transfers persistent game state across a level transition.
    pub fn transfer_persistent_state(&mut self, prev: &ScriptRuntime) {
        self.host.game_state = prev.host.game_state.clone();
        self.host.game_state.previous_world = Some(prev.host.world_name.clone());
        self.arrival_due = true;
    }

    /// ❓ Stand-in, not the game's behaviour: the hamster-ball ride in a1_robinsonhouse_ext isn't
    /// ported and there is no way to walk it, so its start takes Wilbur straight to the trigger
    /// that ends it (the one that sends `HamsterEnd`).
    fn skip_hamster_ride(&mut self) {
        let end = self
            .trigger_boxes
            .iter()
            .find(|t| trigger_sends(&self.host, t.handle, "HamsterEnd"));
        if let Some(t) = end {
            let mid = |i: usize| 0.5 * (t.min[i] + t.max[i]);
            let pos = [mid(0), mid(1), mid(2)];
            println!(
                "scripts: the hamster-ball ride isn't ported; skipped to {}",
                t.name
            );
            self.pending_respawn = Some(pos);
        }
    }

    /// ❓ Stand-in, not the game's behaviour: the ChargeBall minigame isn't ported and its level
    /// can't be left, so going there is skipped. The tutorial (court 0) counts as done, as
    /// `ChargeBall.sx` records it, and Wilbur comes back by the way out the game uses: hub 3,
    /// destination 1. Any other match only stays put and gives no win.
    fn skip_chargeball(&mut self) {
        const CHARGEBALL_HUB: i32 = 3;
        let gs = &mut self.host.game_state;
        let tutorial = gs.persistent_int("CBMinigameCourt") == 0;
        println!("scripts: ChargeBall isn't ported; skipped (tutorial: {tutorial})");
        if tutorial {
            gs.set_persistent("pd:cbtutorial_done", Value::Int(1));
        }
        gs.persistent_global.remove("CBMinigameCourt");
        gs.set_persistent("TeleporterHubID", Value::Int(CHARGEBALL_HUB));
        gs.set_persistent("TeleporterDestIndex", Value::Int(1));
        self.arrival_due = true;
    }

    /// Whether a teleport from another level hasn't yet put Wilbur in his place.
    pub fn arriving(&self) -> bool {
        self.arrival_due || self.pending_respawn.is_some()
    }

    /// Finishes a teleport from another level: `teleport.sx` stored its hub and destination
    /// before the switch, and the same hub here answers `LevelTeleportHub<n>` by moving Wilbur.
    /// 🔍 Who sends that message in the game wasn't found; the short wait lets the teleporters
    /// register first.
    fn arrive_by_teleporter(&mut self) {
        const REGISTERED_BY: f32 = 0.25;
        if !self.arrival_due || self.host.time < REGISTERED_BY {
            return;
        }
        self.arrival_due = false;
        let store = &mut self.host.game_state.persistent_global;
        let mut take = |k: &str| store.remove(k).map_or(0, |v| v.as_i32());
        let (hub, dest) = (take("TeleporterHubID"), take("TeleporterDestIndex"));
        if hub > 0 && dest > 0 {
            println!("scripts: arriving by teleporter hub {hub}, destination {dest}");
            self.host.pending_actions.push(HostAction::SendToAll {
                sender: self.host.avatar_handle,
                msg: format!("LevelTeleportHub{hub}"),
                data: Value::Int(dest),
            });
        }
    }

    pub fn is_trigger_enabled(&self, t: &TriggerVolume) -> bool {
        let hidden = self.host.actors.get(&t.handle).is_some_and(|a| a.hidden);
        !hidden && !t.initially_off
    }

    /// Who can make a message-driven warp fire: every object whose `.AP` command block sends
    /// `msg` with `sendMsg`, as (handle, top-level block name, e.g. `interactcmd`).
    fn message_senders(&self, msg: &str) -> Vec<(u32, String)> {
        let mut out = Vec::new();
        for (&h, a) in &self.host.actors {
            for (k, v) in &a.params {
                let Some(prefix) = k.strip_suffix("/message") else {
                    continue;
                };
                if !v.as_str().trim().eq_ignore_ascii_case(msg) {
                    continue;
                }
                let block = prefix.split('/').next().unwrap_or(prefix);
                let is_send = mtr_vm::commands::parse_command(&a.params, prefix)
                    .is_some_and(|c| c.kind.eq_ignore_ascii_case("sendmsg"));
                if is_send
                    && !out
                        .iter()
                        .any(|(oh, ob): &(u32, String)| *oh == h && ob == block)
                {
                    out.push((h, block.to_owned()));
                }
            }
        }
        out
    }

    fn actor_name(&self, h: u32) -> String {
        self.host
            .actors
            .get(&h)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| format!("#{h}"))
    }

    /// Tries to fire warp trigger `idx` the way the game would. Walk-in warps (no `ai/message`)
    /// get `ActorEntered`. Warps with `ai/message` are fired through whatever sends that message:
    /// an enabled interactable is used, an enabled trigger is entered. Returns a reason on failure.
    fn fire_warp_by_rules(&mut self, idx: usize) -> Result<String, String> {
        let t = self.trigger_boxes[idx].clone();
        if !self.is_trigger_enabled(&t) {
            return Err(format!("{} is hidden or initially off", t.name));
        }
        let msg = self
            .host
            .actors
            .get(&t.handle)
            .and_then(|a| a.params.get("ai/message"))
            .map(|v| v.as_str().trim().to_owned())
            .filter(|m| !m.is_empty());
        let Some(msg) = msg else {
            self.forced_inside = Some((t.handle, 3.0));
            return Ok(format!("entered walk-in warp {}", t.name));
        };
        let senders = self.message_senders(&msg);
        if senders.is_empty() {
            return Err(format!(
                "{} waits for message {msg:?}, which no .AP command sends (a script must)",
                t.name
            ));
        }
        let mut reasons = Vec::new();
        for (h, block) in senders {
            let name = self.actor_name(h);
            if block.eq_ignore_ascii_case("interactcmd") {
                let Some(i) = self.host.interactables.get(&h).cloned() else {
                    reasons.push(format!("{name}: interactcmd without interactable"));
                    continue;
                };
                if i.usable() && self.host.interact(h) {
                    return Ok(format!("used interactable {name} -> {msg:?} -> {}", t.name));
                }
                let how = i
                    .enable_message
                    .map(|m| format!("until message {m:?}"))
                    .unwrap_or_else(|| "(no enable message)".into());
                reasons.push(format!("interactable {name} is disabled {how}"));
            } else if let Some(ti) = self.trigger_boxes.iter().position(|b| b.handle == h) {
                let tb = self.trigger_boxes[ti].clone();
                if let Some((false, why)) = self.host.trigger_active_guess(h) {
                    reasons.push(format!("trigger {name} is {why}"));
                    continue;
                }
                if self.is_trigger_enabled(&tb) {
                    self.forced_inside = Some((tb.handle, 3.0));
                    return Ok(format!(
                        "entered trigger {name} (its {block} sends {msg:?})"
                    ));
                }
                reasons.push(format!("trigger {name} is hidden or initially off"));
            } else {
                reasons.push(format!(
                    "{name} sends it from {block} (not something L can do)"
                ));
            }
        }
        Err(format!("{} needs {msg:?}: {}", t.name, reasons.join("; ")))
    }

    /// Debug key `L`: fires the nearest warp trigger the game would currently allow (see
    /// `fire_warp_by_rules`). With `force` (Shift+L) it enters the nearest warp regardless.
    pub fn fire_nearest_warp(&mut self, pos: [f32; 3], force: bool) -> bool {
        let mut warps: Vec<(usize, f32)> = self
            .trigger_boxes
            .iter()
            .enumerate()
            .filter(|(_, t)| t.is_warp)
            .map(|(i, t)| {
                let c = [
                    0.5 * (t.min[0] + t.max[0]),
                    0.5 * (t.min[1] + t.max[1]),
                    0.5 * (t.min[2] + t.max[2]),
                ];
                let d2 =
                    (c[0] - pos[0]).powi(2) + (c[1] - pos[1]).powi(2) + (c[2] - pos[2]).powi(2);
                (i, d2)
            })
            .collect();
        warps.sort_by(|a, b| a.1.total_cmp(&b.1));
        if warps.is_empty() {
            println!("scripts: no warp triggers in this level");
            return false;
        }
        if force {
            let t = &self.trigger_boxes[warps[0].0];
            println!("scripts: debug FORCE warp {} ({})", t.name, t.script);
            let (h, avatar) = (t.handle, self.host.avatar_handle);
            self.world
                .send_to_actor(h, h, "ActorEntered".into(), Value::Handle(avatar));
            return true;
        }
        let mut why = Vec::new();
        for (idx, _) in warps {
            match self.fire_warp_by_rules(idx) {
                Ok(how) => {
                    println!("scripts: debug warp: {how}");
                    return true;
                }
                Err(e) => why.push(e),
            }
        }
        println!("scripts: no warp is available right now (Shift+L forces one):");
        for w in why {
            println!("  - {w}");
        }
        false
    }

    /// Sends `msg` to every script and component, as a script's `SendMessageToAll` would.
    pub fn send_debug_message(&mut self, msg: &str) {
        let me = self.host.avatar_handle;
        self.host.pending_actions.push(HostAction::SendToAll {
            sender: me,
            msg: msg.to_owned(),
            data: Value::Int(0),
        });
    }

    /// Dispatches a cutscene kind-9 script message (`0x2B` msg, `0x0D` target).
    pub fn send_cutscene_message(&mut self, msg: &str, target: &str) {
        let me = self.host.avatar_handle;
        if target.is_empty() {
            self.host.pending_actions.push(HostAction::SendToAll {
                sender: me,
                msg: msg.to_owned(),
                data: Value::Int(0),
            });
        } else if let Some(h) = self
            .host
            .actors
            .iter()
            .find(|(_, a)| a.name.eq_ignore_ascii_case(target))
            .map(|(&h, _)| h)
        {
            self.host.pending_actions.push(HostAction::SendToActor {
                target: h,
                sender: me,
                msg: msg.to_owned(),
                data: Value::Int(0),
            });
        } else {
            eprintln!("cutscene: message {msg:?} target {target:?} not found; broadcasting");
            self.host.pending_actions.push(HostAction::SendToAll {
                sender: me,
                msg: msg.to_owned(),
                data: Value::Int(0),
            });
        }
    }

    /// Tells every level actor `cs` drives that the cutscene started or ended. Wilbur.exe sends
    /// `ActorStartCutScene` (0x527f84) / `ActorEndCutScene` (0x52b64b) to each such actor;
    /// `grandpa.sx` and `encounterNPC.sx` advance their mission stage on the end message.
    pub fn send_cutscene_actor_message(&mut self, cs: &CutscenePlayer, msg: &str) {
        for track in &cs.actors {
            let target = if track.track_type == "MainCharacter" {
                Some(self.host.avatar_handle)
            } else {
                self.host
                    .actors
                    .iter()
                    .find(|(_, a)| !a.dead && a.name.eq_ignore_ascii_case(track.instance_name()))
                    .map(|(&h, _)| h)
            };
            let Some(target) = target.filter(|&h| h != 0) else {
                continue;
            };
            self.host.pending_actions.push(HostAction::SendToActor {
                target,
                sender: target,
                msg: msg.to_owned(),
                data: Value::Int(0),
            });
        }
    }

    /// Debug/interact key `I`: uses the nearest enabled interactable or active mission NPC within 4 m of `pos`.
    pub fn interact_nearest(&mut self, pos: [f32; 3]) -> bool {
        #[derive(Clone, Copy)]
        enum Kind {
            Interactable,
            MissionNpc,
        }
        let mut best: Option<(u32, f32, Kind)> = None;
        for (&h, i) in &self.host.interactables {
            if !i.usable() {
                continue;
            }
            let Some(a) = self.host.actors.get(&h) else {
                continue;
            };
            let d2 = (0..3)
                .map(|k| (a.position[k] - pos[k]).powi(2))
                .sum::<f32>();
            if d2 <= 16.0 && best.is_none_or(|(_, bd, _)| d2 < bd) {
                best = Some((h, d2, Kind::Interactable));
            }
        }
        for (&h, a) in &self.host.actors {
            if h == 0 || h == self.host.avatar_handle || a.dead || !a.active || a.hidden {
                continue;
            }
            let Some(mname) = self.host.actor_mission_name(h) else {
                continue;
            };
            let (gs, world) = (&self.host.game_state, &self.host.world_name);
            if !gs.npc_has_active_talk(world, &mname) && !gs.starts_cannon_challenge(world, &mname)
            {
                continue;
            }
            let d2 = (0..3)
                .map(|k| (a.position[k] - pos[k]).powi(2))
                .sum::<f32>();
            if d2 <= 16.0 && best.is_none_or(|(_, bd, _)| d2 < bd) {
                best = Some((h, d2, Kind::MissionNpc));
            }
        }
        let Some((h, d2, kind)) = best else {
            println!("scripts: no enabled interactable or mission NPC within 4 m");
            return false;
        };
        match kind {
            Kind::Interactable => {
                println!(
                    "scripts: interact {} ({:.1} m)",
                    self.actor_name(h),
                    d2.sqrt()
                );
                let ok = self.host.interact(h);
                let avatar = self.host.avatar_handle;
                let _ = self.world.call_actor_function(
                    h,
                    "OnInteraction",
                    &[Value::Handle(avatar)],
                    4096,
                    &mut self.host,
                );
                ok
            }
            Kind::MissionNpc => {
                println!(
                    "scripts: talk to {} ({:.1} m)",
                    self.actor_name(h),
                    d2.sqrt()
                );
                self.host.talk_to_npc(h)
            }
        }
    }

    /// Records a collected world/dropped pickup into `GameState` inventory and re-evaluates
    /// missions. A pickup with an `actor` is told Wilbur touched it instead, and its own
    /// script (`pickup.sx`) gives the item (`ActorsCollided`, Wilbur.exe 0x5ca7c3).
    pub fn on_pickup_collected(&mut self, got: &crate::pickups::Collected) {
        if let Some(target) = got.actor {
            self.host.pending_actions.push(HostAction::SendToActor {
                target,
                sender: self.host.avatar_handle,
                msg: "ActorsCollided".to_owned(),
                data: Value::Int(0),
            });
            return;
        }
        self.host.game_state.add_inventory(&got.kind, got.amount);
        self.host.sync_missions();
    }

    /// Prints persistent game state and nearby triggers (debug key `G`).
    pub fn dump_debug_state(&self, pos: [f32; 3]) {
        println!(
            "=== VM Debug ({}, HP {:.0}/{:.0}) ===",
            self.host.game_state.summary_line(),
            self.player_health,
            self.player_max_health
        );
        println!("{}", self.host.game_state.dump());
        println!("Nearby triggers (<= 15 m):");
        for t in &self.trigger_boxes {
            let cx = 0.5 * (t.min[0] + t.max[0]);
            let cy = 0.5 * (t.min[1] + t.max[1]);
            let cz = 0.5 * (t.min[2] + t.max[2]);
            let dist =
                ((cx - pos[0]).powi(2) + (cy - pos[1]).powi(2) + (cz - pos[2]).powi(2)).sqrt();
            if dist <= 15.0 {
                let en = self.is_trigger_enabled(t);
                println!(
                    "  {:28} {:20} {:5.1}m enabled={en} inside={}",
                    t.name, t.script, dist, t.inside
                );
            }
        }
    }

    pub fn summary(&self) -> String {
        let (real, stub, unknown) = self.host.coverage();
        format!(
            "scripts: {} running, {} msgs, {} native calls (real={real}, stub={stub}, unknown={unknown}), parm={}/{}, {} hidden, {} actions",
            self.world.instances.len(),
            self.world.messages_delivered,
            real + stub + unknown,
            self.host.parm_hits,
            self.host.parm_hits + self.host.parm_misses,
            self.hidden_actors.len(),
            self.actions_logged
        )
    }

    /// Collects active gadget-reactive actors (those handling `MunitionImpactActor` /
    /// `Disassemble` or marked `propTargetable`) as projectile/gadget hit targets.
    pub fn collect_hit_targets(&self, scene: &scene::Scene) -> Vec<crate::combat::HitTarget> {
        let mut reactive = std::collections::HashSet::new();
        for inst in &self.world.instances {
            if inst.handles_message("MunitionImpactActor") || inst.handles_message("Disassemble") {
                reactive.insert(inst.self_handle);
            }
        }
        let mut out = Vec::new();
        if let Some(av) = self.host.actors.get(&self.host.avatar_handle) {
            if !av.dead {
                out.push(crate::combat::HitTarget {
                    handle: self.host.avatar_handle,
                    pos: glam::Vec3::from(av.position),
                    radius: 0.55,
                    bounds: None,
                    priority: 0,
                });
            }
        }
        for (&handle, actor) in &self.host.actors {
            if handle == 0
                || handle == self.host.avatar_handle
                || actor.dead
                || !actor.active
                || actor.health <= 0.0
            {
                continue;
            }
            // `.AP` gives propTargetable as "True"/"TRUE"/"False"; scripts turn it off with
            // ParmSetInt(self, "propTargetable", 0) (camerabot2.sx on death), and
            // DisassemblerTarget.sx sets IsDisassembling while taken apart. Keys are lowercase.
            let targetable = actor.params.get("proptargetable").and_then(param_flag);
            let scannable = actor.params.get("propscannable").and_then(param_flag);
            let disassembled = actor
                .params
                .get("isdisassembling")
                .and_then(param_flag)
                .unwrap_or(false);
            if targetable == Some(false) || disassembled {
                continue;
            }
            if !reactive.contains(&handle) && targetable != Some(true) && scannable != Some(true) {
                continue;
            }
            let pos = glam::Vec3::from(actor.position);
            // Characters are placed with a placeholder model whose tiny box at their feet says
            // nothing about them; they get the default body instead. Some nodes sit at the
            // origin with their geometry modelled elsewhere (door_lobby1's is 18 m off), so
            // the box is kept wherever it is, relative to the node.
            let same = |n: &str| n.eq_ignore_ascii_case(&actor.name);
            let bounds = scene
                .node_bounds
                .iter()
                .find(|(n, _, _)| same(n))
                .filter(|_| !scene.placeholders.iter().any(|p| same(&p.node)))
                .and_then(|(_, lo, hi)| {
                    let (_, node, _) = scene.node_positions.iter().find(|(n, _, _)| same(n))?;
                    let rel = |v: &[f32; 3]| glam::Vec3::from(*v) - glam::Vec3::from(*node);
                    let (mut lo, mut hi) = (rel(lo), rel(hi));
                    if let Some(ov) = actor.obb_override {
                        let (l, h) = ov.apply(lo.to_array(), hi.to_array());
                        (lo, hi) = (l.into(), h.into());
                    }
                    Some((pos + lo, pos + hi))
                })
                .or_else(|| {
                    self.trigger_boxes
                        .iter()
                        .find(|tb| tb.handle == handle)
                        .map(|tb| (glam::Vec3::from(tb.min), glam::Vec3::from(tb.max)))
                });
            // `.AP` values are strings ("1"); `Value::as_i32` reads every string as 0, which
            // made all unscripted props priority 0 (garage_panel lost to door_lobby).
            let priority = actor
                .params
                .get("proptargetablepriority")
                .map(|v| match v {
                    mtr_vm::Value::Str(s) => s.trim().parse().unwrap_or(0),
                    other => other.as_i32(),
                })
                .unwrap_or(0);
            out.push(crate::combat::HitTarget {
                handle,
                pos,
                radius: 0.75,
                bounds,
                priority,
            });
        }
        out
    }

    /// Dispatches combat hits to the VM (`MunitionImpactActor` / gadget messages) and queues VFX/SFX.
    pub fn apply_combat_hits(&mut self, hits: &[crate::combat::CombatHit]) {
        let avatar = self.host.avatar_handle;
        for hit in hits {
            match hit {
                crate::combat::CombatHit::Actor {
                    target,
                    four_cc,
                    point,
                    from_dir,
                    damage,
                    hit_reaction,
                    particle,
                    sound,
                } => {
                    let name = self
                        .host
                        .actors
                        .get(target)
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| "?".to_owned());
                    println!(
                        "combat: MunitionImpactActor({four_cc}) -> {name} (#{target}) dmg={damage}"
                    );
                    let id = self
                        .host
                        .record_munition_impact(mtr_vm::world_host::MunitionImpact {
                            four_cc: (*four_cc).to_string(),
                            point: point.to_array(),
                            from_dir: from_dir.to_array(),
                            damage: *damage,
                            hit_reaction: *hit_reaction,
                            sender: avatar,
                        });
                    self.world.send_to_actor(
                        *target,
                        avatar,
                        "MunitionImpactActor".into(),
                        Value::Int(id),
                    );
                    if *four_cc == "scan" {
                        // The end of a scanner sweep: Wilbur.exe 0x486c8f.
                        self.world.send_to_actor(
                            *target,
                            avatar,
                            "SweepScanned".into(),
                            Value::Int(0),
                        );
                        if let Some(a) = self.host.actors.get(target) {
                            let is_scannable = a
                                .params
                                .get("propscannable")
                                .and_then(param_flag)
                                .unwrap_or(false);
                            let scan_name = a
                                .params
                                .get("propscannablename")
                                .map(Value::as_str)
                                .unwrap_or_default();
                            let scan_toggler = a
                                .params
                                .get("addcomponent_scantoggler")
                                .and_then(param_flag)
                                .unwrap_or(false);
                            if is_scannable && !scan_name.is_empty() {
                                let item = format!("s:{scan_name}");
                                println!("scan: scanned {name} (#{target}) -> {item}");
                                self.host.game_state.add_inventory(&item, 1);
                                if scan_toggler {
                                    self.world.send_to_actor(
                                        *target,
                                        avatar,
                                        "scanned".into(),
                                        Value::Handle(avatar),
                                    );
                                }
                                self.host.sync_missions();
                            }
                        }
                    }
                    self.host.perception_impact(*target, avatar);
                    if *damage > 0.0 {
                        let mut died = false;
                        let mut hp_now = None;
                        if let Some(a) = self.host.actors.get_mut(target) {
                            if a.invulnerable_timer <= 0.0 && !a.dead {
                                let was_alive = a.health > 0.0;
                                a.health = (a.health - *damage).max(0.0);
                                if *target == avatar && *four_cc == "ai" {
                                    a.invulnerable_timer = PLAYER_HIT_COOLDOWN;
                                }
                                hp_now = Some((a.health, a.max_health));
                                if was_alive && a.health <= 0.0 {
                                    died = true;
                                }
                            }
                        }
                        if *target == avatar {
                            if let Some((hp, max_hp)) = hp_now {
                                self.player_health = hp;
                                self.player_max_health = max_hp;
                                println!("scripts: Wilbur HP {hp:.0}/{max_hp:.0}");
                            }
                            if died {
                                self.kill_avatar();
                            }
                        } else if died {
                            // To everyone, from the dead actor (Wilbur.exe 0x5b2814).
                            self.world
                                .send_to_all(*target, "ManDown".into(), Value::Int(0));
                        }
                    }
                    if !particle.is_empty() {
                        self.pending_particles.push(PendingParticle::SpawnEffect {
                            name: (*particle).to_string(),
                            pos: point.to_array(),
                        });
                    }
                    if !sound.is_empty() {
                        self.pending_sfx.push(PendingSfx::Play {
                            name: (*sound).to_string(),
                            pos: Some(point.to_array()),
                        });
                    }
                }
                crate::combat::CombatHit::Timeout {
                    point,
                    particle,
                    sound,
                } => {
                    if !particle.is_empty() {
                        self.pending_particles.push(PendingParticle::SpawnEffect {
                            name: (*particle).to_string(),
                            pos: point.to_array(),
                        });
                    }
                    if !sound.is_empty() {
                        self.pending_sfx.push(PendingSfx::Play {
                            name: (*sound).to_string(),
                            pos: Some(point.to_array()),
                        });
                    }
                }
                crate::combat::CombatHit::Message {
                    target,
                    msg,
                    point,
                    particle,
                    sound,
                } => {
                    let name = self
                        .host
                        .actors
                        .get(target)
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| "?".to_owned());
                    let handles_disa = self
                        .world
                        .instances
                        .iter()
                        .any(|i| i.self_handle == *target && i.handles_message(msg));
                    if handles_disa {
                        println!("combat: {msg} -> {name} (#{target})");
                        self.world.send_to_actor(
                            *target,
                            avatar,
                            (*msg).to_string(),
                            Value::Handle(avatar),
                        );
                    } else {
                        println!("combat: MunitionImpactActor(disa) -> {name} (#{target}) dmg=10");
                        let id =
                            self.host
                                .record_munition_impact(mtr_vm::world_host::MunitionImpact {
                                    four_cc: "disa".into(),
                                    point: point.to_array(),
                                    from_dir: [0.0, 0.0, 1.0],
                                    damage: 10.0,
                                    hit_reaction: 0,
                                    sender: avatar,
                                });
                        self.world.send_to_actor(
                            *target,
                            avatar,
                            "MunitionImpactActor".into(),
                            Value::Int(id),
                        );
                        self.host.perception_impact(*target, avatar);
                    }
                    if !particle.is_empty() {
                        self.pending_particles.push(PendingParticle::SpawnEffect {
                            name: (*particle).to_string(),
                            pos: point.to_array(),
                        });
                    }
                    if !sound.is_empty() {
                        self.pending_sfx.push(PendingSfx::Play {
                            name: (*sound).to_string(),
                            pos: Some(point.to_array()),
                        });
                    }
                }
            }
        }
    }

    /// Drains queued enemy `Aiw*` attacks into `CombatSystem` using `weapons.lib` tuning.
    pub fn drain_ai_attacks(&mut self, combat: &mut crate::combat::CombatSystem) {
        let av = self.host.avatar_handle;
        for atk in self.pending_ai_attacks.drain(..) {
            match atk {
                PendingAiAttack::Projectile {
                    owner,
                    origin,
                    dir,
                    weapon,
                } => {
                    let spec = self
                        .host
                        .weapon_lib
                        .as_ref()
                        .and_then(|vl| vl.lookup_weapon(&weapon));
                    // Fallbacks (guesses) for weapons without a weapons.lib record.
                    let speed = spec.as_ref().map(|s| s.speed).unwrap_or(15.0);
                    let fuse = spec.as_ref().map(|s| s.fuse).unwrap_or(2.0);
                    let dmg = spec.as_ref().map(|s| s.damage).unwrap_or(25.0);
                    let react = spec.as_ref().map(|s| s.hit_reaction).unwrap_or(0);
                    let part = spec
                        .as_ref()
                        .map(|s| s.particle.clone())
                        .unwrap_or_default();
                    let snd = spec.as_ref().map(|s| s.sound.clone()).unwrap_or_default();
                    let model = spec.as_ref().map(|s| s.model.clone()).unwrap_or_default();
                    if !model.is_empty() && self.shot_models.insert(model.clone()) {
                        self.pending_shot_models.push(model.clone());
                    }
                    combat.fire_enemy_projectile(
                        owner,
                        Some(av),
                        glam::Vec3::from(origin),
                        glam::Vec3::from(dir),
                        speed,
                        fuse,
                        dmg,
                        react,
                        part,
                        snd,
                        model,
                    );
                }
                PendingAiAttack::Aoe {
                    owner,
                    pos,
                    radius,
                    damage,
                    hit_reaction,
                    particle,
                    sound,
                } => {
                    combat.fire_enemy_aoe(
                        owner,
                        Some(av),
                        glam::Vec3::from(pos),
                        radius,
                        damage,
                        hit_reaction,
                        particle,
                        sound,
                    );
                }
            }
        }
    }

    /// Syncs owned gadgets, selected weapon FourCC, and target lock state between GameState/WorldHost and Player.
    pub fn sync_player_gadgets(&mut self, p: &mut crate::player::Player) {
        let gs = &self.host.game_state;
        let has_cg =
            gs.has_gadget("chargeGlove1") || gs.has_gadget("chargeglove") || gs.cball_upgraded;
        let has_hg =
            gs.has_gadget("havoc2") || gs.has_gadget("havoc1") || gs.has_gadget("havocglove");
        let has_disa = gs.has_gadget("disassembler1") || gs.has_gadget("disassembler");
        let has_scan = gs.has_gadget("scannerSweep") || gs.has_gadget("scanner");
        p.sync_owned_gadgets(has_cg, has_hg, has_disa, has_scan);
        self.host.game_state.selected_gadget = p.active_gadget().map(|g| g.type_cc().to_string());
        self.host.target_locked = p.target_locked;
        let invuln = self
            .host
            .actors
            .get(&self.host.avatar_handle)
            .map_or(0.0, |a| a.invulnerable_timer);
        p.sync_health(self.player_health, self.player_max_health, invuln, false);
    }
}

/// If `a` and `b` (feet positions) are closer than `min` horizontally and within
/// `BODY_BLOCK_HEIGHT` vertically, the XZ shift that moves `a` out to `min` from `b`.
fn horizontal_overlap(a: [f32; 3], b: [f32; 3], min: f32) -> Option<[f32; 2]> {
    if (a[1] - b[1]).abs() >= BODY_BLOCK_HEIGHT {
        return None;
    }
    let dx = a[0] - b[0];
    let dz = a[2] - b[2];
    let dist = (dx * dx + dz * dz).sqrt();
    if dist >= min {
        return None;
    }
    // Exactly on top of each other: pick a fixed direction.
    let (nx, nz) = if dist > 1e-4 {
        (dx / dist, dz / dist)
    } else {
        (1.0, 0.0)
    };
    Some([nx * (min - dist), nz * (min - dist)])
}

/// Whether walking into trigger `h` sends `msg` (`.AP` `entrycmd_2/message`).
fn trigger_sends(host: &WorldHost, h: u32, msg: &str) -> bool {
    host.actors
        .get(&h)
        .and_then(|a| a.params.get("entrycmd_2/message"))
        .is_some_and(|m| m.as_str().trim().eq_ignore_ascii_case(msg))
}

/// Reads an actor param as a flag: ints/floats by value, strings as true/false/1/0.
fn param_flag(v: &Value) -> Option<bool> {
    match v {
        Value::Int(i) => Some(*i != 0),
        Value::Float(f) => Some(*f != 0.0),
        Value::Str(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_overlap_pushes_out_to_min_distance() {
        // 0.5 m apart on X, need 0.75: push `a` a further 0.25 m along +X.
        let d = horizontal_overlap([0.5, 0.0, 0.0], [0.0, 0.0, 0.0], 0.75).unwrap();
        assert!((d[0] - 0.25).abs() < 1e-5 && d[1].abs() < 1e-5);
        // Already far enough apart, or on different floors: no push.
        assert!(horizontal_overlap([1.0, 0.0, 0.0], [0.0, 0.0, 0.0], 0.75).is_none());
        assert!(horizontal_overlap([0.1, 3.0, 0.0], [0.0, 0.0, 0.0], 0.75).is_none());
        // Exactly on top of each other: still separated.
        let d = horizontal_overlap([0.0; 3], [0.0; 3], 0.75).unwrap();
        assert!((d[0] * d[0] + d[1] * d[1]).sqrt() > 0.74);
    }

    #[test]
    fn trigger_volume_aabb_contains_point() {
        let t = TriggerVolume {
            handle: 1,
            name: "WalkTrigger".into(),
            script: "walkintrigger.sx".into(),
            min: [-2.0, 0.0, -2.0],
            max: [2.0, 4.0, 2.0],
            inside: false,
            is_warp: false,
            initially_off: false,
            moved: [0.0; 3],
        };
        assert!(t.touches([0.0, 1.0, 0.0], 0.0));
        assert!(t.touches([-2.0, 0.0, 2.0], 0.0));
        assert!(!t.touches([2.5, 1.0, 0.0], 0.0));
        assert!(!t.touches([0.0, -0.5, 0.0], 0.0));
        assert!(t.touches([2.25, 1.0, 0.0], 0.3));
        assert!(!t.touches([2.25, 1.0, 2.25], 0.3));
        assert!(!t.touches([0.0, -0.5, 0.0], 0.3));
        // It goes where its actor goes (the death box under a1_egypt's rising sand).
        let up = TriggerVolume {
            moved: [0.0, 5.0, 0.0],
            ..t
        };
        assert!(!up.touches([0.0, 1.0, 0.0], 0.0));
        assert!(up.touches([0.0, 8.0, 0.0], 0.0));
    }
}

/// What a `pathfollowercam.sx` camera's Init set up with the `SetPathCam*` natives.
#[derive(Debug, Clone, Default)]
struct PathCamSetup {
    target_actor: Option<u32>,
    target_point: Option<[f32; 3]>,
    time_active: Option<f32>,
}
