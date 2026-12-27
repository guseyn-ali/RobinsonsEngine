//! Driven-key animation: `.dbl` chunks `0x98` (animated nodes), `0x99` (curves) and `0x9A`
//! (drivers). Levels use it for things that break, fall or open on cue: the `a1_egypt`
//! collapsing pillars, crumbling floors and shattering statues.
//!
//! It is Maya's set-driven-key setup, exported: each *driver* is one number (a Maya attribute
//! such as `|DriverSets_RM003|Set14|Driver_Set14.Fall14`). Each animated scene node has a list
//! of *channels* (translate, rotate, scale, visibility); a channel reads a *curve* at its
//! driver's current value. The game moves a driver from a start to an end value over some
//! seconds (`animatedinstancecontrol.sx` → `TriggerAnimatedInstance`, with `ai/driver_name`,
//! `ai/driver_duration`, `ai/driver_start_value`, `ai/driver_end_value` from `.AP`).
//!
//! All three chunks start with `u16 count`, `u16 version` (1), then `count` × `u32` record
//! offsets from the start of the chunk. A record ends where the next one starts.
//!
//! ```text
//! 0x98 record (animated node)
//!   0x00 f32[16]  matrix          identity in every record seen
//!   0x40 u32      parent          scene node (chunk 0x60) index
//!   0x44 u32      node            scene node index that this record animates
//!   0x48 u16      8               always 8
//!   0x4A u16      flags           0x1, 0xF, 0x1F, 0x10F, 0x1DF, 0x30F… (meaning unknown)
//!   0x4C i32      -1
//!   0x50 f32      1.0
//!   0x54 f32[3]   translate       rest pose, local to the parent
//!   0x60 f32[3]   rotate          radians
//!   0x6C f32[3]   scale
//!   0x78 ..0xC0   zero
//!   0xC0 u32      channel_count
//!   0xC4 channel_count × Channel (20 bytes), padding 0xEE to the next record
//!
//! Channel
//!   0x00 u16      0
//!   0x02 u8       target          low nibble: 0 visibility, 1-3 translate x/y/z,
//!                                 4-6 rotate x/y/z, 7-9 scale x/y/z; bit 0x20 unknown
//!   0x03 u8       layer           0 or 1: a node can have two curves on one target (summed)
//!   0x04 u32      driver          index into 0x9A
//!   0x08 u32      curve           index into 0x99
//!   0x0C f32[2]   -3.39e38 twice  (unused limits?)
//!
//! 0x99 record (curve)
//!   0x00 u32      0
//!   0x04 u32      flags           0xC0 translate, 0x2C0 rotate, 0x640/0x680/0x6C0 visibility, …
//!   0x08 u32      key_count
//!   0x0C key_count × Key (28 bytes)
//!
//! Key
//!   0x00 u32      flags           bits 4-7: how the curve goes on from this key (0x20 straight
//!                                 line, 0x50 hold, anything else Hermite)
//!   0x04 f32      time            the driver value of this key
//!   0x08 f32      value
//!   0x0C f32[2]   in tangent      (dx, dy)
//!   0x14 f32[2]   out tangent     (dx, dy)
//!
//! 0x9A record (driver)
//!   0x00 f32[6]   0, 0, 100, 0, 0, 0 in every record seen
//!   0x18 char[]   Maya attribute path, NUL-terminated, padded with 0xEE
//! ```
//!
//! A node's local transform is `v · S · Rx · Ry · Rz · T` (row vectors), and its level-space
//! transform is that times its parent's: checked against the scene nodes' own matrices
//! (see `docs/formats.md`). Curves are evaluated as `Wilbur.exe` does (`0x4e2d80`): the Hermite
//! case is a 2D curve through (time, value) whose tangents are whole vectors, so the time is
//! solved for first.

use thiserror::Error;

pub const CHUNK_NODES: u16 = 0x98;
pub const CHUNK_CURVES: u16 = 0x99;
pub const CHUNK_DRIVERS: u16 = 0x9A;

const NODE_CHANNELS: usize = 0xC0;
const CHANNEL_SIZE: usize = 20;
const KEY_SIZE: usize = 28;
const DRIVER_NAME: usize = 0x18;

