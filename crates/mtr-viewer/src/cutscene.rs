//! Cutscene player (`CutscenePlayer`): loads `.cut` files, advances the timeline,
//! evaluates camera/character Bézier curves, and fires sound/message/text cues.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use glam::{EulerRot, Quat, Vec3};
use mtr_formats::anim::{parse_animations, AnimSet};
use mtr_formats::cut::{
    parse_curves, parse_timeline, Curve, CutFile, CutValue, Timeline, KIND_ANIM, KIND_CURVES,
    KIND_TIMELINE,
};

use crate::cast::{self, CastMember};
use crate::gamecam::CamView;
use crate::music;
use crate::play::{gear_shown, GEAR_BONES};
use crate::scene::{GpuVertex, Scene};

/// Resolves a cutscene argument or `PlayCutScene` path (e.g. `lz_fly.cut` or
/// `cutscene\lz_fly.cut`) relative to the game root or filesystem.
pub fn resolve_cut_path(level_file: &Path, spec: &str) -> Option<PathBuf> {
    let direct = Path::new(spec);
    if direct.is_file() {
        return Some(direct.to_path_buf());
    }
    let rel = spec.replace('\\', "/");
    let root = music::game_root(level_file)?;
    let mut candidates = vec![
        root.join("data").join(&rel),
        root.join("data/cutscene").join(&rel),
        root.join(&rel),
    ];
    if !rel.to_ascii_lowercase().ends_with(".cut") {
        let with_ext = format!("{rel}.cut");
        candidates.push(root.join("data").join(&with_ext));
        candidates.push(root.join("data/cutscene").join(&with_ext));
        candidates.push(root.join(&with_ext));
    }
    if let Some(found) = candidates.into_iter().find(|c| c.is_file()) {
        return Some(found);
    }
    // Case-insensitive fallback in data/cutscene for mixed-case mission cutscene names.
    let base = Path::new(&rel)
        .file_name()?
        .to_string_lossy()
        .to_ascii_lowercase();
    let want = if base.ends_with(".cut") {
        base
    } else {
        format!("{base}.cut")
    };
    let dir = root.join("data/cutscene");
    std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        (name == want && e.path().is_file()).then(|| e.path())
    })
}

#[derive(Debug, Clone)]
pub struct CameraTrack {
    pub pos_curves: [Option<Curve>; 3],
    pub base_pos: [f32; 3],
    pub rot_curves: [Option<Curve>; 4],
    pub base_rot: [f32; 4],
    /// True when rotation is a scaled quaternion `(x, y, z, w) * 100` (channel 7 present or `0x21 == 2`);
    /// false when rotation is Euler radians `(rx, ry, rz)` (`0x21 == 1`).
    pub is_quat: bool,
    pub fov_curve: Option<Curve>,
    pub base_fov: f32,
}

impl CameraTrack {
    fn eval_pos(&self, t: f32) -> [f32; 3] {
        [
            self.pos_curves[0]
                .as_ref()
                .map_or(self.base_pos[0], |c| c.eval(t)),
            self.pos_curves[1]
                .as_ref()
                .map_or(self.base_pos[1], |c| c.eval(t)),
            self.pos_curves[2]
                .as_ref()
                .map_or(self.base_pos[2], |c| c.eval(t)),
        ]
    }

    fn eval_rot(&self, t: f32) -> [f32; 4] {
        [
            self.rot_curves[0]
                .as_ref()
                .map_or(self.base_rot[0], |c| c.eval(t)),
            self.rot_curves[1]
                .as_ref()
                .map_or(self.base_rot[1], |c| c.eval(t)),
            self.rot_curves[2]
                .as_ref()
                .map_or(self.base_rot[2], |c| c.eval(t)),
            self.rot_curves[3]
                .as_ref()
                .map_or(self.base_rot[3], |c| c.eval(t)),
        ]
    }

