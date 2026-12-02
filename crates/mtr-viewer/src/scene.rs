//! Turns a `.dbl` (and optionally an `.mdb`) into GPU-ready, CPU-skinnable data.

use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};
use mtr_formats::{
    anim::{self, AnimSet},
    collision,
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
    /// 1.0 when distance fog applies; 0.0 for the sky and distant backdrops.
    pub fog: f32,
}

/// Scene node flag on the sky dome and far backdrops, which the fog leaves alone.
pub const NODE_SKY: u32 = 0x200;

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
    pub blend: Blend,
    /// Back faces are culled (draw-group flag [`GROUP_CULL`]); otherwise two-sided.
    pub cull: bool,
    /// Index into `Scene::node_positions` when placed by a `0x60` scene node.
    pub node: Option<usize>,
}

/// Draw-group flag (group record +0x00) on single-sided geometry: back faces are culled.
/// Set on 32,144 of 50,487 level draws. Proven by eye on `lz_fly.cut`, whose camera sits
/// behind such a wall: with back faces culled the shot shows Lazlo; culling front faces, or
/// none, shows only the wall.
pub const GROUP_CULL: u32 = 0x08;

/// How a batch combines with what is already drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blend {
    /// Solid, with alpha-to-coverage cut-outs.
    #[default]
    Opaque,
    /// Mixed by texture alpha × vertex alpha: shadow decals, whose vertex alpha fades
    /// them out towards the edges.
    Alpha,
    /// Added to what is behind: glass and reflections (node flag [`NODE_GLASS`]), whose
    /// texture is black where nothing is reflected.
    Additive,
}

/// Scene node flag on windows, glass and reflection shells.
pub const NODE_GLASS: u32 = 0x04;

pub struct Scene {
    pub batches: Vec<Batch>,
    pub images: Vec<Image>,
    pub skeleton: Option<Vec<Bone>>,
    pub anims: Option<AnimSet>,
    /// Axis-aligned bounds of all bind-pose vertices.
    pub bounds: ([f32; 3], [f32; 3]),
    /// Level scene nodes (name, position, facing angle around Y; 0 faces +Z).
    pub node_positions: Vec<(String, [f32; 3], f32)>,
    /// Level scene node AABBs in level space (name, bbox_min, bbox_max).
    pub node_bounds: Vec<(String, [f32; 3], [f32; 3])>,
    /// Level collision triangles (chunk 0x280), for play mode.
    pub collision_objects: Vec<collision::CollisionObject>,
    /// Gameplay action names from the .mdb (`STANCE`, `WALK`, …), one per animation.
    pub actions: Vec<String>,
    /// Level collision (chunk 0x280), one untextured batch per axis bucket.
    pub collision: Vec<Batch>,
    /// Level collision (chunk 0x280), one untextured batch per `SurfType.tbl` surface tag.
    pub collision_tags: Vec<Batch>,
    /// Triangles of the level's props (nodes of kind [`PROP_KIND`]: tables, chairs, vases),
    /// level space. The level collision (0x280) leaves them out; the game presumably
    /// collides with their meshes at run time.
    pub prop_triangles: Vec<[[f32; 3]; 3]>,
    /// Prop triangles grouped by `0x60` scene node index (`node_positions` index).
    pub prop_node_tris: Vec<(usize, Vec<[[f32; 3]; 3]>)>,
    /// Non-`PROP_KIND` `0x60` node triangles, used by `--scripts` for `collisionOn`/`collisionOff` actors.
    pub other_node_tris: Vec<(usize, Vec<[[f32; 3]; 3]>)>,
    /// Level nodes that stand in for an object loaded from its own file.
    pub placeholders: Vec<Placeholder>,
}

/// A level node drawn with a stand-in box that names the real object's file.
#[derive(Clone, Debug)]
pub struct Placeholder {
    pub node: String,
    /// The stand-in model's name: the object's file, e.g. `objects/pickup_battery`.
    pub model: String,
    pub kind: u32,
    pub pos: [f32; 3],
}

/// Node kind of loose props: furniture and other objects the player bumps into.
pub const PROP_KIND: u32 = 0x27;

/// How a node name ranks as the player's spawn point, best first. Levels name it
/// `Start_Position`, `STARTPOS`, `WILBUR_START_POSITIO` (cut to the name field's length)
/// or just `WILBUR`; `CP…_Start` nodes are later checkpoints and don't count.
pub fn spawn_rank(name: &str) -> Option<u8> {
    let n = name.to_ascii_lowercase();
    match n.as_str() {
        "start_position" | "startposition" | "starting_position" => Some(0),
        "startpos" => Some(1),
        _ if n.starts_with("wilbur_start") => Some(2),
        "wilbur" => Some(3),
        // a2_robinson: Wilbur's teleporter pad.
        "telspawn_wilbur_on" => Some(4),
        // a2_altfuture: the first checkpoint.
        "checkpoint1" => Some(5),
        _ => None,
    }
}

