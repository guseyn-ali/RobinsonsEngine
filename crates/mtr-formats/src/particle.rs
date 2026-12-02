//! Particle systems from `data_dx/particles/*.dbl`.
//!
//! All particle-specific chunks have chunk version `0x0A` (10) and begin with an
//! 8-byte header:
//! - `0x00 u16 count`: number of records
//! - `0x02 u16 table_type`: `1` = `u32` offset table (`count` entries at `+0x04`),
//!   `2` = fixed-stride records (`u32 stride` at `+0x04`, data at `+0x08`)
//!
//! Chunk kinds (all version 10):
//! - `0x0064` (type 2, stride 48) + `0x0084` (names): particle system / emitter-instance definitions
//!   (`u16 effect_idx` at `+0x04` into `0x0066`)
//! - `0x0065` (type 1, `508 + 4 * extra_count` B) + `0x0088` (names): emitter definitions
//! - `0x0066` (type 1, `12 + 20 * sub_count` B) + `0x0085` (names): effect definitions
//!   (each sub-entry references a `0x0065` emitter index)
//! - `0x006A` (type 2, stride 240) + `0x008A` (names): swoosh/ribbon definitions
//! - `0x006C` (type 2, stride 56) + `0x008B` (names): swoosh/ribbon instances (`u32 idx` into `0x006A`)
//! - `0x006D` (type 2, stride 312) + `0x008C` (names): arc/beam definitions
//!
//! All padding (4-byte string alignment in name tables, and chunk tails to 32-byte DBL
//! alignment) uses `0xEE`.

use thiserror::Error;

use crate::dbl::{Chunk, Dbl};

pub const CHUNK_SYSTEM: u16 = 0x0064;
pub const CHUNK_EMITTER: u16 = 0x0065;
pub const CHUNK_EFFECT: u16 = 0x0066;
pub const CHUNK_6A: u16 = 0x006A;
pub const CHUNK_6C: u16 = 0x006C;
pub const CHUNK_6D: u16 = 0x006D;

pub const CHUNK_SYSTEM_NAMES: u16 = 0x0084;
pub const CHUNK_EFFECT_NAMES: u16 = 0x0085;
pub const CHUNK_EMITTER_NAMES: u16 = 0x0088;
pub const CHUNK_6A_NAMES: u16 = 0x008A;
pub const CHUNK_6C_NAMES: u16 = 0x008B;
pub const CHUNK_6D_NAMES: u16 = 0x008C;

pub const PARTICLE_VERSION: u16 = 10;

#[derive(Debug, Error)]
pub enum ParticleError {
    #[error("chunk 0x{kind:04x} truncated at offset {offset} (need {need}, have {have})")]
    Truncated {
        kind: u16,
        offset: usize,
        need: usize,
        have: usize,
    },
    #[error("chunk 0x{kind:04x} unexpected table_type {got} (expected {expected})")]
    BadTableType { kind: u16, got: u16, expected: u16 },
    #[error("chunk 0x{kind:04x} unexpected stride {got} (expected {expected})")]
    BadStride { kind: u16, got: u32, expected: u32 },
    #[error("chunk 0x{kind:04x} record {index} offset {offset} out of bounds (len {len})")]
    BadOffset {
        kind: u16,
        index: usize,
        offset: usize,
        len: usize,
    },
    #[error("chunk 0x{kind:04x} record {index} missing NUL terminator")]
    UnterminatedString { kind: u16, index: usize },
    #[error("chunk 0x{kind:04x} has {count} non-0xEE unexplained bytes")]
    UnexplainedBytes { kind: u16, count: usize },
}

/// Byte accounting for one parsed particle chunk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChunkByteStats {
    pub kind: u16,
    pub total_bytes: usize,
    pub header_bytes: usize,
    pub record_bytes: usize,
    pub padding_bytes: usize,
    pub unexplained_bytes: usize,
}

