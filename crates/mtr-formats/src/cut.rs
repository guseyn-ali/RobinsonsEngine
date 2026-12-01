//! Cutscenes (`data/cutscene/*.cut`, `data/CutPreview.cut`).
//!
//! # Container
//!
//! A `.cut` is a text header followed by an ordinary `.dbl` bundle (platform tag `DB`):
//!
//! ```text
//! "416    \n"                       decimal header length (bytes before the .dbl), space padded
//! "File ...cut created by DBLMerge\n"
//! "Command line:\n ..."
//! "Contents:\n"
//! "   0: ...\CutPreview.cutbin 1568 \n"   one line per merged part: index, path, size
//! "   1: ...\CutPreview.dbl 1024 \n"
//! "   2: ...\CutPreview.mdb 69888 \n"
//! (NUL / space padding up to the header length)
//! .dbl bundle: file header (0x20) + one chunk per part
//! ```
//!
//! Each part was a one-chunk `.dbl` (0x20 file header + chunk), so
//! `file size = header_len + 0x20 + Σ (part size - 0x20)` (all 47 shipped files).
//! The three chunks are always, in order:
//!
//! * `0x0403` timeline (the `.cutbin`): a stream of tagged values, see [`parse_timeline`].
//! * `0x0092` animation curves (Bézier, per channel), see [`parse_curves`].
//! * `0x0100` skeletal animation, same layout as `.mdb` chunk `0x100`
//!   ([`crate::anim::parse_animations`]): one animation named after the cutscene.
//!
//! # Timeline (`0x0403`)
//!
//! A sequence of `u32 key` + value. The value type depends only on the key ([`key_type`]):
//! 4-byte `i32` / `f32`, or a NUL-terminated ASCII string padded to a 4-byte boundary (the padding
//! bytes are often leftover garbage, not zeros). Stream ends at the chunk's `0xEE` padding.
//!
//! ```text
//! header: 0x00 "file", 0x01 1.4, 0x05 0, 0x06 duration (s), 0x3A, 0x3B duration, 0x22,
//!         0x37/0x38/0x39 strings, 0x02 track count, 0x03 "0".."n-1" (one per track)
//! track:  0x04 id, 0x00 type name (Camera, MainCharacter, EnvironmentalActor, Sound,
//!         TextPoint, Trigger, ParticleEmitter), 0x12 index, 0x13 parent (-1), 0x14 ?,
//!         track fields (0x0D instance name, 0x0E, 0x0F ";model_name=...;..." params, ...),
//!         elements, 0x08 1 (end of track)
//! element: 0x07 start time (s), 0x09 element kind, then kind-specific fields:
//!         3  animation clip: 0x10 name (last 15 chars), 0x1D, 0x3C
//!         5  curve link: 0x15 channel, 0x16 curve name (matches a 0x0092 curve)
//!         6  position: 0x17 0x18 0x19
//!         8  rotation: 0x17 0x18 0x19 0x1A
//!         9  event: 0x31 + 0x1C sound file (`BHG_001.wav`), or 0x2B message + 0x0D target
//!         10, 11 no fields
//!         12 camera lens: 0x1E field of view (degrees), 0x1F, 0x20, 0x21
//! ```
//!
//! Evidence: all 47 shipped timelines parse to the exact end with this key table; track count
//! equals key `0x02` in 47/47; every track ends with `0x08` (208/208); element times lie in
//! `[0, duration]` and never decrease in 207/208 tracks. Meanings of unnamed keys are open.
//!
//! # Curves (`0x0092`)
//!
//! ```text
//! 0x00 u16 count
//! 0x02 u16 1
//! 0x04 u32[count] offsets from chunk start (offs[0] = 4 + 4*count)
//! curve: char[16] name   last 15 characters of the channel name, NUL-terminated
//!        u32 segments    n
//!        u32 flags       0 in 1,132 of 1,165 curves
//!        f32 duration    = time of the last point (all 1,165)
//!        f32 t0, v0      first point
//!        n × (f32 t1, v1, t2, v2, t3, v3)   control 1, control 2, end point
//! ```
//!
//! Record size is exactly `36 + 24n` for all 1,165 curves; in 1,107 the control times sit at
//! exactly 1/3 and 2/3 of the segment, i.e. a cubic Bézier in (time, value). Curve names match the
//! timeline's curve-link names (`0x16`) as a set in 47/47 files.

