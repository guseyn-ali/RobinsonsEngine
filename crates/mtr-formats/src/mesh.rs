//! Meshes: `.dbl` chunk kinds `0x22` (static) and `0x23` (skinned; the models
//! are followed by skeleton data, not parsed yet).
//!
//! All integers little-endian. Offsets marked "(P)" are relative to the start of
//! the part (its `0xDEADBEEF` marker, a runtime pointer slot).
//!
//! ```text
//! Chunk
//!   0x00 u16 model_count   u16 unknown (=1)
//!   0x04 u32 model_offset[model_count]        from chunk start
//!
//! Model (M)
//!   0x00 u16 9   u16 flags                     0x20 static, 0x160 skinned
//!   0x04 f32[4] bounding sphere (x, y, z, radius)
//!   0x14 f32[6] bounding box (min xyz, max xyz)
//!   0x30 char[64] name                         e.g. "polySurfaceShape1575"
//!   0x74 u32 first_part_offset                 from M; = 0x90 + 4*(part_count-1)
//!   0x84 u32 model_size                        bytes, including padding
//!   0x88 u32 part_count                        parts look like LOD levels
//!   0x8C u32 table_size                        = 4 * part_count
//!   0x90 u32 part_offset[part_count-1]         parts 1.., from M+0x8C
//!
//! Part (P)
//!   0x00 u32 0xDEADBEEF
//!   0x0C u32 vbuf_count
//!   0x10 u32 vbuf_headers_offset (P)            vbuf_count × {data_offset (P), count, stride, bytes}
//!   0x1C u32 format_count  0x20 u32 format_offset (P)   format_count × 0x14-byte record:
//!                                                {u8 kind (0 static, 3 skinned), 0x11, u8, u8,
//!                                                 u32 fvf (0 when skinned), u32 decl_offset (P), u32 id,
//!                                                 u32 vbuf_index}
//!        Draws select a format record by index; the record selects the vertex buffer.
//!        decl: u32 0, u32 element_count, D3DVERTEXELEMENT9[element_count], D3DDECL_END
//!              Position is not listed: it is always at offset 0, followed by one
//!              blend float in skinned meshes (16 bytes before the first element).
//!   0x2C u32 palette_count 0x30 u32 palette_offset (P)  skinned parts only (0 otherwise):
//!        palette_count × {u32 entry_count, u32 entries_offset (P)}; entries are
//!        {u8 bone, u8 slot} with slots 0, 1, 2, … in order. A skinned vertex's blend
//!        float is its slot; the draw's palette maps it to a skeleton bone index.
//!   0x34 u32 group_count   0x38 u32 group_offset (P)    32-byte render groups, see [`Group`]
//!   0x3C u32 draw_count    0x40 u32 draw_offset (P)     40-byte draw records, see [`Draw`]
//!   0x44 u32 index_offset (P)  0x48 u32 index_count  0x4C u32 0x65
//! ```

use thiserror::Error;

const PART_MAGIC: u32 = 0xDEAD_BEEF;
const DRAW_SIZE: usize = 40;
const GROUP_SIZE: usize = 32;
const FORMAT_SIZE: usize = 0x14;

/// D3D flexible-vertex-format bits seen in the data.
pub mod fvf {
    pub const XYZ: u32 = 0x002;
    pub const NORMAL: u32 = 0x010;
    pub const DIFFUSE: u32 = 0x040;
    pub const TEX_COUNT_SHIFT: u32 = 8;
    pub const KNOWN: u32 = XYZ | NORMAL | DIFFUSE | 0xF00;
}

/// D3D primitive types.
pub const PRIM_TRIANGLE_LIST: u32 = 4;
pub const PRIM_TRIANGLE_STRIP: u32 = 5;

