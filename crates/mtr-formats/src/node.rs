//! Level scene nodes: `.dbl` chunk `0x60` (levels only).
//!
//! Every model in a level's mesh chunk is drawn through nodes: a node places one model
//! with a transform, and many nodes can share a model (all ten dining chairs use the
//! same seat, back and leg models). Nodes also mark triggers, cameras, spawn points,
//! occluders and sound emitters, which point at placeholder models.
//!
//! ```text
//! 0x00 u16 node_count   u16 unknown (10 in a1_robinson)
//! 0x04 u32 record_size  0xF0
//! 0x10 node_count × Node, then other data (not decoded)
//!
//! Node (0xF0 bytes)
//!   0x00 f32[16] transform   model -> level space, row-major, translation in the last
//!                            row; may scale (the sky dome is scaled by 0.6)
//!   0x40 f32[4]  sphere      bounding sphere in level space (x, y, z, r)
//!   0x50 f32[3]  bbox_min, 0x5C f32[3] bbox_max   in level space
//!   0x68 u32 flags           0xA0, 0x20, 0x28, 0x21, … (meaning unknown; 0x80 is *not*
//!                            "visible": walls and floors lack it)
//!   0x70 u32 kind            0x27 placed prop parts, 0x2F/0x37/0x3F actors and doors,
//!                            0x31 most other things
//!   0x7C u32 model           index into the level's models (0xFFFFFFFF = none)
//!   0x9C u32                 offset of extra data after the node table, 0 = none
//!   0xD0 char[32] name       "DiningChair11seat", "Start_Position", "occluder13", …
//! ```

use thiserror::Error;

pub const NODE_SIZE: usize = 0xF0;
pub const NO_MODEL: u32 = u32::MAX;

#[derive(Debug, Error)]
pub enum NodeError {
    #[error("read past end of chunk at {0:#x}")]
    Eof(usize),
    #[error("record size is {0:#x}, expected 0xF0")]
    RecordSize(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub name: String,
    pub transform: [[f32; 4]; 4],
    pub sphere: [f32; 4],
    pub bbox_min: [f32; 3],
    pub bbox_max: [f32; 3],
    pub flags: u32,
    pub kind: u32,
    /// Index into the level's models, or [`NO_MODEL`].
    pub model: u32,
    pub extra_offset: u32,
}

impl Node {
    pub fn position(&self) -> [f32; 3] {
        [
            self.transform[3][0],
            self.transform[3][1],
            self.transform[3][2],
        ]
    }

    /// Transforms a model-space point into level space.
    pub fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        let m = &self.transform;
        [0, 1, 2].map(|j| p[0] * m[0][j] + p[1] * m[1][j] + p[2] * m[2][j] + m[3][j])
    }

    /// Transforms a model-space direction (no translation; not renormalised).
    pub fn apply_dir(&self, d: [f32; 3]) -> [f32; 3] {
        let m = &self.transform;
        [0, 1, 2].map(|j| d[0] * m[0][j] + d[1] * m[1][j] + d[2] * m[2][j])
    }
}

fn get(d: &[u8], o: usize, n: usize) -> Result<&[u8], NodeError> {
    d.get(o..o.checked_add(n).ok_or(NodeError::Eof(o))?)
        .ok_or(NodeError::Eof(o))
}

fn u32_at(d: &[u8], o: usize) -> Result<u32, NodeError> {
    Ok(u32::from_le_bytes(get(d, o, 4)?.try_into().unwrap()))
}

fn f32_at(d: &[u8], o: usize) -> Result<f32, NodeError> {
    Ok(f32::from_bits(u32_at(d, o)?))
}

/// Parses a `0x60` chunk.
pub fn parse_nodes(data: &[u8]) -> Result<Vec<Node>, NodeError> {
    let count = u16::from_le_bytes(get(data, 0, 2)?.try_into().unwrap()) as usize;
    let size = u32_at(data, 4)?;
    if size as usize != NODE_SIZE {
        return Err(NodeError::RecordSize(size));
    }
    (0..count)
        .map(|i| {
            let r = 0x10 + i * NODE_SIZE;
            let rec = get(data, r, NODE_SIZE)?;
            let mut transform = [[0.0; 4]; 4];
            for (row, out) in transform.iter_mut().enumerate() {
                for (col, v) in out.iter_mut().enumerate() {
                    *v = f32_at(data, r + (row * 4 + col) * 4)?;
                }
            }
            let f3 = |o: usize| -> Result<[f32; 3], NodeError> {
                Ok([
                    f32_at(data, r + o)?,
                    f32_at(data, r + o + 4)?,
                    f32_at(data, r + o + 8)?,
                ])
            };
            let name = &rec[0xD0..0xF0];
            let n = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            Ok(Node {
                name: String::from_utf8_lossy(&name[..n]).into_owned(),
                transform,
                sphere: [
                    f32_at(data, r + 0x40)?,
                    f32_at(data, r + 0x44)?,
                    f32_at(data, r + 0x48)?,
                    f32_at(data, r + 0x4C)?,
                ],
                bbox_min: f3(0x50)?,
                bbox_max: f3(0x5C)?,
                flags: u32_at(data, r + 0x68)?,
                kind: u32_at(data, r + 0x70)?,
                model: u32_at(data, r + 0x7C)?,
                extra_offset: u32_at(data, r + 0x9C)?,
            })
        })
        .collect()
}

