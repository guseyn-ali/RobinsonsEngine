//! Navigation mesh query & A* pathfinding over `0x0284` [`NavMeshChunk`] data.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use mtr_formats::navmesh::NavMeshChunk;

#[derive(Default, Debug, Clone)]
pub struct NavWorld {
    pub chunks: Vec<NavMeshChunk>,
}

#[derive(Copy, Clone, Debug)]
struct OpenNode {
    tri: usize,
    f_cost: f32,
}

impl PartialEq for OpenNode {
    fn eq(&self, other: &Self) -> bool {
        self.tri == other.tri
    }
}
impl Eq for OpenNode {}

impl Ord for OpenNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f_cost
            .partial_cmp(&self.f_cost)
            .unwrap_or(Ordering::Equal)
            .then_with(|| self.tri.cmp(&other.tri))
    }
}

impl PartialOrd for OpenNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl NavWorld {
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Returns `(chunk_idx, tri_idx, y_on_tri)` if `(p[0], p[2])` lies inside a navmesh
    /// triangle within `max_dy` vertically of `p[1]`.
    pub fn point_on_mesh(&self, p: [f32; 3], max_dy: f32) -> Option<(usize, usize, f32)> {
        let mut best: Option<(usize, usize, f32, f32)> = None;
        for (ci, chunk) in self.chunks.iter().enumerate() {
            for (ti, tri) in chunk.tris.iter().enumerate() {
                let a = chunk.verts[tri.verts[0] as usize];
                let b = chunk.verts[tri.verts[1] as usize];
                let c = chunk.verts[tri.verts[2] as usize];
                if let Some(y) = barycentric_y_xz(p[0], p[2], a, b, c) {
                    let dy = (y - p[1]).abs();
                    if dy <= max_dy && best.as_ref().is_none_or(|b| dy < b.3) {
                        best = Some((ci, ti, y, dy));
                    }
                }
            }
        }
        best.map(|(ci, ti, y, _)| (ci, ti, y))
    }

    /// Nearest triangle `(chunk_idx, tri_idx)` in 3D distance to `p` (within `max_dist`).
    pub fn nearest_tri(&self, p: [f32; 3], max_dist: f32) -> Option<(usize, usize)> {
        let max_sq = max_dist * max_dist;
        let mut best: Option<(usize, usize, f32)> = None;
        for (ci, chunk) in self.chunks.iter().enumerate() {
            for (ti, tri) in chunk.tris.iter().enumerate() {
                let c = tri_centroid(chunk, ti);
                let _ = tri;
                let d2 = dist_sq(p, c);
                if d2 <= max_sq && best.as_ref().is_none_or(|b| d2 < b.2) {
                    best = Some((ci, ti, d2));
                }
            }
        }
        best.map(|(ci, ti, _)| (ci, ti))
    }

    /// Finds the next `(x, z)` waypoint from `from` toward `to` along `0x0284` triangle
    /// adjacency, advancing at least `lookahead` meters along the A* corridor.
    pub fn next_waypoint(&self, from: [f32; 3], to: [f32; 3], lookahead: f32) -> Option<[f32; 2]> {
        let (c_start, t_start) = self
            .point_on_mesh(from, 3.0)
            .map(|(ci, ti, _)| (ci, ti))
            .or_else(|| self.nearest_tri(from, 8.0))?;
        let (c_goal, t_goal) = self
            .point_on_mesh(to, 4.0)
            .map(|(ci, ti, _)| (ci, ti))
            .or_else(|| self.nearest_tri(to, 12.0))?;

        if c_start != c_goal {
            // Disconnected navmesh chunks: steer directly toward target XZ.
            return Some([to[0], to[2]]);
        }
        if t_start == t_goal {
            return Some([to[0], to[2]]);
        }

        let chunk = &self.chunks[c_start];
        let goal_c = tri_centroid(chunk, t_goal);
        let mut open = BinaryHeap::new();
        let mut g_score: HashMap<usize, f32> = HashMap::new();
        let mut came_from: HashMap<usize, usize> = HashMap::new();

        g_score.insert(t_start, 0.0);
        open.push(OpenNode {
            tri: t_start,
            f_cost: dist_xz(tri_centroid(chunk, t_start), goal_c),
        });

        let mut found = false;
        while let Some(cur) = open.pop() {
            if cur.tri == t_goal {
                found = true;
                break;
            }
            let cur_g = g_score.get(&cur.tri).copied().unwrap_or(f32::INFINITY);
            let cur_c = tri_centroid(chunk, cur.tri);
            for &nbr_u16 in &chunk.tris[cur.tri].neighbors {
                if nbr_u16 == 0xFFFF {
                    continue;
                }
                let nbr = nbr_u16 as usize;
                let nbr_c = tri_centroid(chunk, nbr);
                let tent_g = cur_g + dist_xz(cur_c, nbr_c);
                if tent_g < g_score.get(&nbr).copied().unwrap_or(f32::INFINITY) {
                    came_from.insert(nbr, cur.tri);
                    g_score.insert(nbr, tent_g);
                    open.push(OpenNode {
                        tri: nbr,
                        f_cost: tent_g + dist_xz(nbr_c, goal_c),
                    });
                }
            }
        }

        if !found {
            return Some([to[0], to[2]]);
        }

        // Reconstruct triangle chain start -> ... -> goal.
        let mut path = vec![t_goal];
        let mut cur = t_goal;
        while let Some(&prev) = came_from.get(&cur) {
            path.push(prev);
            if prev == t_start {
                break;
            }
            cur = prev;
        }
        path.reverse();

        // Pick first centroid beyond `lookahead` (or the final target).
        for &ti in path.iter().skip(1) {
            let c = tri_centroid(chunk, ti);
            if dist_xz(from, c) >= lookahead.max(0.25) {
                return Some([c[0], c[2]]);
            }
        }
        Some([to[0], to[2]])
    }
}

