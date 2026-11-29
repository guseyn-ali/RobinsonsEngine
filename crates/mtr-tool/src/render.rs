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

/// A decoded texture: straight RGBA8, row-major.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    /// Nearest-neighbour sample with wrapping (D3D UVs, V down).
    fn sample(&self, uv: [f32; 2]) -> [u8; 4] {
        let wrap = |v: f32, n: u32| ((v - v.floor()) * n as f32).min(n as f32 - 1.0) as u32;
        let (x, y) = (wrap(uv[0], self.width), wrap(uv[1], self.height));
        let i = ((y * self.width + x) * 4) as usize;
        self.rgba[i..i + 4].try_into().unwrap()
    }
}

#[derive(Clone)]
pub struct Tri {
    pub pos: [V3; 3],
    pub uv: [[f32; 2]; 3],
    /// Index into the `images` slice passed to [`render`]; `None` draws flat grey.
    pub image: Option<usize>,
}

/// Screen-space framing: the (min, max) corners of what should fill the image, in the
/// view's rotated x/y. Use [`bounds`] to compute one shared by many frames.
pub type Fit = ([f32; 2], [f32; 2]);

fn rotation(view: View) -> impl Fn(V3) -> V3 {
    let (yaw, pitch) = view.angles();
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sp, cp) = pitch.to_radians().sin_cos();
    move |p: V3| -> V3 {
        let x = p[0] * cy - p[2] * sy;
        let z = p[0] * sy + p[2] * cy;
        [x, p[1] * cp - z * sp, p[1] * sp + z * cp]
    }
}

/// The framing that fits `tris` and `lines` from `view`.
pub fn bounds(tris: &[Tri], lines: &[[V3; 2]], view: View) -> Fit {
    let rotate = rotation(view);
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    let pts = tris
        .iter()
        .flat_map(|t| t.pos)
        .chain(lines.iter().flatten().copied());
    for p in pts.map(&rotate).filter(|p| p.iter().all(|c| c.is_finite())) {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, hi)
}

/// The union of two framings.
pub fn union(a: Fit, b: Fit) -> Fit {
    (
        [a.0[0].min(b.0[0]), a.0[1].min(b.0[1])],
        [a.1[0].max(b.1[0]), a.1[1].max(b.1[1])],
    )
}

/// Renders triangles to an RGBA image of `size`×`size`; screen x right, y down, larger z nearer.
/// Texels with alpha below 50% are treated as holes (cut-out).
/// `lines` are drawn last, on top of everything (for skeleton overlays).
/// `fit` fixes the framing (for animation frames); `None` fits this frame's contents.
pub fn render(
    tris: &[Tri],
    images: &[Image],
    lines: &[[V3; 2]],
    size: u32,
    view: View,
    fit: Option<Fit>,
) -> Vec<u8> {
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

    let rt: Vec<([V3; 3], &Tri)> = tris
        .iter()
        .map(|t| (t.pos.map(rotate), t))
        .filter(|(p, _)| p.iter().flatten().all(|c| c.is_finite()))
        .collect();
    let (lo, hi) = fit.unwrap_or_else(|| bounds(tris, lines, view));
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

    for (t, src) in &rt {
        let nrm = normalize(cross(sub(t[1], t[0]), sub(t[2], t[0])));
        // Two-sided: winding is not trusted yet.
        let shade = 0.35 + 0.65 * (nrm[0] * light[0] + nrm[1] * light[1] + nrm[2] * light[2]).abs();
        let image = src.image.and_then(|i| images.get(i));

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
                if z <= depth[i] {
                    continue;
                }
                let base = match image {
                    Some(img) => {
                        let uv = [
                            w0 * src.uv[0][0] + w1 * src.uv[1][0] + w2 * src.uv[2][0],
                            w0 * src.uv[0][1] + w1 * src.uv[1][1] + w2 * src.uv[2][1],
                        ];
                        let texel = img.sample(uv);
                        if texel[3] < 128 {
                            continue;
                        }
                        [texel[0], texel[1], texel[2]]
                    }
                    None => [200, 190, 170],
                };
                depth[i] = z;
                for k in 0..3 {
                    rgba[i * 4 + k] = (base[k] as f32 * shade) as u8;
                }
            }
        }
    }
    for l in lines {
        let [a, b] = l.map(|p| to_screen(rotate(p)));
        let steps = ((b[0] - a[0]).abs().max((b[1] - a[1]).abs()).ceil() as usize).max(1);
        for k in 0..=steps {
            let t = k as f32 / steps as f32;
            let (x, y) = (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t);
            // Bone links in red, with a brighter dot at each joint.
            let (color, r) = if k == 0 || k == steps {
                ([255, 230, 60], 2)
            } else {
                ([255, 40, 40], 1)
            };
            for dy in -r..=r {
                for dx in -r..=r {
                    let (px, py) = (x as i64 + dx, y as i64 + dy);
                    if px >= 0 && py >= 0 && (px as f32) < s && (py as f32) < s {
                        let i = (py as u32 * size + px as u32) as usize * 4;
                        rgba[i..i + 3].copy_from_slice(&color);
                    }
                }
            }
        }
    }
    rgba
}