/// True for models that only stand in for something else and should not be drawn:
/// external-file references (named like `characters/Frankie_Hi.DBL`) that are just
/// a box or a marker. A `.dbl`-named model with real geometry (the transmogrifier
/// keeps a full copy) is drawn. `triangles` is the model's part-0 triangle count.
pub fn is_placeholder(model_name: &str, triangles: usize) -> bool {
    // Named after the file it stands in for: `objects/HavocGloveSeal.dbl`, or a path
    // without the extension (`objects/pickup_battery` in a1_robinsonhouse_ext).
    let n = model_name.to_ascii_lowercase();
    let path_like = n.ends_with(".dbl") || n.contains('/') || n.contains('\\');
    path_like && triangles <= 100
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, model: u32, scale: f32, t: [f32; 3]) -> Vec<u8> {
        let mut r = vec![0u8; NODE_SIZE];
        let put = |r: &mut Vec<u8>, o: usize, v: f32| r[o..o + 4].copy_from_slice(&v.to_le_bytes());
        for i in 0..3 {
            put(&mut r, (i * 4 + i) * 4, scale);
        }
        put(&mut r, 15 * 4, 1.0);
        for (k, v) in t.iter().enumerate() {
            put(&mut r, (12 + k) * 4, *v);
        }
        r[0x68..0x6C].copy_from_slice(&0xA0u32.to_le_bytes());
        r[0x70..0x74].copy_from_slice(&0x27u32.to_le_bytes());
        r[0x7C..0x80].copy_from_slice(&model.to_le_bytes());
        r[0xD0..0xD0 + name.len()].copy_from_slice(name.as_bytes());
        r
    }

    fn chunk(nodes: &[Vec<u8>]) -> Vec<u8> {
        let mut d = vec![0u8; 0x10];
        d[0..2].copy_from_slice(&(nodes.len() as u16).to_le_bytes());
        d[2..4].copy_from_slice(&10u16.to_le_bytes());
        d[4..8].copy_from_slice(&(NODE_SIZE as u32).to_le_bytes());
        for n in nodes {
            d.extend(n);
        }
        d
    }

    #[test]
    fn parses_and_applies_transforms() {
        let c = chunk(&[
            node("DiningChair11seat", 0x149, 0.5, [-23.0, 0.14, -22.8]),
            node("Start_Position", NO_MODEL, 1.0, [0.0; 3]),
        ]);
        let nodes = parse_nodes(&c).unwrap();
        assert_eq!(nodes.len(), 2);
        let n = &nodes[0];
        assert_eq!(
            (n.name.as_str(), n.model, n.kind, n.flags),
            ("DiningChair11seat", 0x149, 0x27, 0xA0)
        );
        assert_eq!(n.position(), [-23.0, 0.14, -22.8]);
        assert_eq!(n.apply([2.0, 0.0, 0.0]), [-22.0, 0.14, -22.8]);
        assert_eq!(n.apply_dir([0.0, 2.0, 0.0]), [0.0, 1.0, 0.0]);
        assert_eq!(nodes[1].model, NO_MODEL);
    }

    #[test]
    fn rejects_unexpected_record_size() {
        let mut c = chunk(&[node("a", 0, 1.0, [0.0; 3])]);
        c[4] = 0xE0;
        assert!(matches!(parse_nodes(&c), Err(NodeError::RecordSize(0xE0))));
    }

    #[test]
    fn placeholder_rule() {
        assert!(is_placeholder("characters/Frankie_Hi.DBL", 12));
        assert!(is_placeholder("objects/HavocGloveSeal.dbl", 12));
        assert!(!is_placeholder("objects/transmogrifier.dbl", 2319));
        assert!(!is_placeholder("DiningChairShape->seat", 12));
        assert!(is_placeholder("objects/pickup_battery", 12));
        assert!(!is_placeholder("polySurfaceShape12", 12));
    }
}
