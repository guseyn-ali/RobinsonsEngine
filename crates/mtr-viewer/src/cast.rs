//! The level's cast: characters standing at their scene nodes, playing an idle animation.
//!
//! Character nodes point at shared placeholder boxes (`franny`, `unclelazlo` and
//! `grandpabud` all use the Grandpa Bud box), so the *node name* says who it is. Which model
//! file a name means comes from the hand-made table below, read off the names. The game's
//! own mapping is the level's `.AP` section for the node (`model_name=`, `mdb1=`); it agrees
//! with the table for every character in it, and is used for the people the table lacks
//! (school kids, Bowler Hat Guy: see [`ap_characters`]). Which animation file goes with a
//! model is otherwise not guessed: every `.mdb` lists the bones it animates, and the one
//! whose bone names best match the model's skeleton is used.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::Result;
use mtr_formats::{anim, dbl::Dbl};

use mtr_vm::world_host::motion_flags;

use crate::scene::{GpuVertex, Scene};

/// Node name (lower case, trailing digits and `_N` removed) -> model file in
/// `data_dx/characters`, without extension.
const CHARACTERS: &[(&str, &str)] = &[
    ("grandpabud", "GrandpaBud_low"),
    ("unclelazlo", "Lazlo_Hi"),
    ("unclegaston", "UncleGaston_low"),
    ("unclejoe", "Unclejoe_Hi"),
    ("uncleart", "UncleArt_low"),
    ("auntbilly", "AuntBilly_Hi"),
    ("tallulah", "Tallulah_Hi"),
    ("franny", "franny_Hi"),
    ("carl", "carl_low"),
    ("spike", "spike_hi"),
    ("dimitri", "spike_hi"),
    ("zumzat", "zumzats"),
    ("frog_frankie", "Frankie_Hi"),
    ("frog_drum", "Frankie_Hi"),
    ("frog_bass", "Frankie_Hi"),
    ("frog_piano", "Frankie_Hi"),
    ("frog_gen", "Frankie_Hi"),
    ("cornelius", "Cornelius_Hi"),
    ("lizzy", "lizzy_low"),
    ("doris", "Doris_Hi"),
];

/// `.AP` `ai=` scripts of the people placed through their section's `model_name`. Other
/// actors with a model (enemies, turrets, cannons) need AI the viewer does not run.
const AP_CHARACTER_SCRIPTS: &[&str] = &["human.sx", "bowlerhat.sx"];

/// A character the level's `.AP` places: model file stem in `data_dx/characters` and the
/// `mdb1=` animation file name, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApCharacter {
    pub model: String,
    pub mdb: Option<String>,
}

/// Node name (lower case) -> character, for `.AP` sections run by
/// [`AP_CHARACTER_SCRIPTS`] whose `model_name` is under `characters/`.
pub fn ap_characters(ap: &mtr_formats::ap::ApFile) -> BTreeMap<String, ApCharacter> {
    let file_name = |v: &str| {
        v.trim()
            .replace('\\', "/")
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_string()
    };
    ap.sections
        .iter()
        .filter(|s| {
            s.script().is_some_and(|a| {
                AP_CHARACTER_SCRIPTS
                    .iter()
                    .any(|w| a.eq_ignore_ascii_case(w))
            })
        })
        .filter_map(|s| {
            let path = s.get("model_name")?.trim().replace('\\', "/");
            let (dir, file) = path.rsplit_once('/')?;
            if !dir.eq_ignore_ascii_case("characters") {
                return None;
            }
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            let mdb = s.get("mdb1").map(file_name).filter(|m| !m.is_empty());
            Some((
                s.name.to_ascii_lowercase(),
                ApCharacter {
                    model: stem.to_string(),
                    mdb,
                },
            ))
        })
        .collect()
}

/// Share of the model's skeleton bones the chosen `.mdb` must animate.
const MIN_BONE_MATCH: f32 = 0.5;
/// Key time units per second.
const TICKS_PER_SECOND: f32 = 300.0;

/// `zumzat_3` -> `zumzat`, `spike1` -> `spike`, `Frog_Gen2` -> `frog_gen`.
pub fn base_name(node: &str) -> String {
    let n = node.to_ascii_lowercase();
    n.trim_end_matches(|c: char| c.is_ascii_digit())
        .trim_end_matches('_')
        .to_string()
}

