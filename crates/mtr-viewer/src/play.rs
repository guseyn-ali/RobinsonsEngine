//! Play mode: Wilbur in a level, driven by the character controller, animated with his own
//! clips and drawn on top of the level.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use glam::Vec3;
use mtr_formats::worlddb::WorldDatabase;

use crate::collide::CollisionWorld;
use crate::player::{Intent, Motion, Player};
use crate::scene::{GpuVertex, Scene};

/// Key time units per second (10 per frame at 30 frames per second).
const TICKS_PER_SECOND: f32 = 300.0;
/// The camera looks at this point above the feet: `focalYAdjust` in `tethercam.var`.
const FOCUS_HEIGHT: f32 = 1.6;

pub struct Play {
    pub player: Player,
    pub world: CollisionWorld,
    actor: Scene,
    /// Clip index per [`Motion`] variant (`Motion::index()`).
    clips: [Option<usize>; Motion::ALL.len()],
    motion: Motion,
    clip_time: f32,
    pub model_name: String,
    /// The node the player started at, or a note that none was found.
    pub spawn_name: String,
    /// Pushed props to redraw: `(node, base, current)` positions, drained by the viewer.
    pub moved_nodes: Vec<(usize, [f32; 3], [f32; 3])>,
}

fn motion_slot(m: Motion) -> usize {
    m.index()
}

/// Finds `dir/name` ignoring case (the game's file names use mixed case).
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

/// Reads `characterparams = class=wilbur; model_name=avatars/wilbur_low;` into
/// (class, model_name).
fn character_params(text: &str) -> (Option<String>, Option<String>) {
    let mut class = None;
    let mut model = None;
    for part in text.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            match k.trim().to_ascii_lowercase().as_str() {
                "class" => class = Some(v.trim().to_string()),
                "model_name" => model = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    (class, model)
}

/// The Disassembler's own model, hung on Wilbur's hand (our name for the bone).
const DISASSEMBLER: &str = "held disassembler";

/// Gear built into Wilbur's model. Wilbur.exe hides it when he appears (0x4220d0; also a
/// `disassembler` and a `shield` bone, which neither Wilbur model has).
pub const GEAR_BONES: [&str; 7] = [
    "chargeglove",
    "glovewrist",
    "havocgloveleft",
    "havocgloveright",
    "backpack!1",
    "straps",
    DISASSEMBLER,
];

/// The [`GEAR_BONES`] Wilbur wears now: the backpack once he owns the scanner (0x42216d), and
/// the selected gadget's (weapons.lib `model0_actorBone0/1`).
pub fn gear_shown(player: &Player) -> Vec<&'static str> {
    use crate::player::GadgetKind;
    let mut shown = Vec::new();
    if player.owned_gadgets.contains(&GadgetKind::Scanner) {
        shown.extend(["backpack!1", "straps"]);
    }
    shown.extend_from_slice(match player.active_gadget() {
        Some(GadgetKind::ChargeGlove) => &["chargeglove", "glovewrist"],
        Some(GadgetKind::HavocGlove) => &["havocgloveright", "havocgloveleft"],
        Some(GadgetKind::Disassembler) => &[DISASSEMBLER],
        Some(GadgetKind::Scanner) | None => &[],
    });
    shown
}

