//! World navigation mesh chunks (`0x0284`) found in `.DBL` bundles.
//!
//! Byte layout (little-endian):
//! - `0x00..0x20`: header
//!   - `0x00 u32`: `off_tris` (expected `0x20`)
//!   - `0x04 u32`: `off_verts` (`off_tris + tri_count * 16`)
//!   - `0x08 u32`: `off_tree` (`off_verts + vert_count * 12`)
//!   - `0x0C u16`: `tri_count`
//!   - `0x0E u16`: `vert_count`
//!   - `0x10 4×f32`: bounding sphere / extents `(cx, cy, cz, r)`
//! - `off_tris..off_verts`: `tri_count × 16` bytes (`NavMeshTri`):
//!   - `u32 flags`
//!   - `[u16; 3] neighbors` (`0xFFFF` = boundary edge, else `< tri_count`)
//!   - `[u16; 3] verts` (`< vert_count`)
//! - `off_verts..off_tree`: `vert_count × 12` bytes (`[f32; 3]` world-space positions, Y-up)
//! - `off_tree..len`: 36-byte spatial tree nodes + leaf triangle/edge index arrays
//!   - If `tag == 0x80000000`: leaf (`nt`, `ne`, `off_tris_list`, `off_edge_tris`, `off_edge_mask`, `3×0`)
//!   - Else: internal node (`tag`, `8 × i32` child offsets or `-1`)

use thiserror::Error;

pub const CHUNK_NAVMESH: u16 = 0x0284;
const HEADER_SIZE: usize = 0x20;
const TRI_STRIDE: usize = 16;
const VERT_STRIDE: usize = 12;
const TREE_NODE_SIZE: usize = 36;

