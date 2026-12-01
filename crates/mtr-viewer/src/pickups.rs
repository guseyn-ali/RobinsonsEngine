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
    phase: f32,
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
        phase,
    })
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
                phase: i as f32 * 0.7,
            });
        }
    }
    (out, notes)
}

impl Pickup {
    /// Vertices at `seconds`: spinning, bobbing, at the node. Taken pickups collapse to a
    /// point so their buffers can stay in place.
    pub fn posed(&self, seconds: f32) -> Vec<Vec<GpuVertex>> {
        let t = seconds + self.phase;
        let (s, c) = (t * SPIN).sin_cos();
        let lift = BOB * (1.0 + (t * BOB_RATE * std::f32::consts::TAU).sin());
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

/// Marks pickups the player touches as taken; returns (kind, node) of each one just
/// collected.
pub fn collect(pickups: &mut [Pickup], feet: Vec3) -> Vec<(String, String)> {
    let mut got = Vec::new();
    for p in pickups.iter_mut().filter(|p| !p.taken) {
        if p.touches(feet) {
            p.taken = true;
            got.push((p.kind.clone(), p.node.clone()));
        }
    }
    got
}

#[cfg(test)]
mod tests {
    use super::*;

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
