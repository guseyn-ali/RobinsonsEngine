//! Skeletal animation: `.mdb` files (same container as `.dbl`, tag `DB`), chunk `0x100`
//! (animations) and chunk `0x102` (named actions).
//!
//! Every pointer in chunk `0x100` is self-relative: the stored `i32` with its low two
//! bits cleared (they are always `0b11`) is added to the pointer's own position + 4.
//!
//! ```text
//! Chunk 0x100
//!   0x00 u16 anim_count   u16 bone_count
//!   0x04 u32 7
//!   0x08 ptr bones                         bone_count × 56-byte AnimBone
//!   0x0C ptr anims[anim_count]
//!
//! AnimBone (56 bytes)
//!   0x00 char[16] name     matches skeleton bone names (case-insensitive, same truncation)
//!   0x10 u32 flags         equals the skeleton bone's group byte in the samples checked
//!   0x14 f32[3][3] rest    local rest rotation, identical to the skeleton's
//!                          bind × inverse(parent bind)
//!
//! Animation
//!   0x00 char[16] name     truncated to the last 15 characters
//!   0x10 u16 duration      in frames; key times run to ~10 × duration
//!   0x12 u16 track_count
//!   0x14 u32, 0x18 u32     unknown
//!   0x1C NUL-terminated strings: key, value, key, value, …, then an empty string
//!        ("MotionRate", "CameraPelvisModeOffFrame", …)
//!   then, 4-byte aligned, track_count × 12-byte Track:
//!     u32 mask               bit 0-2 translation xyz, 3-5 scale xyz, 6-9 rotation quaternion xyzw
//!     ptr bone               into the bone table
//!     ptr channels           popcount(mask) × 12-byte Channel, in bit order
//!
//! Channel
//!   u32 key_count
//!   ptr keys               key_count × {u16 time, i16 value}
//!   f32 scale              value = i16 × scale; when key_count = 0, the constant value
//! ```

use thiserror::Error;

pub const BONE_SIZE: usize = 56;