impl Play {
    /// Sets up play mode for a level file, or returns `None` when the file is not a level
    /// (no collision or no spawn point). Missing player files are an error.
    pub fn load(level_file: &Path, level: &Scene) -> Result<Option<Play>> {
        if level.collision_objects.is_empty() {
            return Ok(None);
        }
        let (zones, mut pushables) = load_ap_traversal_markers(level_file, level);
        // A pushable prop's triangles leave the static grid and become moving triangles.
        let moving: Vec<&[[[f32; 3]; 3]]> = pushables
            .iter()
            .filter_map(|b| {
                level
                    .prop_node_tris
                    .iter()
                    .find(|(ni, _)| *ni == b.node)
                    .map(|(_, t)| t.as_slice())
            })
            .collect();
        let static_props: Vec<[[f32; 3]; 3]> = level
            .prop_triangles
            .iter()
            .filter(|t| !moving.iter().any(|m| m.contains(t)))
            .copied()
            .collect();
        let mut world = CollisionWorld::with_props(&level.collision_objects, &static_props);
        world.sidle_zones = zones;
        world.ladders = load_ladder_paths(level_file);
        for l in &world.ladders {
            eprintln!(
                "play: ladder {} from y {:.2} to {:.2}",
                l.name, l.bottom.y, l.top.y
            );
        }
        for b in &mut pushables {
            let Some((_, raw)) = level.prop_node_tris.iter().find(|(ni, _)| *ni == b.node) else {
                continue;
            };
            b.tris = world.add_dynamic(raw.iter().filter_map(|t| {
                let [a, b2, c] = t.map(Vec3::from);
                let n = (b2 - a).cross(c - a);
                (n.length_squared() > 1e-12).then(|| {
                    let n = n.normalize();
                    crate::collide::Tri {
                        a,
                        b: b2,
                        c,
                        n: if n.y < 0.0 { -n } else { n },
                        surface_type: 0,
                    }
                })
            }));
        }
        // Most pushables (the a1_subbasement vases, the a1_subbasement2 soda packs) have no
        // collision at all, in the level or on their node: give them their node's bounding box
        // (guessed shape) so they block Wilbur and can be pushed.
        for b in &mut pushables {
            if b.tris.is_empty() {
                b.tris = world.add_dynamic(box_tris(b.center, b.half_extents));
            }
        }
        world.pushables = pushables;
        // A named spawn node, else a spot on the floor near the middle of the level.
        let (spawn_pos, spawn_facing, spawn_name) =
            match crate::scene::find_spawn(&level.node_positions) {
                Some(n) => (Vec3::from(n.1), n.2, n.0.clone()),
                None => match world.central_floor() {
                    Some(p) => (p, 0.0, "middle of the level's floor".to_string()),
                    None => return Ok(None),
                },
            };
        let file = std::fs::canonicalize(level_file).unwrap_or_else(|_| level_file.to_path_buf());
        let root =
            crate::music::game_root(&file).context("can't find the game folder above the level")?;
        let level_name = crate::music::level_name(&file).context("not a level under Worlds/")?;
        let db_text = std::fs::read_to_string(root.join("data").join("WorldDatabase.txt"))
            .context("reading WorldDatabase.txt")?;
        let db = WorldDatabase::parse(&db_text);
        let (class, model) = character_params(db.get(&level_name, "characterparams").unwrap_or(""));
        let model = model.unwrap_or_else(|| "avatars/wilbur_low".into());
        let class = class.unwrap_or_else(|| "wilbur".into());

        let (model_dir, model_stem) = model.rsplit_once('/').unwrap_or(("", &model));
        let dbl_path = find_file(
            &root.join("data_dx").join(model_dir),
            &format!("{model_stem}.dbl"),
        )
        .with_context(|| format!("player model {model} not found"))?;
        let mdb_path = find_file(&root.join("data").join("avatars"), &format!("{class}.mdb"))
            .with_context(|| format!("player animations {class}.mdb not found"))?;
        let dbl = std::fs::read(&dbl_path)?;
        let mdb = std::fs::read(&mdb_path)?;
        let mut actor = Scene::load(&dbl, Some(&mdb), None)?;
        if let Some(gun) = find_file(&root.join("data_dx").join("weapons"), "disass.dbl") {
            // weapons.lib: `model0_name=disass`, `model0_attachBone=handright`.
            actor.attach(
                DISASSEMBLER,
                "handright",
                Scene::load(&std::fs::read(gun)?, None, None)?,
            );
        }
        actor.show_only(&GEAR_BONES, &[]);

        let mut clips = [None; Motion::ALL.len()];
        for m in Motion::ALL {
            clips[m.index()] = actor.find_action(m.action_name());
        }

        let mut player = Player::new(spawn_pos, spawn_facing);
        if let Some(d) = level_file
            .parent()
            .and_then(|dir| crate::look::read(dir, "scene.var"))
            .and_then(|v| v.number("scene", "fallToDeathDistance"))
        {
            player.fall_death = d;
        }
        player.settle(&world);
        Ok(Some(Play {
            player,
            world,
            actor,
            clips,
            motion: Motion::Idle,
            clip_time: 0.0,
            model_name: model,
            spawn_name,
            moved_nodes: Vec::new(),
        }))
    }

    pub fn actor(&self) -> &Scene {
        &self.actor
    }

    /// Advances the simulation and the animation clock by `dt` seconds.
    pub fn step(&mut self, dt: f32, intent: Intent) {
        let before: Vec<Vec3> = self.world.pushables.iter().map(|b| b.center).collect();
        self.player.update_world(dt, intent, &mut self.world);
        for (i, old) in before.into_iter().enumerate() {
            let b = self.world.pushables[i].clone();
            let delta = b.center - old;
            if delta != Vec3::ZERO {
                self.world.translate_dynamic(b.tris.clone(), delta);
                let cur = b.base + (b.center - b.start_center);
                self.moved_nodes
                    .push((b.node, b.base.to_array(), cur.to_array()));
            }
        }
        let motion = self.player.motion();
        if motion != self.motion {
            self.motion = motion;
            self.clip_time = 0.0;
        }
        self.clip_time += dt * TICKS_PER_SECOND;
        self.actor.show_only(&GEAR_BONES, &gear_shown(&self.player));
    }

