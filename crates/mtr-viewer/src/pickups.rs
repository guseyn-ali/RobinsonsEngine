//! Pickups: level nodes whose placeholder names an `objects/pickup_*` file. Each is drawn
//! with that file's model, spinning and bobbing in place, and is collected when the player
//! touches it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use glam::Vec3;

use crate::scene::{GpuVertex, Placeholder, Scene, PROP_KIND};

/// Spin speed (radians per second) and bob height (metres) and rate (cycles per second).
const SPIN: f32 = 2.0;
const BOB: f32 = 0.08;
const BOB_RATE: f32 = 0.6;
/// The player collects a pickup within this distance of the middle of his body, which is
/// this high above his feet. Pickups floating up to about 2 m are reached standing.
const REACH: f32 = 1.2;
const BODY_CENTRE: f32 = 0.9;

#[derive(Clone)]
pub struct Pickup {
    pub node: String,
    /// What it is: the file name after `pickup_`, lower case (`battery`).
    pub kind: String,
    pub pos: [f32; 3],
    pub scene: Rc<Scene>,
    pub taken: bool,
    /// The script actor behind a spawner-made pickup.
    pub actor: Option<u32>,
    /// How many it adds to the inventory.
    pub amount: i32,
    magnet: Magnet,
    phase: f32,
    /// Not a pickup but a model for an enemy shot in flight, `taken` while unused.
    shot: bool,
}

/// How many shots with the same model can be seen at once.
const SHOTS_SHOWN: usize = 40;

/// Wilbur.exe's `Magnet` component on Wilbur (0x5ef340, 0x5ef4d0; range set at 0x48e3ff): a
/// `magnetize` pickup within range closes the distance in a set time, wherever he goes. It
/// turns magnetic half a second after it appears (`pickup.sx` `IDLE`). 🔍 Walls are ignored.
const MAGNET_RANGE: f32 = 15.0;
const MAGNET_DELAY: f32 = 0.5;
/// Plus up to a quarter at random; the port spreads them by [`Pickup::phase`].
const MAGNET_TIME: f32 = 3.0;

#[derive(Clone, Copy)]
enum Magnet {
    Off,
    /// Seconds until it can be pulled.
    Waiting(f32),
    /// Seconds until it reaches him.
    Pulled(f32),
}

/// A pickup Wilbur just touched.
pub struct Collected {
    pub kind: String,
    pub node: String,
    pub actor: Option<u32>,
    pub amount: i32,
}

impl std::fmt::Display for Collected {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}x {} ({})", self.amount, self.kind, self.node)
    }
}

/// `objects/pickup_battery.dbl` -> `battery`.
pub fn pickup_kind(model: &str) -> Option<String> {
    let name = model.replace('\\', "/").to_ascii_lowercase();
    let file = name.rsplit('/').next()?;
    let stem = file.strip_suffix(".dbl").unwrap_or(file);
    let kind = stem.strip_prefix("pickup_")?;
    (!kind.is_empty()).then(|| kind.to_string())
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
        })
}

fn load_pickup_model(root: &Path, model: &str) -> Option<Rc<Scene>> {
    let rel = model.replace('\\', "/");
    let (dir, file) = rel.rsplit_once('/').unwrap_or(("", &rel));
    let file = if file.to_ascii_lowercase().ends_with(".dbl") {
        file.to_string()
    } else {
        format!("{file}.dbl")
    };
    let path = find_file(&root.join("data_dx").join(dir), &file);
    path.and_then(|p| std::fs::read(p).ok())
        .and_then(|b| Scene::load(&b, None, None).ok())
        .map(Rc::new)
}

/// Spawns one dynamic pickup (e.g. from `.AP` `spawnPickups`).
pub fn spawn_pickup(
    root: &Path,
    node: &str,
    model: &str,
    pickup_type: &str,
    pos: [f32; 3],
    phase: f32,
) -> Option<Pickup> {
    let scene = load_pickup_model(root, model)?;
    let kind = pickup_kind(model).unwrap_or_else(|| pickup_type.to_ascii_lowercase());
    Some(Pickup {
        node: node.to_owned(),
        kind,
        pos,
        scene,
        taken: false,
        actor: None,
        amount: 1,
        magnet: Magnet::Off,
        phase,
        shot: false,
    })
}

