//! Camera and actor path chunks (`0x203` polylines and `0x210` spline curves).
//!
//! Both chunks start with `u16 count`, `u16 version`, followed by `count` `u32`
//! byte offsets from the start of the chunk payload.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CampathError {
    #[error("chunk too short")]
    TooShort,
    #[error("out-of-bounds offset {0:#x}")]
    OutOfBounds(usize),
    #[error("invalid record size at index {index}: expected {expected}, got {actual}")]
    BadRecordSize {
        index: usize,
        expected: usize,
        actual: usize,
    },
}

#[derive(Debug, Clone)]
pub struct PathPolyline {
    pub name: String,
    pub points: Vec<[f32; 3]>,
}

#[derive(Debug, Clone)]
pub struct PathSpline {
    pub name: String,
    pub degree: u32,
    pub control_points: Vec<[f32; 3]>,
}

fn read_u16(data: &[u8], off: usize) -> Result<u16, CampathError> {
    let bytes: [u8; 2] = data
        .get(off..off + 2)
        .ok_or(CampathError::OutOfBounds(off))?
        .try_into()
        .map_err(|_| CampathError::OutOfBounds(off))?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32(data: &[u8], off: usize) -> Result<u32, CampathError> {
    let bytes: [u8; 4] = data
        .get(off..off + 4)
        .ok_or(CampathError::OutOfBounds(off))?
        .try_into()
        .map_err(|_| CampathError::OutOfBounds(off))?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_f32(data: &[u8], off: usize) -> Result<f32, CampathError> {
    Ok(f32::from_bits(read_u32(data, off)?))
}

fn read_cstr(data: &[u8], off: usize) -> Result<String, CampathError> {
    let slice = data.get(off..).ok_or(CampathError::OutOfBounds(off))?;
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    Ok(String::from_utf8_lossy(&slice[..end]).into_owned())
}

fn parse_offset_table(payload: &[u8]) -> Result<Vec<(usize, usize)>, CampathError> {
    if payload.len() < 4 {
        return Err(CampathError::TooShort);
    }
    let count = read_u16(payload, 0)? as usize;
    let table_end = 4 + count * 4;
    if table_end > payload.len() {
        return Err(CampathError::OutOfBounds(table_end));
    }
    let mut offs = Vec::with_capacity(count);
    for i in 0..count {
        offs.push(read_u32(payload, 4 + i * 4)? as usize);
    }
    let mut ranges = Vec::with_capacity(count);
    for i in 0..count {
        let start = offs[i];
        let end = if i + 1 < count {
            offs[i + 1]
        } else {
            payload.len()
        };
        if start > end || end > payload.len() {
            return Err(CampathError::OutOfBounds(end));
        }
        ranges.push((start, end));
    }
    Ok(ranges)
}

/// Parse a `.dbl` chunk `0x203` (polyline paths).
pub fn parse_polylines_chunk(payload: &[u8]) -> Result<Vec<PathPolyline>, CampathError> {
    let ranges = parse_offset_table(payload)?;
    let mut out = Vec::with_capacity(ranges.len());
    for (index, (start, end)) in ranges.into_iter().enumerate() {
        let rec = &payload[start..end];
        if rec.len() < 0x48 {
            return Err(CampathError::TooShort);
        }
        let name = read_cstr(&rec[..0x40.min(rec.len())], 0)?;
        let npts = read_u32(rec, 0x40)? as usize;
        let expected = 0x48 + npts * 12;
        if expected != rec.len() {
            return Err(CampathError::BadRecordSize {
                index,
                expected,
                actual: rec.len(),
            });
        }
        let mut points = Vec::with_capacity(npts);
        for p in 0..npts {
            let off = 0x48 + p * 12;
            points.push([
                read_f32(rec, off)?,
                read_f32(rec, off + 4)?,
                read_f32(rec, off + 8)?,
            ]);
        }
        out.push(PathPolyline { name, points });
    }
    Ok(out)
}

/// Parse a `.dbl` chunk `0x210` (spline control-point paths).
pub fn parse_splines_chunk(payload: &[u8]) -> Result<Vec<PathSpline>, CampathError> {
    let ranges = parse_offset_table(payload)?;
    let mut out = Vec::with_capacity(ranges.len());
    for (index, (start, end)) in ranges.into_iter().enumerate() {
        let rec = &payload[start..end];
        if rec.len() < 0x20 {
            return Err(CampathError::TooShort);
        }
        let degree = read_u32(rec, 0)?;
        let npts = read_u32(rec, 4)? as usize;
        let name_off = 0x20 + npts * 12 + 24;
        if name_off >= rec.len() {
            return Err(CampathError::BadRecordSize {
                index,
                expected: name_off + 1,
                actual: rec.len(),
            });
        }
        let mut control_points = Vec::with_capacity(npts);
        for p in 0..npts {
            let off = 0x20 + p * 12;
            control_points.push([
                read_f32(rec, off)?,
                read_f32(rec, off + 4)?,
                read_f32(rec, off + 8)?,
            ]);
        }
        let name = read_cstr(rec, name_off)?;
        out.push(PathSpline {
            name,
            degree,
            control_points,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_polyline_and_spline() {
        let mut poly = vec![0u8; 4 + 4 + 0x48 + 24];
        poly[0..2].copy_from_slice(&1u16.to_le_bytes());
        poly[2..4].copy_from_slice(&1u16.to_le_bytes());
        poly[4..8].copy_from_slice(&8u32.to_le_bytes());
        poly[8..15].copy_from_slice(b"cam_p1\0");
        poly[8 + 0x40..8 + 0x44].copy_from_slice(&2u32.to_le_bytes());
        poly[8 + 0x48..8 + 0x4c].copy_from_slice(&1.0f32.to_bits().to_le_bytes());
        poly[8 + 0x54..8 + 0x58].copy_from_slice(&5.0f32.to_bits().to_le_bytes());
        let parsed = parse_polylines_chunk(&poly).expect("parse 0x203");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "cam_p1");
        assert_eq!(parsed[0].points.len(), 2);
        assert_eq!(parsed[0].points[0][0], 1.0);
        assert_eq!(parsed[0].points[1][0], 5.0);

        let name = b"cam_p1\0";
        let rec_len = 0x20 + 24 + 24 + name.len();
        let mut spl = vec![0u8; 8 + rec_len];
        spl[0..2].copy_from_slice(&1u16.to_le_bytes());
        spl[2..4].copy_from_slice(&1u16.to_le_bytes());
        spl[4..8].copy_from_slice(&8u32.to_le_bytes());
        spl[8..12].copy_from_slice(&3u32.to_le_bytes());
        spl[12..16].copy_from_slice(&2u32.to_le_bytes());
        spl[8 + 0x20..8 + 0x24].copy_from_slice(&2.0f32.to_bits().to_le_bytes());
        let name_off = 8 + 0x20 + 24 + 24;
        spl[name_off..name_off + name.len()].copy_from_slice(name);
        let s = parse_splines_chunk(&spl).expect("parse 0x210");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "cam_p1");
        assert_eq!(s[0].degree, 3);
        assert_eq!(s[0].control_points[0][0], 2.0);
    }

    #[test]
    fn rejects_short_chunk() {
        assert!(matches!(
            parse_polylines_chunk(&[0u8; 2]),
            Err(CampathError::TooShort)
        ));
    }
}