/// The model file for a node name, if it names a known character.
pub fn model_for(node: &str) -> Option<&'static str> {
    let base = base_name(node);
    CHARACTERS.iter().find(|(n, _)| *n == base).map(|(_, m)| *m)
}

/// How well an animation file's bones cover a skeleton: matched / skeleton bones.
pub fn bone_match(skeleton: &[String], anim_bones: &HashSet<String>) -> f32 {
    if skeleton.is_empty() {
        return 0.0;
    }
    let hits = skeleton
        .iter()
        .filter(|b| anim_bones.contains(b.as_str()))
        .count();
    hits as f32 / skeleton.len() as f32
}

pub struct CastMember {
    pub node: String,
    pub model: String,
    pub anim_file: String,
    pub pos: [f32; 3],
    pub facing: f32,
    pub scene: Rc<Scene>,
    clip: Option<usize>,
    /// Start offset so identical characters don't move in lockstep.
    phase: f32,
    pub hidden: bool,
    pub looping: bool,
    pub start_time: Option<f32>,
    /// A clip for a few bones played once over `clip` (a weight shift), and when it began.
    overlay: Option<(usize, f32)>,
    pub actor_handle: Option<u32>,
    /// Started with `StartMotion` flag bit 2 ([`motion_flags::ONCE`]): blend out at the end.
    pub blend_out: bool,
    /// The looping clip (and its start time) that a play-once clip replaced: what shows when
    /// the play-once clip blends out. The engine blends the channel's weight to 0 so lower
    /// channels show through; we have one clip per member, so the last loop stands in for them.
    pub base: Option<(Option<usize>, Option<f32>)>,
}

impl CastMember {
    pub fn unanimated(node: String, model: String, pos: [f32; 3], scene: Rc<Scene>) -> Self {
        Self {
            node,
            model,
            anim_file: String::new(),
            pos,
            facing: 0.0,
            scene,
            clip: None,
            phase: 0.0,
            hidden: false,
            looping: false,
            start_time: None,
            overlay: None,
            actor_handle: None,
            blend_out: false,
            base: None,
        }
    }

    /// Key time of `clip` at `time`, started at `start` (`None`: free-running with the
    /// member's phase), looping or held at the end.
    fn clip_ticks(&self, clip: Option<usize>, start: Option<f32>, looping: bool, time: f32) -> f32 {
        let end = clip.map_or(1.0, |c| self.scene.clip_end(c).max(1.0));
        match (start, looping) {
            (Some(t0), true) => ((time - t0).max(0.0) * TICKS_PER_SECOND) % end,
            (Some(t0), false) => ((time - t0).max(0.0) * TICKS_PER_SECOND).min(end),
            (None, true) => (time * TICKS_PER_SECOND + self.phase) % end,
            (None, false) => 0.0,
        }
    }

    /// Weight of [`Self::base`] at `time`: 0 while the play-once clip runs, rising to 1 over
    /// [`motion_flags::BLEND_OUT_SECONDS`] after its end (Wilbur.exe `0xf9a640` bit 2).
    fn blend_out_weight(&self, time: f32) -> f32 {
        let (Some(t0), Some(c), true, Some(_)) =
            (self.start_time, self.clip, self.blend_out, self.base)
        else {
            return 0.0;
        };
        let len = self.scene.clip_end(c).max(1.0) / TICKS_PER_SECOND;
        ((time - t0 - len) / motion_flags::BLEND_OUT_SECONDS).clamp(0.0, 1.0)
    }

    /// Vertices posed at `time` seconds, turned to face `facing` and placed at `pos`.
    pub fn posed(&self, time: f32) -> Vec<Vec<GpuVertex>> {
        if self.hidden {
            return vec![Vec::new(); self.scene.batches.len()];
        }
        let w = self.blend_out_weight(time);
        let base = self.base.unwrap_or((None, None));
        let base_pose = || {
            let t = self.clip_ticks(base.0, base.1, true, time);
            self.scene.posed_vertices(base.0, t)
        };
        let over = self.overlay.and_then(|(clip, t0)| {
            let t = (time - t0).max(0.0) * TICKS_PER_SECOND;
            (t < self.scene.clip_end(clip)).then_some((clip, t))
        });
        let vertices = if w >= 1.0 {
            base_pose()
        } else {
            let t = self.clip_ticks(self.clip, self.start_time, self.looping, time);
            let mut vertices = match (&self.scene.anims, self.clip, over) {
                (Some(set), Some(clip), Some(over)) => {
                    self.scene.posed_vertices_layered(set, &[(clip, t), over])
                }
                _ => self.scene.posed_vertices(self.clip, t),
            };
            if w > 0.0 {
                blend_poses(&mut vertices, &base_pose(), w);
            }
            vertices
        };
        place(vertices, self.pos, self.facing)
    }