    fn current_clip(&self) -> Option<usize> {
        self.clips[motion_slot(self.motion)].or(self.clips[0])
    }

    /// Action name of the currently active animation clip (e.g. `"STANCE"`).
    pub fn clip_name(&self) -> &str {
        self.current_clip()
            .and_then(|c| self.actor.actions.get(c))
            .map(String::as_str)
            .unwrap_or("<none>")
    }

    /// Wilbur's vertices for this frame: posed by the current clip, turned to face his
    /// direction and placed at his position.
    pub fn posed_actor(&self) -> Vec<Vec<GpuVertex>> {
        let clip = self.current_clip();
        let end = clip.map_or(1.0, |c| self.actor.clip_end(c).max(1.0));
        let time = if self.motion.loops() {
            self.clip_time % end
        } else {
            self.clip_time.min(end) // hold the final pose for one-shot motions
        };
        let (s, c) = self.player.facing.sin_cos();
        let pos = self.player.pos;
        // Model space faces +Z; rotate +Z onto (sin f, 0, cos f).
        let turn = |v: [f32; 3]| [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c];
        self.actor
            .posed_vertices(clip, time)
            .into_iter()
            .map(|batch| {
                batch
                    .into_iter()
                    .map(|v| {
                        let p = turn(v.position);
                        GpuVertex {
                            position: [p[0] + pos.x, p[1] + pos.y, p[2] + pos.z],
                            normal: turn(v.normal),
                            ..v
                        }
                    })
                    .collect()
            })
            .collect()
    }

    /// The point the camera orbits: a little above Wilbur's feet.
    pub fn focus(&self) -> Vec3 {
        self.player.pos + Vec3::Y * FOCUS_HEIGHT
    }

    /// Where to put an orbit camera looking along `forward` from `distance` away, pulled
    /// in so it doesn't end up inside a wall.
    pub fn camera_position(&self, forward: Vec3, distance: f32) -> Vec3 {
        let focus = self.focus();
        let wanted = focus - forward * distance;
        match self.world.ray(focus, wanted) {
            Some(t) => focus - forward * (t - 0.2).max(0.3),
            None => wanted,
        }
    }

    pub fn motion(&self) -> Motion {
        self.motion
    }
}

/// The four sides and top of an axis-aligned box, normals pointing out.
fn box_tris(center: Vec3, half: Vec3) -> Vec<crate::collide::Tri> {
    let c = |sx: f32, sy: f32, sz: f32| center + half * Vec3::new(sx, sy, sz);
    let quad = |a: Vec3, b: Vec3, cc: Vec3, d: Vec3, n: Vec3| {
        [
            crate::collide::Tri {
                a,
                b,
                c: cc,
                n,
                surface_type: 0,
            },
            crate::collide::Tri {
                a,
                b: cc,
                c: d,
                n,
                surface_type: 0,
            },
        ]
    };
    let mut out = Vec::with_capacity(10);
    out.extend(quad(
        c(-1., -1., 1.),
        c(1., -1., 1.),
        c(1., 1., 1.),
        c(-1., 1., 1.),
        Vec3::Z,
    ));
    out.extend(quad(
        c(1., -1., -1.),
        c(-1., -1., -1.),
        c(-1., 1., -1.),
        c(1., 1., -1.),
        Vec3::NEG_Z,
    ));
    out.extend(quad(
        c(1., -1., 1.),
        c(1., -1., -1.),
        c(1., 1., -1.),
        c(1., 1., 1.),
        Vec3::X,
    ));
    out.extend(quad(
        c(-1., -1., -1.),
        c(-1., -1., 1.),
        c(-1., 1., 1.),
        c(-1., 1., -1.),
        Vec3::NEG_X,
    ));
    out.extend(quad(
        c(-1., 1., 1.),
        c(1., 1., 1.),
        c(1., 1., -1.),
        c(-1., 1., -1.),
        Vec3::Y,
    ));
    out
}