/// Adds hidden copies of `weapons/<model>.dbl` for [`show_shots`]; false if there is no such file.
pub fn add_shot_models(root: &Path, model: &str, pickups: &mut Vec<Pickup>) -> bool {
    let Some(scene) = load_pickup_model(root, &format!("weapons/{model}")) else {
        return false;
    };
    pickups.extend((0..SHOTS_SHOWN).map(|i| Pickup {
        node: String::new(),
        kind: model.to_owned(),
        pos: [0.0; 3],
        scene: scene.clone(),
        taken: true,
        actor: None,
        amount: 0,
        magnet: Magnet::Off,
        phase: i as f32 * 0.7,
        shot: true,
    }));
    true
}

/// Puts the shot models where the shots are now.
pub fn show_shots<'a>(pickups: &mut [Pickup], shots: impl Iterator<Item = (&'a str, Vec3)>) {
    for p in pickups.iter_mut().filter(|p| p.shot) {
        p.taken = true;
    }
    for (model, pos) in shots.filter(|(m, _)| !m.is_empty()) {
        if let Some(p) = pickups
            .iter_mut()
            .find(|p| p.shot && p.taken && p.kind == model)
        {
            p.taken = false;
            p.pos = pos.to_array();
        }
    }
}

/// Loads every pickup a level places. Returns the pickups and notes about files that could
/// not be loaded.
pub fn load_pickups(root: &Path, placeholders: &[Placeholder]) -> (Vec<Pickup>, Vec<String>) {
    let mut notes = Vec::new();
    let mut models: BTreeMap<String, Option<Rc<Scene>>> = BTreeMap::new();
    let mut out = Vec::new();
    for (i, ph) in placeholders.iter().enumerate() {
        let (node, model, pos) = (&ph.node, &ph.model, &ph.pos);
        // Triggers, effect markers (kind 0x31) and characters (0x37) borrow the same
        // stand-in box; real pickups are object nodes (0x27, and 0x3f in a2_oldtown2).
        if ph.kind != PROP_KIND && ph.kind != 0x3f {
            continue;
        }
        let Some(kind) = pickup_kind(model) else {
            continue;
        };
        let scene = models
            .entry(model.to_ascii_lowercase())
            .or_insert_with(|| {
                let s = load_pickup_model(root, model);
                if s.is_none() {
                    notes.push(format!("{model}: pickup model not found or unreadable"));
                }
                s
            })
            .clone();
        if let Some(scene) = scene {
            out.push(Pickup {
                node: node.clone(),
                kind,
                pos: *pos,
                scene,
                taken: false,
                actor: None,
                amount: 1,
                magnet: Magnet::Off,
                phase: i as f32 * 0.7,
                shot: false,
            });
        }
    }
    (out, notes)
}

impl Pickup {
    /// Whether this is only the model of an enemy shot ([`add_shot_models`]).
    pub fn is_shot(&self) -> bool {
        self.shot
    }

    /// Makes it fly to Wilbur ([`MAGNET_RANGE`]).
    pub fn magnetize(&mut self) {
        self.magnet = Magnet::Waiting(MAGNET_DELAY);
    }

    /// Vertices at `seconds`: spinning, bobbing, at the node. Taken pickups collapse to a
    /// point so their buffers can stay in place.
    pub fn posed(&self, seconds: f32) -> Vec<Vec<GpuVertex>> {
        let t = seconds + self.phase;
        let (s, c) = (t * SPIN).sin_cos();
        let bob = if self.shot { 0.0 } else { BOB };
        let lift = bob * (1.0 + (t * BOB_RATE * std::f32::consts::TAU).sin());
        let turn = |v: [f32; 3]| [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c];
        self.scene
            .batches
            .iter()
            .map(|b| {
                b.vertices
                    .iter()
                    .map(|v| {
                        if self.taken {
                            return GpuVertex {
                                position: self.pos,
                                ..*v
                            };
                        }
                        let p = turn(v.position);
                        GpuVertex {
                            position: [
                                p[0] + self.pos[0],
                                p[1] + self.pos[1] + lift,
                                p[2] + self.pos[2],
                            ],
                            normal: turn(v.normal),
                            ..*v
                        }
                    })
                    .collect()
            })
            .collect()
    }

    /// Whether a player standing with feet at `feet` touches this pickup.
    pub fn touches(&self, feet: Vec3) -> bool {
        Vec3::from(self.pos).distance(feet + Vec3::Y * BODY_CENTRE) < REACH
    }
}

/// Moves magnetic pickups towards Wilbur.
pub fn attract(pickups: &mut [Pickup], feet: Vec3, dt: f32) {
    let target = feet + Vec3::Y * BODY_CENTRE;
    for p in pickups.iter_mut().filter(|p| !p.taken) {
        let (magnet, pos) = p
            .magnet
            .pull(Vec3::from(p.pos), target, p.phase.fract(), dt);
        p.magnet = magnet;
        p.pos = pos.to_array();
    }
}