    /// Plays a script motion from `now`. A clip that moves only a few bones goes over the
    /// one already playing; replacing it would leave every other bone in the T-pose.
    /// `flags`: the word of `StartMotion(name, start_frame, flags)`: loops on bit 6 and
    /// blends out at the end on bit 2; other clips hold their last frame. `None`
    /// (`StartAction` has no flags) keeps the current looping.
    pub fn start_motion(&mut self, motion: &str, now: f32, flags: Option<u32>) -> bool {
        // `ProceduralFollow` is not played in time: the engine picks its frame from where
        // the character should look. We don't turn heads yet.
        if motion.eq_ignore_ascii_case("follow") {
            return true;
        }
        let before = (self.clip, self.start_time, self.looping);
        let blend_out = self.blend_out;
        if !self.set_motion(motion) {
            return false;
        }
        let tracks = |clip: Option<usize>| {
            let set = self.scene.anims.as_ref()?;
            Some(set.anims.get(clip?)?.tracks.len())
        };
        if let (Some(now_playing), Some(new)) = (tracks(before.0), tracks(self.clip)) {
            if is_partial(new, now_playing) {
                self.overlay = self.clip.map(|c| (c, now));
                self.clip = before.0;
                self.blend_out = blend_out;
                return true;
            }
        }
        self.overlay = None;
        self.start_time = Some(now);
        if let Some(flags) = flags {
            self.looping = flags & motion_flags::LOOP != 0;
            self.blend_out = flags & motion_flags::ONCE != 0 && !self.looping;
        }
        if self.looping {
            self.base = None;
        } else if before.2 {
            self.base = Some((before.0, before.1));
        }
        true
    }

    /// Maps a script motion/action name (e.g. `"STANCE"`, `"WALK"`) to an `.mdb` clip.
    /// Length in seconds of the clip named `motion` (gameplay action name or clip name;
    /// exact or suffix match only, so a wrong clip doesn't set an action's length).
    pub fn clip_seconds(&self, motion: &str) -> Option<f32> {
        let lower = motion.to_ascii_lowercase();
        let names = self.scene.clip_names();
        let idx = self
            .scene
            .actions
            .iter()
            .position(|a| a.eq_ignore_ascii_case(&lower))
            .or_else(|| names.iter().position(|n| n.eq_ignore_ascii_case(&lower)))
            .or_else(|| {
                names
                    .iter()
                    .position(|n| n.to_ascii_lowercase().ends_with(&lower))
            })?;
        Some(self.scene.clip_end(idx) / TICKS_PER_SECOND)
    }

    fn set_motion(&mut self, motion: &str) -> bool {
        let lower = motion.to_ascii_lowercase();
        let names = self.scene.clip_names();
        let found = self
            .scene
            .actions
            .iter()
            .position(|a| a.eq_ignore_ascii_case(&lower))
            .or_else(|| names.iter().position(|n| n.eq_ignore_ascii_case(&lower)))
            .or_else(|| {
                names
                    .iter()
                    .position(|n| n.to_ascii_lowercase().ends_with(&lower))
            })
            .or_else(|| {
                names
                    .iter()
                    .position(|n| n.to_ascii_lowercase().contains(&lower))
            });
        if let Some(idx) = found {
            self.clip = Some(idx);
            self.blend_out = false;
            true
        } else {
            false
        }
    }
}

/// Whether a clip with `new` tracks is a layer for one with `playing` tracks. The game's
/// layers have 1 to 7 tracks and its full-body clips 40 or more; props have a handful in all.
fn is_partial(new: usize, playing: usize) -> bool {
    new * 4 < playing
}