#[derive(Debug, Error)]
pub enum MeshError {
    #[error("read past end of chunk at {0:#x}")]
    Eof(usize),
    #[error("model {model}: part {part} at {offset:#x} has no 0xDEADBEEF marker")]
    NoPartMarker {
        model: usize,
        part: usize,
        offset: usize,
    },
    #[error("model {model}: bad vertex declaration: {what}")]
    Decl { model: usize, what: String },
    #[error("model {model}: vertex stride {stride} does not match FVF {fvf:#x} ({expected})")]
    Stride {
        model: usize,
        fvf: u32,
        stride: u32,
        expected: u32,
    },
    #[error("model {model}: vertex buffer has {count} × {stride} != {bytes} bytes")]
    VbufSize {
        model: usize,
        count: u32,
        stride: u32,
        bytes: u32,
    },
    #[error("model {model}: bone palette: {what}")]
    Palette { model: usize, what: String },
    #[error("model {model}: draw {draw} {what}")]
    BadDraw {
        model: usize,
        draw: usize,
        what: String,
    },
}

struct Reader<'a> {
    d: &'a [u8],
}

impl Reader<'_> {
    fn bytes(&self, o: usize, n: usize) -> Result<&[u8], MeshError> {
        self.d
            .get(o..o.checked_add(n).ok_or(MeshError::Eof(o))?)
            .ok_or(MeshError::Eof(o))
    }
    fn u16(&self, o: usize) -> Result<u16, MeshError> {
        Ok(u16::from_le_bytes(self.bytes(o, 2)?.try_into().unwrap()))
    }
    fn u32(&self, o: usize) -> Result<u32, MeshError> {
        Ok(u32::from_le_bytes(self.bytes(o, 4)?.try_into().unwrap()))
    }
    fn f32(&self, o: usize) -> Result<f32, MeshError> {
        Ok(f32::from_bits(self.u32(o)?))
    }
    fn f32s<const N: usize>(&self, o: usize) -> Result<[f32; N], MeshError> {
        let mut out = [0.0; N];
        for (i, v) in out.iter_mut().enumerate() {
            *v = self.f32(o + i * 4)?;
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vertex {
    pub position: [f32; 3],
    /// Skinned meshes only. Always 0.0 or 1.0 so far: probably a bone slot, not a weight.
    pub blend: Option<f32>,
    pub normal: Option<[f32; 3]>,
    /// D3DCOLOR as stored (0xAARRGGBB).
    pub color: Option<u32>,
    pub uv: Option<[f32; 2]>,
    pub uv2: Option<[f32; 2]>,
}

/// Where each attribute sits in a vertex, from the D3D9 declaration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VertexLayout {
    pub blend: Option<u16>,
    pub normal: Option<u16>,
    pub color: Option<u16>,
    pub uv: Option<u16>,
    pub uv2: Option<u16>,
}

/// D3DDECLTYPE / D3DDECLUSAGE values used by the game.
mod decl {
    pub const FLOAT2: u8 = 1;
    pub const FLOAT3: u8 = 2;
    pub const D3DCOLOR: u8 = 4;
    pub const UNUSED: u8 = 17;
    pub const USAGE_NORMAL: u8 = 3;
    pub const USAGE_TEXCOORD: u8 = 5;
    pub const USAGE_COLOR: u8 = 10;
    pub const END_STREAM: u16 = 0xFF;
}

#[derive(Debug, Clone)]
pub struct VertexBuffer {
    /// 0 for skinned meshes, which are described only by their declaration.
    pub fvf: u32,
    pub stride: u32,
    pub layout: VertexLayout,
    pub vertices: Vec<Vertex>,
}

/// One `DrawIndexedPrimitive` call.
#[derive(Debug, Clone, Copy)]
pub struct Draw {
    /// +0x04: index into the part's 32-byte "list1" records (material/state group?).
    pub group: u32,
    /// +0x08: index of the format record used.
    pub format: u32,
    /// Vertex buffer, taken from the format record.
    pub vbuf: u32,
    /// +0x10: index into [`Part::palettes`] in skinned meshes (0 in static ones).
    pub palette: u32,
    pub start_index: u32,
    pub min_vertex: u32,
    pub vertex_count: u32,
    pub prim_count: u32,
    pub prim_type: u32,
}

/// A vertex format record (0x14 bytes).
#[derive(Debug, Clone, Copy)]
struct Format {
    fvf: u32,
    vbuf: u32,
    layout: VertexLayout,
}

#[derive(Debug, Clone)]
pub struct Part {
    pub vbufs: Vec<VertexBuffer>,
    pub indices: Vec<u16>,
    /// Render groups, indexed by [`Draw::group`].
    pub groups: Vec<Group>,
    /// Bone palettes (skinned parts only), indexed by [`Draw::palette`]: slot -> skeleton bone.
    pub palettes: Vec<Vec<u8>>,
    pub draws: Vec<Draw>,
}

impl Part {
    /// The skeleton bone a vertex of `draw` is bound to, for skinned parts.
    pub fn vertex_bone(&self, draw: &Draw, vertex: &Vertex) -> Option<usize> {
        let palette = self.palettes.get(draw.palette as usize)?;
        let slot = vertex.blend? as usize;
        palette.get(slot).map(|&b| b as usize)
    }
}

/// A 32-byte render group record: which material a set of draws uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Group {
    /// +0x00: 0 or 8 in static meshes, 9/0x19 in skinned ones. Render flags?
    pub flags: u32,
    /// +0x04: 0 or 1.
    pub unknown_04: u32,
    /// +0x08: always 100.0 so far.
    pub unknown_08: f32,
    /// +0x0C: index into the file's material list (chunk 0x67), null record included.
    pub material: u32,
}