fn tri_centroid(chunk: &NavMeshChunk, ti: usize) -> [f32; 3] {
    let t = &chunk.tris[ti];
    let a = chunk.verts[t.verts[0] as usize];
    let b = chunk.verts[t.verts[1] as usize];
    let c = chunk.verts[t.verts[2] as usize];
    [
        (a[0] + b[0] + c[0]) / 3.0,
        (a[1] + b[1] + c[1]) / 3.0,
        (a[2] + b[2] + c[2]) / 3.0,
    ]
}

fn dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

fn dist_xz(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dz = a[2] - b[2];
    (dx * dx + dz * dz).sqrt()
}

fn barycentric_y_xz(px: f32, pz: f32, a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> Option<f32> {
    let v0x = c[0] - a[0];
    let v0z = c[2] - a[2];
    let v1x = b[0] - a[0];
    let v1z = b[2] - a[2];
    let v2x = px - a[0];
    let v2z = pz - a[2];

    let dot00 = v0x * v0x + v0z * v0z;
    let dot01 = v0x * v1x + v0z * v1z;
    let dot02 = v0x * v2x + v0z * v2z;
    let dot11 = v1x * v1x + v1z * v1z;
    let dot12 = v1x * v2x + v1z * v2z;

    let denom = dot00 * dot11 - dot01 * dot01;
    if denom.abs() < 1e-8 {
        return None;
    }
    let inv = 1.0 / denom;
    let u = (dot11 * dot02 - dot01 * dot12) * inv;
    let v = (dot00 * dot12 - dot01 * dot02) * inv;
    let eps = -1e-3;
    if u >= eps && v >= eps && (u + v) <= 1.0 - eps {
        Some(a[1] + u * (c[1] - a[1]) + v * (b[1] - a[1]))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtr_formats::navmesh::NavMeshTri;

    #[test]
    fn point_on_mesh_and_astar_corridor() {
        // L-shaped 3-triangle corridor:
        // tri 0: (0,0)-(4,0)-(0,4), neighbor [1, FFFF, FFFF]
        // tri 1: (4,0)-(4,4)-(0,4), neighbor [0, 2, FFFF]
        // tri 2: (4,0)-(8,0)-(4,4), neighbor [1, FFFF, FFFF]
        let chunk = NavMeshChunk {
            sphere: [4.0, 0.0, 2.0, 6.0],
            verts: vec![
                [0.0, 0.0, 0.0],
                [4.0, 0.0, 0.0],
                [0.0, 0.0, 4.0],
                [4.0, 0.0, 4.0],
                [8.0, 0.0, 0.0],
            ],
            tris: vec![
                NavMeshTri {
                    flags: 0,
                    neighbors: [1, 0xFFFF, 0xFFFF],
                    verts: [0, 1, 2],
                },
                NavMeshTri {
                    flags: 0,
                    neighbors: [0, 2, 0xFFFF],
                    verts: [1, 3, 2],
                },
                NavMeshTri {
                    flags: 0,
                    neighbors: [1, 0xFFFF, 0xFFFF],
                    verts: [1, 4, 3],
                },
            ],
            tree_nodes: 1,
            bytes_accounted: 0,
        };
        let nw = NavWorld {
            chunks: vec![chunk],
        };
        assert!(nw.point_on_mesh([1.0, 0.5, 1.0], 1.0).is_some());
        assert!(nw.point_on_mesh([1.0, 5.0, 1.0], 1.0).is_none());
        assert!(nw.point_on_mesh([20.0, 0.0, 20.0], 1.0).is_none());

        let wp = nw
            .next_waypoint([0.5, 0.0, 0.5], [6.5, 0.0, 0.5], 0.5)
            .expect("should find path");
        assert!(wp[0] > 1.0);
    }
}