/// Rotates model-space vertices (facing +Z) to `facing` around Y and moves them to `pos`.
pub fn place(batches: Vec<Vec<GpuVertex>>, pos: [f32; 3], facing: f32) -> Vec<Vec<GpuVertex>> {
    let (s, c) = facing.sin_cos();
    let turn = |v: [f32; 3]| [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c];
    batches
        .into_iter()
        .map(|batch| {
            batch
                .into_iter()
                .map(|v| {
                    let p = turn(v.position);
                    GpuVertex {
                        position: [p[0] + pos[0], p[1] + pos[1], p[2] + pos[2]],
                        normal: turn(v.normal),
                        ..v
                    }
                })
                .collect()
        })
        .collect()
}

/// Applies `scale`, `rot`, and translation `pos` to model-space vertices.
pub fn place_transform(
    batches: Vec<Vec<GpuVertex>>,
    pos: [f32; 3],
    rot: glam::Quat,
    scale: [f32; 3],
) -> Vec<Vec<GpuVertex>> {
    let sc = glam::Vec3::from(scale);
    let tr = glam::Vec3::from(pos);
    batches
        .into_iter()
        .map(|batch| {
            batch
                .into_iter()
                .map(|v| {
                    let p = rot * (glam::Vec3::from(v.position) * sc) + tr;
                    let n = (rot * glam::Vec3::from(v.normal)).normalize_or_zero();
                    GpuVertex {
                        position: p.to_array(),
                        normal: n.to_array(),
                        ..v
                    }
                })
                .collect()
        })
        .collect()
}

/// Loads a character/object `.DBL` by model path or stem (case-insensitive) for cutscenes.
pub fn load_model_scene(root: &Path, spec: &str) -> Option<(String, Rc<Scene>)> {
    let clean = spec
        .replace('\\', "/")
        .to_ascii_lowercase()
        .trim_end_matches(".dbl")
        .trim_end_matches(".mdb")
        .to_owned();
    let stem = clean.rsplit('/').next().unwrap_or(&clean);
    for sub in ["characters", "avatars", "objects"] {
        let dir = root.join("data_dx").join(sub);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for p in entries.flatten().map(|e| e.path()) {
            let is_dbl = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dbl"));
            let matches_stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(stem));
            if is_dbl && matches_stem {
                if let Ok(bytes) = std::fs::read(&p) {
                    if let Ok(sc) = Scene::load(&bytes, None, None) {
                        let name = p
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or(stem)
                            .to_owned();
                        return Some((name, Rc::new(sc)));
                    }
                }
            }
        }
    }
    None
}

struct AnimFile {
    path: PathBuf,
    /// Lower-case names of the bones it animates.
    bones: HashSet<String>,
    /// Whether any clip is a standing idle (named `…Stance`).
    has_stance: bool,
}

fn is_stance(clip: &str) -> bool {
    clip.to_ascii_lowercase().ends_with("stance")
}

/// Every `.mdb` in the game's character/avatar/object folders, with its bone names.
fn animation_files(root: &Path) -> Vec<AnimFile> {
    let mut out = Vec::new();
    for dir in ["characters", "avatars", "objects"] {
        let Ok(entries) = std::fs::read_dir(root.join("data").join(dir)) else {
            continue;
        };
        for p in entries.flatten().map(|e| e.path()) {
            if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("mdb")) {
                continue;
            }
            let file = (|| -> Result<AnimFile> {
                let bytes = std::fs::read(&p)?;
                let dbl = Dbl::parse(&bytes)?;
                let c = dbl
                    .chunks
                    .iter()
                    .find(|c| c.kind == 0x100)
                    .ok_or_else(|| anyhow::anyhow!("no 0x100"))?;
                let set = anim::parse_animations(c.data)?;
                Ok(AnimFile {
                    path: p.clone(),
                    has_stance: set.anims.iter().any(|a| is_stance(&a.name)),
                    bones: set
                        .bones
                        .into_iter()
                        .map(|b| b.name.to_ascii_lowercase())
                        .collect(),
                })
            })();
            if let Ok(file) = file {
                out.push(file);
            }
        }
    }
    out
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

