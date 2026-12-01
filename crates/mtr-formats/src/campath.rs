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

/// Bit in the first `0x210` word: the curve is periodic (a closed loop). Its last `degree`
/// control points repeat the first ones and its knots are uniform and unclamped.
pub const SPLINE_PERIODIC: u32 = 0x20;

#[derive(Debug, Clone)]
pub struct PathSpline {
    pub name: String,
    /// Low 5 bits of the record's first word.
    pub degree: u32,
    /// The rest of the first word: only [`SPLINE_PERIODIC`] occurs.
    pub flags: u32,
    pub control_points: Vec<[f32; 3]>,
    /// The stored knots: `control_points + degree - 1` of them (the full vector minus its first and
    /// last knot, which never affect the curve inside its domain).
    pub knots: Vec<f32>,
}

impl PathSpline {
    pub fn is_periodic(&self) -> bool {
        self.flags & SPLINE_PERIODIC != 0
    }

    /// The full knot vector (`n + degree + 1` knots), or `None` if the record can't be evaluated
    /// as a B-spline. The two missing outer knots are repeated (clamped) or extrapolated
    /// (periodic); they only matter outside the domain.
    fn full_knots(&self) -> Option<Vec<f32>> {
        let n = self.control_points.len();
        let deg = self.degree as usize;
        if deg == 0 || n <= deg || self.knots.len() != n + deg - 1 {
            return None;
        }
        let k = &self.knots;
        let (first, last) = if self.is_periodic() && k.len() >= 2 {
            (2.0 * k[0] - k[1], 2.0 * k[k.len() - 1] - k[k.len() - 2])
        } else {
            (k[0], k[k.len() - 1])
        };
        let mut f = Vec::with_capacity(k.len() + 2);
        f.push(first);
        f.extend_from_slice(k);
        f.push(last);
        Some(f)
    }

    /// The parameter domain `[knot[degree], knot[n]]` of the full knot vector.
    pub fn domain(&self) -> Option<(f32, f32)> {
        let f = self.full_knots()?;
        let (u0, u1) = (f[self.degree as usize], f[self.control_points.len()]);
        (u1 > u0).then_some((u0, u1))
    }

    /// The distinct knot values inside the domain, in order: the span boundaries.
    pub fn span_knots(&self) -> Vec<f32> {
        let (Some(f), Some((u0, u1))) = (self.full_knots(), self.domain()) else {
            return Vec::new();
        };
        let mut out: Vec<f32> = Vec::new();
        for &k in &f {
            if k >= u0 && k <= u1 && out.last().is_none_or(|&l| k > l) {
                out.push(k);
            }
        }
        out
    }