#[derive(Debug, Clone)]
pub struct Model {
    pub name: String,
    pub sphere: [f32; 4],
    pub bbox_min: [f32; 3],
    pub bbox_max: [f32; 3],
    pub parts: Vec<Part>,
}

pub fn fvf_stride(fvf: u32) -> Option<u32> {
    if fvf & !fvf::KNOWN != 0 || fvf & fvf::XYZ == 0 {
        return None;
    }
    let mut s = 12;
    if fvf & fvf::NORMAL != 0 {
        s += 12;
    }
    if fvf & fvf::DIFFUSE != 0 {
        s += 4;
    }
    s += 8 * ((fvf >> fvf::TEX_COUNT_SHIFT) & 0xF);
    Some(s)
}

/// Reads a vertex declaration (see module docs) and checks it fits `stride`.
fn parse_decl(r: &Reader, at: usize, stride: u32, model: usize) -> Result<VertexLayout, MeshError> {
    let bad = |what: String| MeshError::Decl { model, what };
    // The u32 at +4 is not a reliable element count; read up to D3DDECL_END.
    const MAX_ELEMENTS: usize = 16;
    let mut layout = VertexLayout::default();
    let mut first_offset = stride;
    for i in 0..=MAX_ELEMENTS {
        let e = at + 8 + i * 8;
        let stream = r.u16(e)?;
        let offset = r.u16(e + 2)?;
        let ty = r.bytes(e + 4, 1)?[0];
        let usage = r.bytes(e + 6, 1)?[0];
        let usage_index = r.bytes(e + 7, 1)?[0];
        if stream == decl::END_STREAM {
            if ty != decl::UNUSED {
                return Err(bad(format!("element {i}: end marker with type {ty}")));
            }
            break;
        }
        if i == MAX_ELEMENTS {
            return Err(bad(format!(
                "no D3DDECL_END within {MAX_ELEMENTS} elements"
            )));
        }
        if stream != 0 {
            return Err(bad(format!("element {i} uses stream {stream}")));
        }
        let size = match ty {
            decl::FLOAT2 => 8,
            decl::FLOAT3 => 12,
            decl::D3DCOLOR => 4,
            _ => return Err(bad(format!("element {i} has type {ty}"))),
        };
        if offset as u32 + size > stride {
            return Err(bad(format!(
                "element {i} at {offset}+{size} exceeds stride {stride}"
            )));
        }
        first_offset = first_offset.min(offset as u32);
        let slot = match (usage, ty, usage_index) {
            (decl::USAGE_NORMAL, decl::FLOAT3, 0) => &mut layout.normal,
            (decl::USAGE_COLOR, decl::D3DCOLOR, 0) => &mut layout.color,
            (decl::USAGE_TEXCOORD, decl::FLOAT2, 0) => &mut layout.uv,
            (decl::USAGE_TEXCOORD, decl::FLOAT2, 1) => &mut layout.uv2,
            _ => {
                return Err(bad(format!(
                    "element {i} has usage {usage}.{usage_index} type {ty}"
                )))
            }
        };
        *slot = Some(offset);
    }
    // Position (FLOAT3) is implicit at 0; 4 spare bytes before the first element hold a blend value.
    match first_offset {
        12 => {}
        16 => layout.blend = Some(12),
        o => return Err(bad(format!("{o} bytes before the first element"))),
    }
    Ok(layout)
}