/// A `0x0064` record (48 bytes): particle system / emitter-instance entry.
#[derive(Debug, Clone)]
pub struct SystemRecord {
    pub name: String,
    pub flags: u32,
    pub effect_index: u16,
    /// LOD fade distance (m) at `+0x14` (`10000.0` = always visible).
    pub fade_dist: f32,
    /// LOD cull distance (m) at `+0x18` (`10000.0` = never culled).
    pub cull_dist: f32,
    /// Emit interval in seconds (`+0x1C` u16 / 655.35).
    pub emit_interval: f32,
    /// Emit interval variance percentage (`+0x1E` u16).
    pub emit_interval_var_pct: u16,
    pub raw: [u8; 48],
}

/// Four-keyframe normalized curve over particle lifetime (36 bytes in `0x0065`).
///
/// Only `v0..v3` / `t1`, `t2` are used by `eval`. Three more fields are kept raw because
/// they vary in the data but their meaning is unknown (❓, counts over all 4,173 emitters):
/// - `head` (`+0x00`): for curves 1–5 one byte `0..=3` padded with `0xEE` (curves 4 and 5:
///   always `3`); for curve 0 (`+0x0F8`) an `f32` instead (`1.0` in 4,019, also `2.0`, `3.0`,
///   `1.5`, …). It may belong to the previous block rather than this one.
/// - `extra` (`+0x1C`): `1.0` almost everywhere, but 76 distinct values in the alpha curve
///   (e.g. `0.527` on `Fire_Pot_BaseFlame`), 24 in curve 0, 18 in curve 2.
/// - `tail` (`+0x20`): `0` except in 22 records (curves 0–2).
#[derive(Debug, Clone, Copy)]
pub struct Curve4 {
    pub head: u32,
    pub v0: f32,
    pub t1: f32,
    pub v1: f32,
    pub t2: f32,
    pub v2: f32,
    pub v3: f32,
    pub extra: f32,
    pub tail: u32,
}

impl Curve4 {
    pub fn from_bytes(b: &[u8]) -> Self {
        let u = |off: usize| u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]);
        let f = |off: usize| f32::from_bits(u(off));
        Self {
            head: u(0),
            v0: f(4),
            t1: f(8),
            v1: f(12),
            t2: f(16),
            v2: f(20),
            v3: f(24),
            extra: f(28),
            tail: u(32),
        }
    }

    /// Evaluate piecewise-linearly at normalized age `t` in `[0.0, 1.0]`.
    pub fn eval(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t <= self.t1 && self.t1 > 0.0 {
            let u = t / self.t1;
            self.v0 + (self.v1 - self.v0) * u
        } else if t <= self.t2 && self.t2 > self.t1 {
            let u = (t - self.t1) / (self.t2 - self.t1);
            self.v1 + (self.v2 - self.v1) * u
        } else if self.t2 < 1.0 {
            let u = (t - self.t2) / (1.0 - self.t2);
            self.v2 + (self.v3 - self.v2) * u
        } else {
            self.v3
        }
    }
}

/// One sub-entry (20 bytes) inside a `0x0066` effect record.
#[derive(Debug, Clone)]
pub struct EffectSubEntry {
    pub emitter_index: u32,
    pub delay: f32,
    pub duration: f32,
    pub spawn_count: u16,
    pub sub_flags: u16,
    pub flags: u32,
    pub raw: [u8; 20],
}

/// A `0x0066` record: effect definition referencing one or more `0x0065` emitters.
#[derive(Debug, Clone)]
pub struct EffectRecord {
    pub name: String,
    pub header_flags: [u32; 2],
    pub entries: Vec<EffectSubEntry>,
}

/// A `0x0065` record (`508 + 4 * extra_count` bytes): particle emitter definition.
#[derive(Debug, Clone)]
pub struct EmitterRecord {
    pub name: String,
    pub body: [u8; 508],
    pub extra: Vec<u32>,
}

impl EmitterRecord {
    fn u16_at(&self, off: usize) -> u16 {
        u16::from_le_bytes([self.body[off], self.body[off + 1]])
    }

