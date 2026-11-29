//! Turns a `.dbl` (and optionally an `.mdb`) into GPU-ready, CPU-skinnable data.

use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};
use mtr_formats::{
    anim::{self, AnimSet},
    dbl::Dbl,
    material, mesh,
    node::{self, is_placeholder, Node},
    skeleton::{self, Bone},
    texture::{AnimatedTexture, TextureSet},
};

/// A vertex as uploaded to the GPU.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    /// D3DCOLOR vertex colour as RGBA, 1.0 when the format has none.
    pub color: [f32; 4],
    pub normal: [f32; 3],
    /// 1.0 when `normal` is real (shade it); 0.0 for geometry with no normals, whose
    /// lighting is already baked into the vertex colour (levels, sky).
    pub lit: f32,
}

/// A decoded RGBA8 texture.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// All triangles of one draw call, unrolled (3 vertices per triangle).
pub struct Batch {
    /// Bind-pose vertices.
    pub vertices: Vec<GpuVertex>,
    /// Skeleton bone per vertex, for skinned draws.
    pub bones: Option<Vec<usize>>,
    /// Index into [`Scene::images`].
    pub image: Option<usize>,
}

pub struct Scene {
    pub batches: Vec<Batch>,
    pub images: Vec<Image>,
    pub skeleton: Option<Vec<Bone>>,
    pub anims: Option<AnimSet>,
    /// Axis-aligned bounds of all bind-pose vertices.
    pub bounds: ([f32; 3], [f32; 3]),
    /// Level scene nodes (name, position), for placing the camera.
    pub node_positions: Vec<(String, [f32; 3])>,
}

const TEXTURES: u16 = 0x82;
const ANIMATED: u16 = 0x87;
const MATERIALS: u16 = 0x67;
const NODES: u16 = 0x60;

fn d3dcolor_to_rgba(c: u32) -> [f32; 4] {
    let b = |s: u32| ((c >> s) & 0xFF) as f32 / 255.0;
    [b(16), b(8), b(0), b(24)]
}