/// Parses every model in a `0x22` or `0x23` chunk.
pub fn parse_models(data: &[u8]) -> Result<Vec<Model>, MeshError> {
    let r = Reader { d: data };
    let count = r.u16(0)? as usize;
    (0..count)
        .map(|i| {
            let m = r.u32(4 + i * 4)? as usize;
            parse_model(&r, i, m)
        })
        .collect()
}

fn parse_model(r: &Reader, index: usize, m: usize) -> Result<Model, MeshError> {
    let name_bytes = r.bytes(m + 0x30, 0x40)?;
    let end = name_bytes
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(name_bytes.len());
    let name = String::from_utf8_lossy(&name_bytes[..end]).into_owned();
    let bbox: [f32; 6] = r.f32s(m + 0x14)?;

    let part_count = r.u32(m + 0x88)? as usize;
    let mut parts = Vec::with_capacity(part_count);
    for k in 0..part_count {
        let p = if k == 0 {
            m + r.u32(m + 0x74)? as usize
        } else {
            m + 0x8C + r.u32(m + 0x90 + 4 * (k - 1))? as usize
        };
        if r.u32(p)? != PART_MAGIC {
            return Err(MeshError::NoPartMarker {
                model: index,
                part: k,
                offset: p,
            });
        }
        parts.push(parse_part(r, index, p)?);
    }

    Ok(Model {
        name,
        sphere: r.f32s(m + 0x04)?,
        bbox_min: [bbox[0], bbox[1], bbox[2]],
        bbox_max: [bbox[3], bbox[4], bbox[5]],
        parts,
    })
}