    fn f32_at(&self, off: usize) -> f32 {
        f32::from_le_bytes([
            self.body[off],
            self.body[off + 1],
            self.body[off + 2],
            self.body[off + 3],
        ])
    }

    /// Inclusive texture index range into the file's `0x0082` texture chunk.
    /// `(0xFFFD, 0xFFFD)` indicates screen-space distortion (no texture).
    pub fn tex_range(&self) -> (u16, u16) {
        (self.u16_at(0x0C), self.u16_at(0x0E))
    }

    /// True if bit 0 of `+0x0B` is set (additive blending).
    pub fn is_additive(&self) -> bool {
        (self.body[0x0B] & 0x01) != 0
    }

    /// Particle lifetime in seconds (`+0x92` frames / 30.0).
    pub fn lifetime_secs(&self) -> f32 {
        (self.body[0x92] as f32 / 30.0).max(1.0 / 30.0)
    }

    /// Lifetime variance percentage (`+0x93`).
    pub fn lifetime_var_pct(&self) -> u8 {
        self.body[0x93]
    }

    /// Base particle size in metres `(width, height)`: `+0x98`, `+0x9A` in centimetres (🔍).
    ///
    /// Centimetres fit things of known size (median leaf 11 cm, drip 13 cm, bubble 19 cm,
    /// flame 1.3 m) and the owner's reference frame of the Egypt fire pot; the earlier
    /// `/ 655.35` made them 6.5x too small (leaves 1.7 cm, flames 20 cm).
    pub fn size_meters(&self) -> (f32, f32) {
        (
            self.u16_at(0x98) as f32 / 100.0,
            self.u16_at(0x9A) as f32 / 100.0,
        )
    }

    /// Spawn radius / offset (`+0xAC`).
    pub fn spawn_radius(&self) -> f32 {
        self.f32_at(0xAC)
    }

    /// Initial speed in m/s (`+0xB8`).
    pub fn initial_speed(&self) -> f32 {
        self.f32_at(0xB8)
    }

    /// Cone / spread angles in radians (`+0xC4`, `+0xC8`).
    pub fn spread_radians(&self) -> (f32, f32) {
        (self.f32_at(0xC4), self.f32_at(0xC8))
    }

    /// Vertical acceleration / gravity in m/s² (`+0xD0`).
    pub fn gravity(&self) -> f32 {
        self.f32_at(0xD0)
    }

    /// Secondary vertical/drag term (`+0xD4`).
    pub fn drag_or_vy(&self) -> f32 {
        self.f32_at(0xD4)
    }

    /// Size X over life (`curve[0]` at `+0x0F8`).
    pub fn size_x_curve(&self) -> Curve4 {
        Curve4::from_bytes(&self.body[0x0F8..0x11C])
    }

    /// Size Y over life (`curve[1]` at `+0x11C`).
    pub fn size_y_curve(&self) -> Curve4 {
        Curve4::from_bytes(&self.body[0x11C..0x140])
    }

    /// Color blend over life (`curve[2]` at `+0x140`).
    pub fn color_curve(&self) -> Curve4 {
        Curve4::from_bytes(&self.body[0x140..0x164])
    }

    /// Alpha over life (`curve[5]` at `+0x1AC`).
    pub fn alpha_curve(&self) -> Curve4 {
        Curve4::from_bytes(&self.body[0x1AC..0x1D0])
    }

    /// Start and end RGB colors (each `0.0..=1.0`, decoded from `0.0..=255.0` at `+0x1D4..+0x1EC`).
    pub fn colors_rgb(&self) -> ([f32; 3], [f32; 3]) {
        let c1 = [
            (self.f32_at(0x1D4) / 255.0).clamp(0.0, 1.0),
            (self.f32_at(0x1D8) / 255.0).clamp(0.0, 1.0),
            (self.f32_at(0x1DC) / 255.0).clamp(0.0, 1.0),
        ];
        let c2 = [
            (self.f32_at(0x1E0) / 255.0).clamp(0.0, 1.0),
            (self.f32_at(0x1E4) / 255.0).clamp(0.0, 1.0),
            (self.f32_at(0x1E8) / 255.0).clamp(0.0, 1.0),
        ];
        (c1, c2)
    }
}

