//! Tiny orthographic software rasteriser for eyeballing decoded meshes.

use anyhow::{bail, Result};

#[derive(Clone, Copy)]
pub enum View {
    Iso,
    Top,
    Front,
    Side,
}

impl View {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "iso" => Self::Iso,
            "top" => Self::Top,
            "front" => Self::Front,
            "side" => Self::Side,
            _ => bail!("unknown view {s:?} (iso, top, front, side)"),
        })
    }

    /// (yaw, pitch) in degrees. Y is up in the game data.
    fn angles(self) -> (f32, f32) {
        match self {
            Self::Iso => (45.0, 30.0),
            Self::Top => (0.0, 90.0),
            Self::Front => (0.0, 0.0),
            Self::Side => (90.0, 0.0),
        }
    }
}

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(v: V3) -> V3 {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 0.0 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        v
    }
}

/// Renders triangles to an RGBA image of `size`×`size`; screen x right, y down, larger z nearer.
pub fn render(tris: &[[V3; 3]], size: u32, view: View) -> Vec<u8> {
    let (yaw, pitch) = view.angles();
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sp, cp) = pitch.to_radians().sin_cos();
    let rotate = |p: V3| -> V3 {
        // yaw around Y, then pitch around X.
        let x = p[0] * cy - p[2] * sy;
        let z = p[0] * sy + p[2] * cy;
        let y = p[1] * cp - z * sp;
        let z2 = p[1] * sp + z * cp;
        [x, y, z2]
    };

    let rt: Vec<[V3; 3]> = tris
        .iter()
        .map(|t| t.map(rotate))
        .filter(|t| t.iter().flatten().all(|c| c.is_finite()))
        .collect();
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for p in rt.iter().flatten() {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let s = size as f32;
    let extent = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-6);
    let scale = s * 0.92 / extent;
    let cx = (lo[0] + hi[0]) / 2.0;
    let cyy = (lo[1] + hi[1]) / 2.0;
    let to_screen = |p: V3| -> V3 {
        [
            (p[0] - cx) * scale + s / 2.0,
            s / 2.0 - (p[1] - cyy) * scale,
            p[2],
        ]
    };

    let n = (size * size) as usize;
    let mut depth = vec![f32::MIN; n];
    let mut rgba = vec![0u8; n * 4];
    for px in rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&[24, 26, 32, 255]);
    }
    let light = normalize([0.4, 0.8, 0.6]);

    for t in &rt {
        let nrm = normalize(cross(sub(t[1], t[0]), sub(t[2], t[0])));
        // Two-sided: winding is not trusted yet.
        let shade = 0.25 + 0.75 * (nrm[0] * light[0] + nrm[1] * light[1] + nrm[2] * light[2]).abs();
        let color = [
            (200.0 * shade) as u8,
            (190.0 * shade) as u8,
            (170.0 * shade) as u8,
        ];

        let [a, b, c] = t.map(to_screen);
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-9 {
            continue;
        }
        let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as i64;
        let x1 = a[0].max(b[0]).max(c[0]).ceil().min(s - 1.0) as i64;
        let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as i64;
        let y1 = a[1].max(b[1]).max(c[1]).ceil().min(s - 1.0) as i64;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) / area;
                let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
                let i = (y as u32 * size + x as u32) as usize;
                if z > depth[i] {
                    depth[i] = z;
                    rgba[i * 4..i * 4 + 3].copy_from_slice(&color);
                }
            }
        }
    }
    rgba
}