    /// The polar form (blossom) of the span that contains `span_u`, at the `degree` arguments in
    /// `args`. With all arguments equal to `u` it is the curve point at `u`; with `a`s and `b`s
    /// (the span's ends) it gives the span's Bézier control points.
    fn blossom(&self, f: &[f32], span_u: f32, args: &[f32]) -> [f32; 3] {
        let n = self.control_points.len();
        let deg = self.degree as usize;
        let mut k = n - 1;
        for idx in deg..n {
            if f[idx] <= span_u && span_u < f[idx + 1] {
                k = idx;
                break;
            }
        }
        let mut p: Vec<[f32; 3]> = (k - deg..=k).map(|j| self.control_points[j]).collect();
        for (r, &u) in (1..=deg).zip(args) {
            for j in (r..=deg).rev() {
                let left = f[j + k - deg];
                let right = f[j + 1 + k - r];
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

    /// Evaluate at knot-space parameter `u` (clamped to the domain), by de Boor's algorithm.
    pub fn eval_u(&self, u: f32) -> [f32; 3] {
        let (Some(f), Some((u0, u1))) = (self.full_knots(), self.domain()) else {
            return eval_polyline(&self.control_points, 0.0);
        };
        let u = u.clamp(u0, u1);
        let args = vec![u; self.degree as usize];
        // At the very end, evaluate in the last span (whose right end is u1).
        let span_u = if u >= u1 { u1 - 1e-6 * (u1 - u0) } else { u };
        self.blossom(&f, span_u, &args)
    }

    /// Evaluate at normalized parameter `t` in `0.0..=1.0`, mapped linearly onto the knot domain.
    /// A record that isn't a valid B-spline falls back to its control polygon.
    pub fn eval(&self, t: f32) -> [f32; 3] {
        match self.domain() {
            Some((u0, u1)) => self.eval_u(u0 + t.clamp(0.0, 1.0) * (u1 - u0)),
            None => eval_polyline(&self.control_points, t),
        }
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

    /// Sample count for the arc-length helpers: 16 per span, at least 64.
    fn steps(&self) -> usize {
        (self.span_knots().len().saturating_sub(1) * 16).max(64)
    }

    /// Approximate arc length over uniform parameter samples.
    pub fn length(&self) -> f32 {
        let steps = self.steps();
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
        let steps = self.steps();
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
        let steps = self.steps();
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

/// Parse a `.dbl` chunk `0x210` (B-spline paths: degree and flags, control points, knots).
pub fn parse_splines_chunk(payload: &[u8]) -> Result<Vec<PathSpline>, CampathError> {
    let ranges = parse_offset_table(payload)?;
    let mut out = Vec::with_capacity(ranges.len());
    for (index, (start, end)) in ranges.into_iter().enumerate() {
        let rec = &payload[start..end];
        if rec.len() < 0x20 {
            return Err(CampathError::TooShort);
        }
        let word = read_u32(rec, 0)?;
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
            degree: word & 0x1F,
            flags: word & !0x1F,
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

    fn spline(word: u32, cvs: &[[f32; 3]], knots: &[f32]) -> PathSpline {
        let name = b"loop\0";
        let rec_len = 0x20 + cvs.len() * 12 + knots.len() * 4 + name.len();
        let mut b = vec![0u8; 8 + rec_len];
        b[0..2].copy_from_slice(&1u16.to_le_bytes());
        b[4..8].copy_from_slice(&8u32.to_le_bytes());
        b[8..12].copy_from_slice(&word.to_le_bytes());
        b[12..16].copy_from_slice(&(cvs.len() as u32).to_le_bytes());
        b[16..20].copy_from_slice(&(knots.len() as u32).to_le_bytes());
        let mut off = 8 + 0x20;
        for v in cvs.iter().flatten().chain(knots) {
            b[off..off + 4].copy_from_slice(&v.to_le_bytes());
            off += 4;
        }
        b[off..off + name.len()].copy_from_slice(name);
        parse_splines_chunk(&b).expect("parse 0x210").remove(0)
    }

    #[test]
    fn periodic_flag_and_closed_curve() {
        // A square of 4 points as a periodic cubic: the last 3 CVs repeat the first 3, and the
        // n + 2 knots are uniform and unclamped, like the game's 0x23 records.
        let sq = [
            [0.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
            [4.0, 0.0, 4.0],
            [0.0, 0.0, 4.0],
        ];
        let cvs: Vec<[f32; 3]> = (0..7).map(|i| sq[i % 4]).collect();
        let knots: Vec<f32> = (0..9).map(|i| (i as f32 - 2.0) * 0.25).collect();
        let s = spline(0x23, &cvs, &knots);
        assert_eq!(s.degree, 3);
        assert!(s.is_periodic());
        assert_eq!(s.domain(), Some((0.0, 1.0)));
        assert_eq!(s.span_knots().len(), 5);
        let (a, b) = (s.eval(0.0), s.eval(1.0));
        assert!(dist(a, b) < 1e-4, "closed loop: {a:?} vs {b:?}");
        // A uniform cubic B-spline point is (P0 + 4 P1 + P2) / 6.
        assert!(dist(a, [20.0 / 6.0, 0.0, 4.0 / 6.0]) < 1e-4, "{a:?}");
        // Symmetric square: the curve stays inside it and never reaches a corner.
        for i in 0..=40 {
            let p = s.eval(i as f32 / 40.0);
            assert!(
                p[0] > 0.1 && p[0] < 3.9 && p[2] > 0.1 && p[2] < 3.9,
                "{p:?}"
            );
        }
        // Without the flag the same word would have been read as degree 35.
        assert_eq!(
            spline(3, &cvs[..4], &[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]).flags,
            0
        );
    }

    #[test]
    fn rejects_short_chunk() {
        assert!(matches!(
            parse_polylines_chunk(&[0u8; 2]),
            Err(CampathError::TooShort)
        ));
    }
}