/// A `0x006A` record (240 bytes).
#[derive(Debug, Clone)]
pub struct Record6A {
    pub name: String,
    pub raw: [u8; 240],
}

/// A `0x006C` record (56 bytes).
#[derive(Debug, Clone)]
pub struct Record6C {
    pub name: String,
    pub ref_6a_index: u32,
    pub raw: [u8; 56],
}

/// A `0x006D` record (312 bytes).
#[derive(Debug, Clone)]
pub struct Record6D {
    pub name: String,
    pub raw: [u8; 312],
}

/// All particle chunks parsed from one `.dbl` file.
#[derive(Debug, Clone, Default)]
pub struct ParticleBundle {
    pub systems: Vec<SystemRecord>,
    pub emitters: Vec<EmitterRecord>,
    pub effects: Vec<EffectRecord>,
    pub records_6a: Vec<Record6A>,
    pub records_6c: Vec<Record6C>,
    pub records_6d: Vec<Record6D>,
    pub stats: Vec<ChunkByteStats>,
}

pub fn is_particle_chunk(chunk: &Chunk<'_>) -> bool {
    chunk.version == PARTICLE_VERSION
        && matches!(
            chunk.kind,
            CHUNK_SYSTEM
                | CHUNK_EMITTER
                | CHUNK_EFFECT
                | CHUNK_6A
                | CHUNK_6C
                | CHUNK_6D
                | CHUNK_SYSTEM_NAMES
                | CHUNK_EFFECT_NAMES
                | CHUNK_EMITTER_NAMES
                | CHUNK_6A_NAMES
                | CHUNK_6C_NAMES
                | CHUNK_6D_NAMES
        )
}