impl Magnet {
    /// One step of `dt`; `spread` (0..1) sets how much of the extra quarter it takes.
    fn pull(self, pos: Vec3, target: Vec3, spread: f32, dt: f32) -> (Self, Vec3) {
        match self {
            Magnet::Off => (self, pos),
            Magnet::Waiting(t) if t > dt => (Magnet::Waiting(t - dt), pos),
            Magnet::Waiting(_) if pos.distance(target) <= MAGNET_RANGE => {
                (Magnet::Pulled(MAGNET_TIME * (1.0 + 0.25 * spread)), pos)
            }
            Magnet::Waiting(_) => (Magnet::Waiting(0.0), pos),
            Magnet::Pulled(t) if t <= dt => (Magnet::Pulled(0.0), target),
            Magnet::Pulled(t) => (Magnet::Pulled(t - dt), pos.lerp(target, dt / t)),
        }
    }
}

/// Marks pickups the player touches as taken; returns the ones just collected.
pub fn collect(pickups: &mut [Pickup], feet: Vec3) -> Vec<Collected> {
    let mut got = Vec::new();
    for p in pickups.iter_mut().filter(|p| !p.taken && !p.shot) {
        if p.touches(feet) {
            p.taken = true;
            got.push(Collected {
                kind: p.kind.clone(),
                node: p.node.clone(),
                actor: p.actor,
                amount: p.amount,
            });
        }
    }
    got
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnetic_pickups_fly_to_wilbur_from_fifteen_metres() {
        let run = |start: Vec3, steps: usize| {
            (0..steps).fold((Magnet::Waiting(MAGNET_DELAY), start), |(m, p), _| {
                m.pull(p, Vec3::ZERO, 0.0, 0.1)
            })
        };
        let near = Vec3::new(0.0, 6.0, 10.0);
        assert_eq!(run(near, 4).1, near);
        let half_way = run(near, 21).1.length();
        assert!((half_way - 0.5 * near.length()).abs() < 1.0, "{half_way}");
        assert!(run(near, 37).1.length() < 0.01);
        let far = Vec3::new(0.0, 0.0, 16.0);
        assert_eq!(run(far, 60).1, far);
    }

    #[test]
    fn shot_models_follow_the_shots_and_are_not_collected() {
        let mut list: Vec<Pickup> = (0..2)
            .map(|_| Pickup {
                node: String::new(),
                kind: "meatball".into(),
                pos: [0.0; 3],
                scene: Rc::new(Scene {
                    lights: Vec::new(),
                    starts_hidden: Vec::new(),
                    visibility: None,
                    node_models: Vec::new(),
                    hidden_bones: Vec::new(),
                    batches: Vec::new(),
                    images: Vec::new(),
                    skeleton: None,
                    anims: None,
                    bounds: ([0.0; 3], [0.0; 3]),
                    node_positions: Vec::new(),
                    node_bounds: Vec::new(),
                    collision_objects: Vec::new(),
                    actions: Vec::new(),
                    collision: Vec::new(),
                    collision_tags: Vec::new(),
                    prop_triangles: Vec::new(),
                    prop_node_tris: Vec::new(),
                    solid_actors: Vec::new(),
                    other_node_tris: Vec::new(),
                    placeholders: Vec::new(),
                }),
                taken: true,
                actor: None,
                amount: 0,
                magnet: Magnet::Off,
                phase: 0.0,
                shot: true,
            })
            .collect();
        let at = Vec3::new(0.0, BODY_CENTRE, 0.0);
        show_shots(&mut list, [("meatball", at), ("other", at)].into_iter());
        assert_eq!(list.iter().filter(|p| !p.taken).count(), 1);
        assert!(collect(&mut list, Vec3::ZERO).is_empty());
        show_shots(&mut list, std::iter::empty());
        assert!(list.iter().all(|p| p.taken));
    }

    #[test]
    fn kinds_come_from_the_file_name() {
        assert_eq!(
            pickup_kind("objects/pickup_battery.dbl").as_deref(),
            Some("battery")
        );
        assert_eq!(
            pickup_kind("objects/Pickup_ConceptArt").as_deref(),
            Some("conceptart")
        );
        assert_eq!(
            pickup_kind("objects\\pickup_disassembler.dbl").as_deref(),
            Some("disassembler")
        );
        assert_eq!(pickup_kind("objects/HavocGloveSeal.dbl"), None);
        assert_eq!(pickup_kind("characters/GrandpaBud_low.dbl"), None);
    }
}