/// Words in a node name that can name its animation file: `Frog_Bass` -> `frogbass`,
/// `frog`, `bass`; `unclelazlo` -> `unclelazlo`, `lazlo`.
fn name_keys(node: &str) -> Vec<String> {
    let base = base_name(node);
    let mut keys = vec![base.replace('_', "")];
    keys.extend(base.split('_').map(str::to_string));
    for prefix in ["uncle", "aunt"] {
        if let Some(rest) = base.strip_prefix(prefix) {
            keys.push(rest.to_string());
        }
    }
    keys.retain(|k| k.len() >= 3);
    keys
}

/// How strongly an animation file's name matches a node: 2 for the whole name
/// (`frogbass.mdb` for `Frog_Bass`), 1 for a word of it (`encounterNPClazlo.mdb` for
/// `unclelazlo`), 0 otherwise.
pub fn name_match(node: &str, anim_file: &str) -> u8 {
    let stem = anim_file.to_ascii_lowercase();
    let stem = stem.trim_end_matches(".mdb");
    let stem = stem.strip_prefix("encounternpc").unwrap_or(stem);
    let keys = name_keys(node);
    if keys.first().is_some_and(|k| k == stem) {
        2
    } else if keys
        .iter()
        .any(|k| stem == k || (stem.len() >= 4 && k.starts_with(stem)))
    {
        1
    } else {
        0
    }
}

/// Loads the characters for a level's nodes. Returns the cast plus notes about any node
/// that names a character but could not be loaded (missing file, no matching animations).
///
/// The animation file is the one named after the node (see [`name_match`]) among those
/// that animate at least [`MIN_BONE_MATCH`] of the model's bones, else the one that
/// animates the most of them: many characters share bone names, so bones alone can't tell
/// Lazlo's file from Spike's. A node in `ap` (see [`ap_characters`]) uses its `.AP` model,
/// and its `mdb1` file ahead of every other whenever that file animates any of its bones.
pub fn load_cast(
    root: &Path,
    nodes: &[(String, [f32; 3], f32)],
    ap: &BTreeMap<String, ApCharacter>,
) -> (Vec<CastMember>, Vec<String>) {
    let mut notes = Vec::new();
    let wanted: Vec<_> = nodes
        .iter()
        .filter_map(|n| {
            let from_ap = ap.get(&n.0.to_ascii_lowercase());
            model_for(&n.0)
                .map(|m| (m.to_string(), None))
                .or_else(|| from_ap.map(|c| (c.model.clone(), c.mdb.as_deref())))
                .map(|(m, mdb)| (n, m, mdb))
        })
        .collect();
    if wanted.is_empty() {
        return (Vec::new(), notes);
    }
    let anims = animation_files(root);
    let dir = root.join("data_dx").join("characters");
    // Model file -> (bytes, skeleton bone names), loaded once.
    let mut models: BTreeMap<String, Option<(Vec<u8>, Vec<String>)>> = BTreeMap::new();
    // (model, animation file) -> scene, loaded once.
    let mut scenes: BTreeMap<(String, Option<usize>), Option<Rc<Scene>>> = BTreeMap::new();
    let mut cast = Vec::new();
    for (i, (node, model, ap_mdb)) in wanted.into_iter().enumerate() {
        let model = model.as_str();
        let entry = models.entry(model.to_string()).or_insert_with(|| {
            let Some(path) = find_file(&dir, &format!("{model}.dbl")) else {
                notes.push(format!("{model}: model file not found"));
                return None;
            };
            let bytes = std::fs::read(&path).ok()?;
            let bare = Scene::load(&bytes, None, None).ok()?;
            let skeleton = bare
                .skeleton
                .as_ref()
                .map(|s| s.iter().map(|b| b.name.to_ascii_lowercase()).collect())
                .unwrap_or_default();
            Some((bytes, skeleton))
        });
        let Some((bytes, skeleton)) = entry.as_ref() else {
            continue;
        };
        let file_name = |a: usize| {
            anims[a]
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        // Rank: the `.AP` `mdb1` file, then named after the node or model (`dimitri` uses
        // Spike's), then has a stance clip, then bone coverage.
        let pick = anims
            .iter()
            .enumerate()
            .map(|(a, f)| {
                let name = file_name(a);
                let named = if ap_mdb.is_some_and(|m| m.eq_ignore_ascii_case(&name)) {
                    3
                } else {
                    name_match(&node.0, &name).max(name_match(model, &name))
                };
                (a, bone_match(skeleton, &f.bones), named, f.has_stance)
            })
            // The game names the `.AP` file itself; kid skeletons carry many helper bones no
            // clip drives (`ol …`, `unscale …`), so it may cover less than the minimum.
            .filter(|&(_, score, named, _)| score >= MIN_BONE_MATCH || (named == 3 && score > 0.0))
            .max_by(|x, y| (x.2, x.3, x.1).partial_cmp(&(y.2, y.3, y.1)).unwrap())
            .map(|(a, score, _, _)| (a, score));
        if pick.is_none() && !skeleton.is_empty() {
            notes.push(format!(
                "{}: no animation file fits {model}; shown unanimated",
                node.0
            ));
        }
        let scene = scenes
            .entry((model.to_string(), pick.map(|p| p.0)))
            .or_insert_with(|| {
                let mdb = pick.and_then(|(a, _)| std::fs::read(&anims[a].path).ok());
                Scene::load(bytes, mdb.as_deref(), None).ok().map(Rc::new)
            })
            .clone();
        let Some(scene) = scene else {
            notes.push(format!("{}: {model} failed to load", node.0));
            continue;
        };
        let anim_file = pick.map_or_else(
            || "none".to_string(),
            |(a, score)| format!("{} ({:.0}% of bones)", file_name(a), score * 100.0),
        );
        // Idle: the STANCE action, else a clip named `…Stance`, else one named like an idle;
        // with none, the bind pose.
        let names = scene.clip_names();
        let clip = scene
            .find_action("STANCE")
            .or_else(|| names.iter().position(|n| is_stance(n)))
            .or_else(|| {
                names
                    .iter()
                    .position(|n| n.to_ascii_lowercase().contains("idle"))
            });
        let anim_file = match clip {
            Some(c) => format!("{anim_file}, clip {}", scene.clip_names()[c]),
            None => anim_file,
        };
        cast.push(CastMember {
            node: node.0.clone(),
            model: model.to_string(),
            anim_file,
            pos: node.1,
            facing: node.2,
            scene,
            clip,
            phase: i as f32 * 37.0,
            hidden: false,
            looping: true,
            start_time: None,
            overlay: None,
            actor_handle: None,
            blend_out: false,
            base: None,
        });
    }
    (cast, notes)
}

fn find_rel_ci(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut cur = base.to_path_buf();
    for seg in rel.replace('\\', "/").split('/').filter(|s| !s.is_empty()) {
        let found = std::fs::read_dir(&cur)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(seg))
            })?;
        cur = found;
    }
    cur.is_file().then_some(cur)
}