/// Reads sidle zones (`ai=sidletrigger.sx`) and pushable props (`propPushPullable=True`)
/// from the level's `.AP` file and `0x60` node bounds.
/// The level's ladders: `0x203` paths named `ladder…` (any case) that run straight up. All 16
/// in the install are vertical to 0.02 m; a slanted one would be skipped as not understood.
fn load_ladder_paths(level_file: &Path) -> Vec<crate::collide::LadderPath> {
    let Ok(bytes) = std::fs::read(level_file) else {
        return Vec::new();
    };
    let Ok(dbl) = mtr_formats::dbl::Dbl::parse(&bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ch in dbl.chunks.iter().filter(|c| c.kind == 0x203) {
        let Ok(paths) = mtr_formats::campath::parse_polylines_chunk(ch.trimmed()) else {
            continue;
        };
        for p in paths {
            if !p.name.to_ascii_lowercase().starts_with("ladder") {
                continue;
            }
            let (Some(&a), Some(&b)) = (p.points.first(), p.points.last()) else {
                continue;
            };
            let (a, b) = (Vec3::from(a), Vec3::from(b));
            let (bottom, top) = if a.y <= b.y { (a, b) } else { (b, a) };
            let rise = top.y - bottom.y;
            let run = Vec3::new(top.x - bottom.x, 0.0, top.z - bottom.z).length();
            if rise > 0.5 && run < 0.1 * rise {
                out.push(crate::collide::LadderPath {
                    name: p.name,
                    bottom,
                    top,
                });
            }
        }
    }
    out
}

/// The level's `<level>.AP` object settings, if it has them.
fn load_ap(level_file: &Path) -> Option<mtr_formats::ap::ApFile> {
    let stem = level_file.file_stem()?.to_str()?;
    let path = find_file(level_file.parent()?, &format!("{stem}.AP"))?;
    mtr_formats::ap::ApFile::parse(&std::fs::read_to_string(path).ok()?).ok()
}

/// The level's collision without its doors, lifts and platforms, for planning test routes.
pub fn world_without_doors(level: &Scene) -> CollisionWorld {
    let props: Vec<[[f32; 3]; 3]> = (level.prop_node_tris.iter())
        .filter(|(ni, _)| !level.solid_actors.contains(ni))
        .flat_map(|(_, t)| t.iter().copied())
        .collect();
    CollisionWorld::with_props(&level.collision_objects, &props)
}

/// Makes the level's objects solid or not as their `.AP` settings say
/// (see [`Scene::apply_actor_collision`]).
pub fn apply_actor_collision(level_file: &Path, level: &mut Scene) {
    if let Some(ap) = load_ap(level_file) {
        level.apply_actor_collision(&ap);
    }
}

fn load_ap_traversal_markers(
    level_file: &Path,
    level: &Scene,
) -> (
    Vec<crate::collide::SidleZone>,
    Vec<crate::collide::PushableBox>,
) {
    let mut zones = Vec::new();
    let mut boxes = Vec::new();
    let ap = load_ap(level_file);
    let Some(ap) = ap else {
        return (zones, boxes);
    };
    for sec in &ap.sections {
        let is_sidle = sec
            .get("ai")
            .is_some_and(|v| v.eq_ignore_ascii_case("sidletrigger.sx"));
        let is_push = sec
            .get("proppushpullable")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"));
        if !is_sidle && !is_push {
            continue;
        }
        if let Some((_, bmin, bmax)) = level
            .node_bounds
            .iter()
            .find(|(n, _, _)| n.eq_ignore_ascii_case(&sec.name))
        {
            let min = Vec3::from(*bmin);
            let max = Vec3::from(*bmax);
            if is_sidle {
                zones.push(crate::collide::SidleZone {
                    min,
                    max,
                    wall_normal: Vec3::ZERO,
                });
            }
            let node = level
                .node_positions
                .iter()
                .position(|(n, _, _)| n.eq_ignore_ascii_case(&sec.name));
            if let (true, Some(ni)) = (is_push, node) {
                let center = (min + max) * 0.5;
                boxes.push(crate::collide::PushableBox {
                    center,
                    half_extents: (max - min) * 0.5,
                    node: ni,
                    base: Vec3::from(level.node_positions[ni].1),
                    start_center: center,
                    tris: 0..0,
                });
            }
        }
    }
    (zones, boxes)
}

#[cfg(test)]
mod tests {
    use super::character_params;

    #[test]
    fn reads_character_params() {
        let (class, model) = character_params("class=wilbur; model_name=avatars/wilburegypt_low;");
        assert_eq!(class.as_deref(), Some("wilbur"));
        assert_eq!(model.as_deref(), Some("avatars/wilburegypt_low"));
        assert_eq!(character_params(""), (None, None));
    }
}
