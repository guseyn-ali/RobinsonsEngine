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

impl PathPolyline {
    pub fn length(&self) -> f32 {
        self.points.windows(2).map(|w| dist(w[0], w[1])).sum()
    }
}

#[derive(Debug, Clone)]
pub struct PathSpline {
    pub name: String,
    pub degree: u32,
    pub control_points: Vec<[f32; 3]>,
    pub knots: Vec<f32>,
}

impl PathSpline {
    /// Evaluate the B-spline at normalized parameter `t` in `0.0..=1.0` using
    /// Cox-de Boor with the stored knot vector.
    pub fn eval(&self, t: f32) -> [f32; 3] {
        let n = self.control_points.len();
        if n == 0 {
            return [0.0; 3];
        }
        if n == 1 {
            return self.control_points[0];
        }
        let deg = (self.degree as usize).min(n - 1);
        if deg == 0 || self.knots.len() < n + deg - 1 {
            return eval_polyline(&self.control_points, t);
        }

        let mut k_full = Vec::with_capacity(self.knots.len() + 2);
        k_full.push(self.knots[0]);
        k_full.extend_from_slice(&self.knots);
        k_full.push(*self.knots.last().unwrap_or(&1.0));

        let u0 = k_full[deg];
        let u1 = k_full[n];
        if u1 <= u0 {
            return self.control_points[0];
        }
        let tc = t.clamp(0.0, 1.0);
        let u = if tc >= 1.0 {
            u1 - 1e-6 * (u1 - u0)
        } else {
            u0 + tc * (u1 - u0)
        };

        let mut k = n - 1;
        for idx in deg..n {
            if k_full[idx] <= u && u < k_full[idx + 1] {
                k = idx;
                break;
            }
        }

        let mut p: Vec<[f32; 3]> = (k - deg..=k).map(|j| self.control_points[j]).collect();
        for r in 1..=deg {
            for j in (r..=deg).rev() {
                let left = k_full[j + k - deg];
                let right = k_full[j + 1 + k - r];
                let denom = right - left;
                let alpha = if denom.abs() > 1e-12 {
                    (u - left) / denom
                } else {
                    0.0
                };
                for c in 0..3 {
                    p[j][c] = (1.0 - alpha) * p[j - 1][c] + alpha * p[j][c];
                }
            }
        }
        p[deg]
    }

    /// Evaluate the tangent vector at normalized parameter `t` in `0.0..=1.0`.
    pub fn tangent(&self, t: f32) -> [f32; 3] {
        let eps = 1e-3f32;
        let t0 = (t - eps).clamp(0.0, 1.0);
        let t1 = (t + eps).clamp(0.0, 1.0);
        let p0 = self.eval(t0);
        let p1 = self.eval(t1);
        let d = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if len > 1e-6 {
            [d[0] / len, d[1] / len, d[2] / len]
        } else {
            [0.0, 0.0, 1.0]
        }
    }

    /// Approximate arc length over 64 uniform parameter samples.
    pub fn length(&self) -> f32 {
        let steps = 64;
        let mut total = 0.0f32;
        let mut prev = self.eval(0.0);
        for i in 1..=steps {
            let cur = self.eval(i as f32 / steps as f32);
            total += dist(prev, cur);
            prev = cur;
        }
        total
    }

    /// Approximate normalized parameter `t` in `0.0..=1.0` for an arc-length distance.
    pub fn t_from_distance(&self, distance: f32) -> f32 {
        let steps = 64;
        if distance <= 0.0 {
            return 0.0;
        }
        let mut accum = 0.0f32;
        let mut prev = self.eval(0.0);
        for i in 1..=steps {
            let t1 = i as f32 / steps as f32;
            let cur = self.eval(t1);
            let seg = dist(prev, cur);
            if accum + seg >= distance && seg > 1e-6 {
                let t0 = (i - 1) as f32 / steps as f32;
                let frac = (distance - accum) / seg;
                return t0 + frac * (t1 - t0);
            }
            accum += seg;
            prev = cur;
        }
        1.0
    }