#[derive(Debug, Error)]
pub enum AnimError {
    #[error("read past end of chunk at {0:#x}")]
    Eof(usize),
    #[error("pointer at {at:#x} has low bits {bits:#b} (expected 0b11)")]
    PointerBits { at: usize, bits: u32 },
    #[error("animation {anim} track {track}: bone pointer {target:#x} is not a bone record")]
    BonePointer {
        anim: usize,
        track: usize,
        target: usize,
    },
    #[error("animation {anim} track {track}: mask {mask:#x} uses unknown bits")]
    Mask {
        anim: usize,
        track: usize,
        mask: u32,
    },
    #[error("animation {anim}: key times are not increasing")]
    KeyOrder { anim: usize },
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes(&self, o: usize, n: usize) -> Result<&[u8], AnimError> {
        self.0
            .get(o..o.checked_add(n).ok_or(AnimError::Eof(o))?)
            .ok_or(AnimError::Eof(o))
    }
    fn u16(&self, o: usize) -> Result<u16, AnimError> {
        Ok(u16::from_le_bytes(self.bytes(o, 2)?.try_into().unwrap()))
    }
    fn i16(&self, o: usize) -> Result<i16, AnimError> {
        Ok(i16::from_le_bytes(self.bytes(o, 2)?.try_into().unwrap()))
    }
    fn u32(&self, o: usize) -> Result<u32, AnimError> {
        Ok(u32::from_le_bytes(self.bytes(o, 4)?.try_into().unwrap()))
    }
    fn f32(&self, o: usize) -> Result<f32, AnimError> {
        Ok(f32::from_bits(self.u32(o)?))
    }
    /// Resolves the self-relative pointer stored at `at`.
    fn ptr(&self, at: usize) -> Result<usize, AnimError> {
        let v = self.u32(at)?;
        if v & 3 != 3 {
            return Err(AnimError::PointerBits { at, bits: v & 3 });
        }
        let target = (at as i64 + 4 + (v & !3) as i32 as i64) as usize;
        if target > self.0.len() {
            return Err(AnimError::Eof(target));
        }
        Ok(target)
    }
    fn name16(&self, o: usize) -> Result<String, AnimError> {
        let b = self.bytes(o, 16)?;
        let n = b.iter().position(|&c| c == 0).unwrap_or(16);
        Ok(String::from_utf8_lossy(&b[..n]).into_owned())
    }
    fn cstr(&self, o: usize) -> Result<(String, usize), AnimError> {
        let rest = self.0.get(o..).ok_or(AnimError::Eof(o))?;
        let n = rest.iter().position(|&c| c == 0).ok_or(AnimError::Eof(o))?;
        Ok((String::from_utf8_lossy(&rest[..n]).into_owned(), o + n + 1))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnimBone {
    pub name: String,
    pub flags: u32,
    pub rest: [[f32; 3]; 3],
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Channel {
    /// The mask bit is clear: use the default (0 translation, 1 scale, identity rotation).
    #[default]
    Absent,
    Constant(f32),
    /// (time, value) pairs, times strictly increasing from 0.
    Keys(Vec<(u16, f32)>),
}

impl Channel {
    /// Linearly interpolated value at `time` (held after the last key).
    pub fn sample(&self, time: f32, default: f32) -> f32 {
        match self {
            Channel::Absent => default,
            Channel::Constant(v) => *v,
            Channel::Keys(keys) => {
                let i = keys.partition_point(|&(t, _)| (t as f32) <= time);
                match (i.checked_sub(1).map(|j| keys[j]), keys.get(i)) {
                    (Some((t0, v0)), Some(&(t1, v1))) => {
                        let f = (time - t0 as f32) / (t1 as f32 - t0 as f32);
                        v0 + (v1 - v0) * f
                    }
                    (Some((_, v)), None) => v,
                    (None, Some(&(_, v))) => v,
                    (None, None) => default,
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    /// Index into [`AnimSet::bones`].
    pub bone: usize,
    pub mask: u32,
    /// Translation xyz, scale xyz, rotation xyzw: indexed by mask bit.
    pub channels: [Channel; 10],
}

/// A sampled local transform.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// `None` when the track leaves translation alone (keep the bind translation).
    pub translation: Option<[f32; 3]>,
    pub scale: [f32; 3],
    /// `None` when the track leaves rotation alone.
    pub rotation: Option<[f32; 4]>,
}

impl Track {
    pub fn sample(&self, time: f32) -> Pose {
        let c = |i: usize, d: f32| self.channels[i].sample(time, d);
        let has = |bits: u32| self.mask & bits != 0;
        let rotation = has(0x3C0).then(|| {
            let q = [c(6, 0.0), c(7, 0.0), c(8, 0.0), c(9, 1.0)];
            let n = (q.iter().map(|v| v * v).sum::<f32>()).sqrt();
            if n > 0.0 {
                q.map(|v| v / n)
            } else {
                [0.0, 0.0, 0.0, 1.0]
            }
        });
        Pose {
            translation: has(0x7).then(|| [c(0, 0.0), c(1, 0.0), c(2, 0.0)]),
            scale: [c(3, 1.0), c(4, 1.0), c(5, 1.0)],
            rotation,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    pub name: String,
    pub duration: u16,
    pub unknown_14: u32,
    pub unknown_18: u32,
    pub properties: Vec<(String, String)>,
    pub tracks: Vec<Track>,
}

impl Animation {
    /// The last key time across all tracks (key time units).
    pub fn end_time(&self) -> u16 {
        self.tracks
            .iter()
            .flat_map(|t| t.channels.iter())
            .filter_map(|c| match c {
                Channel::Keys(k) => k.last().map(|&(t, _)| t),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnimSet {
    pub bones: Vec<AnimBone>,
    pub anims: Vec<Animation>,
}

/// Parses an `.mdb` chunk `0x100`.
pub fn parse_animations(data: &[u8]) -> Result<AnimSet, AnimError> {
    let r = Reader(data);
    let anim_count = r.u16(0)? as usize;
    let bone_count = r.u16(2)? as usize;
    let bones_at = r.ptr(8)?;
    let bones = (0..bone_count)
        .map(|b| {
            let o = bones_at + b * BONE_SIZE;
            let mut rest = [[0.0; 3]; 3];
            for (i, row) in rest.iter_mut().enumerate() {
                for (j, v) in row.iter_mut().enumerate() {
                    *v = r.f32(o + 20 + (i * 3 + j) * 4)?;
                }
            }
            Ok(AnimBone {
                name: r.name16(o)?,
                flags: r.u32(o + 16)?,
                rest,
            })
        })
        .collect::<Result<Vec<_>, AnimError>>()?;

    let mut anims = Vec::with_capacity(anim_count);
    for a in 0..anim_count {
        let at = r.ptr(12 + 4 * a)?;
        let track_count = r.u16(at + 0x12)? as usize;
        let mut properties = Vec::new();
        let mut o = at + 0x1C;
        loop {
            let (key, next) = r.cstr(o)?;
            o = next;
            if key.is_empty() {
                break;
            }
            let (value, next) = r.cstr(o)?;
            o = next;
            properties.push((key, value));
        }
        let tracks_at = (o + 3) & !3;
        let mut tracks = Vec::with_capacity(track_count);
        for t in 0..track_count {
            let tr = tracks_at + t * 12;
            let mask = r.u32(tr)?;
            if mask & !0x3FF != 0 {
                return Err(AnimError::Mask {
                    anim: a,
                    track: t,
                    mask,
                });
            }
            let bone_at = r.ptr(tr + 4)?;
            let rel = bone_at.wrapping_sub(bones_at);
            if rel % BONE_SIZE != 0 || rel / BONE_SIZE >= bone_count {
                return Err(AnimError::BonePointer {
                    anim: a,
                    track: t,
                    target: bone_at,
                });
            }
            let chans_at = r.ptr(tr + 8)?;
            let mut channels: [Channel; 10] = Default::default();
            let mut slot = 0;
            for (bit, ch) in channels.iter_mut().enumerate() {
                if mask >> bit & 1 == 0 {
                    continue;
                }
                let cd = chans_at + slot * 12;
                slot += 1;
                let count = r.u32(cd)? as usize;
                let scale = r.f32(cd + 8)?;
                *ch = if count == 0 {
                    Channel::Constant(scale)
                } else {
                    let keys_at = r.ptr(cd + 4)?;
                    let keys = (0..count)
                        .map(|k| {
                            Ok((
                                r.u16(keys_at + 4 * k)?,
                                r.i16(keys_at + 4 * k + 2)? as f32 * scale,
                            ))
                        })
                        .collect::<Result<Vec<_>, AnimError>>()?;
                    if keys.windows(2).any(|w| w[1].0 <= w[0].0) {
                        return Err(AnimError::KeyOrder { anim: a });
                    }
                    Channel::Keys(keys)
                };
            }
            tracks.push(Track {
                bone: rel / BONE_SIZE,
                mask,
                channels,
            });
        }
        anims.push(Animation {
            name: r.name16(at)?,
            duration: r.u16(at + 0x10)?,
            unknown_14: r.u32(at + 0x14)?,
            unknown_18: r.u32(at + 0x18)?,
            properties,
            tracks,
        });
    }
    Ok(AnimSet { bones, anims })
}

/// Parses an `.mdb` chunk `0x102`: `u32 count, u32 id[count]`, then `count` NUL-terminated
/// action names ("STANCE", "FLY_LOOP", …). How ids map to animations is not known yet.
pub fn parse_action_names(data: &[u8]) -> Result<Vec<(u32, String)>, AnimError> {
    let r = Reader(data);
    let count = r.u32(0)? as usize;
    let mut o = 4 + count * 4;
    (0..count)
        .map(|i| {
            let (name, next) = r.cstr(o)?;
            o = next;
            Ok((r.u32(4 + i * 4)?, name))
        })
        .collect()
}

/// Rotation matrix for quaternion `[x, y, z, w]`, row-vector convention
/// (`D3DXMatrixRotationQuaternion`). Pass `conjugate` to get the transpose.
pub fn quat_to_mat3(q: [f32; 4], conjugate: bool) -> [[f32; 3]; 3] {
    let [x, y, z, w] = q;
    let w = if conjugate { -w } else { w };
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + z * w),
            2.0 * (x * z - y * w),
        ],
        [
            2.0 * (x * y - z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + x * w),
        ],
        [
            2.0 * (x * z + y * w),
            2.0 * (y * z - x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

/// The unit quaternion (w >= 0) of a rotation matrix; inverse of [`quat_to_mat3`].
pub fn mat3_to_quat(m: &[[f32; 3]; 3]) -> [f32; 4] {
    let (a, b, c) = (m[0][0], m[1][1], m[2][2]);
    // Start from the largest component, so nothing is divided by a value near zero.
    let q = if a + b + c > 0.0 {
        [
            m[1][2] - m[2][1],
            m[2][0] - m[0][2],
            m[0][1] - m[1][0],
            1.0 + a + b + c,
        ]
    } else if a >= b && a >= c {
        [
            1.0 + a - b - c,
            m[0][1] + m[1][0],
            m[0][2] + m[2][0],
            m[1][2] - m[2][1],
        ]
    } else if b >= c {
        [
            m[0][1] + m[1][0],
            1.0 - a + b - c,
            m[1][2] + m[2][1],
            m[2][0] - m[0][2],
        ]
    } else {
        [
            m[0][2] + m[2][0],
            m[1][2] + m[2][1],
            1.0 - a - b + c,
            m[0][1] - m[1][0],
        ]
    };
    let len = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    let len = if q[3] < 0.0 { -len } else { len };
    q.map(|v| v / len)
}

/// `q` turned only part of the way: the same axis, `share` of the angle.
fn part_of_turn(q: [f32; 4], share: f32) -> [f32; 4] {
    let sin = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt();
    if sin < 1e-6 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let half = sin.atan2(q[3]) * share;
    let k = half.sin() / sin;
    [q[0] * k, q[1] * k, q[2] * k, half.cos()]
}

/// Turns the helper bones (`ol calfleft-40`, `olxyz bicepleft`): each takes a share of
/// another bone's rotation, about its own bind position. `Wilbur.exe` does this at
/// `0x4c71d0`, with rotations measured from the bind pose along the *model's* axes.
/// Sleeves, elbows and knees are skinned to these bones.
fn follow(skeleton: &[crate::skeleton::Bone], locals: &mut [Mat4]) {
    let parent = |i: usize| skeleton.get(skeleton[i].parent as usize);
    let turn = |i: usize, locals: &[Mat4]| -> [f32; 4] {
        let Some(p) = parent(i).filter(|_| i != 0) else {
            return [0.0, 0.0, 0.0, 1.0];
        };
        let m = mat4_mul(&mat4_mul(&skeleton[i].inverse_bind, &locals[i]), &p.bind);
        let unit = [0, 1, 2].map(|r| {
            let len = (0..3).map(|c| m[r][c] * m[r][c]).sum::<f32>().sqrt();
            [0, 1, 2].map(|c| m[r][c] / len.max(1e-6))
        });
        mat3_to_quat(&unit)
    };
    for (i, b) in skeleton.iter().enumerate() {
        let Some(p) = parent(i).filter(|_| i != 0 && b.is_follower()) else {
            continue;
        };
        let q = turn(b.follows as usize, locals);
        let share = b.percent.map(|v| v as f32 / 100.0);
        let rot = if b.per_axis {
            let q = [q[0] * share[0], q[1] * share[1], q[2] * share[2], q[3]];
            let len = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
            quat_to_mat3(q.map(|v| v / len), false)
        } else {
            let first = quat_to_mat3(part_of_turn(q, share[0]), false);
            if b.percent[1] > 0 && b.follows_too != 0 {
                let too = turn(b.follows_too as usize, locals);
                let too = quat_to_mat3(part_of_turn(too, share[1]), false);
                [0, 1, 2].map(|r| [0, 1, 2].map(|c| (0..3).map(|k| too[r][k] * first[k][c]).sum()))
            } else {
                first
            }
        };
        let pivot = b.position();
        let mut about = [[0.0; 4]; 4];
        for c in 0..3 {
            for r in 0..3 {
                about[r][c] = rot[r][c];
            }
            about[3][c] = pivot[c] - (0..3).map(|r| pivot[r] * rot[r][c]).sum::<f32>();
        }
        about[3][3] = 1.0;
        locals[i] = mat4_mul(&mat4_mul(&b.bind, &about), &p.inverse_bind);
    }
}

pub type Mat4 = [[f32; 4]; 4];

/// `a × b` for row-vector 4×4 matrices.
pub fn mat4_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut o = [[0.0; 4]; 4];
    for (i, row) in o.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    o
}

/// A skeleton posed by an animation.
#[derive(Debug, Clone)]
pub struct Posed {
    /// Bone -> model space, one per skeleton bone (row-vector convention).
    pub world: Vec<Mat4>,
    /// Skeleton bones that had a track in the animation.
    pub matched: usize,
}

impl Posed {
    pub fn positions(&self) -> Vec<[f32; 3]> {
        self.world
            .iter()
            .map(|w| [w[3][0], w[3][1], w[3][2]])
            .collect()
    }
}

/// The key a bone is matched by: its name lower-cased and cut to 15 characters. Skeleton
/// bone names (chunk `0x23`) are stored lower-case and at most 15 characters long
/// (`unscale thighle`), while animation bone names keep their case and run to 16
/// (`lowereyelid1Righ`), so whole-name matching misses bones. With this key a cutscene
/// clip such as `ar_001.cut`'s Wilbur drives 156 of its 193 bones instead of 141.
pub fn bone_key(name: &str) -> String {
    name.chars().take(15).collect::<String>().to_lowercase()
}

/// The uncut name of bone `i` when another bone of the skeleton has the same one.
///
/// The cut to 15 characters makes `LipsCornerRight1` and `LipsCornerRight2` the same, but
/// their twins on the left keep the digit. The bone mirrored across the body gives it back;
/// with no such twin (both sides cut), the bones are numbered in skeleton order (a guess).
fn full_name(skeleton: &[crate::skeleton::Bone], i: usize) -> Option<String> {
    let bone = &skeleton[i];
    let same = |b: &crate::skeleton::Bone| b.name == bone.name;
    if skeleton.iter().filter(|b| same(b)).count() < 2 {
        return None;
    }
    let off_mirror = |b: &crate::skeleton::Bone| {
        let (p, q) = (bone.bind[3], b.bind[3]);
        (p[0] + q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)
    };
    let twin = skeleton
        .iter()
        .map(|b| (b, b.name.replace("left", "right")))
        .filter(|(b, n)| !same(b) && n.len() > bone.name.len() && n.starts_with(&bone.name))
        .min_by(|a, b| off_mirror(a.0).total_cmp(&off_mirror(b.0)));
    Some(match twin {
        Some((_, name)) => name,
        None => {
            let nth = skeleton[..=i].iter().filter(|b| same(b)).count();
            format!("{}{nth}", bone.name)
        }
    })
}

/// Poses `skeleton` with `anim` at key time `time`.
///
/// Tracks are matched to skeleton bones by [`bone_key`] (case-insensitive, first 15 characters),
/// and by `full_name` where that leaves two bones with one name. Keys are offsets from
/// the rest pose: a bone's local transform is `scale × R(anim quaternion) × R(rest)`
/// with translation `rest + anim translation × R(rest)`, where "rest" is the bind-local transform
/// `bind × inverse(parent bind)`. Confirmed visually on Wilbur's stance and walk: the
/// transposed quaternion and the reversed multiplication order both give broken poses.
/// Bones without a track keep their bind-local transform.
pub fn pose(
    skeleton: &[crate::skeleton::Bone],
    set: &AnimSet,
    anim: &Animation,
    time: f32,
) -> Posed {
    pose_layers(skeleton, set, &[(anim, time)])
}

/// Poses `skeleton` with several animations at once, each at its own time. A bone takes
/// the last layer that has a track for it, so a clip with a few tracks (a weight shift,
/// a head turn) moves only its own bones over a full-body one.
pub fn pose_layers(
    skeleton: &[crate::skeleton::Bone],
    set: &AnimSet,
    layers: &[(&Animation, f32)],
) -> Posed {
    use std::collections::HashMap;
    // By key, then by full name; a later layer replaces an earlier one's track.
    type Named<'a> = Vec<(String, (&'a Track, f32))>;
    let mut tracks: HashMap<String, Named> = HashMap::new();
    for &(anim, time) in layers {
        for t in &anim.tracks {
            let name = &set.bones[t.bone].name;
            let named = tracks.entry(bone_key(name)).or_default();
            let name = name.to_lowercase();
            named.retain(|(n, _)| *n != name);
            named.push((name, (t, time)));
        }
    }
    let track_of = |i: usize| {
        let named = tracks.get(&bone_key(&skeleton[i].name))?;
        let full = (named.len() > 1).then(|| full_name(skeleton, i)).flatten();
        let exact = full.and_then(|f| named.iter().find(|(n, _)| *n == f));
        exact.or(named.last()).map(|(_, t)| *t)
    };
    let n = skeleton.len();
    let parent_of = |i: usize| -> Option<usize> {
        let p = skeleton[i].parent as usize;
        (i != 0 && p != i && p < n).then_some(p)
    };
    let mut matched = 0;
    let mut locals: Vec<Mat4> = (0..n)
        .map(|i| {
            let rest = match parent_of(i) {
                Some(p) => mat4_mul(&skeleton[i].bind, &skeleton[p].inverse_bind),
                None => skeleton[i].bind,
            };
            let Some((track, time)) = track_of(i) else {
                return rest;
            };
            matched += 1;
            let p = track.sample(time);
            let rest_rot = [0, 1, 2].map(|r| [rest[r][0], rest[r][1], rest[r][2]]);
            let rot = match p.rotation {
                Some(q) => {
                    let a = quat_to_mat3(q, false);
                    [0, 1, 2].map(|i| {
                        [0, 1, 2].map(|j| (0..3).map(|k| a[i][k] * rest_rot[k][j]).sum::<f32>())
                    })
                }
                None => rest_rot,
            };
            // Along the bone's own rest axes, not its parent's.
            let d = p.translation.unwrap_or([0.0; 3]);
            let d = [0, 1, 2].map(|c| (0..3).map(|r| d[r] * rest_rot[r][c]).sum::<f32>());
            let mut m = [[0.0; 4]; 4];
            for r in 0..3 {
                for c in 0..3 {
                    m[r][c] = rot[r][c] * p.scale[r];
                }
            }
            m[3] = [rest[3][0] + d[0], rest[3][1] + d[1], rest[3][2] + d[2], 1.0];
            m
        })
        .collect();
    follow(skeleton, &mut locals);

    // world = local × parent world. Parents may come after children, so walk each chain
    // up to an already-solved bone (or the root); the length cap stops malformed cycles.
    let mut world: Vec<Option<Mat4>> = vec![None; n];
    for start in 0..n {
        let mut chain = vec![start];
        while let Some(p) = parent_of(*chain.last().unwrap()) {
            chain.push(p);
            if world[p].is_some() || chain.len() > n {
                break;
            }
        }
        let mut above: Option<Mat4> = None;
        for &i in chain.iter().rev() {
            let w = match (world[i], above) {
                (Some(w), _) => w,
                (None, Some(pw)) => mat4_mul(&locals[i], &pw),
                (None, None) => locals[i],
            };
            world[i] = Some(w);
            above = Some(w);
        }
    }
    Posed {
        world: world.into_iter().map(|w| w.unwrap()).collect(),
        matched,
    }
}

#[cfg(test)]
mod bone_key_tests {
    use super::bone_key;

    #[test]
    fn bone_key_ignores_case_and_15_char_truncation() {
        // A 16-character animation name matches the skeleton's 15-character copy.
        assert_eq!(bone_key("lowereyelid1Righ"), bone_key("lowereyelid1rig"));
        assert_eq!(bone_key("Spine1"), "spine1");
        assert_ne!(bone_key("cheek1Right"), bone_key("cheek1left"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_keys_reproduce_the_bind_pose() {
        use crate::skeleton::Bone;
        let bone = |name: &str, world_t: [f32; 3]| {
            let mut bind = [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ];
            bind[3][..3].copy_from_slice(&world_t);
            let mut inverse_bind = bind;
            inverse_bind[3][..3].copy_from_slice(&world_t.map(|v| -v));
            Bone {
                name: name.into(),
                bind,
                inverse_bind,
                first_child: 0,
                parent: 0,
                group: 0,
                percent: [0; 3],
                per_axis: false,
                follows: 0,
                follows_too: 0,
                sphere: [0.0; 4],
                unknown_84: 0,
                unknown_8a: 0,
                unknown_c0: 0,
            }
        };
        let skel = vec![bone("main", [0.0; 3]), bone("head", [0.0, 1.5, 0.0])];
        let set = parse_animations(&build()).unwrap();
        // At t=0 the "spin" track's quaternion is identity, so the bind pose comes back.
        let posed = pose(&skel, &set, &set.anims[0], 0.0);
        assert_eq!(posed.matched, 1);
        assert_eq!(posed.positions(), vec![[0.0; 3], [0.0, 1.5, 0.0]]);
        // At t=40 the head turns about Z: the joint stays put, its frame rotates.
        let posed = pose(&skel, &set, &set.anims[0], 40.0);
        assert_eq!(posed.positions()[1], [0.0, 1.5, 0.0]);
        assert!(posed.world[1][0][1].abs() > 0.5);
    }

    #[test]
    fn keys_move_a_bone_along_its_own_axes() {
        use crate::skeleton::Bone;
        // Axes turned a quarter about X (y -> z, z -> -y), as on the characters' `head`
        // children; and two bones cut to one name, told apart by their twins on the left.
        let turned = |x: f32| {
            [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, -1.0, 0.0, 0.0],
                [x, 0.0, 0.0, 1.0],
            ]
        };
        let mut unit = [[0.0; 4]; 4];
        for (i, row) in unit.iter_mut().enumerate() {
            row[i] = 1.0;
        }
        let bone = |name: &str, bind: Mat4| Bone {
            name: name.into(),
            bind,
            inverse_bind: unit,
            first_child: 0,
            parent: 0,
            group: 0,
            percent: [0; 3],
            per_axis: false,
            follows: 0,
            follows_too: 0,
            sphere: [0.0; 4],
            unknown_84: 0,
            unknown_8a: 0,
            unknown_c0: 0,
        };
        let skel = [
            bone("head", unit),
            bone("lipscornerright", turned(-0.4)),
            bone("lipscornerright", turned(-0.2)),
            bone("lipscornerleft2", turned(0.4)),
            bone("lipscornerleft1", turned(0.2)),
        ];
        let mut set = parse_animations(&build()).unwrap();
        let mut tracks = Vec::new();
        for (i, (name, up)) in [("LipsCornerRight1", 1.0), ("LipsCornerRight2", 2.0)]
            .into_iter()
            .enumerate()
        {
            let mut named = set.bones[0].clone();
            named.name = name.into();
            set.bones.push(named);
            let mut channels: [Channel; 10] = std::array::from_fn(|_| Channel::Absent);
            channels[1] = Channel::Constant(up);
            tracks.push(Track {
                bone: i + 1,
                mask: 2,
                channels,
            });
        }
        set.anims[0].tracks = tracks;
        let posed = pose(&skel, &set, &set.anims[0], 0.0);
        // Up along the bone's own y is the parent's z; the outer bone is number 2.
        assert_eq!(posed.world[1][3], [-0.4, 0.0, 2.0, 1.0]);
        assert_eq!(posed.world[2][3], [-0.2, 0.0, 1.0, 1.0]);
        assert_eq!(posed.world[3][3], [0.4, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn helper_bones_take_a_share_of_the_turn() {
        use crate::skeleton::Bone;
        // An arm along X whose shoulder is at (1, 2, 0), turned 80 degrees about Z.
        let at = |x: f32, y: f32| {
            let mut m = [[0.0; 4]; 4];
            for (i, row) in m.iter_mut().enumerate() {
                row[i] = 1.0;
            }
            m[3] = [x, y, 0.0, 1.0];
            m
        };
        let bone = |bind: Mat4, parent, percent, per_axis| Bone {
            name: String::new(),
            bind,
            inverse_bind: at(-bind[3][0], -bind[3][1]),
            first_child: 0,
            parent,
            group: 0,
            percent,
            per_axis,
            follows: 1,
            follows_too: 0,
            sphere: [0.0; 4],
            unknown_84: 0,
            unknown_8a: 0,
            unknown_c0: 0,
        };
        let skel = [
            bone(at(0.0, 0.0), 0, [0; 3], false),
            bone(at(1.0, 2.0), 0, [0; 3], false),
            bone(at(1.0, 2.0), 0, [25, 0, 0], false),
            bone(at(1.0, 2.0), 0, [100, 0, 0], true),
            bone(at(1.0, 2.0), 0, [0, 0, 100], true),
        ];
        let half = 40f32.to_radians();
        let r = quat_to_mat3([0.0, 0.0, half.sin(), half.cos()], false);
        let mut locals: Vec<Mat4> = skel.iter().map(|b| b.bind).collect();
        for i in 0..3 {
            locals[1][i][..3].copy_from_slice(&r[i]);
        }
        follow(&skel, &mut locals);
        let angle = |m: &Mat4| m[0][1].atan2(m[0][0]).to_degrees();
        assert!((angle(&locals[1]) - 80.0).abs() < 0.01);
        assert!((angle(&locals[2]) - 20.0).abs() < 0.01);
        // Per axis: a turn about Z has no X part to take, but all of it is Z.
        assert!(angle(&locals[3]).abs() < 0.01);
        assert!((angle(&locals[4]) - 80.0).abs() < 0.01);
        // The helper turns in place.
        assert!((locals[2][3][0] - 1.0).abs() < 1e-5 && (locals[2][3][1] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn matrices_give_their_quaternion_back() {
        for q in [
            [0.0, 0.0, 0.0, 1.0f32],
            [0.6, 0.0, 0.0, 0.8],
            [0.0, 1.0, 0.0, 0.0],
            [0.1, 0.7, 0.7, 0.1],
            [0.5, -0.5, 0.5, 0.5],
        ] {
            let back = mat3_to_quat(&quat_to_mat3(q, false));
            for k in 0..4 {
                assert!((back[k] - q[k]).abs() < 1e-3, "{q:?} {back:?}");
            }
        }
    }

    /// Writes a self-relative pointer at `at` targeting `target`.
    fn put_ptr(d: &mut [u8], at: usize, target: usize) {
        let v = (target as i64 - at as i64 - 4) as i32 as u32 | 3;
        d[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// One bone, one animation, one track rotating about Z with two keys.
    fn build() -> Vec<u8> {
        let mut d = vec![0u8; 0x200];
        d[0..2].copy_from_slice(&1u16.to_le_bytes());
        d[2..4].copy_from_slice(&1u16.to_le_bytes());
        d[4] = 7;
        let bones = 0x10;
        put_ptr(&mut d, 8, bones);
        d[bones..bones + 4].copy_from_slice(b"head");
        for i in 0..3 {
            let o = bones + 20 + (i * 3 + i) * 4;
            d[o..o + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        let anim = bones + BONE_SIZE;
        put_ptr(&mut d, 12, anim);
        d[anim..anim + 4].copy_from_slice(b"spin");
        d[anim + 0x10..anim + 0x12].copy_from_slice(&4u16.to_le_bytes());
        d[anim + 0x12..anim + 0x14].copy_from_slice(&1u16.to_le_bytes());
        let props = b"MotionRate\x001\x00\x00";
        d[anim + 0x1C..anim + 0x1C + props.len()].copy_from_slice(props);
        let track = (anim + 0x1C + props.len() + 3) & !3;
        d[track..track + 4].copy_from_slice(&0x300u32.to_le_bytes()); // z, w
        put_ptr(&mut d, track + 4, bones);
        let chans = track + 12;
        put_ptr(&mut d, track + 8, chans);
        let keys = chans + 24;
        // z: two keys
        d[chans..chans + 4].copy_from_slice(&2u32.to_le_bytes());
        put_ptr(&mut d, chans + 4, keys);
        d[chans + 8..chans + 12].copy_from_slice(&(1.0f32 / 32768.0).to_le_bytes());
        // w: constant 1.0
        d[chans + 20..chans + 24].copy_from_slice(&1.0f32.to_le_bytes());
        let k = [(0u16, 0i16), (40u16, 16384i16)];
        for (i, (t, v)) in k.iter().enumerate() {
            d[keys + 4 * i..keys + 4 * i + 2].copy_from_slice(&t.to_le_bytes());
            d[keys + 4 * i + 2..keys + 4 * i + 4].copy_from_slice(&v.to_le_bytes());
        }
        d
    }

    #[test]
    fn parses_tracks_channels_and_properties() {
        let set = parse_animations(&build()).unwrap();
        assert_eq!(set.bones[0].name, "head");
        assert_eq!(set.bones[0].rest[1][1], 1.0);
        let a = &set.anims[0];
        assert_eq!((a.name.as_str(), a.duration), ("spin", 4));
        assert_eq!(a.properties, vec![("MotionRate".into(), "1".into())]);
        let t = &a.tracks[0];
        assert_eq!(t.bone, 0);
        assert_eq!(t.channels[9], Channel::Constant(1.0));
        assert_eq!(t.channels[8], Channel::Keys(vec![(0, 0.0), (40, 0.5)]));
        assert_eq!(a.end_time(), 40);
    }

    #[test]
    fn samples_with_interpolation_and_defaults() {
        let set = parse_animations(&build()).unwrap();
        let p = set.anims[0].tracks[0].sample(20.0);
        assert!(p.translation.is_none());
        assert_eq!(p.scale, [1.0; 3]);
        let q = p.rotation.unwrap();
        // z = 0.25, w = 1 before normalising.
        let n = (0.25f32 * 0.25 + 1.0).sqrt();
        assert!((q[2] - 0.25 / n).abs() < 1e-6 && (q[3] - 1.0 / n).abs() < 1e-6);
        // Held after the last key.
        assert_eq!(set.anims[0].tracks[0].channels[8].sample(100.0, 0.0), 0.5);
    }

    #[test]
    fn rejects_pointer_without_tag_bits() {
        let mut d = build();
        d[8] &= !3;
        assert!(matches!(
            parse_animations(&d),
            Err(AnimError::PointerBits { at: 8, .. })
        ));
    }

    #[test]
    fn identity_quaternion_is_identity_matrix() {
        let m = quat_to_mat3([0.0, 0.0, 0.0, 1.0], false);
        assert_eq!(m, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    }

    #[test]
    fn parses_action_names() {
        let mut d = Vec::new();
        for v in [3u32, 11, 16, 17] {
            d.extend(v.to_le_bytes());
        }
        d.extend(b"FLY_LOOP\0DIE1\0DIE2\0");
        assert_eq!(
            parse_action_names(&d).unwrap(),
            vec![
                (11, "FLY_LOOP".into()),
                (16, "DIE1".into()),
                (17, "DIE2".into())
            ]
        );
    }
}
