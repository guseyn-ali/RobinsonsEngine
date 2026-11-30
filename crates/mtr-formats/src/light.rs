//! Level lights (`.dbl` chunk `0x200`) and locators (`.dbl` chunk `0x201`).
//!
//! # Lights (`0x200`)
//!
//! Layout (little-endian):
//!
//! ```text
//! 0x00 u16  count          number of light records
//! 0x02 u16  version        9 in every shipped file
//! 0x04 u32[count] offsets  from chunk start; offs[0] = align16(4 + count * 4),
//!                          offs[i] = offs[0] + i * 0xD0
//!
//! Light record (0xD0 bytes):
//!   0x00 f32[4] color      RGBA (alpha is 0.0 in every shipped record)
//!   0x10 f32[4] color2     identical to color in every shipped record
//!   0x20 f32[3] position   level-space position (x, y, z)
//!   0x2C f32[3] position2  identical to position in every shipped record
//!   0x38 f32[3] direction  unit vector (0, 0, 1 when unused)
//!   0x44 f32[6] reserved   all 0.0 in every shipped record
//!   0x5C u32    kind       0 = point, 4 = directional, 5 = ambient
//!   0x60 f32[9] params     +0x68 typically 0.1; +0x70/+0x74 = 1.0; +0x78/+0x7C
//!                          non-zero only on point lights (exact meaning unknown)
//!   0x84 u32    flags_84   0x70 in every shipped record
//!   0x88 char[72] name     NUL-terminated ASCII name, NUL-padded
//! ```
//!
//! # Locators (`0x201`)
//!
//! Layout (little-endian):
//!
//! ```text
//! 0x00 u16  count          number of locator records
//! 0x02 u16  version        1 in every shipped file
//! 0x04 u32[count] offsets  from chunk start; offs[0] = 4 + count * 4
//!
//! Locator record (variable size, 4-byte aligned with 0xEE padding):
//!   0x00 f32[3] position   level-space position (x, y, z)
//!   0x0C char[] name       NUL-terminated ASCII name, padded with 0xEE
//! ```

use thiserror::Error;

pub const LIGHT_CHUNK: u16 = 0x200;
pub const LOCATOR_CHUNK: u16 = 0x201;
pub const LIGHT_RECORD_SIZE: usize = 0xD0;
pub const LIGHT_VERSION: u16 = 9;
pub const LOCATOR_VERSION: u16 = 1;