    /// Nearest arc-length distance on the spline to `point`.
    pub fn nearest_distance(&self, point: [f32; 3]) -> f32 {
        let steps = 64;
        let mut best_d2 = f32::MAX;
        let mut best_dist = 0.0f32;
        let mut accum = 0.0f32;
        let mut prev = self.eval(0.0);
        for i in 1..=steps {
            let cur = self.eval(i as f32 / steps as f32);
            let seg_len = dist(prev, cur);
            let ab = [cur[0] - prev[0], cur[1] - prev[1], cur[2] - prev[2]];
            let ap = [point[0] - prev[0], point[1] - prev[1], point[2] - prev[2]];
            let ab2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
            let frac = if ab2 > 1e-12 {
                ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / ab2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let q = [
                prev[0] + ab[0] * frac,
                prev[1] + ab[1] * frac,
                prev[2] + ab[2] * frac,
            ];
            let d2 =
                (point[0] - q[0]).powi(2) + (point[1] - q[1]).powi(2) + (point[2] - q[2]).powi(2);
            if d2 < best_d2 {
                best_d2 = d2;
                best_dist = accum + seg_len * frac;
            }
            accum += seg_len;
            prev = cur;
        }
        best_dist
    }

    /// Evaluate as a single de Casteljau Bézier curve (used for basis comparison).
    pub fn eval_bezier(&self, t: f32) -> [f32; 3] {
        if self.control_points.is_empty() {
            return [0.0; 3];
        }
        let tc = t.clamp(0.0, 1.0);
        let mut cur = self.control_points.clone();
        while cur.len() > 1 {
            cur = cur
                .windows(2)
                .map(|w| {
                    [
                        (1.0 - tc) * w[0][0] + tc * w[1][0],
                        (1.0 - tc) * w[0][1] + tc * w[1][1],
                        (1.0 - tc) * w[0][2] + tc * w[1][2],
                    ]
                })
                .collect();
        }
        cur[0]
    }

    /// Evaluate as a uniform Catmull-Rom spline (used for basis comparison).
    pub fn eval_catmull_rom(&self, t: f32) -> [f32; 3] {
        let pts = &self.control_points;
        if pts.len() < 4 {
            return self.eval_bezier(t);
        }
        let spans = pts.len() - 3;
        let u = t.clamp(0.0, 1.0) * spans as f32;
        let seg = (u as usize).min(spans - 1);
        let s = u - seg as f32;
        let s2 = s * s;
        let s3 = s2 * s;
        let (p0, p1, p2, p3) = (pts[seg], pts[seg + 1], pts[seg + 2], pts[seg + 3]);
        let mut out = [0.0; 3];
        for c in 0..3 {
            out[c] = 0.5
                * (2.0 * p1[c]
                    + (-p0[c] + p2[c]) * s
                    + (2.0 * p0[c] - 5.0 * p1[c] + 4.0 * p2[c] - p3[c]) * s2
                    + (-p0[c] + 3.0 * p1[c] - 3.0 * p2[c] + p3[c]) * s3);
        }
        out
    }
}

pub fn eval_polyline(pts: &[[f32; 3]], t: f32) -> [f32; 3] {
    if pts.is_empty() {
        return [0.0; 3];
    }
    if pts.len() == 1 {
        return pts[0];
    }
    let u = t.clamp(0.0, 1.0) * (pts.len() - 1) as f32;
    let i = (u as usize).min(pts.len() - 2);
    let f = u - i as f32;
    [
        pts[i][0] + (pts[i + 1][0] - pts[i][0]) * f,
        pts[i][1] + (pts[i + 1][1] - pts[i][1]) * f,
        pts[i][2] + (pts[i + 1][2] - pts[i][2]) * f,
    ]
}

pub fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

pub fn max_dist_to_polyline(samples: &[[f32; 3]], poly: &[[f32; 3]]) -> f32 {
    if poly.is_empty() {
        return 0.0;
    }
    if poly.len() == 1 {
        return samples
            .iter()
            .map(|&s| dist(s, poly[0]))
            .fold(0.0, f32::max);
    }
    let mut max_d = 0.0f32;
    for &s in samples {
        let mut best = f32::MAX;
        for w in poly.windows(2) {
            let ab = [w[1][0] - w[0][0], w[1][1] - w[0][1], w[1][2] - w[0][2]];
            let ap = [s[0] - w[0][0], s[1] - w[0][1], s[2] - w[0][2]];
            let ab2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
            let t = if ab2 > 1e-12 {
                ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / ab2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let q = [
                w[0][0] + ab[0] * t,
                w[0][1] + ab[1] * t,
                w[0][2] + ab[2] * t,
            ];
            best = best.min(dist(s, q));
        }
        max_d = max_d.max(best);
    }
    max_d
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

/// Parse a `.dbl` chunk `0x210` (B-spline control-point paths with knot vector).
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
        let nknots = read_u32(rec, 8)? as usize;
        let name_off = 0x20 + npts * 12 + nknots * 4;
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
        let mut knots = Vec::with_capacity(nknots);
        for k in 0..nknots {
            knots.push(read_f32(rec, 0x20 + npts * 12 + k * 4)?);
        }
        let name = read_cstr(rec, name_off)?;
        out.push(PathSpline {
            name,
            degree,
            control_points,
            knots,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_polyline_and_spline_and_evaluates() {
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
        assert!((parsed[0].length() - 4.0).abs() < 1e-5);

        let name = b"cam_p1\0";
        // degree=3, npts=4, nknots=6 -> straight line along X from 0 to 3
        let npts = 4usize;
        let nknots = 6usize;
        let rec_len = 0x20 + npts * 12 + nknots * 4 + name.len();
        let mut spl = vec![0u8; 8 + rec_len];
        spl[0..2].copy_from_slice(&1u16.to_le_bytes());
        spl[2..4].copy_from_slice(&1u16.to_le_bytes());
        spl[4..8].copy_from_slice(&8u32.to_le_bytes());
        spl[8..12].copy_from_slice(&3u32.to_le_bytes());
        spl[12..16].copy_from_slice(&(npts as u32).to_le_bytes());
        spl[16..20].copy_from_slice(&(nknots as u32).to_le_bytes());
        for (i, x) in [0.0f32, 1.0, 2.0, 3.0].iter().enumerate() {
            let off = 8 + 0x20 + i * 12;
            spl[off..off + 4].copy_from_slice(&x.to_bits().to_le_bytes());
        }
        for (k, kv) in [0.0f32, 0.0, 0.0, 1.0, 1.0, 1.0].iter().enumerate() {
            let off = 8 + 0x20 + npts * 12 + k * 4;
            spl[off..off + 4].copy_from_slice(&kv.to_bits().to_le_bytes());
        }
        let name_off = 8 + 0x20 + npts * 12 + nknots * 4;
        spl[name_off..name_off + name.len()].copy_from_slice(name);
        let s = parse_splines_chunk(&spl).expect("parse 0x210");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "cam_p1");
        assert_eq!(s[0].degree, 3);
        assert_eq!(s[0].knots.len(), 6);
        let start = s[0].eval(0.0);
        let mid = s[0].eval(0.5);
        let end = s[0].eval(1.0);
        assert!(start[0].abs() < 1e-4);
        assert!((mid[0] - 1.5).abs() < 1e-3);
        assert!((end[0] - 3.0).abs() < 1e-3);
        assert!((s[0].length() - 3.0).abs() < 1e-2);
    }

    #[test]
    fn rejects_short_chunk() {
        assert!(matches!(
            parse_polylines_chunk(&[0u8; 2]),
            Err(CampathError::TooShort)
        ));
    }
}