    pub fn eval_view(&self, t: f32) -> CamView {
        let eye = self.eval_pos(t);
        let rot = self.eval_rot(t);
        let q = if self.is_quat {
            let q = Quat::from_xyzw(rot[0], rot[1], rot[2], rot[3]);
            if q.length_squared() > 1e-8 {
                q.normalize()
            } else {
                Quat::IDENTITY
            }
        } else {
            Quat::from_euler(EulerRot::YXZ, rot[1], rot[0], rot[2])
        };
        let forward = q * Vec3::Z;
        let target = (Vec3::from(eye) + forward).to_array();
        let fov_deg = self
            .fov_curve
            .as_ref()
            .map_or(self.base_fov, |c| c.eval(t))
            .clamp(10.0, 140.0);
        CamView {
            eye,
            target,
            fov_deg,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CutClip {
    pub time: f32,
    pub name: String,
    pub speed: f32,
    pub looping: bool,
}

#[derive(Debug, Clone)]
pub struct ActorTrack {
    pub track_type: String,
    pub instance: String,
    pub model_name: Option<String>,
    pub pos_curves: [Option<Curve>; 3],
    pub base_pos: [f32; 3],
    pub rot_curves: [Option<Curve>; 4],
    pub base_rot: [f32; 4],
    pub has_rot_w: bool,
    pub scale_curves: [Option<Curve>; 3],
    pub clips: Vec<CutClip>,
    pub starts_hidden: bool,
}

impl ActorTrack {
    /// The level instance this track drives (some tracks carry a "Shortcut to " prefix).
    pub fn instance_name(&self) -> &str {
        self.instance
            .strip_prefix("Shortcut to ")
            .unwrap_or(&self.instance)
    }

    pub fn eval_pose(&self, t: f32) -> ([f32; 3], Quat, [f32; 3]) {
        let pos = [
            self.pos_curves[0]
                .as_ref()
                .map_or(self.base_pos[0], |c| c.eval(t)),
            self.pos_curves[1]
                .as_ref()
                .map_or(self.base_pos[1], |c| c.eval(t)),
            self.pos_curves[2]
                .as_ref()
                .map_or(self.base_pos[2], |c| c.eval(t)),
        ];
        let rot = [
            self.rot_curves[0]
                .as_ref()
                .map_or(self.base_rot[0], |c| c.eval(t)),
            self.rot_curves[1]
                .as_ref()
                .map_or(self.base_rot[1], |c| c.eval(t)),
            self.rot_curves[2]
                .as_ref()
                .map_or(self.base_rot[2], |c| c.eval(t)),
            self.rot_curves[3]
                .as_ref()
                .map_or(self.base_rot[3], |c| c.eval(t)),
        ];
        let q = if self.has_rot_w || self.base_rot[3].abs() > 1e-4 {
            let q = Quat::from_xyzw(rot[0], rot[1], rot[2], rot[3]);
            if q.length_squared() > 1e-8 {
                q.normalize()
            } else {
                Quat::IDENTITY
            }
        } else {
            Quat::from_euler(EulerRot::YXZ, rot[1], rot[0], rot[2])
        };
        let scale = [
            self.scale_curves[0].as_ref().map_or(1.0, |c| c.eval(t)),
            self.scale_curves[1].as_ref().map_or(1.0, |c| c.eval(t)),
            self.scale_curves[2].as_ref().map_or(1.0, |c| c.eval(t)),
        ];
        (pos, q, scale)
    }

    pub fn active_clip(&self, t: f32) -> Option<(&CutClip, f32)> {
        let clip = self.clips.iter().rfind(|c| c.time <= t + 1e-5)?;
        let elapsed = (t - clip.time).max(0.0) * clip.speed;
        Some((clip, elapsed))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CutEventKind {
    Sound(String),
    Message { msg: String, target: String },
    TextCue { id: String },
    ActorShow(usize),
    ActorHide(usize),
    EmitterShow { name: String, pos: [f32; 3] },
    EmitterHide { name: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct CutEvent {
    pub time: f32,
    pub kind: CutEventKind,
}

#[derive(Debug, Default)]
pub struct StepResult {
    pub events: Vec<CutEventKind>,
    pub finished: bool,
}

#[derive(Debug, Clone)]
pub struct CutActorBinding {
    pub actor_idx: usize,
    pub cast_idx: usize,
    pub was_hidden: bool,
    pub spawned: bool,
    pub hidden_in_cut: bool,
}

pub struct CutscenePlayer {
    pub name: String,
    pub duration: f32,
    pub time: f32,
    pub finished: bool,
    pub camera: Option<CameraTrack>,
    pub actors: Vec<ActorTrack>,
    pub anim_set: AnimSet,
    pub events: Vec<CutEvent>,
    pub bindings: Vec<CutActorBinding>,
    next_event: usize,
}

impl CutscenePlayer {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("reading cutscene {}", path.display()))?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("cutscene")
            .to_owned();
        Self::parse(&name, &bytes)
    }

    pub fn parse(name: &str, bytes: &[u8]) -> Result<Self> {
        let cut = CutFile::parse(bytes).context("parsing .cut container")?;
        let tl_data = cut
            .chunk(KIND_TIMELINE)
            .context("cutscene missing 0x0403 timeline chunk")?;
        let tl = Timeline::from_tokens(&parse_timeline(tl_data)?);
        let curves = if let Some(c_data) = cut.chunk(KIND_CURVES) {
            parse_curves(c_data)?
        } else {
            Vec::new()
        };
        let curve_map: BTreeMap<String, Curve> =
            curves.into_iter().map(|c| (c.name.clone(), c)).collect();
        let anim_set = if let Some(a_data) = cut.chunk(KIND_ANIM) {
            parse_animations(a_data)?
        } else {
            AnimSet {
                bones: Vec::new(),
                anims: Vec::new(),
            }
        };

        let duration = tl.duration();
        let mut camera = None;
        let mut actors = Vec::new();
        let mut events = Vec::new();

        for tr in &tl.tracks {
            let link = |ch: i32| -> Option<Curve> {
                tr.elements
                    .iter()
                    .find(|e| e.kind == 5 && e.get(0x15).map(CutValue::as_i32) == Some(ch))
                    .and_then(|e| e.get(0x16).and_then(CutValue::as_str))
                    .and_then(|cname| curve_map.get(cname).cloned())
            };
            let base_pos = tr
                .elements
                .iter()
                .find(|e| e.kind == 6)
                .map_or([0.0; 3], |e| {
                    [
                        e.get(0x17).map_or(0.0, CutValue::as_f32),
                        e.get(0x18).map_or(0.0, CutValue::as_f32),
                        e.get(0x19).map_or(0.0, CutValue::as_f32),
                    ]
                });
            let base_rot =
                tr.elements
                    .iter()
                    .find(|e| e.kind == 8)
                    .map_or([0.0, 0.0, 0.0, 0.0], |e| {
                        [
                            e.get(0x17).map_or(0.0, CutValue::as_f32),
                            e.get(0x18).map_or(0.0, CutValue::as_f32),
                            e.get(0x19).map_or(0.0, CutValue::as_f32),
                            e.get(0x1A).map_or(0.0, CutValue::as_f32),
                        ]
                    });

            match tr.name.as_str() {
                "Camera" => {
                    let lens = tr.elements.iter().find(|e| e.kind == 12);
                    let base_fov = lens
                        .and_then(|e| e.get(0x1E))
                        .map_or(60.0, CutValue::as_f32);
                    let rot_mode = lens.and_then(|e| e.get(0x21)).map(CutValue::as_i32);
                    let rot_w = link(7);
                    let is_quat = rot_w.is_some() || rot_mode == Some(2);
                    camera = Some(CameraTrack {
                        pos_curves: [link(1), link(2), link(3)],
                        base_pos,
                        rot_curves: [link(4), link(5), link(6), rot_w],
                        base_rot,
                        is_quat,
                        fov_curve: link(12),
                        base_fov,
                    });
                }
                "MainCharacter" | "EnvironmentalActor" => {
                    let actor_idx = actors.len();
                    let mut clips = Vec::new();
                    let mut first_show = None;
                    for e in &tr.elements {
                        match e.kind {
                            3 => {
                                if let Some(cname) = e.get(0x10).and_then(CutValue::as_str) {
                                    clips.push(CutClip {
                                        time: e.time,
                                        name: cname.to_owned(),
                                        speed: e.get(0x3C).map_or(1.0, CutValue::as_f32),
                                        looping: e.get(0x1D).is_some_and(|v| v.as_i32() != 0),
                                    });
                                }
                            }
                            10 => {
                                if first_show.is_none() {
                                    first_show = Some(e.time);
                                }
                                events.push(CutEvent {
                                    time: e.time,
                                    kind: CutEventKind::ActorShow(actor_idx),
                                });
                            }
                            11 => {
                                events.push(CutEvent {
                                    time: e.time,
                                    kind: CutEventKind::ActorHide(actor_idx),
                                });
                            }
                            _ => {}
                        }
                    }
                    let rot_w = link(7);
                    let has_rot_w = rot_w.is_some();
                    actors.push(ActorTrack {
                        track_type: tr.name.clone(),
                        instance: tr.instance().unwrap_or("").to_owned(),
                        model_name: tr.model_name().map(str::to_owned),
                        pos_curves: [link(1), link(2), link(3)],
                        base_pos,
                        rot_curves: [link(4), link(5), link(6), rot_w],
                        base_rot,
                        has_rot_w,
                        scale_curves: [link(8), link(9), link(10)],
                        clips,
                        starts_hidden: first_show.is_some_and(|t| t > 1e-3),
                    });
                }
                "ParticleEmitter" => {
                    let name = tr.instance().unwrap_or("").to_owned();
                    for e in &tr.elements {
                        match e.kind {
                            10 => events.push(CutEvent {
                                time: e.time,
                                kind: CutEventKind::EmitterShow {
                                    name: name.clone(),
                                    pos: base_pos,
                                },
                            }),
                            11 => events.push(CutEvent {
                                time: e.time,
                                kind: CutEventKind::EmitterHide { name: name.clone() },
                            }),
                            _ => {}
                        }
                    }
                }
                "TextPoint" => {
                    let id = tr.instance().unwrap_or("").to_owned();
                    for e in tr.elements.iter().filter(|e| e.kind == -1) {
                        events.push(CutEvent {
                            time: e.time,
                            kind: CutEventKind::TextCue { id: id.clone() },
                        });
                    }
                }
                _ => {
                    for e in tr.elements.iter().filter(|e| e.kind == 9) {
                        if let Some(wav) = e.get(0x1C).and_then(CutValue::as_str) {
                            events.push(CutEvent {
                                time: e.time,
                                kind: CutEventKind::Sound(wav.to_owned()),
                            });
                        } else if let Some(msg) = e.get(0x2B).and_then(CutValue::as_str) {
                            let target = e
                                .get(0x0D)
                                .and_then(CutValue::as_str)
                                .unwrap_or("")
                                .to_owned();
                            events.push(CutEvent {
                                time: e.time,
                                kind: CutEventKind::Message {
                                    msg: msg.to_owned(),
                                    target,
                                },
                            });
                        }
                    }
                }
            }
        }

        // Also collect any kind-9 events on Camera or Actor tracks if present
        for tr in &tl.tracks {
            if matches!(
                tr.name.as_str(),
                "Camera" | "MainCharacter" | "EnvironmentalActor"
            ) {
                for e in tr.elements.iter().filter(|e| e.kind == 9) {
                    if let Some(wav) = e.get(0x1C).and_then(CutValue::as_str) {
                        events.push(CutEvent {
                            time: e.time,
                            kind: CutEventKind::Sound(wav.to_owned()),
                        });
                    } else if let Some(msg) = e.get(0x2B).and_then(CutValue::as_str) {
                        let target = e
                            .get(0x0D)
                            .and_then(CutValue::as_str)
                            .unwrap_or("")
                            .to_owned();
                        events.push(CutEvent {
                            time: e.time,
                            kind: CutEventKind::Message {
                                msg: msg.to_owned(),
                                target,
                            },
                        });
                    }
                }
            }
        }

        events.sort_by(|a, b| a.time.total_cmp(&b.time));

        Ok(Self {
            name: name.to_owned(),
            duration,
            time: 0.0,
            finished: false,
            camera,
            actors,
            anim_set,
            events,
            bindings: Vec::new(),
            next_event: 0,
        })
    }

    /// `wilbur` is the level's player, whose model and gear the cutscene's Wilbur takes.
    pub fn attach_cast(
        &mut self,
        root: Option<&Path>,
        cast: &mut Vec<CastMember>,
        wilbur: Option<&crate::play::Play>,
    ) -> bool {
        self.bindings.clear();
        let mut spawned_any = false;

        for (actor_idx, track) in self.actors.iter().enumerate() {
            let clean_inst = track.instance_name();
            let existing = if track.track_type == "MainCharacter" {
                None
            } else {
                cast.iter().position(|m| {
                    m.node.eq_ignore_ascii_case(&track.instance)
                        || m.node.eq_ignore_ascii_case(clean_inst)
                })
            };

            let (cast_idx, was_hidden, spawned) = if let Some(idx) = existing {
                let was_hidden = cast[idx].hidden;
                (idx, was_hidden, false)
            } else {
                let loaded = if track.track_type == "MainCharacter" {
                    let model = wilbur.map_or("avatars/wilbur_low", |w| &w.model_name);
                    root.and_then(|r| cast::load_model_scene(r, model))
                        .map(|(name, mut scene)| {
                            if let Some(s) = std::rc::Rc::get_mut(&mut scene) {
                                let shown = wilbur.map_or_else(Vec::new, |w| gear_shown(&w.player));
                                s.show_only(&GEAR_BONES, &shown);
                            }
                            (name, scene)
                        })
                } else {
                    let model_spec = track
                        .model_name
                        .as_deref()
                        .or_else(|| cast::model_for(clean_inst))
                        .unwrap_or(clean_inst);
                    root.and_then(|r| cast::load_model_scene(r, model_spec))
                };
                let Some((model_name, scene)) = loaded else {
                    eprintln!(
                        "cutscene {}: could not resolve model for {} ({:?})",
                        self.name, track.instance, track.model_name
                    );
                    continue;
                };
                let idx = cast.len();
                cast.push(CastMember::unanimated(
                    track.instance.clone(),
                    model_name,
                    track.base_pos,
                    scene,
                ));
                spawned_any = true;
                (idx, false, true)
            };

            // How many of this track's clip bones the model's skeleton has, matched the way
            // `anim::pose` matches them.
            let skel_keys: HashSet<String> = cast[cast_idx]
                .scene
                .skeleton_bones()
                .iter()
                .map(|b| mtr_formats::anim::bone_key(b))
                .collect();
            let clip_bones: HashSet<String> = track
                .clips
                .iter()
                .filter_map(|c| self.anim_set.anims.iter().find(|a| a.name == c.name))
                .flat_map(|a| a.tracks.iter())
                .map(|t| mtr_formats::anim::bone_key(&self.anim_set.bones[t.bone].name))
                .collect();
            let hits = clip_bones.iter().filter(|b| skel_keys.contains(*b)).count();
            println!(
                "cutscene {}: track {} ({}) -> {} ({hits}/{} clip bones in its skeleton)",
                self.name,
                track.instance,
                track.track_type,
                cast[cast_idx].model,
                clip_bones.len()
            );

            self.bindings.push(CutActorBinding {
                actor_idx,
                cast_idx,
                was_hidden,
                spawned,
                hidden_in_cut: track.starts_hidden,
            });
        }
        spawned_any
    }

    pub fn detach_cast(&mut self, cast: &mut Vec<CastMember>) -> bool {
        let mut removed_any = false;
        let mut to_remove = Vec::new();
        for b in &self.bindings {
            if b.spawned {
                to_remove.push(b.cast_idx);
            } else if let Some(m) = cast.get_mut(b.cast_idx) {
                m.hidden = b.was_hidden;
            }
        }
        to_remove.sort_unstable();
        to_remove.dedup();
        for idx in to_remove.into_iter().rev() {
            if idx < cast.len() {
                cast.remove(idx);
                removed_any = true;
            }
        }
        self.bindings.clear();
        removed_any
    }

    pub fn apply_event(&mut self, ev: &CutEventKind) {
        match ev {
            CutEventKind::ActorShow(a) => {
                if let Some(b) = self.bindings.iter_mut().find(|b| b.actor_idx == *a) {
                    b.hidden_in_cut = false;
                }
            }
            CutEventKind::ActorHide(a) => {
                if let Some(b) = self.bindings.iter_mut().find(|b| b.actor_idx == *a) {
                    b.hidden_in_cut = true;
                }
            }
            _ => {}
        }
    }

    pub fn pose_cast_member(&self, cast_idx: usize, scene: &Scene) -> Option<Vec<Vec<GpuVertex>>> {
        let binding = self.bindings.iter().find(|b| b.cast_idx == cast_idx)?;
        if binding.hidden_in_cut {
            return Some(vec![Vec::new(); scene.batches.len()]);
        }
        let track = &self.actors[binding.actor_idx];
        let (pos, rot, scale) = track.eval_pose(self.time);
        let batches = if let Some((clip, elapsed_s)) = track.active_clip(self.time) {
            if let Some(anim_idx) = self.anim_set.anims.iter().position(|a| a.name == clip.name) {
                let end = (self.anim_set.anims[anim_idx].end_time() as f32).max(1.0);
                let ticks = if clip.looping {
                    (elapsed_s * 300.0) % end
                } else {
                    (elapsed_s * 300.0).min(end)
                };
                scene.posed_vertices_with(&self.anim_set, anim_idx, ticks)
            } else {
                scene.posed_vertices(None, 0.0)
            }
        } else {
            scene.posed_vertices(None, 0.0)
        };
        Some(cast::place_transform(batches, pos, rot, scale))
    }

    pub fn step(&mut self, dt: f32) -> StepResult {
        if self.finished {
            return StepResult {
                events: Vec::new(),
                finished: true,
            };
        }
        self.time = (self.time + dt.max(0.0)).min(self.duration);
        let at_end = self.time >= self.duration - 1e-6;
        let mut fired = Vec::new();
        while self.next_event < self.events.len() {
            let ev = &self.events[self.next_event];
            if ev.time < self.time || (at_end && ev.time <= self.duration + 1e-4) {
                fired.push(ev.kind.clone());
                self.next_event += 1;
            } else {
                break;
            }
        }
        if at_end {
            self.finished = true;
        }
        StepResult {
            events: fired,
            finished: self.finished,
        }
    }

    pub fn seek(&mut self, t: f32) -> Vec<CutEventKind> {
        let clamped = t.clamp(0.0, self.duration);
        self.time = 0.0;
        self.next_event = 0;
        self.finished = false;
        if clamped == 0.0 {
            return self.step(0.0).events;
        }
        self.step(clamped).events
    }

    /// Where the `MainCharacter` track leaves Wilbur (level position, facing yaw), so play
    /// can carry on from there: `a1_egypt` `egy001.cut` drops him from Room 3's collapsing
    /// floor into the sand room, 70 m away (where `CP1b_Start` sits).
    pub fn main_character_end(&self) -> Option<([f32; 3], f32)> {
        let track = self
            .actors
            .iter()
            .find(|a| a.track_type == "MainCharacter")?;
        let (pos, rot, _) = track.eval_pose(self.duration);
        let fwd = rot * Vec3::Z;
        Some((pos, fwd.x.atan2(fwd.z)))
    }

    pub fn view(&self) -> Option<CamView> {
        self.camera.as_ref().map(|c| c.eval_view(self.time))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn game_cut_dir() -> Option<PathBuf> {
        let base = std::env::var_os("MTR_GAME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let home = std::env::var_os("HOME").unwrap_or_default();
                PathBuf::from(home).join("Downloads/Meet the Robinson")
            });
        let dir = base.join("data/cutscene");
        dir.is_dir().then_some(dir)
    }

    #[test]
    fn camera_eval_matches_cut_data() {
        let Some(dir) = game_cut_dir() else {
            return;
        };

        // 1. lz_fly.cut: Euler radians camera + sound event at t=0 + 1 actor
        let mut lz = CutscenePlayer::load(&dir.join("lz_fly.cut")).unwrap();
        assert!((lz.duration - 3.43).abs() < 0.02);
        let v0 = lz.view().unwrap();
        assert!((v0.eye[0] - 31.817).abs() < 0.01);
        assert!((v0.eye[1] - 5.574).abs() < 0.01);
        assert!((v0.eye[2] - (-16.166)).abs() < 0.01);
        assert!((v0.fov_deg - 30.0).abs() < 0.01);
        assert!(!lz.camera.as_ref().unwrap().is_quat);
        let step0 = lz.step(0.016);
        assert!(step0
            .events
            .iter()
            .any(|e| matches!(e, CutEventKind::Sound(s) if s == "lzfly.wav")));
        assert_eq!(lz.actors.len(), 1);
        assert_eq!(lz.actors[0].instance, "unclelazlo");

        // 2. gs_can.cut: Euler radians camera, fov 70.0, 2 actors
        let gs = CutscenePlayer::load(&dir.join("gs_can.cut")).unwrap();
        let gv = gs.view().unwrap();
        assert!((gv.eye[0] - (-30.16)).abs() < 0.02);
        assert!((gv.fov_deg - 70.0).abs() < 0.01);
        assert_eq!(gs.actors.len(), 2);

        // 3. gg_001.cut: Quaternion camera (channel 7 / 0x21 == 2)
        let mut gg = CutscenePlayer::load(&dir.join("gg_001.cut")).unwrap();
        assert!(gg.camera.as_ref().unwrap().is_quat);
        let gg_v0 = gg.view().unwrap();
        let dir_v = Vec3::from(gg_v0.target) - Vec3::from(gg_v0.eye);
        assert!((dir_v.length() - 1.0).abs() < 1e-4);
        let res = gg.step(gg.duration + 1.0);
        assert!(res.finished);
    }

    #[test]
    fn step_advances_and_finishes() {
        let cam = CameraTrack {
            pos_curves: [None, None, None],
            base_pos: [1.0, 2.0, 3.0],
            rot_curves: [None, None, None, None],
            base_rot: [0.0, 0.0, 0.0, 0.0],
            is_quat: false,
            fov_curve: None,
            base_fov: 55.0,
        };
        let mut p = CutscenePlayer {
            name: "test.cut".into(),
            duration: 2.0,
            time: 0.0,
            finished: false,
            camera: Some(cam),
            actors: Vec::new(),
            anim_set: AnimSet {
                bones: Vec::new(),
                anims: Vec::new(),
            },
            events: vec![
                CutEvent {
                    time: 0.5,
                    kind: CutEventKind::Sound("a.wav".into()),
                },
                CutEvent {
                    time: 1.5,
                    kind: CutEventKind::Message {
                        msg: "Done".into(),
                        target: "door".into(),
                    },
                },
            ],
            bindings: Vec::new(),
            next_event: 0,
        };
        let r1 = p.step(1.0);
        assert!(!r1.finished);
        assert_eq!(r1.events, vec![CutEventKind::Sound("a.wav".into())]);
        let r2 = p.step(1.5);
        assert!(r2.finished);
        assert_eq!(
            r2.events,
            vec![CutEventKind::Message {
                msg: "Done".into(),
                target: "door".into()
            }]
        );
        let v = p.view().unwrap();
        assert_eq!(v.eye, [1.0, 2.0, 3.0]);
        assert!((v.fov_deg - 55.0).abs() < 1e-5);
    }
}