use thiserror::Error;

use crate::dbl::{Dbl, DblError};

pub const KIND_TIMELINE: u16 = 0x0403;
pub const KIND_CURVES: u16 = 0x0092;
pub const KIND_ANIM: u16 = 0x0100;

#[derive(Debug, Error)]
pub enum CutError {
    #[error("no decimal header length on the first line")]
    HeaderLength,
    #[error("header length {0} is past the end of the file ({1} bytes)")]
    HeaderTooLong(usize, usize),
    #[error("bad Contents line: {0:?}")]
    ContentsLine(String),
    #[error("part sizes give {expected} bytes but the file has {actual}")]
    SizeMismatch { expected: usize, actual: usize },
    #[error("dbl: {0}")]
    Dbl(#[from] DblError),
    #[error("timeline: unknown key {key:#x} at {offset:#x}")]
    UnknownKey { key: u32, offset: usize },
    #[error("timeline: value of key {key:#x} at {offset:#x} runs past the end")]
    Truncated { key: u32, offset: usize },
    #[error("timeline: string at {offset:#x} is not printable ASCII")]
    BadString { offset: usize },
    #[error("curves: {0}")]
    Curves(String),
}

/// One part merged into the `.cut` (from the header's `Contents:` list).
#[derive(Debug, Clone, PartialEq)]
pub struct CutPart {
    pub path: String,
    pub size: u32,
}

#[derive(Debug)]
pub struct CutFile<'a> {
    pub header_len: usize,
    pub parts: Vec<CutPart>,
    pub dbl: Dbl<'a>,
}

impl<'a> CutFile<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, CutError> {
        let first_line = bytes
            .iter()
            .position(|&c| c == b'\n')
            .map(|e| &bytes[..e])
            .ok_or(CutError::HeaderLength)?;
        let header_len: usize = std::str::from_utf8(first_line)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .ok_or(CutError::HeaderLength)?;
        if header_len > bytes.len() {
            return Err(CutError::HeaderTooLong(header_len, bytes.len()));
        }
        let text = String::from_utf8_lossy(&bytes[..header_len]);
        let mut parts = Vec::new();
        let mut in_contents = false;
        for line in text.lines() {
            let line = line.trim_matches(|c: char| c == '\0' || c.is_whitespace());
            if line.starts_with("Contents:") {
                in_contents = true;
                continue;
            }
            if !in_contents || line.is_empty() {
                continue;
            }
            // "N: <path> <size>"
            let Some((idx, rest)) = line.split_once(':') else {
                break;
            };
            if idx.trim().parse::<u32>().is_err() {
                break;
            }
            let (path, size) = rest
                .trim()
                .rsplit_once(' ')
                .and_then(|(p, s)| s.trim().parse::<u32>().ok().map(|s| (p.trim(), s)))
                .ok_or_else(|| CutError::ContentsLine(line.to_owned()))?;
            parts.push(CutPart {
                path: path.to_owned(),
                size,
            });
        }
        if !parts.is_empty() {
            let expected = header_len
                + 0x20
                + parts
                    .iter()
                    .map(|p| (p.size as usize).saturating_sub(0x20))
                    .sum::<usize>();
            if expected != bytes.len() {
                return Err(CutError::SizeMismatch {
                    expected,
                    actual: bytes.len(),
                });
            }
        }
        let dbl = Dbl::parse(&bytes[header_len..])?;
        Ok(Self {
            header_len,
            parts,
            dbl,
        })
    }

    pub fn chunk(&self, kind: u16) -> Option<&'a [u8]> {
        self.dbl
            .chunks
            .iter()
            .find(|c| c.kind == kind)
            .map(|c| c.data)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyType {
    Int,
    Float,
    Str,
}

