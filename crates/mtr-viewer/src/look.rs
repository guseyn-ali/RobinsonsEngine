//! A level's look, from the settings files next to it: `scene.var` (background colour,
//! fog, field of view) and `tonemapping.var` or `LightBloom.var` (bloom and exposure).

use std::path::Path;

use mtr_formats::var::VarFile;

#[derive(Clone, Copy, Debug)]
pub struct Fog {
    /// Distances (metres) where fog starts and where it is total; linear in between.
    pub near: f32,
    pub far: f32,
    /// Linear RGB.
    pub color: [f32; 3],
}

/// Bloom and exposure, in the terms of the DirectX HDR sample the game's settings follow.
#[derive(Clone, Copy, Debug)]
pub struct Tone {
    /// Exposure target: the scene is scaled by `key / average luminance`.
    pub key: f32,
    /// How fast the measured luminance follows the scene (per second).
    pub adaptation_speed: f32,
    /// Bright pass: exposed colour minus `threshold`, then `c / (offset + c)`.
    pub threshold: f32,
    pub offset: f32,
    /// Blur spread, in quarter-resolution pixels.
    pub bloom_size: f32,
    /// Strength the blurred bright pass is added with.
    pub bloom_strength: f32,
    /// Mix between the plain image (0) and the tone-mapped one (1).
    pub tone_amount: f32,
    /// Whether the bright pass uses the exposure (tonemapping.var) or a fixed threshold
    /// on the plain colour (LightBloom.var).
    pub exposed: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// Background colour, linear RGB.
    pub clear: [f32; 3],
    pub fog: Option<Fog>,
    /// Vertical field of view, degrees.
    pub fov: f32,
    pub tone: Option<Tone>,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            clear: [0.03, 0.035, 0.05],
            fog: None,
            fov: 60.0,
            tone: None,
        }
    }
}

/// sRGB 0–255 to linear 0–1.
fn linear(c: f32) -> f32 {
    let c = (c / 255.0).clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn read(dir: &Path, name: &str) -> Option<VarFile> {
    let path = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
        })?;
    Some(VarFile::parse(&std::fs::read_to_string(path).ok()?))
}

impl Look {
    /// Reads the settings in `level_dir`; anything missing keeps the viewer's default.
    pub fn load(level_dir: &Path) -> Look {
        let mut look = Look::default();
        if let Some(v) = read(level_dir, "scene.var") {
            let rgb = |prefix: &str| -> Option<[f32; 3]> {
                Some([
                    linear(v.number("scene", &format!("{prefix}R"))?),
                    linear(v.number("scene", &format!("{prefix}G"))?),
                    linear(v.number("scene", &format!("{prefix}B"))?),
                ])
            };
            if let Some(c) = rgb("clearColor") {
                look.clear = c;
            }
            if v.flag("scene", "fogEnabled") == Some(true) {
                if let (Some(near), Some(far), Some(color)) = (
                    v.number("scene", "fogNear"),
                    v.number("scene", "fogFar"),
                    rgb("fogColor"),
                ) {
                    if far > near {
                        look.fog = Some(Fog { near, far, color });
                    }
                }
            }
            if let Some(f) = v.number("scene", "baseFOV") {
                look.fov = f;
            }
        }
        if let Some(v) = read(level_dir, "tonemapping.var") {
            if v.flag("tonemapping", "Enabled") != Some(false) {
                let n = |k: &str, d: f32| v.number("tonemapping", k).unwrap_or(d);
                look.tone = Some(Tone {
                    key: n("MiddleGrayKey", 0.5),
                    adaptation_speed: n("AdaptationSpeed", 2.0),
                    threshold: n("BrightPassThreshold", 0.5),
                    offset: n("BrightPassOffset", 1.0),
                    bloom_size: n("BloomSize", 1.0),
                    bloom_strength: n("BloomBrightness", 1.0)
                        * n("BloomScale", 1.0)
                        * n("BloomAmount", 1.0),
                    // Most files don't set it; tone mapping LDR art fully would grey it out.
                    tone_amount: n("ToneAmount", 0.0),
                    exposed: true,
                });
            }
        } else if let Some(v) = read(level_dir, "LightBloom.var") {
            let n = |k: &str, d: f32| v.number("lightbloom", k).unwrap_or(d);
            look.tone = Some(Tone {
                key: 0.5,
                adaptation_speed: 2.0,
                threshold: n("Threshold", 200.0) / 255.0,
                offset: 1.0,
                bloom_size: n("ShiftPixels", 1.0),
                bloom_strength: n("Brightness", 0.3) * n("Iterations", 1.0),
                tone_amount: 0.0,
                exposed: false,
            });
        }
        look
    }
}

#[cfg(test)]
mod tests {
    use super::linear;

    #[test]
    fn srgb_to_linear() {
        assert_eq!(linear(0.0), 0.0);
        assert!((linear(255.0) - 1.0).abs() < 1e-6);
        assert!((linear(128.0) - 0.2158).abs() < 1e-3);
    }
}