impl Scene {
    /// Loads part 0 of every model in `dbl_bytes`, optionally with animations.
    pub fn load(dbl_bytes: &[u8], mdb_bytes: Option<&[u8]>, filter: Option<&str>) -> Result<Self> {
        let dbl = Dbl::parse(dbl_bytes)?;
        let mut textures = None;
        let mut animated = BTreeMap::new();
        let mut materials = Vec::new();
        let mut models = Vec::new();
        let mut skel = None;
        let mut nodes: Option<Vec<Node>> = None;
        for c in &dbl.chunks {
            match c.kind {
                TEXTURES if textures.is_none() => textures = Some(TextureSet::parse(c.data)?),
                ANIMATED => {
                    let a = AnimatedTexture::parse(c.data)?;
                    animated.insert(a.texture as u16, a);
                }
                MATERIALS => materials = material::parse_materials(c.data)?,
                NODES => nodes = Some(node::parse_nodes(c.data)?),
                0x22 | 0x23 => {
                    models.extend(mesh::parse_models(c.data)?);
                    if c.kind == 0x23 && skel.is_none() {
                        skel = skeleton::parse_skeleton(c.data)?;
                    }
                }
                _ => {}
            }
        }

        // Decode each texture the first time a draw uses it (frame 0 for animated ones).
        let mut images = Vec::new();
        let mut image_of: BTreeMap<u16, Option<usize>> = BTreeMap::new();
        let mut decode = |t: u16| -> Option<usize> {
            *image_of.entry(t).or_insert_with(|| {
                let set = textures.as_ref()?;
                let info = set.textures.get(t as usize)?;
                let (w, h, rgba) = if info.is_animated() {
                    let a = animated.get(&t)?;
                    let f = a.frames.first()?;
                    (f.width, f.height, a.decode_frame(0).ok()?)
                } else {
                    (info.width, info.height, set.decode_rgba(info).ok()?)
                };
                images.push(Image {
                    width: w,
                    height: h,
                    rgba,
                });
                Some(images.len() - 1)
            })
        };

        // Levels place every model through scene nodes (chunk 0x60), often several times;
        // other files draw each model once, untransformed.
        let placements: Vec<(usize, Option<&Node>)> = match &nodes {
            Some(nodes) => nodes
                .iter()
                // The spawn marker has its own small cube model, which the game never draws.
                .filter(|n| !n.name.eq_ignore_ascii_case("Start_Position"))
                .filter_map(|n| {
                    let m = models.get(n.model as usize)?;
                    let tris = m.parts.first().map_or(0, |p| {
                        p.draws.iter().map(|d| d.triangles(&p.indices).len()).sum()
                    });
                    (!is_placeholder(&m.name, tris)).then_some((n.model as usize, Some(n)))
                })
                .collect(),
            None => (0..models.len()).map(|i| (i, None)).collect(),
        };

        let mut batches = Vec::new();
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for (mi, node) in placements {
            let m = &models[mi];
            if filter
                .is_some_and(|f| !m.name.contains(f) && !node.is_some_and(|n| n.name.contains(f)))
            {
                continue;
            }
            let Some(part) = m.parts.first() else {
                continue;
            };
            for d in &part.draws {
                let vb = &part.vbufs[d.vbuf as usize];
                let material = part
                    .groups
                    .get(d.group as usize)
                    .and_then(|g| materials.get(g.material as usize));
                // In levels, draws with an empty material are editor/helper surfaces
                // (occluders, portals, blockers): flat white or magenta panels the game
                // does not show.
                if node.is_some() && material.is_some_and(|m| m.layers.is_empty()) {
                    continue;
                }
                let texture = material.and_then(|mat| mat.base_texture());
                let image = texture.and_then(&mut decode);
                let skinned = node.is_none() && !part.palettes.is_empty() && skel.is_some();
                let mut vertices = Vec::new();
                let mut bones = Vec::new();
                for t in d.triangles(&part.indices) {
                    for i in t {
                        let v = &vb.vertices[i as usize];
                        let (position, normal) = match node {
                            Some(n) => (
                                n.apply(v.position),
                                v.normal.map(|nv| {
                                    let w = n.apply_dir(nv);
                                    let len =
                                        (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt().max(1e-8);
                                    w.map(|c| c / len)
                                }),
                            ),
                            None => (v.position, v.normal),
                        };
                        for k in 0..3 {
                            lo[k] = lo[k].min(position[k]);
                            hi[k] = hi[k].max(position[k]);
                        }
                        vertices.push(GpuVertex {
                            position,
                            uv: v.uv.unwrap_or([0.0, 0.0]),
                            color: v.color.map_or([1.0; 4], d3dcolor_to_rgba),
                            normal: normal.unwrap_or([0.0, 1.0, 0.0]),
                            lit: if normal.is_some() { 1.0 } else { 0.0 },
                        });
                        if skinned {
                            bones.push(part.vertex_bone(d, v).unwrap_or(0));
                        }
                    }
                }
                if !vertices.is_empty() {
                    batches.push(Batch {
                        vertices,
                        bones: skinned.then_some(bones),
                        image,
                    });
                }
            }
        }
        if batches.is_empty() {
            bail!("no geometry matched");
        }

        let anims = match mdb_bytes {
            Some(b) => {
                let dbl = Dbl::parse(b)?;
                let c = dbl
                    .chunks
                    .iter()
                    .find(|c| c.kind == 0x100)
                    .context("no animation chunk in the .mdb")?;
                Some(anim::parse_animations(c.data)?)
            }
            None => None,
        };

        let node_positions = nodes.as_ref().map_or_else(Vec::new, |ns| {
            ns.iter().map(|n| (n.name.clone(), n.position())).collect()
        });
        Ok(Scene {
            batches,
            images,
            skeleton: skel,
            anims,
            bounds: (lo, hi),
            node_positions,
        })
    }

    /// Vertices of every batch posed by animation `clip` at key time `time`
    /// (bind pose for batches that are not skinned, or with no animation).
    pub fn posed_vertices(&self, clip: Option<usize>, time: f32) -> Vec<Vec<GpuVertex>> {
        let skin = match (&self.skeleton, &self.anims, clip) {
            (Some(skel), Some(set), Some(c)) if c < set.anims.len() => {
                let posed = anim::pose(skel, set, &set.anims[c], time);
                Some(
                    (0..skel.len())
                        .map(|b| anim::mat4_mul(&skel[b].inverse_bind, &posed.world[b]))
                        .collect::<Vec<_>>(),
                )
            }
            _ => None,
        };
        self.batches
            .iter()
            .map(|b| match (&skin, &b.bones) {
                (Some(skin), Some(bones)) => b
                    .vertices
                    .iter()
                    .zip(bones)
                    .map(|(v, &bone)| {
                        let m = &skin[bone.min(skin.len() - 1)];
                        let p = [v.position[0], v.position[1], v.position[2], 1.0];
                        // Normals rotate with the bone (3×3 part; bones carry no scale here).
                        let n = v.normal;
                        GpuVertex {
                            position: [0, 1, 2].map(|j| (0..4).map(|k| p[k] * m[k][j]).sum()),
                            normal: [0, 1, 2].map(|j| (0..3).map(|k| n[k] * m[k][j]).sum()),
                            ..*v
                        }
                    })
                    .collect(),
                _ => b.vertices.clone(),
            })
            .collect()
    }

    pub fn clip_names(&self) -> Vec<String> {
        self.anims.as_ref().map_or_else(Vec::new, |s| {
            s.anims.iter().map(|a| a.name.clone()).collect()
        })
    }

    pub fn clip_end(&self, clip: usize) -> f32 {
        self.anims
            .as_ref()
            .and_then(|s| s.anims.get(clip))
            .map_or(0.0, |a| a.end_time() as f32)
    }
}