fn parse_part(r: &Reader, model: usize, p: usize) -> Result<Part, MeshError> {
    let vbuf_count = r.u32(p + 0x0C)? as usize;
    let vbuf_headers = p + r.u32(p + 0x10)? as usize;
    let format_count = r.u32(p + 0x1C)? as usize;
    let formats = p + r.u32(p + 0x20)? as usize;
    let palette_count = r.u32(p + 0x2C)? as usize;
    let palettes = if palette_count == 0 {
        Vec::new()
    } else {
        let at = p + r.u32(p + 0x30)? as usize;
        (0..palette_count)
            .map(|i| {
                let n = r.u32(at + i * 8)? as usize;
                let entries = p + r.u32(at + i * 8 + 4)? as usize;
                let raw = r.bytes(entries, n * 2)?;
                raw.chunks_exact(2)
                    .enumerate()
                    .map(|(k, e)| {
                        if e[1] as usize != k {
                            return Err(MeshError::Palette {
                                model,
                                what: format!("palette {i} entry {k} has slot {}", e[1]),
                            });
                        }
                        Ok(e[0])
                    })
                    .collect::<Result<Vec<u8>, MeshError>>()
            })
            .collect::<Result<Vec<_>, MeshError>>()?
    };
    let group_count = r.u32(p + 0x34)? as usize;
    let groups_at = p + r.u32(p + 0x38)? as usize;
    let groups = (0..group_count)
        .map(|i| {
            let o = groups_at + i * GROUP_SIZE;
            Ok(Group {
                flags: r.u32(o)?,
                unknown_04: r.u32(o + 4)?,
                unknown_08: r.f32(o + 8)?,
                material: r.u32(o + 0x0C)?,
            })
        })
        .collect::<Result<Vec<_>, MeshError>>()?;
    let draw_count = r.u32(p + 0x3C)? as usize;
    let draws_at = p + r.u32(p + 0x40)? as usize;
    let index_at = p + r.u32(p + 0x44)? as usize;
    let index_count = r.u32(p + 0x48)? as usize;

    let indices = r
        .bytes(index_at, index_count * 2)?
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect::<Vec<_>>();

    // Vertex buffer headers: {data_offset (P), count, stride, bytes}.
    let mut headers = Vec::with_capacity(vbuf_count);
    for v in 0..vbuf_count {
        let h = vbuf_headers + v * 16;
        let (data_at, count, stride, bytes) = (
            p + r.u32(h)? as usize,
            r.u32(h + 4)?,
            r.u32(h + 8)?,
            r.u32(h + 12)?,
        );
        if count as u64 * stride as u64 != bytes as u64 {
            return Err(MeshError::VbufSize {
                model,
                count,
                stride,
                bytes,
            });
        }
        headers.push((data_at, stride, bytes));
    }

    // Format records: draws pick one by index; the record names its vertex buffer.
    let mut formats_parsed = Vec::with_capacity(format_count);
    for f in 0..format_count {
        let rec = formats + f * FORMAT_SIZE;
        let fvf = r.u32(rec + 4)?;
        let vbuf = r.u32(rec + 0x10)?;
        let &(_, stride, _) = headers.get(vbuf as usize).ok_or_else(|| MeshError::Decl {
            model,
            what: format!("format {f} names missing vbuf {vbuf}"),
        })?;
        let layout = parse_decl(r, p + r.u32(rec + 8)? as usize, stride, model)?;
        // Static meshes also carry an FVF; use it to cross-check the declaration.
        if fvf != 0 {
            let expected = fvf_stride(fvf).unwrap_or(0);
            if expected != stride {
                return Err(MeshError::Stride {
                    model,
                    fvf,
                    stride,
                    expected,
                });
            }
        }
        formats_parsed.push(Format { fvf, vbuf, layout });
    }

    let mut vbufs = Vec::with_capacity(vbuf_count);
    for (v, &(data_at, stride, bytes)) in headers.iter().enumerate() {
        let users: Vec<&Format> = formats_parsed
            .iter()
            .filter(|f| f.vbuf as usize == v)
            .collect();
        let Some(first) = users.first() else {
            return Err(MeshError::Decl {
                model,
                what: format!("vbuf {v} has no format record"),
            });
        };
        if users.iter().any(|f| f.layout != first.layout) {
            return Err(MeshError::Decl {
                model,
                what: format!("vbuf {v} has conflicting layouts"),
            });
        }
        let (fvf, layout) = (first.fvf, first.layout);
        let raw = r.bytes(data_at, bytes as usize)?;
        let vertices = raw
            .chunks_exact(stride as usize)
            .map(|c| decode_vertex(c, &layout))
            .collect();
        vbufs.push(VertexBuffer {
            fvf,
            stride,
            layout,
            vertices,
        });
    }

    let mut draws = Vec::with_capacity(draw_count);
    for i in 0..draw_count {
        let o = draws_at + i * DRAW_SIZE;
        let format = r.u32(o + 0x08)?;
        let vbuf = formats_parsed
            .get(format as usize)
            .map(|f| f.vbuf)
            .ok_or_else(|| MeshError::BadDraw {
                model,
                draw: i,
                what: format!("uses missing format {format}"),
            })?;
        let d = Draw {
            group: r.u32(o + 0x04)?,
            format,
            vbuf,
            palette: r.u32(o + 0x10)?,
            start_index: r.u32(o + 0x14)?,
            min_vertex: r.u32(o + 0x18)?,
            vertex_count: r.u32(o + 0x1C)?,
            prim_count: r.u32(o + 0x20)?,
            prim_type: r.u32(o + 0x24)?,
        };
        validate_draw(model, i, &d, &indices, &vbufs)?;
        draws.push(d);
    }

    if let Some((i, d)) = draws
        .iter()
        .enumerate()
        .find(|(_, d)| d.group as usize >= groups.len())
    {
        return Err(MeshError::BadDraw {
            model,
            draw: i,
            what: format!("uses group {} of {}", d.group, groups.len()),
        });
    }

    if !palettes.is_empty() {
        for (i, d) in draws.iter().enumerate() {
            let Some(pal) = palettes.get(d.palette as usize) else {
                return Err(MeshError::BadDraw {
                    model,
                    draw: i,
                    what: format!("uses palette {} of {}", d.palette, palettes.len()),
                });
            };
            // Every vertex the draw's triangles use must have a slot inside its palette.
            // (Vertex ranges overlap between draws, so check indices, not the range.)
            let vb = &vbufs[d.vbuf as usize];
            if vb.layout.blend.is_some() {
                let used = d.triangles(&indices).into_iter().flatten();
                if let Some(v) = used.map(|i| &vb.vertices[i as usize]).find(|v| {
                    v.blend
                        .is_some_and(|b| b < 0.0 || b as usize >= pal.len() || b.fract() != 0.0)
                }) {
                    return Err(MeshError::Palette {
                        model,
                        what: format!(
                            "draw {i}: blend {:?} outside palette of {}",
                            v.blend,
                            pal.len()
                        ),
                    });
                }
            }
        }
    }

    Ok(Part {
        vbufs,
        indices,
        palettes,
        groups,
        draws,
    })
}