#[derive(Debug, Error)]
pub enum NavMeshError {
    #[error("navmesh chunk too short: {len} bytes")]
    TooShort { len: usize },
    #[error("invalid navmesh offsets: off_tris={off_tris:#x}, off_verts={off_verts:#x}, off_tree={off_tree:#x}, len={len}")]
    BadOffsets {
        off_tris: usize,
        off_verts: usize,
        off_tree: usize,
        len: usize,
    },
    #[error("triangle {tri} vertex index {idx} out of range (vert_count={vert_count})")]
    VertexOutOfRange { tri: usize, idx: u16, vert_count: usize },
    #[error("triangle {tri} neighbor index {nbr} out of range (tri_count={tri_count})")]
    NeighborOutOfRange { tri: usize, nbr: u16, tri_count: usize },
    #[error("non-finite vertex float at vertex {vert}")]
    NonFiniteVertex { vert: usize },
    #[error("spatial tree node at {offset:#x} out of bounds (len={len})")]
    BadTreeNode { offset: usize, len: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavMeshTri {
    pub flags: u32,
    pub neighbors: [u16; 3],
    pub verts: [u16; 3],
}

#[derive(Clone, Debug)]
pub struct NavMeshChunk {
    pub sphere: [f32; 4],
    pub tris: Vec<NavMeshTri>,
    pub verts: Vec<[f32; 3]>,
    pub tree_nodes: usize,
    pub bytes_accounted: usize,
}

fn read_u16(data: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([data[off], data[off + 1]])
}

fn read_u32(data: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

fn read_i32(data: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

fn read_f32(data: &[u8], off: usize) -> f32 {
    f32::from_bits(read_u32(data, off))
}

impl NavMeshChunk {
    pub fn parse(data: &[u8]) -> Result<Self, NavMeshError> {
        if data.len() < HEADER_SIZE {
            return Err(NavMeshError::TooShort { len: data.len() });
        }
        let off_tris = read_u32(data, 0) as usize;
        let off_verts = read_u32(data, 4) as usize;
        let off_tree = read_u32(data, 8) as usize;
        let tri_count = read_u16(data, 12) as usize;
        let vert_count = read_u16(data, 14) as usize;
        let sphere = [
            read_f32(data, 16),
            read_f32(data, 20),
            read_f32(data, 24),
            read_f32(data, 28),
        ];

        let exp_verts = off_tris.saturating_add(tri_count * TRI_STRIDE);
        let exp_tree = off_verts.saturating_add(vert_count * VERT_STRIDE);
        if off_tris != HEADER_SIZE
            || off_verts != exp_verts
            || off_tree != exp_tree
            || off_tree > data.len()
        {
            return Err(NavMeshError::BadOffsets {
                off_tris,
                off_verts,
                off_tree,
                len: data.len(),
            });
        }

        let mut tris = Vec::with_capacity(tri_count);
        for t in 0..tri_count {
            let base = off_tris + t * TRI_STRIDE;
            let flags = read_u32(data, base);
            let neighbors = [
                read_u16(data, base + 4),
                read_u16(data, base + 6),
                read_u16(data, base + 8),
            ];
            let verts = [
                read_u16(data, base + 10),
                read_u16(data, base + 12),
                read_u16(data, base + 14),
            ];
            for &v in &verts {
                if v as usize >= vert_count {
                    return Err(NavMeshError::VertexOutOfRange {
                        tri: t,
                        idx: v,
                        vert_count,
                    });
                }
            }
            for &n in &neighbors {
                if n != 0xFFFF && n as usize >= tri_count {
                    return Err(NavMeshError::NeighborOutOfRange {
                        tri: t,
                        nbr: n,
                        tri_count,
                    });
                }
            }
            tris.push(NavMeshTri {
                flags,
                neighbors,
                verts,
            });
        }

        let mut verts = Vec::with_capacity(vert_count);
        for v in 0..vert_count {
            let base = off_verts + v * VERT_STRIDE;
            let p = [
                read_f32(data, base),
                read_f32(data, base + 4),
                read_f32(data, base + 8),
            ];
            if !p.iter().all(|x| x.is_finite()) {
                return Err(NavMeshError::NonFiniteVertex { vert: v });
            }
            verts.push(p);
        }

        // Walk spatial tree from off_tree to validate every node and account for tail bytes.
        let mut accounted = vec![false; data.len()];
        for b in &mut accounted[..off_tree] {
            *b = true;
        }
        let mut visited = std::collections::HashSet::new();
        let mut stack = vec![off_tree];
        while let Some(off) = stack.pop() {
            if !visited.insert(off) {
                continue;
            }
            if off < off_tree || off + TREE_NODE_SIZE > data.len() {
                return Err(NavMeshError::BadTreeNode {
                    offset: off,
                    len: data.len(),
                });
            }
            for b in &mut accounted[off..off + TREE_NODE_SIZE] {
                *b = true;
            }
            let tag = read_u32(data, off);
            if tag == 0x8000_0000 {
                let nt = read_u32(data, off + 4) as usize;
                let ne = read_u32(data, off + 8) as usize;
                let o_tris = read_u32(data, off + 12) as usize;
                let o_edges = read_u32(data, off + 16) as usize;
                let o_mask = read_u32(data, off + 20) as usize;
                for (start, len) in [(o_tris, nt * 2), (o_edges, ne), (o_mask, ne)] {
                    if len > 0 {
                        if start < off_tree || start.saturating_add(len) > data.len() {
                            return Err(NavMeshError::BadTreeNode {
                                offset: start,
                                len: data.len(),
                            });
                        }
                        for b in &mut accounted[start..start + len] {
                            *b = true;
                        }
                    }
                }
            } else {
                for i in 0..8 {
                    let ch = read_i32(data, off + 4 + i * 4);
                    if ch >= 0 {
                        stack.push(ch as usize);
                    }
                }
            }
        }
        let bytes_accounted = accounted.iter().filter(|&&x| x).count();

        Ok(Self {
            sphere,
            tris,
            verts,
            tree_nodes: visited.len(),
            bytes_accounted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_navmesh() {
        let mut buf = Vec::new();
        // off_tris=0x20, off_verts=0x30 (1 tri), off_tree=0x54 (3 verts)
        buf.extend_from_slice(&0x20u32.to_le_bytes());
        buf.extend_from_slice(&0x30u32.to_le_bytes());
        buf.extend_from_slice(&0x54u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&3u16.to_le_bytes());
        for f in [0.0f32, 0.0, 0.0, 5.0] {
            buf.extend_from_slice(&f.to_le_bytes());
        }
        // 1 tri
        buf.extend_from_slice(&0x20u32.to_le_bytes());
        for n in [0xFFFFu16, 0xFFFF, 0xFFFF] {
            buf.extend_from_slice(&n.to_le_bytes());
        }
        for v in [0u16, 1, 2] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        // 3 verts
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]] {
            for f in p {
                buf.extend_from_slice(&f.to_le_bytes());
            }
        }
        // 1 leaf node at 0x54 (36 B) + 2 B tri list + 1 B edge + 1 B mask = 0x7c
        buf.extend_from_slice(&0x8000_0000u32.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&0x78u32.to_le_bytes());
        buf.extend_from_slice(&0x7au32.to_le_bytes());
        buf.extend_from_slice(&0x7bu32.to_le_bytes());
        buf.extend_from_slice(&[0u8; 12]);
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.push(0);
        buf.push(1);

        let nm = NavMeshChunk::parse(&buf).unwrap();
        assert_eq!(nm.tris.len(), 1);
        assert_eq!(nm.verts.len(), 3);
        assert_eq!(nm.tree_nodes, 1);
        assert_eq!(nm.bytes_accounted, buf.len());
    }

    #[test]
    fn rejects_out_of_range_vertex() {
        let mut buf = vec![0u8; 0x30];
        buf[0..4].copy_from_slice(&0x20u32.to_le_bytes());
        buf[4..8].copy_from_slice(&0x30u32.to_le_bytes());
        buf[8..12].copy_from_slice(&0x30u32.to_le_bytes());
        buf[12..14].copy_from_slice(&1u16.to_le_bytes());
        buf[14..16].copy_from_slice(&0u16.to_le_bytes());
        // tri vertex 0 >= vert_count(0)
        buf[0x24..0x2A].copy_from_slice(&[0xFF; 6]);
        assert!(matches!(
            NavMeshChunk::parse(&buf),
            Err(NavMeshError::VertexOutOfRange { .. })
        ));
    }
}