/// Value type of each timeline key seen in the shipped files; `None` for keys never seen.
pub fn key_type(key: u32) -> Option<KeyType> {
    use KeyType::*;
    Some(match key {
        0x00 | 0x03 | 0x04 | 0x0D | 0x0F | 0x10 | 0x16 | 0x1C | 0x2B | 0x37 | 0x38 | 0x39 => Str,
        0x01 | 0x06 | 0x07 | 0x17..=0x1A | 0x1E..=0x20 | 0x29 | 0x2A | 0x3B | 0x3C => Float,
        0x02
        | 0x05
        | 0x08
        | 0x09
        | 0x0E
        | 0x12..=0x15
        | 0x1D
        | 0x21
        | 0x22
        | 0x27
        | 0x28
        | 0x2D..=0x2F
        | 0x31..=0x34
        | 0x36
        | 0x3A => Int,
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum CutValue {
    Int(i32),
    Float(f32),
    Str(String),
}

impl CutValue {
    pub fn as_f32(&self) -> f32 {
        match self {
            Self::Int(i) => *i as f32,
            Self::Float(f) => *f,
            Self::Str(_) => 0.0,
        }
    }
    pub fn as_i32(&self) -> i32 {
        match self {
            Self::Int(i) => *i,
            Self::Float(f) => *f as i32,
            Self::Str(_) => 0,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub key: u32,
    pub value: CutValue,
}

/// Parses a timeline chunk (`0x0403`) into its key/value tokens.
pub fn parse_timeline(data: &[u8]) -> Result<Vec<Token>, CutError> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        if data[i..].iter().all(|&b| b == 0xEE) {
            break;
        }
        let offset = i;
        let key_bytes = data
            .get(i..i + 4)
            .ok_or(CutError::Truncated { key: 0, offset })?;
        let key = u32::from_le_bytes(key_bytes.try_into().unwrap());
        i += 4;
        let ty = key_type(key).ok_or(CutError::UnknownKey { key, offset })?;
        let value = match ty {
            KeyType::Str => {
                let rest = data.get(i..).unwrap_or(&[]);
                let nul = rest
                    .iter()
                    .position(|&c| c == 0)
                    .ok_or(CutError::Truncated { key, offset })?;
                let s = &rest[..nul];
                if !s.iter().all(|&c| (0x20..0x7F).contains(&c)) {
                    return Err(CutError::BadString { offset: i });
                }
                let end = (i + nul + 1).div_ceil(4) * 4;
                if end > data.len() {
                    return Err(CutError::Truncated { key, offset });
                }
                i = end;
                CutValue::Str(String::from_utf8_lossy(s).into_owned())
            }
            KeyType::Int | KeyType::Float => {
                let raw: [u8; 4] = data
                    .get(i..i + 4)
                    .ok_or(CutError::Truncated { key, offset })?
                    .try_into()
                    .unwrap();
                i += 4;
                if ty == KeyType::Int {
                    CutValue::Int(i32::from_le_bytes(raw))
                } else {
                    CutValue::Float(f32::from_le_bytes(raw))
                }
            }
        };
        out.push(Token { key, value });
    }
    Ok(out)
}

/// One timed entry on a track (`0x07` time, `0x09` kind, then its fields).
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub time: f32,
    pub kind: i32,
    pub fields: Vec<Token>,
}

impl Element {
    pub fn get(&self, key: u32) -> Option<&CutValue> {
        self.fields.iter().find(|t| t.key == key).map(|t| &t.value)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: Option<String>,
    /// Track type name: `Camera`, `MainCharacter`, `EnvironmentalActor`, `Sound`, ...
    pub name: String,
    /// Fields before the first element (`0x12` index, `0x0D` instance name, `0x0F` params, ...).
    pub fields: Vec<Token>,
    pub elements: Vec<Element>,
    /// The track ended with key `0x08`.
    pub closed: bool,
}

impl Track {
    pub fn get(&self, key: u32) -> Option<&CutValue> {
        self.fields.iter().find(|t| t.key == key).map(|t| &t.value)
    }
    /// The actor this track drives (`0x0D`), e.g. `main_character1`, `unclegaston`.
    pub fn instance(&self) -> Option<&str> {
        self.get(0x0D).and_then(CutValue::as_str)
    }
    /// `model_name=` from the `0x0F` parameter string.
    pub fn model_name(&self) -> Option<&str> {
        let params = self.get(0x0F)?.as_str()?;
        params
            .split(';')
            .find_map(|kv| kv.strip_prefix("model_name="))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    pub header: Vec<Token>,
    pub tracks: Vec<Track>,
}

impl Timeline {
    pub fn from_tokens(tokens: &[Token]) -> Self {
        let mut header = Vec::new();
        let mut tracks: Vec<Track> = Vec::new();
        let mut pending_id: Option<String> = None;
        let mut seen_file = false;
        for t in tokens {
            let in_track = tracks.last().is_some_and(|tr| !tr.closed);
            match t.key {
                0x00 if !seen_file => {
                    seen_file = true;
                    header.push(t.clone());
                }
                0x00 => tracks.push(Track {
                    id: pending_id.take(),
                    name: t.value.as_str().unwrap_or_default().to_owned(),
                    fields: Vec::new(),
                    elements: Vec::new(),
                    closed: false,
                }),
                0x04 if !in_track => {
                    pending_id = t.value.as_str().map(str::to_owned);
                }
                0x08 if in_track => {
                    if let Some(tr) = tracks.last_mut() {
                        tr.closed = true;
                    }
                }
                0x07 if in_track => {
                    if let Some(tr) = tracks.last_mut() {
                        tr.elements.push(Element {
                            time: t.value.as_f32(),
                            kind: -1,
                            fields: Vec::new(),
                        });
                    }
                }
                _ if in_track => {
                    let tr = tracks.last_mut().unwrap();
                    match tr.elements.last_mut() {
                        Some(e) if t.key == 0x09 && e.kind == -1 && e.fields.is_empty() => {
                            e.kind = t.value.as_i32();
                        }
                        Some(e) => e.fields.push(t.clone()),
                        None => tr.fields.push(t.clone()),
                    }
                }
                _ => header.push(t.clone()),
            }
        }
        Self { header, tracks }
    }

    fn header_value(&self, key: u32) -> Option<&CutValue> {
        self.header.iter().find(|t| t.key == key).map(|t| &t.value)
    }

    /// Cutscene length in seconds (`0x06`).
    pub fn duration(&self) -> f32 {
        self.header_value(0x06).map_or(0.0, CutValue::as_f32)
    }

    /// Declared track count (`0x02`).
    pub fn declared_tracks(&self) -> Option<i32> {
        self.header_value(0x02).map(CutValue::as_i32)
    }
}

/// A cubic Bézier animation curve in (time, value).
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    pub name: String,
    pub flags: u32,
    pub duration: f32,
    pub start: (f32, f32),
    /// Per segment: control 1, control 2, end point.
    pub segments: Vec<[(f32, f32); 3]>,
}

impl Curve {
    /// Value at time `t` (clamped to the curve's range).
    pub fn eval(&self, t: f32) -> f32 {
        let mut p0 = self.start;
        if t <= p0.0 || self.segments.is_empty() {
            return p0.1;
        }
        for seg in &self.segments {
            let [c1, c2, p3] = *seg;
            if t <= p3.0 {
                let bez = |u: f32, a: f32, b: f32, c: f32, d: f32| {
                    let v = 1.0 - u;
                    v * v * v * a + 3.0 * v * v * u * b + 3.0 * v * u * u * c + u * u * u * d
                };
                // Find u with time(u) = t by bisection (time is monotone in shipped curves).
                let (mut lo, mut hi) = (0.0f32, 1.0f32);
                for _ in 0..32 {
                    let mid = 0.5 * (lo + hi);
                    if bez(mid, p0.0, c1.0, c2.0, p3.0) < t {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                let u = 0.5 * (lo + hi);
                return bez(u, p0.1, c1.1, c2.1, p3.1);
            }
            p0 = p3;
        }
        p0.1
    }
}

/// Parses a curve chunk (`0x0092`).
pub fn parse_curves(data: &[u8]) -> Result<Vec<Curve>, CutError> {
    let err = |m: String| CutError::Curves(m);
    let u32_at = |o: usize| -> Result<u32, CutError> {
        data.get(o..o + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| err(format!("read past end at {o:#x}")))
    };
    let f32_at = |o: usize| u32_at(o).map(f32::from_bits);
    let head = data.get(0..4).ok_or_else(|| err("too small".into()))?;
    let count = u16::from_le_bytes([head[0], head[1]]) as usize;
    let first = 4 + 4 * count;
    let mut curves = Vec::with_capacity(count);
    for i in 0..count {
        let o = u32_at(4 + 4 * i)? as usize;
        if i == 0 && o != first {
            return Err(err(format!("first offset {o:#x}, expected {first:#x}")));
        }
        let name_bytes = data
            .get(o..o + 16)
            .ok_or_else(|| err(format!("curve {i} name past end")))?;
        let nul = name_bytes.iter().position(|&c| c == 0).unwrap_or(16);
        let name = String::from_utf8_lossy(&name_bytes[..nul]).into_owned();
        let n = u32_at(o + 16)? as usize;
        if n > 4096 {
            return Err(err(format!("curve {i} has {n} segments")));
        }
        let size = 36 + 24 * n;
        let end = o + size;
        if end > data.len() {
            return Err(err(format!("curve {i} ({name}) runs past the end")));
        }
        if i + 1 < count {
            let next = u32_at(4 + 4 * (i + 1))? as usize;
            if next != end {
                return Err(err(format!(
                    "curve {i} ({name}): next offset {next:#x}, expected {end:#x}"
                )));
            }
        } else if data[end..].iter().any(|&b| b != 0xEE) {
            return Err(err(format!("bytes after the last curve ({name})")));
        }
        let flags = u32_at(o + 20)?;
        let duration = f32_at(o + 24)?;
        let start = (f32_at(o + 28)?, f32_at(o + 32)?);
        let mut segments = Vec::with_capacity(n);
        for s in 0..n {
            let b = o + 36 + 24 * s;
            let mut seg = [(0.0, 0.0); 3];
            for (j, p) in seg.iter_mut().enumerate() {
                *p = (f32_at(b + 8 * j)?, f32_at(b + 8 * j + 4)?);
            }
            segments.push(seg);
        }
        curves.push(Curve {
            name,
            flags,
            duration,
            start,
            segments,
        });
    }
    Ok(curves)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_key(out: &mut Vec<u8>, key: u32) {
        out.extend_from_slice(&key.to_le_bytes());
    }
    fn push_i(out: &mut Vec<u8>, key: u32, v: i32) {
        push_key(out, key);
        out.extend_from_slice(&v.to_le_bytes());
    }
    fn push_f(out: &mut Vec<u8>, key: u32, v: f32) {
        push_key(out, key);
        out.extend_from_slice(&v.to_le_bytes());
    }
    fn push_s(out: &mut Vec<u8>, key: u32, s: &str, junk: u8) {
        push_key(out, key);
        out.extend_from_slice(s.as_bytes());
        out.push(0);
        while !out.len().is_multiple_of(4) {
            out.push(junk); // padding is not always zero in shipped files
        }
    }

    fn sample_timeline() -> Vec<u8> {
        let mut b = Vec::new();
        push_s(&mut b, 0x00, "file", 0x96);
        push_f(&mut b, 0x01, 1.4);
        push_f(&mut b, 0x06, 2.5);
        push_i(&mut b, 0x02, 1);
        push_s(&mut b, 0x03, "0", 0);
        push_s(&mut b, 0x04, "0", 0);
        push_s(&mut b, 0x00, "MainCharacter", 0);
        push_i(&mut b, 0x12, 0);
        push_i(&mut b, 0x13, -1);
        push_s(&mut b, 0x0D, "main_character1", 0);
        push_s(
            &mut b,
            0x0F,
            ";model_name=characters\\x;cut_scene_shadow_alpha=1",
            0,
        );
        push_f(&mut b, 0x07, 0.0);
        push_i(&mut b, 0x09, 6);
        push_f(&mut b, 0x17, 1.0);
        push_f(&mut b, 0x18, 2.0);
        push_f(&mut b, 0x19, 3.0);
        push_f(&mut b, 0x07, 1.5);
        push_i(&mut b, 0x09, 5);
        push_i(&mut b, 0x15, 1);
        push_s(&mut b, 0x16, "x_1_0", 0x01);
        push_i(&mut b, 0x08, 1);
        b.extend_from_slice(&[0xEE; 8]);
        b
    }

    #[test]
    fn timeline_tokens_tracks_and_elements() {
        let toks = parse_timeline(&sample_timeline()).unwrap();
        assert_eq!(toks.len(), 21);
        let tl = Timeline::from_tokens(&toks);
        assert_eq!(tl.duration(), 2.5);
        assert_eq!(tl.declared_tracks(), Some(1));
        assert_eq!(tl.tracks.len(), 1);
        let tr = &tl.tracks[0];
        assert_eq!(tr.id.as_deref(), Some("0"));
        assert_eq!(tr.name, "MainCharacter");
        assert_eq!(tr.instance(), Some("main_character1"));
        assert_eq!(tr.model_name(), Some("characters\\x"));
        assert!(tr.closed);
        assert_eq!(tr.elements.len(), 2);
        assert_eq!(tr.elements[0].kind, 6);
        assert_eq!(tr.elements[0].get(0x18), Some(&CutValue::Float(2.0)));
        assert_eq!(tr.elements[1].time, 1.5);
        assert_eq!(
            tr.elements[1].get(0x16),
            Some(&CutValue::Str("x_1_0".into()))
        );
    }

    #[test]
    fn timeline_rejects_unknown_keys_and_truncation() {
        let mut b = Vec::new();
        push_i(&mut b, 0x0A, 0);
        assert!(matches!(
            parse_timeline(&b),
            Err(CutError::UnknownKey { key: 0x0A, .. })
        ));
        let mut b = Vec::new();
        push_key(&mut b, 0x06);
        b.extend_from_slice(&[0, 0]);
        assert!(matches!(
            parse_timeline(&b),
            Err(CutError::Truncated { .. })
        ));
    }

    fn sample_curves() -> Vec<u8> {
        // Two curves: a 1-segment ramp 0 -> 3 over 3 s, then a constant.
        let mut b = Vec::new();
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        let first = 4 + 8u32;
        b.extend_from_slice(&first.to_le_bytes());
        b.extend_from_slice(&(first + 60).to_le_bytes());
        let mut rec = |name: &str, pts: &[f32]| {
            let mut n = [0u8; 16];
            n[..name.len()].copy_from_slice(name.as_bytes());
            b.extend_from_slice(&n);
            b.extend_from_slice(&1u32.to_le_bytes());
            b.extend_from_slice(&0u32.to_le_bytes());
            for v in pts {
                b.extend_from_slice(&v.to_le_bytes());
            }
        };
        rec("ramp_1_0", &[3.0, 0.0, 0.0, 1.0, 1.0, 2.0, 2.0, 3.0, 3.0]);
        rec(
            "flat_2_0",
            &[2.0, 0.0, 5.0, 0.667, 5.0, 1.333, 5.0, 2.0, 5.0],
        );
        b.extend_from_slice(&[0xEE; 8]);
        b
    }

    #[test]
    fn curves_parse_and_evaluate() {
        let c = parse_curves(&sample_curves()).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].name, "ramp_1_0");
        assert_eq!(c[0].duration, 3.0);
        assert!((c[0].eval(1.5) - 1.5).abs() < 1e-3);
        assert_eq!(c[0].eval(-1.0), 0.0);
        assert_eq!(c[0].eval(10.0), 3.0);
        assert!((c[1].eval(1.0) - 5.0).abs() < 1e-4);
        let mut bad = sample_curves();
        bad[4] = 0x20; // first offset no longer 4 + 4*count
        assert!(parse_curves(&bad).is_err());
    }

    #[test]
    fn container_header_and_size_check() {
        // Header + a one-chunk DB bundle.
        let mut dbl = vec![0u8; 0x20];
        dbl[0] = 0x30;
        dbl[8] = b'D';
        dbl[9] = b'B';
        dbl[0x18] = 1;
        let mut chunk = vec![0u8; 0x40];
        chunk[0..2].copy_from_slice(&KIND_TIMELINE.to_le_bytes());
        chunk[4..8].copy_from_slice(&32u32.to_le_bytes());
        dbl.extend_from_slice(&chunk);
        dbl.extend_from_slice(&[0xEE; 32]);
        let part = (0x20 + 0x40 + 32) as u32;
        let mut text = format!("64      \nContents:\n   0: a.cutbin {part} \n").into_bytes();
        text.resize(64, b' ');
        let mut file = text.clone();
        file.extend_from_slice(&dbl);
        let cut = CutFile::parse(&file).unwrap();
        assert_eq!(cut.header_len, 64);
        assert_eq!(cut.parts.len(), 1);
        assert!(cut.chunk(KIND_TIMELINE).is_some());
        file.push(0);
        assert!(CutFile::parse(&file).is_err());
    }
}