fn index_count_for(d: &Draw) -> Option<usize> {
    match d.prim_type {
        PRIM_TRIANGLE_STRIP => Some(d.prim_count as usize + 2),
        PRIM_TRIANGLE_LIST => Some(d.prim_count as usize * 3),
        _ => None,
    }
}

fn validate_draw(
    model: usize,
    draw: usize,
    d: &Draw,
    indices: &[u16],
    vbufs: &[VertexBuffer],
) -> Result<(), MeshError> {
    let bad = |what: String| MeshError::BadDraw { model, draw, what };
    let vb = vbufs
        .get(d.vbuf as usize)
        .ok_or_else(|| bad(format!("uses missing vbuf {}", d.vbuf)))?;
    let n = index_count_for(d).ok_or_else(|| bad(format!("has primitive type {}", d.prim_type)))?;
    let range = indices
        .get(d.start_index as usize..d.start_index as usize + n)
        .ok_or_else(|| {
            bad(format!(
                "index range {}+{n} past {}",
                d.start_index,
                indices.len()
            ))
        })?;
    let (lo, hi) = (
        d.min_vertex as usize,
        (d.min_vertex + d.vertex_count) as usize,
    );
    if hi > vb.vertices.len() {
        return Err(bad(format!(
            "vertex range {lo}..{hi} past {}",
            vb.vertices.len()
        )));
    }
    if let Some(&i) = range.iter().find(|&&i| !(lo..hi).contains(&(i as usize))) {
        return Err(bad(format!("index {i} outside {lo}..{hi}")));
    }
    Ok(())
}

fn decode_vertex(c: &[u8], l: &VertexLayout) -> Vertex {
    let f = |o: usize| f32::from_le_bytes(c[o..o + 4].try_into().unwrap());
    let at = |o: Option<u16>| o.map(|o| o as usize);
    Vertex {
        position: [f(0), f(4), f(8)],
        blend: at(l.blend).map(f),
        normal: at(l.normal).map(|o| [f(o), f(o + 4), f(o + 8)]),
        color: at(l.color).map(|o| u32::from_le_bytes(c[o..o + 4].try_into().unwrap())),
        uv: at(l.uv).map(|o| [f(o), f(o + 4)]),
        uv2: at(l.uv2).map(|o| [f(o), f(o + 4)]),
    }
}

