use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

pub const TEXTURE_CHUNK: u16 = 0x82;
pub const MATERIAL_CHUNK: u16 = 0x67;
pub const ANIMATED_TEXTURE_CHUNK: u16 = 0x87;
pub const SKINNED_MESH_CHUNK: u16 = 0x23;
pub const MODEL_MATERIALS_CHUNK: u16 = 0x29;

/// Static (0x22) and skinned (0x23) mesh chunks.
pub fn is_mesh_chunk(kind: u16) -> bool {
    matches!(kind, 0x22 | 0x23)
}

pub fn read_file(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("reading {}", path.display()))
}

pub fn collect_dbls(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    collect_ext(dir, "dbl", out)
}

pub fn collect_ext(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            collect_ext(&path, ext, out)?;
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            out.push(path);
        }
    }
    Ok(())
}

pub fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<()> {
    let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(rgba)?;
    Ok(())
}

/// Everything in one .dbl that is needed to texture its meshes.
pub struct Scene<'a> {
    pub textures: Option<mtr_formats::texture::TextureSet<'a>>,
    pub texture_sets: usize,
    pub materials: Vec<mtr_formats::material::Material>,
    /// One entry per mesh chunk, in file order.
    pub meshes: Vec<Vec<mtr_formats::mesh::Model>>,
    /// One entry per 0x29 chunk, in file order.
    pub model_lists: Vec<Vec<Vec<u32>>>,
    /// Skeletons found after the models in 0x23 chunks.
    pub skeletons: Vec<Vec<mtr_formats::skeleton::Bone>>,
    /// Animated textures (0x87), keyed by their placeholder's texture index.
    pub animated: BTreeMap<u32, mtr_formats::texture::AnimatedTexture<'a>>,
}

impl Scene<'_> {
    /// Decodes texture `index`; animated placeholders use `frame` (wrapping).
    pub fn texture_rgba(&self, index: u16, frame: usize) -> Option<(u32, u32, Vec<u8>)> {
        let set = self.textures.as_ref()?;
        let info = set.textures.get(index as usize)?;
        if info.is_animated() {
            let anim = self.animated.get(&(index as u32))?;
            let f = frame % anim.frames.len().max(1);
            let t = anim.frames.get(f)?;
            return Some((t.width, t.height, anim.decode_frame(f).ok()?));
        }
        Some((info.width, info.height, set.decode_rgba(info).ok()?))
    }
}

pub fn load_scene(bytes: &[u8]) -> Result<Scene<'_>> {
    use mtr_formats::{dbl::Dbl, material, mesh, texture::TextureSet};
    let dbl = Dbl::parse(bytes)?;
    let mut s = Scene {
        textures: None,
        texture_sets: 0,
        materials: Vec::new(),
        meshes: Vec::new(),
        model_lists: Vec::new(),
        animated: BTreeMap::new(),
        skeletons: Vec::new(),
    };
    let mut material_chunks = 0;
    for c in &dbl.chunks {
        match c.kind {
            TEXTURE_CHUNK => {
                s.texture_sets += 1;
                if s.textures.is_none() {
                    s.textures = Some(TextureSet::parse(c.data)?);
                }
            }
            ANIMATED_TEXTURE_CHUNK => {
                let a = mtr_formats::texture::AnimatedTexture::parse(c.data)?;
                s.animated.insert(a.texture, a);
            }
            MATERIAL_CHUNK => {
                material_chunks += 1;
                s.materials = material::parse_materials(c.data)?;
            }
            MODEL_MATERIALS_CHUNK => s
                .model_lists
                .push(material::parse_model_texture_lists(c.data)?),
            k if is_mesh_chunk(k) => {
                s.meshes.push(mesh::parse_models(c.data)?);
                if k == SKINNED_MESH_CHUNK {
                    if let Some(sk) = mtr_formats::skeleton::parse_skeleton(c.data)? {
                        s.skeletons.push(sk);
                    }
                }
            }
            _ => {}
        }
    }
    if material_chunks > 1 {
        bail!("{material_chunks} material chunks in one file");
    }
    Ok(s)
}