#[derive(Debug, Error)]
pub enum LightError {
    #[error("chunk too small ({len} bytes, need at least {need})")]
    TooSmall { len: usize, need: usize },
    #[error("unexpected {chunk} version {version} (expected {expected})")]
    Version {
        chunk: &'static str,
        version: u16,
        expected: u16,
    },
    #[error("record {index} offset {offset:#x} invalid (expected {expected:#x})")]
    BadOffset {
        index: usize,
        offset: u32,
        expected: usize,
    },
    #[error("record {index} runs past end of chunk (end {end:#x}, len {len:#x})")]
    OutOfBounds {
        index: usize,
        end: usize,
        len: usize,
    },
    #[error("record {index} has non-finite float in {field}")]
    NonFinite { index: usize, field: &'static str },
    #[error("record {index} name is not NUL-terminated")]
    UnterminatedName { index: usize },
    #[error("record {index} name is not valid UTF-8")]
    InvalidUtf8 { index: usize },
    #[error("locator {index} has non-0xEE padding byte {byte:#04x}")]
    BadPadding { index: usize, byte: u8 },
    #[error("{0} trailing non-padding bytes after last record")]
    TrailingBytes(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightKind {
    Point,
    Directional,
    Ambient,
    Unknown(u32),
}

impl LightKind {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            0 => Self::Point,
            4 => Self::Directional,
            5 => Self::Ambient,
            other => Self::Unknown(other),
        }
    }

    pub fn raw(self) -> u32 {
        match self {
            Self::Point => 0,
            Self::Directional => 4,
            Self::Ambient => 5,
            Self::Unknown(v) => v,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Light {
    pub name: String,
    pub kind: LightKind,
    pub color: [f32; 4],
    pub color2: [f32; 4],
    pub position: [f32; 3],
    pub position2: [f32; 3],
    pub direction: [f32; 3],
    pub reserved_44: [f32; 6],
    pub params: [f32; 9],
    pub flags_84: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Locator {
    pub name: String,
    pub position: [f32; 3],
}

fn read_u16(d: &[u8], off: usize) -> Result<u16, LightError> {
    let b: [u8; 2] = d
        .get(off..off + 2)
        .ok_or(LightError::TooSmall {
            len: d.len(),
            need: off + 2,
        })?
        .try_into()
        .unwrap();
    Ok(u16::from_le_bytes(b))
}

fn read_u32(d: &[u8], off: usize) -> Result<u32, LightError> {
    let b: [u8; 4] = d
        .get(off..off + 4)
        .ok_or(LightError::TooSmall {
            len: d.len(),
            need: off + 4,
        })?
        .try_into()
        .unwrap();
    Ok(u32::from_le_bytes(b))
}

fn read_f32(d: &[u8], off: usize) -> Result<f32, LightError> {
    let b: [u8; 4] = d
        .get(off..off + 4)
        .ok_or(LightError::TooSmall {
            len: d.len(),
            need: off + 4,
        })?
        .try_into()
        .unwrap();
    Ok(f32::from_le_bytes(b))
}

fn read_f32_array<const N: usize>(
    d: &[u8],
    off: usize,
    index: usize,
    field: &'static str,
) -> Result<[f32; N], LightError> {
    let mut out = [0.0f32; N];
    for (i, slot) in out.iter_mut().enumerate() {
        let v = read_f32(d, off + i * 4)?;
        if !v.is_finite() {
            return Err(LightError::NonFinite { index, field });
        }
        *slot = v;
    }
    Ok(out)
}

fn trim_ee_tail(data: &[u8]) -> &[u8] {
    let end = data.iter().rposition(|&b| b != 0xEE).map_or(0, |i| i + 1);
    &data[..end]
}

/// Parses a `0x200` lights chunk. Accepts raw chunk data (with `0xEE` tail padding) or trimmed data.
pub fn parse_lights(data: &[u8]) -> Result<Vec<Light>, LightError> {
    let data = trim_ee_tail(data);
    if data.len() < 4 {
        return Err(LightError::TooSmall {
            len: data.len(),
            need: 4,
        });
    }
    let count = read_u16(data, 0)? as usize;
    let version = read_u16(data, 2)?;
    if version != LIGHT_VERSION {
        return Err(LightError::Version {
            chunk: "0x200",
            version,
            expected: LIGHT_VERSION,
        });
    }
    let table_end = 4 + count * 4;
    if data.len() < table_end {
        return Err(LightError::TooSmall {
            len: data.len(),
            need: table_end,
        });
    }
    if count == 0 {
        if data.len() > 4 {
            return Err(LightError::TrailingBytes(data.len() - 4));
        }
        return Ok(Vec::new());
    }

    let expected_first = (table_end + 15) & !15;
    let mut lights = Vec::with_capacity(count);
    for i in 0..count {
        let offset = read_u32(data, 4 + i * 4)?;
        let expected = expected_first + i * LIGHT_RECORD_SIZE;
        if offset as usize != expected {
            return Err(LightError::BadOffset {
                index: i,
                offset,
                expected,
            });
        }
        let end = expected + LIGHT_RECORD_SIZE;
        if end > data.len() {
            return Err(LightError::OutOfBounds {
                index: i,
                end,
                len: data.len(),
            });
        }
        let rec = &data[expected..end];
        let color = read_f32_array(rec, 0x00, i, "color")?;
        let color2 = read_f32_array(rec, 0x10, i, "color2")?;
        let position = read_f32_array(rec, 0x20, i, "position")?;
        let position2 = read_f32_array(rec, 0x2C, i, "position2")?;
        let direction = read_f32_array(rec, 0x38, i, "direction")?;
        let reserved_44 = read_f32_array(rec, 0x44, i, "reserved_44")?;
        let kind = LightKind::from_raw(read_u32(rec, 0x5C)?);
        let params = read_f32_array(rec, 0x60, i, "params")?;
        let flags_84 = read_u32(rec, 0x84)?;
        let name_bytes = &rec[0x88..LIGHT_RECORD_SIZE];
        let nul = name_bytes
            .iter()
            .position(|&b| b == 0)
            .ok_or(LightError::UnterminatedName { index: i })?;
        let name = std::str::from_utf8(&name_bytes[..nul])
            .map_err(|_| LightError::InvalidUtf8 { index: i })?
            .to_owned();

        lights.push(Light {
            name,
            kind,
            color,
            color2,
            position,
            position2,
            direction,
            reserved_44,
            params,
            flags_84,
        });
    }

    let expected_end = expected_first + count * LIGHT_RECORD_SIZE;
    if data.len() > expected_end {
        return Err(LightError::TrailingBytes(data.len() - expected_end));
    }

    Ok(lights)
}

/// Parses a `0x201` locators chunk. Accepts raw chunk data (with `0xEE` tail padding) or trimmed data.
pub fn parse_locators(data: &[u8]) -> Result<Vec<Locator>, LightError> {
    let data = trim_ee_tail(data);
    if data.len() < 4 {
        return Err(LightError::TooSmall {
            len: data.len(),
            need: 4,
        });
    }
    let count = read_u16(data, 0)? as usize;
    let version = read_u16(data, 2)?;
    if version != LOCATOR_VERSION {
        return Err(LightError::Version {
            chunk: "0x201",
            version,
            expected: LOCATOR_VERSION,
        });
    }
    let table_end = 4 + count * 4;
    if data.len() < table_end {
        return Err(LightError::TooSmall {
            len: data.len(),
            need: table_end,
        });
    }
    if count == 0 {
        if data.len() > 4 {
            return Err(LightError::TrailingBytes(data.len() - 4));
        }
        return Ok(Vec::new());
    }

    let mut offsets = Vec::with_capacity(count);
    for i in 0..count {
        let off = read_u32(data, 4 + i * 4)? as usize;
        if i == 0 && off != table_end {
            return Err(LightError::BadOffset {
                index: 0,
                offset: off as u32,
                expected: table_end,
            });
        }
        if i > 0 && off <= offsets[i - 1] {
            return Err(LightError::BadOffset {
                index: i,
                offset: off as u32,
                expected: offsets[i - 1] + 16,
            });
        }
        if off + 13 > data.len() {
            return Err(LightError::OutOfBounds {
                index: i,
                end: off + 13,
                len: data.len(),
            });
        }
        offsets.push(off);
    }

    let mut locators = Vec::with_capacity(count);
    for (i, &start) in offsets.iter().enumerate() {
        let end = offsets.get(i + 1).copied().unwrap_or(data.len());
        let rec = &data[start..end];
        let position = read_f32_array(rec, 0x00, i, "position")?;
        let rest = &rec[12..];
        let nul = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or(LightError::UnterminatedName { index: i })?;
        let name = std::str::from_utf8(&rest[..nul])
            .map_err(|_| LightError::InvalidUtf8 { index: i })?
            .to_owned();
        for &b in &rest[nul + 1..] {
            if b != 0xEE {
                return Err(LightError::BadPadding { index: i, byte: b });
            }
        }
        locators.push(Locator { name, position });
    }

    Ok(locators)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_f32s(buf: &mut Vec<u8>, vals: &[f32]) {
        for &v in vals {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    }

    /// (name, kind, colour, position, direction)
    type TestLight<'a> = (&'a str, LightKind, [f32; 4], [f32; 3], [f32; 3]);

    fn build_light_chunk(entries: &[TestLight]) -> Vec<u8> {
        let count = entries.len();
        let first_off = (4 + count * 4 + 15) & !15;
        let mut out = Vec::new();
        out.extend_from_slice(&(count as u16).to_le_bytes());
        out.extend_from_slice(&LIGHT_VERSION.to_le_bytes());
        for i in 0..count {
            out.extend_from_slice(&((first_off + i * LIGHT_RECORD_SIZE) as u32).to_le_bytes());
        }
        out.resize(first_off, 0);
        for (name, kind, color, pos, dir) in entries {
            let start = out.len();
            push_f32s(&mut out, color);
            push_f32s(&mut out, color);
            push_f32s(&mut out, pos);
            push_f32s(&mut out, pos);
            push_f32s(&mut out, dir);
            push_f32s(&mut out, &[0.0; 6]);
            out.extend_from_slice(&kind.raw().to_le_bytes());
            push_f32s(&mut out, &[0.0, 0.0, 0.1, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0]);
            out.extend_from_slice(&0x70u32.to_le_bytes());
            let mut name_buf = [0u8; 72];
            let nb = name.as_bytes();
            name_buf[..nb.len()].copy_from_slice(nb);
            out.extend_from_slice(&name_buf);
            assert_eq!(out.len() - start, LIGHT_RECORD_SIZE);
        }
        out
    }

    fn build_locator_chunk(entries: &[(&str, [f32; 3])]) -> Vec<u8> {
        let count = entries.len();
        let table_end = 4 + count * 4;
        let mut body = Vec::new();
        let mut offsets = Vec::with_capacity(count);
        for (name, pos) in entries {
            offsets.push((table_end + body.len()) as u32);
            push_f32s(&mut body, pos);
            body.extend_from_slice(name.as_bytes());
            body.push(0);
            while body.len() % 4 != 0 {
                body.push(0xEE);
            }
        }
        let mut out = Vec::new();
        out.extend_from_slice(&(count as u16).to_le_bytes());
        out.extend_from_slice(&LOCATOR_VERSION.to_le_bytes());
        for o in offsets {
            out.extend_from_slice(&o.to_le_bytes());
        }
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn parses_synthetic_lights() {
        let mut bytes = build_light_chunk(&[
            (
                "ambientLight1",
                LightKind::Ambient,
                [0.2, 0.3, 0.4, 0.0],
                [1.0, 2.0, 3.0],
                [0.0, 0.0, 1.0],
            ),
            (
                "pointLight1",
                LightKind::Point,
                [1.0, 0.8, 0.5, 0.0],
                [-5.0, 10.0, 2.5],
                [0.0, 1.0, 0.0],
            ),
        ]);
        // Append chunk-end 0xEE padding to verify raw chunk handling.
        bytes.extend_from_slice(&[0xEE; 16]);
        let lights = parse_lights(&bytes).unwrap();
        assert_eq!(lights.len(), 2);
        assert_eq!(lights[0].name, "ambientLight1");
        assert_eq!(lights[0].kind, LightKind::Ambient);
        assert_eq!(lights[0].color, [0.2, 0.3, 0.4, 0.0]);
        assert_eq!(lights[1].name, "pointLight1");
        assert_eq!(lights[1].kind, LightKind::Point);
        assert_eq!(lights[1].position, [-5.0, 10.0, 2.5]);
    }

    #[test]
    fn rejects_bad_light_trailing_and_non_finite() {
        let mut bytes = build_light_chunk(&[(
            "sun",
            LightKind::Directional,
            [1.0, 1.0, 1.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        )]);
        bytes.push(0x01);
        assert!(matches!(
            parse_lights(&bytes),
            Err(LightError::TrailingBytes(1))
        ));

        let nan_bytes = build_light_chunk(&[(
            "sun",
            LightKind::Directional,
            [1.0, 1.0, 1.0, 0.0],
            [f32::NAN, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        )]);
        assert!(matches!(
            parse_lights(&nan_bytes),
            Err(LightError::NonFinite {
                index: 0,
                field: "position"
            })
        ));
        // Also reject unterminated name.
        let mut bad_name = build_light_chunk(&[(
            "sun",
            LightKind::Directional,
            [1.0, 1.0, 1.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        )]);
        bad_name[0x10 + 0x88..0x10 + 0xD0].fill(b'A');
        assert!(matches!(
            parse_lights(&bad_name),
            Err(LightError::UnterminatedName { index: 0 })
        ));
    }

    #[test]
    fn parses_synthetic_locators_and_validates() {
        let mut bytes = build_locator_chunk(&[
            ("Final_spawn", [10.0, 20.0, -5.0]),
            ("LOC_sandDoor_up", [1.5, 2.5, 3.5]),
        ]);
        bytes.extend_from_slice(&[0xEE; 8]);
        let locs = parse_locators(&bytes).unwrap();
        assert_eq!(locs.len(), 2);
        assert_eq!(locs[0].name, "Final_spawn");
        assert_eq!(locs[0].position, [10.0, 20.0, -5.0]);
        assert_eq!(locs[1].name, "LOC_sandDoor_up");

        // Corrupt padding byte between records.
        let mut bad_pad = build_locator_chunk(&[("a", [0.0; 3]), ("b", [1.0; 3])]);
        // First record starts at 4 + 8 = 12; 12 bytes pos + "a\0" (2 bytes) = 14 -> 2 bytes pad at 26..28.
        bad_pad[26] = 0xAA;
        assert!(matches!(
            parse_locators(&bad_pad),
            Err(LightError::BadPadding {
                index: 0,
                byte: 0xAA
            })
        ));
    }
}