fn read_u16(b: &[u8], off: usize, kind: u16) -> Result<u16, ParticleError> {
    let s = b.get(off..off + 2).ok_or(ParticleError::Truncated {
        kind,
        offset: off,
        need: 2,
        have: b.len().saturating_sub(off),
    })?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32(b: &[u8], off: usize, kind: u16) -> Result<u32, ParticleError> {
    let s = b.get(off..off + 4).ok_or(ParticleError::Truncated {
        kind,
        offset: off,
        need: 4,
        have: b.len().saturating_sub(off),
    })?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_f32(b: &[u8], off: usize, kind: u16) -> Result<f32, ParticleError> {
    Ok(f32::from_bits(read_u32(b, off, kind)?))
}

fn count_padding_and_unexplained(bytes: &[u8]) -> (usize, usize) {
    let pad = bytes.iter().filter(|&&b| b == 0xEE).count();
    (pad, bytes.len() - pad)
}

fn parse_table_header(
    data: &[u8],
    kind: u16,
    expected_type: u16,
) -> Result<(usize, u32), ParticleError> {
    if data.len() < 8 {
        return Err(ParticleError::Truncated {
            kind,
            offset: 0,
            need: 8,
            have: data.len(),
        });
    }
    let count = read_u16(data, 0, kind)? as usize;
    let table_type = read_u16(data, 2, kind)?;
    if table_type != expected_type {
        return Err(ParticleError::BadTableType {
            kind,
            got: table_type,
            expected: expected_type,
        });
    }
    let val = read_u32(data, 4, kind)?;
    Ok((count, val))
}

fn parse_offset_table(data: &[u8], kind: u16) -> Result<(Vec<usize>, usize), ParticleError> {
    let (count, _) = parse_table_header(data, kind, 1)?;
    let header_bytes = 4 + 4 * count;
    if data.len() < header_bytes {
        return Err(ParticleError::Truncated {
            kind,
            offset: 4,
            need: 4 * count,
            have: data.len().saturating_sub(4),
        });
    }
    let mut offsets = Vec::with_capacity(count);
    for i in 0..count {
        let off = read_u32(data, 4 + i * 4, kind)? as usize;
        if off < header_bytes || off >= data.len() {
            return Err(ParticleError::BadOffset {
                kind,
                index: i,
                offset: off,
                len: data.len(),
            });
        }
        if let Some(&prev) = offsets.last() {
            if off < prev {
                return Err(ParticleError::BadOffset {
                    kind,
                    index: i,
                    offset: off,
                    len: data.len(),
                });
            }
        }
        offsets.push(off);
    }
    Ok((offsets, header_bytes))
}

/// Parse a name-table chunk (`0x84`, `0x85`, `0x88`, `0x8A`, `0x8B`, `0x8C`).
pub fn parse_name_table(
    data: &[u8],
    kind: u16,
) -> Result<(Vec<String>, ChunkByteStats), ParticleError> {
    let (offsets, header_bytes) = parse_offset_table(data, kind)?;
    let mut names = Vec::with_capacity(offsets.len());
    let mut record_bytes = 0usize;
    let mut padding_bytes = 0usize;
    let mut unexplained_bytes = 0usize;
    let mut cursor = header_bytes;

    for (i, &off) in offsets.iter().enumerate() {
        let gap = &data[cursor..off];
        let (p, u) = count_padding_and_unexplained(gap);
        padding_bytes += p;
        unexplained_bytes += u;

        let tail = &data[off..];
        let nul = tail
            .iter()
            .position(|&b| b == 0)
            .ok_or(ParticleError::UnterminatedString { kind, index: i })?;
        names.push(String::from_utf8_lossy(&tail[..nul]).into_owned());
        record_bytes += nul + 1;
        cursor = off + nul + 1;
    }

    let (p, u) = count_padding_and_unexplained(&data[cursor..]);
    padding_bytes += p;
    unexplained_bytes += u;

    Ok((
        names,
        ChunkByteStats {
            kind,
            total_bytes: data.len(),
            header_bytes,
            record_bytes,
            padding_bytes,
            unexplained_bytes,
        },
    ))
}

fn parse_fixed_records<const N: usize>(
    data: &[u8],
    kind: u16,
) -> Result<(Vec<[u8; N]>, ChunkByteStats), ParticleError> {
    let (count, stride) = parse_table_header(data, kind, 2)?;
    if stride as usize != N {
        return Err(ParticleError::BadStride {
            kind,
            got: stride,
            expected: N as u32,
        });
    }
    let header_bytes = 8;
    let need = header_bytes + count * N;
    if data.len() < need {
        return Err(ParticleError::Truncated {
            kind,
            offset: header_bytes,
            need: count * N,
            have: data.len().saturating_sub(header_bytes),
        });
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let start = header_bytes + i * N;
        let mut buf = [0u8; N];
        buf.copy_from_slice(&data[start..start + N]);
        out.push(buf);
    }
    let (padding_bytes, unexplained_bytes) = count_padding_and_unexplained(&data[need..]);
    Ok((
        out,
        ChunkByteStats {
            kind,
            total_bytes: data.len(),
            header_bytes,
            record_bytes: count * N,
            padding_bytes,
            unexplained_bytes,
        },
    ))
}

/// Parse a `0x0065` emitter chunk.
pub fn parse_emitters(
    data: &[u8],
    names: &[String],
) -> Result<(Vec<EmitterRecord>, ChunkByteStats), ParticleError> {
    let (offsets, header_bytes) = parse_offset_table(data, CHUNK_EMITTER)?;
    let mut records = Vec::with_capacity(offsets.len());
    let mut record_bytes = 0usize;
    let mut padding_bytes = 0usize;
    let mut unexplained_bytes = 0usize;
    let mut cursor = header_bytes;

    for (i, &off) in offsets.iter().enumerate() {
        let (p, u) = count_padding_and_unexplained(&data[cursor..off]);
        padding_bytes += p;
        unexplained_bytes += u;

        let next_off = offsets.get(i + 1).copied().unwrap_or(data.len());
        let slice = &data[off..next_off];
        if slice.len() < 508 {
            return Err(ParticleError::Truncated {
                kind: CHUNK_EMITTER,
                offset: off,
                need: 508,
                have: slice.len(),
            });
        }
        let extra_count = read_u16(slice, 504, CHUNK_EMITTER)? as usize;
        let expected_len = 508 + 4 * extra_count;
        if slice.len() < expected_len {
            return Err(ParticleError::Truncated {
                kind: CHUNK_EMITTER,
                offset: off + 508,
                need: 4 * extra_count,
                have: slice.len().saturating_sub(508),
            });
        }
        let mut body = [0u8; 508];
        body.copy_from_slice(&slice[..508]);
        let mut extra = Vec::with_capacity(extra_count);
        for e in 0..extra_count {
            extra.push(read_u32(slice, 508 + e * 4, CHUNK_EMITTER)?);
        }
        let name = names.get(i).cloned().unwrap_or_default();
        records.push(EmitterRecord { name, body, extra });
        record_bytes += expected_len;
        cursor = off + expected_len;
    }

    let (p, u) = count_padding_and_unexplained(&data[cursor..]);
    padding_bytes += p;
    unexplained_bytes += u;

    Ok((
        records,
        ChunkByteStats {
            kind: CHUNK_EMITTER,
            total_bytes: data.len(),
            header_bytes,
            record_bytes,
            padding_bytes,
            unexplained_bytes,
        },
    ))
}

/// Parse a `0x0066` effect chunk.
pub fn parse_effects(
    data: &[u8],
    names: &[String],
) -> Result<(Vec<EffectRecord>, ChunkByteStats), ParticleError> {
    let (offsets, header_bytes) = parse_offset_table(data, CHUNK_EFFECT)?;
    let mut records = Vec::with_capacity(offsets.len());
    let mut record_bytes = 0usize;
    let mut padding_bytes = 0usize;
    let mut unexplained_bytes = 0usize;
    let mut cursor = header_bytes;

    for (i, &off) in offsets.iter().enumerate() {
        let (p, u) = count_padding_and_unexplained(&data[cursor..off]);
        padding_bytes += p;
        unexplained_bytes += u;

        let next_off = offsets.get(i + 1).copied().unwrap_or(data.len());
        let slice = &data[off..next_off];
        if slice.len() < 12 {
            return Err(ParticleError::Truncated {
                kind: CHUNK_EFFECT,
                offset: off,
                need: 12,
                have: slice.len(),
            });
        }
        let h0 = read_u32(slice, 0, CHUNK_EFFECT)?;
        let h1 = read_u32(slice, 4, CHUNK_EFFECT)?;
        let sub_count = read_u32(slice, 8, CHUNK_EFFECT)? as usize;
        let expected_len = 12 + 20 * sub_count;
        if slice.len() < expected_len {
            return Err(ParticleError::Truncated {
                kind: CHUNK_EFFECT,
                offset: off + 12,
                need: 20 * sub_count,
                have: slice.len().saturating_sub(12),
            });
        }
        let mut entries = Vec::with_capacity(sub_count);
        for s in 0..sub_count {
            let base = 12 + s * 20;
            let mut raw = [0u8; 20];
            raw.copy_from_slice(&slice[base..base + 20]);
            entries.push(EffectSubEntry {
                emitter_index: read_u32(slice, base, CHUNK_EFFECT)?,
                delay: read_f32(slice, base + 4, CHUNK_EFFECT)?,
                duration: read_f32(slice, base + 8, CHUNK_EFFECT)?,
                spawn_count: read_u16(slice, base + 12, CHUNK_EFFECT)?,
                sub_flags: read_u16(slice, base + 14, CHUNK_EFFECT)?,
                flags: read_u32(slice, base + 12, CHUNK_EFFECT)?,
                raw,
            });
        }
        let name = names.get(i).cloned().unwrap_or_default();
        records.push(EffectRecord {
            name,
            header_flags: [h0, h1],
            entries,
        });
        record_bytes += expected_len;
        cursor = off + expected_len;
    }

    let (p, u) = count_padding_and_unexplained(&data[cursor..]);
    padding_bytes += p;
    unexplained_bytes += u;

    Ok((
        records,
        ChunkByteStats {
            kind: CHUNK_EFFECT,
            total_bytes: data.len(),
            header_bytes,
            record_bytes,
            padding_bytes,
            unexplained_bytes,
        },
    ))
}

/// Parse all particle chunks in a [`Dbl`].
pub fn parse_bundle(dbl: &Dbl<'_>) -> Result<ParticleBundle, ParticleError> {
    let mut bundle = ParticleBundle::default();
    let mut names_64 = Vec::new();
    let mut names_65 = Vec::new();
    let mut names_66 = Vec::new();
    let mut names_6a = Vec::new();
    let mut names_6c = Vec::new();
    let mut names_6d = Vec::new();

    for c in &dbl.chunks {
        if c.version != PARTICLE_VERSION {
            continue;
        }
        let target = match c.kind {
            CHUNK_SYSTEM_NAMES => &mut names_64,
            CHUNK_EMITTER_NAMES => &mut names_65,
            CHUNK_EFFECT_NAMES => &mut names_66,
            CHUNK_6A_NAMES => &mut names_6a,
            CHUNK_6C_NAMES => &mut names_6c,
            CHUNK_6D_NAMES => &mut names_6d,
            _ => continue,
        };
        let (names, stats) = parse_name_table(c.data, c.kind)?;
        *target = names;
        bundle.stats.push(stats);
    }

    for c in &dbl.chunks {
        if c.version != PARTICLE_VERSION {
            continue;
        }
        match c.kind {
            CHUNK_SYSTEM => {
                let (raws, stats) = parse_fixed_records::<48>(c.data, CHUNK_SYSTEM)?;
                bundle.systems = raws
                    .into_iter()
                    .enumerate()
                    .map(|(i, raw)| SystemRecord {
                        name: names_64.get(i).cloned().unwrap_or_default(),
                        flags: u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]),
                        effect_index: u16::from_le_bytes([raw[4], raw[5]]),
                        fade_dist: f32::from_le_bytes([raw[20], raw[21], raw[22], raw[23]]),
                        cull_dist: f32::from_le_bytes([raw[24], raw[25], raw[26], raw[27]]),
                        emit_interval: u16::from_le_bytes([raw[28], raw[29]]) as f32 / 655.35,
                        emit_interval_var_pct: u16::from_le_bytes([raw[30], raw[31]]),
                        raw,
                    })
                    .collect();
                bundle.stats.push(stats);
            }
            CHUNK_EMITTER => {
                let (emitters, stats) = parse_emitters(c.data, &names_65)?;
                bundle.emitters = emitters;
                bundle.stats.push(stats);
            }
            CHUNK_EFFECT => {
                let (effects, stats) = parse_effects(c.data, &names_66)?;
                bundle.effects = effects;
                bundle.stats.push(stats);
            }
            CHUNK_6A => {
                let (raws, stats) = parse_fixed_records::<240>(c.data, CHUNK_6A)?;
                bundle.records_6a = raws
                    .into_iter()
                    .enumerate()
                    .map(|(i, raw)| Record6A {
                        name: names_6a.get(i).cloned().unwrap_or_default(),
                        raw,
                    })
                    .collect();
                bundle.stats.push(stats);
            }
            CHUNK_6C => {
                let (raws, stats) = parse_fixed_records::<56>(c.data, CHUNK_6C)?;
                bundle.records_6c = raws
                    .into_iter()
                    .enumerate()
                    .map(|(i, raw)| Record6C {
                        name: names_6c.get(i).cloned().unwrap_or_default(),
                        ref_6a_index: u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]),
                        raw,
                    })
                    .collect();
                bundle.stats.push(stats);
            }
            CHUNK_6D => {
                let (raws, stats) = parse_fixed_records::<312>(c.data, CHUNK_6D)?;
                bundle.records_6d = raws
                    .into_iter()
                    .enumerate()
                    .map(|(i, raw)| Record6D {
                        name: names_6d.get(i).cloned().unwrap_or_default(),
                        raw,
                    })
                    .collect();
                bundle.stats.push(stats);
            }
            _ => {}
        }
    }

    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_name_table(names: &[&str]) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(names.len() as u16).to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        let header_size = 4 + 4 * names.len();
        buf.resize(header_size, 0);
        for (i, n) in names.iter().enumerate() {
            while buf.len() % 4 != 0 {
                buf.push(0xEE);
            }
            let off = buf.len() as u32;
            buf[4 + i * 4..8 + i * 4].copy_from_slice(&off.to_le_bytes());
            buf.extend_from_slice(n.as_bytes());
            buf.push(0);
        }
        while buf.len() % 32 != 0 {
            buf.push(0xEE);
        }
        buf
    }

    #[test]
    fn parses_synthetic_name_table_with_zero_unexplained_bytes() {
        let raw = make_name_table(&["Alpha", "BetaEffect"]);
        let (names, stats) = parse_name_table(&raw, CHUNK_EFFECT_NAMES).unwrap();
        assert_eq!(names, vec!["Alpha", "BetaEffect"]);
        assert_eq!(stats.unexplained_bytes, 0);
        assert_eq!(
            stats.header_bytes + stats.record_bytes + stats.padding_bytes,
            stats.total_bytes
        );
    }

    #[test]
    fn parses_synthetic_emitter_and_effect() {
        let mut em = Vec::new();
        em.extend_from_slice(&1u16.to_le_bytes());
        em.extend_from_slice(&1u16.to_le_bytes());
        em.extend_from_slice(&8u32.to_le_bytes());
        let mut body = vec![0u8; 508];
        body[504..506].copy_from_slice(&1u16.to_le_bytes());
        em.extend_from_slice(&body);
        em.extend_from_slice(&42u32.to_le_bytes());
        em.extend_from_slice(&[0xEE; 12]);
        let (emitters, em_stats) = parse_emitters(&em, &["Smoke".into()]).unwrap();
        assert_eq!(emitters.len(), 1);
        assert_eq!(emitters[0].name, "Smoke");
        assert_eq!(emitters[0].extra, vec![42]);
        assert_eq!(em_stats.unexplained_bytes, 0);

        let mut fx = Vec::new();
        fx.extend_from_slice(&1u16.to_le_bytes());
        fx.extend_from_slice(&1u16.to_le_bytes());
        fx.extend_from_slice(&8u32.to_le_bytes());
        fx.extend_from_slice(&0u32.to_le_bytes());
        fx.extend_from_slice(&0u32.to_le_bytes());
        fx.extend_from_slice(&1u32.to_le_bytes()); // sub_count = 1
        fx.extend_from_slice(&0u32.to_le_bytes()); // emitter_index = 0
        fx.extend_from_slice(&0.5f32.to_le_bytes()); // delay
        fx.extend_from_slice(&1.5f32.to_le_bytes()); // duration
        fx.extend_from_slice(&0u32.to_le_bytes()); // flags
        fx.extend_from_slice(&0u32.to_le_bytes());
        fx.extend_from_slice(&[0xEE; 24]);
        let (effects, fx_stats) = parse_effects(&fx, &["SmokeFx".into()]).unwrap();
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].entries[0].emitter_index, 0);
        assert_eq!(effects[0].entries[0].delay, 0.5);
        assert_eq!(fx_stats.unexplained_bytes, 0);
    }

    #[test]
    fn rejects_truncated_chunks_without_panicking() {
        assert!(parse_name_table(&[0, 1], CHUNK_EFFECT_NAMES).is_err());
        assert!(parse_emitters(&[1, 0, 1, 0, 8, 0, 0, 0], &[]).is_err());
        assert!(parse_effects(&[1, 0, 1, 0, 8, 0, 0, 0], &[]).is_err());
        assert!(parse_fixed_records::<48>(&[1, 0, 2, 0, 48, 0, 0, 0], CHUNK_SYSTEM).is_err());
    }
}