/// The level's spawn node (name, position, facing), if it has one.
pub fn find_spawn(nodes: &[(String, [f32; 3], f32)]) -> Option<&(String, [f32; 3], f32)> {
    nodes
        .iter()
        .filter_map(|n| spawn_rank(&n.0).map(|r| (r, n)))
        .min_by_key(|(r, _)| *r)
        .map(|(_, n)| n)
}

/// Display colour for a collision surface type (the triangle tag's high byte).
fn surface_colour(surface: u8) -> [f32; 4] {
    match surface {
        0 => [0.70, 0.70, 0.70, 1.0],
        1 => [0.35, 0.75, 0.40, 1.0],
        2 => [0.35, 0.55, 0.95, 1.0],
        4 => [0.95, 0.60, 0.25, 1.0],
        5 => [0.75, 0.40, 0.90, 1.0],
        6 => [0.95, 0.85, 0.30, 1.0],
        _ => [1.0, 0.2, 0.2, 1.0],
    }
}

/// Display colour for a `SurfType.tbl` surface type index (bits 16..23 of `tag`).
fn surface_tag_colour(surface_type: u8) -> [f32; 4] {
    match surface_type {
        0 => [0.55, 0.55, 0.55, 1.0],         // default
        4 => [1.00, 0.90, 0.10, 1.0],         // ladder (bright yellow)
        5 | 6 => [0.95, 0.55, 0.15, 1.0],     // vaulttrigger / vaultable (orange)
        7 => [0.20, 0.90, 0.35, 1.0],         // climbable (bright green)
        10..=12 => [0.95, 0.15, 0.15, 1.0],   // damage1..3 (red)
        16..=18 => [0.15, 0.55, 0.95, 1.0],   // shallowwater / deepwater / water (blue)
        50 => [0.90, 0.25, 0.85, 1.0],        // sidlebarrier (magenta)
        t => {
            let h = (t as u32).wrapping_mul(73) % 360;
            let s = h as f32 / 360.0;
            [0.35 + 0.5 * s, 0.75 - 0.35 * s, 0.45 + 0.4 * (1.0 - s), 1.0]
        }
    }
}

/// Collision triangles grouped by key (axis bucket or `SurfType.tbl` tag), lit by stored normals.
fn collision_batches(objects: &[collision::CollisionObject], by_tag: bool) -> Vec<Batch> {
    let mut by_surface: std::collections::BTreeMap<u8, Vec<GpuVertex>> = Default::default();
    for t in objects.iter().flat_map(|o| &o.triangles) {
        let key = if by_tag { t.surface_type() } else { t.surface() };
        let color = if by_tag {
            surface_tag_colour(key)
        } else {
            surface_colour(key)
        };
        let out = by_surface.entry(key).or_default();
        for v in t.vertices {
            out.push(GpuVertex {
                position: v,
                uv: [0.0, 0.0],
                color,
                normal: t.normal,
                lit: 1.0,
                fog: 1.0,
            });
        }
    }
    by_surface
        .into_values()
        .map(|vertices| Batch {
            vertices,
            bones: None,
            image: None,
            blend: Blend::Opaque,
            cull: false,
            node: None,
        })
        .collect()
}

