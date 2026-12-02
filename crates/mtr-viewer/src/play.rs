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
/// The camera looks at this point above the feet.
const FOCUS_HEIGHT: f32 = 1.1;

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

impl Play {
    /// Sets up play mode for a level file, or returns `None` when the file is not a level
    /// (no collision or no spawn point). Missing player files are an error.
    pub fn load(level_file: &Path, level: &Scene) -> Result<Option<Play>> {
        if level.collision_objects.is_empty() {
            return Ok(None);
        }
        let mut world = CollisionWorld::with_props(&level.collision_objects, &level.prop_triangles);
        load_ap_traversal_markers(level_file, level, &mut world);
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
        let actor = Scene::load(&dbl, Some(&mdb), None)?;

        let mut clips = [None; Motion::ALL.len()];
        for m in Motion::ALL {
            clips[m.index()] = actor.find_action(m.action_name());
        }

        let mut player = Player::new(spawn_pos, spawn_facing);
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
        }))
    }

    pub fn actor(&self) -> &Scene {
        &self.actor
    }

    /// Advances the simulation and the animation clock by `dt` seconds.
    pub fn step(&mut self, dt: f32, intent: Intent) {
        self.player.update_world(dt, intent, &mut self.world);
        let motion = self.player.motion();
        if motion != self.motion {
            self.motion = motion;
            self.clip_time = 0.0;
        }
        self.clip_time += dt * TICKS_PER_SECOND;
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

/// Populates `sidle_zones` (`ai=sidletrigger.sx`) and `pushables` (`propPushPullable=True`)
/// from the level's `.AP` file and `0x60` node bounds.
fn load_ap_traversal_markers(level_file: &Path, level: &Scene, world: &mut CollisionWorld) {
    let Some(dir) = level_file.parent() else {
        return;
    };
    let Some(stem) = level_file.file_stem().and_then(|s| s.to_str()) else {
        return;
    };
    let Some(ap_path) = find_file(dir, &format!("{stem}.AP")) else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(ap_path) else {
        return;
    };
    let Ok(ap) = mtr_formats::ap::ApFile::parse(&text) else {
        return;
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
                world.sidle_zones.push(crate::collide::SidleZone {
                    min,
                    max,
                    wall_normal: Vec3::ZERO,
                });
            }
            if is_push {
                world.pushables.push(crate::collide::PushableBox {
                    center: (min + max) * 0.5,
                    half_extents: (max - min) * 0.5,
                });
            }
        }
    }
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