/// Channel targets (low nibble of [`Channel::target`]).
pub const TARGET_VISIBILITY: u8 = 0;
pub const TARGET_TRANSLATE_X: u8 = 1;
pub const TARGET_ROTATE_X: u8 = 4;
pub const TARGET_SCALE_X: u8 = 7;

#[derive(Debug, Error, PartialEq)]
pub enum DrivenError {
    #[error("chunk too short")]
    TooShort,
    #[error("record {index}: offset {offset:#x} out of bounds")]
    BadOffset { index: usize, offset: usize },
    #[error("record {index}: needs {need} bytes, has {have}")]
    ShortRecord {
        index: usize,
        need: usize,
        have: usize,
    },
    #[error("record {index}: channel target {target:#x} is not 0-9")]
    BadTarget { index: usize, target: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Channel {
    /// Low nibble: `TARGET_*` (0-9). Bit `0x20` is set on some channels; meaning unknown.
    pub target: u8,
    pub layer: u8,
    pub driver: u32,
    pub curve: u32,
    pub limits: [f32; 2],
}

impl Channel {
    pub fn kind(&self) -> u8 {
        self.target & 0x0F
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrivenNode {
    pub matrix: [[f32; 4]; 4],
    pub parent: u32,
    pub node: u32,
    pub flags: u16,
    pub translate: [f32; 3],
    pub rotate: [f32; 3],
    pub scale: [f32; 3],
    pub channels: Vec<Channel>,
}

/// [`Key::shape`]: a straight line to the next key.
pub const LINE: u32 = 0x20;
/// [`Key::shape`]: the value stays until the next key.
pub const HOLD: u32 = 0x50;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub flags: u32,
    pub time: f32,
    pub value: f32,
    pub in_tangent: [f32; 2],
    pub out_tangent: [f32; 2],
}

impl Key {
    /// How the curve goes on from this key: [`LINE`], [`HOLD`] or else Hermite.
    pub fn shape(&self) -> u32 {
        self.flags & 0xF0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    pub flags: u32,
    pub keys: Vec<Key>,
}

impl Curve {
    /// The curve's value at driver value `t`; constant before the first and after the last key.
    pub fn eval(&self, t: f32) -> f32 {
        let keys = &self.keys;
        let Some(first) = keys.first() else {
            return 0.0;
        };
        if t <= first.time {
            return first.value;
        }
        let last = keys[keys.len() - 1];
        if t >= last.time {
            return last.value;
        }
        let i = keys.partition_point(|k| k.time <= t).saturating_sub(1);
        let (a, b) = (keys[i], keys[(i + 1).min(keys.len() - 1)]);
        let h = b.time - a.time;
        if h <= 1e-6 {
            return b.value;
        }
        let s = (t - a.time) / h;
        match a.shape() {
            LINE => a.value + (b.value - a.value) * s,
            HOLD => a.value,
            _ => {
                let axis = |p0, p1, i: usize| hermite(p0, p1, a.out_tangent[i], b.in_tangent[i]);
                let time = axis(a.time - t, b.time - t, 0);
                cubic(axis(a.value, b.value, 1), solve(time, s))
            }
        }
    }
}

/// Coefficients (highest power first) of the cubic from `p0` to `p1` with end tangents.
fn hermite(p0: f32, p1: f32, m0: f32, m1: f32) -> [f32; 4] {
    [
        2.0 * (p0 - p1) + m0 + m1,
        3.0 * (p1 - p0) - 2.0 * m0 - m1,
        m0,
        p0,
    ]
}

fn cubic(c: [f32; 4], s: f32) -> f32 {
    ((c[0] * s + c[1]) * s + c[2]) * s + c[3]
}

/// The root of `c` between 0 and 1, by Newton's method from `s`, bisecting where it would
/// leave the range (times rise from key to key, so there is one).
fn solve(c: [f32; 4], mut s: f32) -> f32 {
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let err = cubic(c, s);
        if err.abs() < 1e-5 {
            break;
        }
        if err > 0.0 {
            hi = s;
        } else {
            lo = s;
        }
        let slope = (3.0 * c[0] * s + 2.0 * c[1]) * s + c[2];
        let next = s - err / slope;
        s = if next > lo && next < hi {
            next
        } else {
            0.5 * (lo + hi)
        };
    }
    s
}

#[derive(Debug, Clone, PartialEq)]
pub struct Driver {
    pub values: [f32; 6],
    /// Maya attribute path, e.g. `|DriverSets_RM003|Set14|Driver_Set14.Fall14`.
    pub path: String,
}

impl Driver {
    /// The attribute name after the last `.` (`Fall14`): what `.AP` `ai/driver_name` gives.
    pub fn attribute(&self) -> &str {
        self.path.rsplit('.').next().unwrap_or(&self.path)
    }
}

/// A level's driven-key animation: all three chunks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DrivenAnim {
    pub nodes: Vec<DrivenNode>,
    pub curves: Vec<Curve>,
    pub drivers: Vec<Driver>,
}

/// Local transform pieces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trs {
    pub translate: [f32; 3],
    pub rotate: [f32; 3],
    pub scale: [f32; 3],
    pub visible: bool,
}

impl Trs {
    /// Row-vector matrix `S · Rx · Ry · Rz · T`.
    pub fn matrix(&self) -> [[f32; 4]; 4] {
        let [sx, sy, sz] = self.scale;
        let s = [
            [sx, 0.0, 0.0, 0.0],
            [0.0, sy, 0.0, 0.0],
            [0.0, 0.0, sz, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let (cx, snx) = (self.rotate[0].cos(), self.rotate[0].sin());
        let (cy, sny) = (self.rotate[1].cos(), self.rotate[1].sin());
        let (cz, snz) = (self.rotate[2].cos(), self.rotate[2].sin());
        let rx = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, cx, snx, 0.0],
            [0.0, -snx, cx, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let ry = [
            [cy, 0.0, -sny, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [sny, 0.0, cy, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let rz = [
            [cz, snz, 0.0, 0.0],
            [-snz, cz, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let [tx, ty, tz] = self.translate;
        let t = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [tx, ty, tz, 1.0],
        ];
        mat_mul(&mat_mul(&mat_mul(&mat_mul(&s, &rx), &ry), &rz), &t)
    }
}

/// Row-major 4×4 product `a · b`.
pub fn mat_mul(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut m = [[0.0; 4]; 4];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

impl DrivenNode {
    /// The rest pose (the record's stored transform).
    pub fn rest(&self) -> Trs {
        Trs {
            translate: self.translate,
            rotate: self.rotate,
            scale: self.scale,
            visible: true,
        }
    }
}

impl DrivenAnim {
    /// Reads the three chunks; `None` for a chunk the level doesn't have.
    pub fn parse(
        nodes: Option<&[u8]>,
        curves: Option<&[u8]>,
        drivers: Option<&[u8]>,
    ) -> Result<Self, DrivenError> {
        Ok(DrivenAnim {
            nodes: nodes.map(parse_nodes).transpose()?.unwrap_or_default(),
            curves: curves.map(parse_curves).transpose()?.unwrap_or_default(),
            drivers: drivers.map(parse_drivers).transpose()?.unwrap_or_default(),
        })
    }

    /// Driver index for an `.AP` `ai/driver_name` (case-insensitive attribute name). When two
    /// drivers share a name (`a1_egypt` has two `Fall22`), the first wins.
    pub fn driver_by_name(&self, name: &str) -> Option<usize> {
        self.drivers
            .iter()
            .position(|d| d.attribute().eq_ignore_ascii_case(name.trim()))
    }

    /// A node's local transform with the drivers at `driver_values` (indexed like
    /// [`DrivenAnim::drivers`]). Targets with no channel keep the rest pose; a target with
    /// several channels (layers) takes their sum.
    pub fn local(&self, node: &DrivenNode, driver_values: &[f32]) -> Trs {
        let mut vals = [0.0f32; 10];
        let mut set = [false; 10];
        for ch in &node.channels {
            let k = ch.kind() as usize;
            let (Some(curve), Some(&dv)) = (
                self.curves.get(ch.curve as usize),
                driver_values.get(ch.driver as usize),
            ) else {
                continue;
            };
            if k < 10 {
                vals[k] += curve.eval(dv);
                set[k] = true;
            }
        }
        let rest = node.rest();
        let pick = |k: usize, r: f32| if set[k] { vals[k] } else { r };
        Trs {
            translate: [
                pick(1, rest.translate[0]),
                pick(2, rest.translate[1]),
                pick(3, rest.translate[2]),
            ],
            rotate: [
                pick(4, rest.rotate[0]),
                pick(5, rest.rotate[1]),
                pick(6, rest.rotate[2]),
            ],
            scale: [
                pick(7, rest.scale[0]),
                pick(8, rest.scale[1]),
                pick(9, rest.scale[2]),
            ],
            visible: !set[0] || vals[0] >= 0.5,
        }
    }
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

fn f32_at(d: &[u8], o: usize) -> Option<f32> {
    u32_at(d, o).map(f32::from_bits)
}

fn f32s<const N: usize>(d: &[u8], o: usize) -> Option<[f32; N]> {
    let mut out = [0.0; N];
    for (i, v) in out.iter_mut().enumerate() {
        *v = f32_at(d, o + i * 4)?;
    }
    Some(out)
}

/// The records of an offset-table chunk, as byte slices.
fn records(data: &[u8]) -> Result<Vec<&[u8]>, DrivenError> {
    let count = u16_at(data, 0).ok_or(DrivenError::TooShort)? as usize;
    let table_end = 4 + count * 4;
    if data.len() < table_end {
        return Err(DrivenError::TooShort);
    }
    let offsets: Vec<usize> = (0..count)
        .map(|i| u32_at(data, 4 + i * 4).unwrap_or(0) as usize)
        .collect();
    let mut out = Vec::with_capacity(count);
    for (i, &start) in offsets.iter().enumerate() {
        let end = offsets.get(i + 1).copied().unwrap_or(data.len());
        if start < table_end || start > end || end > data.len() {
            return Err(DrivenError::BadOffset {
                index: i,
                offset: start,
            });
        }
        out.push(&data[start..end]);
    }
    Ok(out)
}

fn short(index: usize, need: usize, rec: &[u8]) -> DrivenError {
    DrivenError::ShortRecord {
        index,
        need,
        have: rec.len(),
    }
}

/// Chunk `0x98`.
pub fn parse_nodes(data: &[u8]) -> Result<Vec<DrivenNode>, DrivenError> {
    records(data)?
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let count =
                u32_at(r, NODE_CHANNELS).ok_or_else(|| short(i, NODE_CHANNELS + 4, r))? as usize;
            let need = NODE_CHANNELS + 4 + count * CHANNEL_SIZE;
            if r.len() < need {
                return Err(short(i, need, r));
            }
            let m: [f32; 16] = f32s(r, 0).ok_or_else(|| short(i, 64, r))?;
            let mut matrix = [[0.0; 4]; 4];
            for (k, row) in matrix.iter_mut().enumerate() {
                row.copy_from_slice(&m[k * 4..k * 4 + 4]);
            }
            let channels = (0..count)
                .map(|c| {
                    let o = NODE_CHANNELS + 4 + c * CHANNEL_SIZE;
                    let target = r[o + 2];
                    if target & 0x0F > 9 {
                        return Err(DrivenError::BadTarget { index: i, target });
                    }
                    Ok(Channel {
                        target,
                        layer: r[o + 3],
                        driver: u32_at(r, o + 4).unwrap_or(0),
                        curve: u32_at(r, o + 8).unwrap_or(0),
                        limits: f32s(r, o + 12).unwrap_or([0.0; 2]),
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(DrivenNode {
                matrix,
                parent: u32_at(r, 0x40).unwrap_or(0),
                node: u32_at(r, 0x44).unwrap_or(0),
                flags: u16_at(r, 0x4A).unwrap_or(0),
                translate: f32s(r, 0x54).unwrap_or([0.0; 3]),
                rotate: f32s(r, 0x60).unwrap_or([0.0; 3]),
                scale: f32s(r, 0x6C).unwrap_or([1.0; 3]),
                channels,
            })
        })
        .collect()
}

/// Chunk `0x99`.
pub fn parse_curves(data: &[u8]) -> Result<Vec<Curve>, DrivenError> {
    records(data)?
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let count = u32_at(r, 8).ok_or_else(|| short(i, 12, r))? as usize;
            let need = 12 + count * KEY_SIZE;
            if r.len() < need {
                return Err(short(i, need, r));
            }
            let keys = (0..count)
                .map(|k| {
                    let o = 12 + k * KEY_SIZE;
                    let f: [f32; 6] = f32s(r, o + 4).unwrap_or([0.0; 6]);
                    Key {
                        flags: u32_at(r, o).unwrap_or(0),
                        time: f[0],
                        value: f[1],
                        in_tangent: [f[2], f[3]],
                        out_tangent: [f[4], f[5]],
                    }
                })
                .collect();
            Ok(Curve {
                flags: u32_at(r, 4).unwrap_or(0),
                keys,
            })
        })
        .collect()
}

/// Chunk `0x9A`.
pub fn parse_drivers(data: &[u8]) -> Result<Vec<Driver>, DrivenError> {
    records(data)?
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let values = f32s(r, 0).ok_or_else(|| short(i, DRIVER_NAME, r))?;
            let name = &r[DRIVER_NAME.min(r.len())..];
            let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
            Ok(Driver {
                values,
                path: String::from_utf8_lossy(&name[..end]).into_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(records: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(records.len() as u16).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        let mut off = 4 + records.len() * 4;
        for r in records {
            out.extend_from_slice(&(off as u32).to_le_bytes());
            off += r.len();
        }
        for r in records {
            out.extend_from_slice(r);
        }
        out
    }

    fn f(v: &mut Vec<u8>, x: f32) {
        v.extend_from_slice(&x.to_le_bytes());
    }

    fn u(v: &mut Vec<u8>, x: u32) {
        v.extend_from_slice(&x.to_le_bytes());
    }

    fn curve(keys: &[(u32, f32, f32)]) -> Vec<u8> {
        let mut r = Vec::new();
        u(&mut r, 0);
        u(&mut r, 0xC0);
        u(&mut r, keys.len() as u32);
        for &(flags, t, v) in keys {
            u(&mut r, flags);
            for x in [t, v, 0.0, 0.0, 0.0, 0.0] {
                f(&mut r, x);
            }
        }
        r
    }

    fn node(parent: u32, node: u32, channels: &[(u8, u32, u32)]) -> Vec<u8> {
        let mut r = Vec::new();
        for i in 0..16 {
            f(&mut r, if i % 5 == 0 { 1.0 } else { 0.0 });
        }
        u(&mut r, parent);
        u(&mut r, node);
        r.extend_from_slice(&8u16.to_le_bytes());
        r.extend_from_slice(&0xFu16.to_le_bytes());
        u(&mut r, u32::MAX);
        for x in [1.0, 5.0, 6.0, 7.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0] {
            f(&mut r, x);
        }
        r.resize(NODE_CHANNELS, 0);
        u(&mut r, channels.len() as u32);
        for &(target, driver, curve) in channels {
            r.extend_from_slice(&[0, 0, target, 0]);
            u(&mut r, driver);
            u(&mut r, curve);
            f(&mut r, -3.39e38);
            f(&mut r, -3.39e38);
        }
        r.extend_from_slice(&[0xEE; 4]);
        r
    }

    fn driver(path: &str) -> Vec<u8> {
        let mut r = Vec::new();
        for x in [0.0, 0.0, 100.0, 0.0, 0.0, 0.0] {
            f(&mut r, x);
        }
        r.extend_from_slice(path.as_bytes());
        r.push(0);
        r.extend_from_slice(&[0xEE; 3]);
        r
    }

    #[test]
    fn reads_all_three_chunks_and_drives_a_node() {
        let curves = table(&[
            curve(&[(0x344, 0.0, 5.0), (0x344, 100.0, 15.0)]),
            curve(&[(0x354, 0.0, 1.0), (0x354, 50.0, 0.0)]),
        ]);
        let nodes = table(&[node(3, 9, &[(TARGET_TRANSLATE_X, 0, 0), (0, 0, 1)])]);
        let drivers = table(&[driver("|Set1|Driver_Set1.Fall1")]);
        let a = DrivenAnim::parse(Some(&nodes), Some(&curves), Some(&drivers)).unwrap();
        assert_eq!(a.nodes[0].parent, 3);
        assert_eq!(a.nodes[0].node, 9);
        assert_eq!(a.nodes[0].translate, [5.0, 6.0, 7.0]);
        assert_eq!(a.driver_by_name("fall1"), Some(0));
        assert_eq!(a.drivers[0].attribute(), "Fall1");
        let at = |v: f32| a.local(&a.nodes[0], &[v]);
        assert_eq!(at(0.0).translate, [5.0, 6.0, 7.0]);
        assert!((at(50.0).translate[0] - 10.0).abs() < 1e-5);
        assert!(at(49.0).visible, "step key holds 1 until the next key");
        assert!(!at(50.0).visible);
    }

    fn two_keys(flags: u32, out_tangent: [f32; 2], in_tangent: [f32; 2]) -> Curve {
        let key = |time, value| Key {
            flags,
            time,
            value,
            in_tangent,
            out_tangent,
        };
        Curve {
            flags: 0,
            keys: vec![key(10.0, 2.0), key(20.0, 6.0)],
        }
    }

    #[test]
    fn curve_shape_comes_from_bits_4_to_7() {
        let flat = [10.0, 0.0];
        let c = two_keys(0x322, flat, flat);
        assert!(
            (c.eval(12.5) - 3.0).abs() < 1e-5,
            "a line, whatever the tangents"
        );
        assert_eq!((c.eval(0.0), c.eval(99.0)), (2.0, 6.0));
        assert_eq!(two_keys(0x354, flat, flat).eval(19.9), 2.0);
        // Flat at both ends: slow, fast, slow, through the middle.
        for flags in [0x333, 0x344, 0x311, 0x388] {
            let c = two_keys(flags, flat, flat);
            assert!((c.eval(15.0) - 4.0).abs() < 1e-4);
            assert!((c.eval(12.5) - 2.625).abs() < 1e-4);
        }
    }

    #[test]
    fn long_tangents_bend_time_too() {
        // Three times the usual length in time: the plain value cubic would be wrong.
        let c = two_keys(0x344, [30.0, 0.0], [10.0, 0.0]);
        let mut last = 2.0;
        for i in 0..=100 {
            let t = 10.0 + 0.1 * i as f32;
            let v = c.eval(t);
            assert!(v >= last - 1e-4 && v <= 6.0 + 1e-4, "t {t}: {last} -> {v}");
            last = v;
        }
        assert!(c.eval(15.0) < 3.0, "{}", c.eval(15.0));
    }

    #[test]
    fn trs_matrix_is_scale_rotate_translate_for_row_vectors() {
        let t = Trs {
            translate: [1.0, 2.0, 3.0],
            rotate: [0.0, 0.0, std::f32::consts::FRAC_PI_2],
            scale: [2.0, 2.0, 2.0],
            visible: true,
        };
        let m = t.matrix();
        // (1,0,0) scaled to (2,0,0), turned 90° about Z to (0,2,0), moved by (1,2,3).
        let p: Vec<f32> = (0..3).map(|j| 1.0 * m[0][j] + m[3][j]).collect();
        assert!(
            (p[0] - 1.0).abs() < 1e-5 && (p[1] - 4.0).abs() < 1e-5 && (p[2] - 3.0).abs() < 1e-5
        );
    }

    #[test]
    fn bad_data_is_an_error_not_a_panic() {
        assert_eq!(parse_nodes(&[1]), Err(DrivenError::TooShort));
        let mut bad = table(&[node(0, 0, &[(0x0C, 0, 0)])]);
        assert!(matches!(
            parse_nodes(&bad),
            Err(DrivenError::BadTarget { .. })
        ));
        bad.truncate(bad.len() - 30);
        assert!(parse_nodes(&bad).is_err());
        let mut c = table(&[curve(&[(0x344, 0.0, 1.0)])]);
        c[4] = 0xFF; // offset past the end
        assert!(parse_curves(&c).is_err());
    }
}