impl Draw {
    /// Triangles as vertex indices into this draw's vertex buffer, with strip
    /// winding alternated and degenerate triangles dropped.
    pub fn triangles(&self, indices: &[u16]) -> Vec<[u32; 3]> {
        let Some(n) = index_count_for(self) else {
            return Vec::new();
        };
        let idx = &indices[self.start_index as usize..self.start_index as usize + n];
        let mut out = Vec::new();
        match self.prim_type {
            PRIM_TRIANGLE_LIST => {
                for t in idx.chunks_exact(3) {
                    out.push([t[0] as u32, t[1] as u32, t[2] as u32]);
                }
            }
            _ => {
                for i in 0..idx.len().saturating_sub(2) {
                    let (a, b, c) = (idx[i] as u32, idx[i + 1] as u32, idx[i + 2] as u32);
                    if a == b || b == c || a == c {
                        continue;
                    }
                    out.push(if i % 2 == 0 { [a, b, c] } else { [b, a, c] });
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a one-model, one-part chunk: a quad as a 4-index strip.
    fn build_quad(fvf: u32) -> Vec<u8> {
        let stride = fvf_stride(fvf).unwrap() as usize;
        let indices: [u16; 4] = [0, 1, 2, 3];
        let verts: [[f32; 3]; 4] = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ];

        // Part layout: header 0x50, indices, vbuf header, vertices, format record, draw.
        let mut p = vec![0u8; 0x50];
        let put = |b: &mut Vec<u8>, o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
        for i in indices {
            p.extend(i.to_le_bytes());
        }
        let vb_hdr = p.len();
        p.extend([0u8; 16]);
        let vdata = p.len();
        for v in verts {
            let mut raw = vec![0u8; stride];
            for (k, c) in v.iter().enumerate() {
                raw[k * 4..k * 4 + 4].copy_from_slice(&c.to_le_bytes());
            }
            p.extend(raw);
        }
        let fmt = p.len();
        p.extend([0u8; FORMAT_SIZE]);
        // Declaration for colour @12 and UV @16 (FVF 0x142).
        let decl_at = p.len();
        p.extend(0u32.to_le_bytes());
        p.extend(2u32.to_le_bytes());
        p.extend([0, 0, 12, 0, decl::D3DCOLOR, 0, decl::USAGE_COLOR, 0]);
        p.extend([0, 0, 16, 0, decl::FLOAT2, 0, decl::USAGE_TEXCOORD, 0]);
        p.extend([0xFF, 0, 0, 0, decl::UNUSED, 0, 0, 0]);
        let group = p.len();
        p.extend([0u8; GROUP_SIZE]);
        let draw = p.len();
        p.extend([0u8; DRAW_SIZE]);

        put(&mut p, 0x34, 1);
        put(&mut p, 0x38, group as u32);
        put(&mut p, group, 8);
        put(&mut p, group + 8, 100.0f32.to_bits());
        put(&mut p, group + 0x0C, 1);
        put(&mut p, 0x00, PART_MAGIC);
        put(&mut p, 0x0C, 1);
        put(&mut p, 0x10, vb_hdr as u32);
        put(&mut p, 0x1C, 1);
        put(&mut p, 0x20, fmt as u32);
        put(&mut p, 0x3C, 1);
        put(&mut p, 0x40, draw as u32);
        put(&mut p, 0x44, 0x50);
        put(&mut p, 0x48, 4);
        put(&mut p, vb_hdr, vdata as u32);
        put(&mut p, vb_hdr + 4, 4);
        put(&mut p, vb_hdr + 8, stride as u32);
        put(&mut p, vb_hdr + 12, (4 * stride) as u32);
        put(&mut p, fmt, 0x1100);
        put(&mut p, fmt + 4, fvf);
        put(&mut p, fmt + 8, decl_at as u32);
        put(&mut p, draw + 0x1C, 4);
        put(&mut p, draw + 0x20, 2);
        put(&mut p, draw + 0x24, PRIM_TRIANGLE_STRIP);

        let model_at = 8;
        let mut m = vec![0u8; 0x90];
        put(&mut m, 0x74, 0x90);
        put(&mut m, 0x88, 1);
        put(&mut m, 0x8C, 4);
        m[0x30..0x34].copy_from_slice(b"Quad");
        m.extend(p);

        let mut chunk = vec![0u8; model_at];
        chunk[0..2].copy_from_slice(&1u16.to_le_bytes());
        chunk[4..8].copy_from_slice(&(model_at as u32).to_le_bytes());
        chunk.extend(m);
        chunk
    }

    #[test]
    fn strides_from_fvf() {
        assert_eq!(fvf_stride(0x002), Some(12));
        assert_eq!(fvf_stride(0x042), Some(16));
        assert_eq!(fvf_stride(0x102), Some(20));
        assert_eq!(fvf_stride(0x112), Some(32));
        assert_eq!(fvf_stride(0x142), Some(24));
        assert_eq!(fvf_stride(0x152), Some(36));
        assert_eq!(fvf_stride(0x004), None);
    }

    #[test]
    fn parses_quad() {
        let models = parse_models(&build_quad(0x142)).unwrap();
        assert_eq!(models.len(), 1);
        let m = &models[0];
        assert_eq!(m.name, "Quad");
        let part = &m.parts[0];
        assert_eq!(part.vbufs[0].vertices[3].position, [1.0, 1.0, 0.0]);
        assert_eq!(part.vbufs[0].vertices[0].uv, Some([0.0, 0.0]));
        assert_eq!(part.groups[part.draws[0].group as usize].material, 1);
        assert_eq!(
            part.draws[0].triangles(&part.indices),
            vec![[0, 1, 2], [2, 1, 3]]
        );
    }

    #[test]
    fn strip_skips_degenerates() {
        let d = Draw {
            group: 0,
            format: 0,
            vbuf: 0,
            palette: 0,
            start_index: 0,
            min_vertex: 0,
            vertex_count: 6,
            prim_count: 5,
            prim_type: 5,
        };
        // (1,2,2) and (2,2,3) are degenerate; odd positions flip winding.
        let idx = [0u16, 1, 2, 2, 3, 4, 5];
        assert_eq!(d.triangles(&idx), vec![[0, 1, 2], [3, 2, 4], [3, 4, 5]]);
    }

    #[test]
    fn palette_maps_blend_slot_to_bone() {
        let part = Part {
            vbufs: Vec::new(),
            indices: Vec::new(),
            groups: Vec::new(),
            palettes: vec![vec![5, 20, 8], vec![13, 32]],
            draws: Vec::new(),
        };
        let draw = |palette| Draw {
            group: 0,
            format: 0,
            vbuf: 0,
            palette,
            start_index: 0,
            min_vertex: 0,
            vertex_count: 0,
            prim_count: 0,
            prim_type: PRIM_TRIANGLE_STRIP,
        };
        let v = |blend| Vertex {
            blend,
            ..Default::default()
        };
        assert_eq!(part.vertex_bone(&draw(0), &v(Some(2.0))), Some(8));
        assert_eq!(part.vertex_bone(&draw(1), &v(Some(1.0))), Some(32));
        // Out of range slot, missing palette, or a static vertex: no bone.
        assert_eq!(part.vertex_bone(&draw(1), &v(Some(2.0))), None);
        assert_eq!(part.vertex_bone(&draw(9), &v(Some(0.0))), None);
        assert_eq!(part.vertex_bone(&draw(0), &v(None)), None);
    }

    #[test]
    fn rejects_bad_stride() {
        let mut c = build_quad(0x142);
        // Corrupt the FVF to one with a different stride.
        let pos = c
            .windows(8)
            .position(|w| w == [0x00, 0x11, 0, 0, 0x42, 0x01, 0, 0])
            .unwrap();
        c[pos + 4] = 0x02;
        c[pos + 5] = 0x00;
        assert!(matches!(parse_models(&c), Err(MeshError::Stride { .. })));
    }

    #[test]
    fn layout_from_decl() {
        let models = parse_models(&build_quad(0x142)).unwrap();
        let vb = &models[0].parts[0].vbufs[0];
        assert_eq!(
            vb.layout,
            VertexLayout {
                color: Some(12),
                uv: Some(16),
                ..Default::default()
            }
        );
        assert_eq!(vb.vertices[0].blend, None);
    }

    #[test]
    fn rejects_unterminated_decl() {
        let mut c = build_quad(0x142);
        let end = c
            .windows(8)
            .position(|w| w == [0xFF, 0, 0, 0, decl::UNUSED, 0, 0, 0])
            .unwrap();
        c[end] = 0;
        assert!(matches!(parse_models(&c), Err(MeshError::Decl { .. })));
    }
}