const TEXTURES: u16 = 0x82;
const ANIMATED: u16 = 0x87;
const MATERIALS: u16 = 0x67;
const NODES: u16 = 0x60;
const COLLISION: u16 = 0x280;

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
        let mut collision_objects = Vec::new();
        for c in &dbl.chunks {
            match c.kind {
                TEXTURES if textures.is_none() => textures = Some(TextureSet::parse(c.data)?),
                ANIMATED => {
                    let a = AnimatedTexture::parse(c.data)?;
                    animated.insert(a.texture as u16, a);
                }
                MATERIALS => materials = material::parse_materials(c.data)?,
                NODES => nodes = Some(node::parse_nodes(c.data)?),
                COLLISION => collision_objects = collision::parse_collision(c.data)?,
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
        let placements: Vec<(usize, Option<(usize, &Node)>)> = match &nodes {
            Some(nodes) => nodes
                .iter()
                .enumerate()
                // Spawn markers have their own small models, which the game never draws.
                .filter(|(_, n)| spawn_rank(&n.name).is_none())
                // The same model placed twice with the same transform (a1_robinsonhouse_ext's
                // `Stair_base`) would draw its blended layers twice.
                .filter(|(i, n)| {
                    !nodes[..*i]
                        .iter()
                        .any(|m| m.model == n.model && m.transform == n.transform)
                })
                .filter_map(|(ni, n)| {
                    let m = models.get(n.model as usize)?;
                    let tris = m.parts.first().map_or(0, |p| {
                        p.draws.iter().map(|d| d.triangles(&p.indices).len()).sum()
                    });
                    // `…_fadein` models (only a1_robinsonhouse_ext's `Stair_base1Shape_fadein`)
                    // overlap the real geometry a few centimetres off; presumably the game
                    // shows them only while something fades in.
                    let fade_in = m.name.to_ascii_lowercase().ends_with("_fadein");
                    (!is_placeholder(&m.name, tris) && !fade_in)
                        .then_some((n.model as usize, Some((ni, n))))
                })
                .collect(),
            None => (0..models.len()).map(|i| (i, None)).collect(),
        };

        let mut batches = Vec::new();
        let mut prop_triangles = Vec::new();
        let mut prop_by_node: std::collections::BTreeMap<usize, Vec<[[f32; 3]; 3]>> =
            std::collections::BTreeMap::new();
        let mut other_by_node: std::collections::BTreeMap<usize, Vec<[[f32; 3]; 3]>> =
            std::collections::BTreeMap::new();
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for (mi, node_pair) in placements {
            let node_idx = node_pair.map(|(ni, _)| ni);
            let node = node_pair.map(|(_, n)| n);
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
                // In levels, empty materials (no layers) are used two ways. Editor/helper
                // surfaces (occluders, portals, help volumes) have no normals: flat white or
                // magenta panels the game does not show. Real untextured geometry (fridge
                // trim, couch backs, room panels) has normals and is drawn plain and lit.
                let has_normals = vb.vertices.first().is_some_and(|v| v.normal.is_some());
                if node.is_some() && material.is_some_and(|m| m.layers.is_empty()) && !has_normals {
                    continue;
                }
                let texture = material.and_then(|mat| mat.base_texture());
                let image = texture.and_then(&mut decode);
                let skinned = node.is_none() && !part.palettes.is_empty() && skel.is_some();
                // Single-sided level geometry: the game draws these faces from the front only.
                // Cutscene cameras rely on it (lz_fly.cut films from behind a one-sided wall),
                // so drawing them two-sided hides whole shots.
                let cull = node.is_some()
                    && part
                        .groups
                        .get(d.group as usize)
                        .is_some_and(|g| g.flags as u32 & GROUP_CULL != 0);
                // A mirroring node transform (negative determinant) turns front faces into
                // back faces; reverse those triangles so culling keeps the visible side.
                let mirrored = node.is_some_and(|n| {
                    let m = n.transform;
                    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
                        < 0.0
                });
                let mut vertices = Vec::new();
                let mut bones = Vec::new();
                for t in d.triangles(&part.indices) {
                    let t = if cull && mirrored {
                        [t[0], t[2], t[1]]
                    } else {
                        t
                    };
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
                            fog: if node.is_some_and(|n| n.flags as u32 & NODE_SKY != 0) {
                                0.0
                            } else {
                                1.0
                            },
                        });
                        if skinned {
                            bones.push(part.vertex_bone(d, v).unwrap_or(0));
                        }
                    }
                }
                if let (Some(ni), Some(n)) = (node_idx, node) {
                    let tris_iter = vertices
                        .chunks_exact(3)
                        .map(|t| [t[0].position, t[1].position, t[2].position]);
                    if n.kind as u32 == PROP_KIND {
                        let entry = prop_by_node.entry(ni).or_default();
                        for tri in tris_iter {
                            prop_triangles.push(tri);
                            entry.push(tri);
                        }
                    } else {
                        other_by_node.entry(ni).or_default().extend(tris_iter);
                    }
                }
                if !vertices.is_empty() {
                    let blend = if node.is_some_and(|n| n.flags as u32 & NODE_GLASS != 0) {
                        Blend::Additive
                    } else if node.is_some() && vertices.iter().any(|v| v.color[3] < 0.99) {
                        Blend::Alpha
                    } else {
                        Blend::Opaque
                    };
                    batches.push(Batch {
                        cull,
                        blend,
                        vertices,
                        bones: skinned.then_some(bones),
                        image,
                        node: node_idx,
                    });
                }
            }
        }
        if batches.is_empty() {
            bail!("no geometry matched");
        }

        let actions = match mdb_bytes {
            Some(b) => Dbl::parse(b)?
                .chunks
                .iter()
                .find(|c| c.kind == 0x102)
                .map(|c| anim::parse_action_names(c.data))
                .transpose()?
                .map_or_else(Vec::new, |a| a.into_iter().map(|(_, n)| n).collect()),
            None => Vec::new(),
        };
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
            ns.iter()
                .map(|n| {
                    // Facing from the node's Z axis (third row of the transform).
                    let z = n.transform[2];
                    (n.name.clone(), n.position(), z[0].atan2(z[2]))
                })
                .collect()
        });
        let node_bounds = nodes.as_ref().map_or_else(Vec::new, |ns| {
            ns.iter()
                .map(|n| (n.name.clone(), n.bbox_min, n.bbox_max))
                .collect()
        });
        let placeholders = nodes.as_ref().map_or_else(Vec::new, |ns| {
            ns.iter()
                .filter_map(|n| {
                    let m = models.get(n.model as usize)?;
                    let tris = m.parts.first().map_or(0, |p| {
                        p.draws.iter().map(|d| d.triangles(&p.indices).len()).sum()
                    });
                    is_placeholder(&m.name, tris).then(|| Placeholder {
                        node: n.name.clone(),
                        model: m.name.clone(),
                        kind: n.kind as u32,
                        pos: n.position(),
                    })
                })
                .collect()
        });
        let prop_node_tris: Vec<(usize, Vec<[[f32; 3]; 3]>)> = prop_by_node.into_iter().collect();
        let other_node_tris: Vec<(usize, Vec<[[f32; 3]; 3]>)> = other_by_node.into_iter().collect();
        let collision = collision_batches(&collision_objects, false);
        let collision_tags = collision_batches(&collision_objects, true);
        Ok(Scene {
            placeholders,
            prop_triangles,
            prop_node_tris,
            other_node_tris,
            collision,
            collision_tags,
            collision_objects,
            actions,
            batches,
            images,
            skeleton: skel,
            anims,
            bounds: (lo, hi),
            node_positions,
            node_bounds,
        })
    }

    /// Vertices of every batch posed by animation `clip` at key time `time`
    /// (bind pose for batches that are not skinned, or with no animation).
    pub fn posed_vertices(&self, clip: Option<usize>, time: f32) -> Vec<Vec<GpuVertex>> {
        match (&self.anims, clip) {
            (Some(set), Some(c)) if c < set.anims.len() => self.posed_vertices_with(set, c, time),
            _ => self.batches.iter().map(|b| b.vertices.clone()).collect(),
        }
    }

    /// Vertices posed by `set.anims[clip]` at key time `time` (mapped by bone name).
    pub fn posed_vertices_with(
        &self,
        set: &anim::AnimSet,
        clip: usize,
        time: f32,
    ) -> Vec<Vec<GpuVertex>> {
        let skin = match (&self.skeleton, set.anims.get(clip)) {
            (Some(skel), Some(anim)) => {
                let posed = anim::pose(skel, set, anim, time);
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

    pub fn skeleton_bones(&self) -> Vec<String> {
        self.skeleton
            .as_ref()
            .map_or_else(Vec::new, |s| s.iter().map(|b| b.name.clone()).collect())
    }

    pub fn clip_names(&self) -> Vec<String> {
        self.anims.as_ref().map_or_else(Vec::new, |s| {
            s.anims.iter().map(|a| a.name.clone()).collect()
        })
    }

    /// The animation for a gameplay action name (`WALK`), case-insensitive.
    pub fn find_action(&self, action: &str) -> Option<usize> {
        self.actions
            .iter()
            .position(|a| a.eq_ignore_ascii_case(action))
    }

    pub fn clip_end(&self, clip: usize) -> f32 {
        self.anims
            .as_ref()
            .and_then(|s| s.anims.get(clip))
            .map_or(0.0, |a| a.end_time() as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::{find_spawn, spawn_rank};

    #[test]
    fn spawn_names_rank_in_order() {
        assert_eq!(spawn_rank("Start_Position"), Some(0));
        assert_eq!(spawn_rank("STARTPOS"), Some(1));
        assert_eq!(spawn_rank("WILBUR_START_POSITIO"), Some(2));
        assert_eq!(spawn_rank("WILBUR"), Some(3));
        assert_eq!(spawn_rank("CP2_Start"), None);
        assert_eq!(spawn_rank("Starting_Position"), Some(0));
        assert_eq!(spawn_rank("CheckPoint1"), Some(5));
        assert_eq!(spawn_rank("CheckPoint2"), None);
        assert_eq!(spawn_rank("wilburroom_mesh"), None);
        let nodes = vec![
            ("WILBUR".to_string(), [1.0, 0.0, 0.0], 0.0),
            ("STARTPOS".to_string(), [2.0, 0.0, 0.0], 0.0),
            ("CP1_Start".to_string(), [3.0, 0.0, 0.0], 0.0),
        ];
        assert_eq!(find_spawn(&nodes).unwrap().0, "STARTPOS");
    }
}