/// Loads one animated prop (`ActorLoadMotion`) from its placeholder `.dbl` and `.mdb`.
pub fn load_prop_member(
    root: &Path,
    node: &str,
    model_rel: &str,
    mdb_rel: &str,
    pos: [f32; 3],
    facing: f32,
) -> Option<CastMember> {
    let dbl_path = find_rel_ci(&root.join("data_dx"), model_rel)?;
    let mdb_path = find_rel_ci(&root.join("data"), mdb_rel)?;
    let dbl_bytes = std::fs::read(&dbl_path).ok()?;
    let mdb_bytes = std::fs::read(&mdb_path).ok()?;
    let scene = Rc::new(Scene::load(&dbl_bytes, Some(&mdb_bytes), None).ok()?);
    let clip = if !scene.clip_names().is_empty() {
        Some(0)
    } else {
        None
    };
    Some(CastMember {
        node: node.to_owned(),
        model: model_rel.to_owned(),
        anim_file: mdb_rel.to_owned(),
        pos,
        facing,
        scene,
        clip,
        phase: 0.0,
        hidden: false,
        looping: false,
        start_time: None,
        overlay: None,
        actor_handle: None,
        blend_out: false,
        base: None,
    })
}

/// Moves `a` towards `b` by weight `w` (positions and normals), batch by batch. A linear
/// stand-in for the engine's channel blend; batches that differ in size are left alone.
fn blend_poses(a: &mut [Vec<GpuVertex>], b: &[Vec<GpuVertex>], w: f32) {
    for (va, vb) in a.iter_mut().zip(b) {
        if va.len() != vb.len() {
            continue;
        }
        for (x, y) in va.iter_mut().zip(vb) {
            for k in 0..3 {
                x.position[k] += (y.position[k] - x.position[k]) * w;
                x.normal[k] += (y.normal[k] - x.normal[k]) * w;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_names_map_to_models() {
        assert_eq!(base_name("zumzat_3"), "zumzat");
        assert_eq!(base_name("spike1"), "spike");
        assert_eq!(base_name("Frog_Gen2"), "frog_gen");
        assert_eq!(model_for("dimitri2"), Some("spike_hi"));
        assert_eq!(model_for("Frog_Piano"), Some("Frankie_Hi"));
        assert_eq!(model_for("unclelazlo"), Some("Lazlo_Hi"));
        assert_eq!(model_for("WalkTrigger_lazlo"), None);
        assert_eq!(model_for("cannon3"), None);
    }

    #[test]
    fn only_clips_for_a_few_bones_are_layers() {
        assert!(is_partial(7, 48)); // a weight shift over a stance
        assert!(!is_partial(54, 48)); // talking replaces the stance
        assert!(!is_partial(1, 1)); // a door's two clips
        assert!(!is_partial(48, 7));
    }

    #[test]
    fn ap_sections_name_the_people_models() {
        let ap = mtr_formats::ap::ApFile::parse(
            "[NPC_Girl_C3]\nclass=compActor\nai=human.sx\n\
             model_name=characters/GenericGirlC_low.dbl\nmdb1=characters\\humangirl.mdb\n\
             [sciencegeek1]\nai=Human.sx\nmodel_name=characters\\GenericBoygeek_A_low.dbl\n\
             [BHGSpawner]\nai=Spawner.sx\nst1/ai=bowlerhat.sx\n\
             st1/model_name=characters/BowlerHatGuy_low.DBL\n\
             [ant1]\nai=armyant.sx\nmodel_name=characters/ant_army1.dbl\n\
             [cup]\nai=human.sx\nmodel_name=objects/cup.dbl\n",
        )
        .unwrap();
        let people = ap_characters(&ap);
        assert_eq!(
            people.get("npc_girl_c3"),
            Some(&ApCharacter {
                model: "GenericGirlC_low".into(),
                mdb: Some("humangirl.mdb".into()),
            })
        );
        assert_eq!(
            people.get("sciencegeek1"),
            Some(&ApCharacter {
                model: "GenericBoygeek_A_low".into(),
                mdb: None,
            })
        );
        // Spawned actors (`st1/…`), enemies and non-character models are left out.
        assert_eq!(people.len(), 2);
    }

    #[test]
    fn bone_match_is_the_share_of_skeleton_bones_animated() {
        let skel: Vec<String> = ["main", "body", "head", "tail"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let anim: HashSet<String> = ["main", "body", "head", "wing"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(bone_match(&skel, &anim), 0.75);
        assert_eq!(bone_match(&[], &anim), 0.0);
    }

    #[test]
    fn blend_out_moves_towards_the_base_pose() {
        let v = |x: f32| GpuVertex {
            position: [x, 0.0, 0.0],
            uv: [0.0; 2],
            color: [1.0; 4],
            normal: [0.0, 1.0, 0.0],
            lit: 1.0,
            fog: 1.0,
        };
        let mut a = vec![vec![v(0.0), v(2.0)], vec![v(5.0)]];
        let b = vec![vec![v(4.0), v(2.0)], vec![v(1.0), v(1.0)]];
        blend_poses(&mut a, &b, 0.25);
        assert_eq!(a[0][0].position[0], 1.0);
        assert_eq!(a[0][1].position[0], 2.0);
        // batch sizes differ: left alone
        assert_eq!(a[1][0].position[0], 5.0);
    }

    #[test]
    fn animation_files_named_after_the_node_win() {
        assert_eq!(name_match("Frog_Bass", "frogbass.mdb"), 2);
        assert_eq!(name_match("Frog_Bass", "frog.mdb"), 1);
        assert_eq!(name_match("unclelazlo", "encounterNPClazlo.mdb"), 1);
        assert_eq!(name_match("grandpabud", "grandpa.mdb"), 1);
        assert_eq!(name_match("spike2", "spike.mdb"), 2);
        assert_eq!(name_match("franny", "spike.mdb"), 0);
    }
}
