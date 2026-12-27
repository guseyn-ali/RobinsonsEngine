//! Collision queries against a level's collision triangles (chunk 0x280), bucketed into a
//! grid over the ground plane so each query only looks at nearby triangles.

use glam::{Vec2, Vec3};
use mtr_formats::collision::CollisionObject;

/// Surfaces at most 65° steep (normal.y at least cos 65°) can be stood on: Wilbur.exe's
/// `GroundFollower` (`0x5e92b1`, test at `0x5ea076`).
pub const WALKABLE_NORMAL_Y: f32 = 0.422_618_26;
const CELL: f32 = 2.0;

/// `SurfType.tbl` index of `damage1`.
const SURF_DAMAGE1: u8 = 10;

#[derive(Clone, Copy, Debug)]
pub struct Tri {
    pub a: Vec3,
    pub b: Vec3,
    pub c: Vec3,
    pub n: Vec3,
    /// `SurfType.tbl` index (`0` = default, `4` = ladder, `7` = climbable, `10..=12` = damage, `16..=18` = water).
    pub surface_type: u8,
}

impl Tri {
    pub fn walkable(&self) -> bool {
        self.n.y >= WALKABLE_NORMAL_Y
    }

    /// Closest point on the triangle to `p` (Ericson, Real-Time Collision Detection 5.1.5).
    pub fn closest_point(&self, p: Vec3) -> Vec3 {
        let (a, b, c) = (self.a, self.b, self.c);
        let (ab, ac, ap) = (b - a, c - a, p - a);
        let (d1, d2) = (ab.dot(ap), ac.dot(ap));
        if d1 <= 0.0 && d2 <= 0.0 {
            return a;
        }
        let bp = p - b;
        let (d3, d4) = (ab.dot(bp), ac.dot(bp));
        if d3 >= 0.0 && d4 <= d3 {
            return b;
        }
        let vc = d1 * d4 - d3 * d2;
        if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
            return a + ab * (d1 / (d1 - d3));
        }
        let cp = p - c;
        let (d5, d6) = (ab.dot(cp), ac.dot(cp));
        if d6 >= 0.0 && d5 <= d6 {
            return c;
        }
        let vb = d5 * d2 - d1 * d6;
        if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
            return a + ac * (d2 / (d2 - d6));
        }
        let va = d3 * d6 - d5 * d4;
        if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
            return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
        }
        let denom = 1.0 / (va + vb + vc);
        a + ab * (vb * denom) + ac * (vc * denom)
    }

    /// Height of the triangle's plane above (x, z) if (x, z) lies inside it seen from above.
    pub fn height_at(&self, x: f32, z: f32) -> Option<f32> {
        let (a, b, c) = (self.a, self.b, self.c);
        let det = (b.x - a.x) * (c.z - a.z) - (c.x - a.x) * (b.z - a.z);
        if det.abs() < 1e-9 {
            return None;
        }
        let u = ((x - a.x) * (c.z - a.z) - (c.x - a.x) * (z - a.z)) / det;
        let v = ((b.x - a.x) * (z - a.z) - (x - a.x) * (b.z - a.z)) / det;
        (u >= -1e-5 && v >= -1e-5 && u + v <= 1.0 + 1e-5)
            .then(|| a.y + u * (b.y - a.y) + v * (c.y - a.y))
    }

    /// Distance along `dir` (unit) from `origin` to the triangle, if hit within `max`.
    pub fn ray(&self, origin: Vec3, dir: Vec3, max: f32) -> Option<f32> {
        let (e1, e2) = (self.b - self.a, self.c - self.a);
        let p = dir.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-9 {
            return None;
        }
        let inv = 1.0 / det;
        let s = origin - self.a;
        let u = s.dot(p) * inv;
        if !(0.0..=1.0).contains(&u) {
            return None;
        }
        let q = s.cross(e1);
        let v = dir.dot(q) * inv;
        if v < 0.0 || u + v > 1.0 {
            return None;
        }
        let t = e2.dot(q) * inv;
        (t >= 0.0 && t <= max).then_some(t)
    }
}

/// `(base_pos, current_pos, rot_xyz)` transform for a moved `0x60` node.
pub type NodeXform = ([f32; 3], [f32; 3], [f32; 3]);

/// A node's triangle where the moved node has it now.
fn place(t: &[[f32; 3]; 3], &(base, cur, rot): &NodeXform) -> [Vec3; 3] {
    let (base, cur) = (Vec3::from(base), Vec3::from(cur));
    if rot.iter().all(|r| r.abs() <= 1e-5) {
        return t.map(|p| Vec3::from(p) + (cur - base));
    }
    let mat = glam::Mat3::from_euler(glam::EulerRot::YXZ, rot[1], rot[0], rot[2]);
    t.map(|p| cur + mat * (Vec3::from(p) - base))
}

/// Whether someone with his feet at `feet` stands on a moved node's triangles, so that it
/// carries him along. Being next to it is not enough: the a1_robinson train runs past Wilbur.
pub fn stands_on(tris: &[[[f32; 3]; 3]], xform: &NodeXform, feet: Vec3) -> bool {
    const TOLERANCE: f32 = 0.5;
    tris.iter().any(|t| {
        let [a, b, c] = place(t, xform);
        let tri = Tri {
            a,
            b,
            c,
            n: Vec3::Y,
            surface_type: 0,
        };
        tri.height_at(feet.x, feet.z)
            .is_some_and(|y| (y - feet.y).abs() <= TOLERANCE)
    })
}

/// A ladder: a vertical `.dbl` path (`0x203`) whose name starts with `ladder`. The game's
/// ladders are these paths, not tagged walls: none of the install's 16 ladder paths stands on
/// `SurfType` `ladder` collision (`a1_egypt` `Ladder_room2` is the sand-room ladder).
#[derive(Clone, Debug)]
pub struct LadderPath {
    pub name: String,
    pub bottom: Vec3,
    pub top: Vec3,
}

/// Sidle trigger region (from `.AP` `sidletrigger.sx` boxes or `SurfType` `sidle` / `sidlebarrier`).
#[derive(Clone, Copy, Debug)]
pub struct SidleZone {
    pub min: Vec3,
    pub max: Vec3,
    /// Outward wall normal (unit XZ).
    pub wall_normal: Vec3,
}

impl SidleZone {
    pub fn contains(&self, p: Vec3) -> bool {
        p.x >= self.min.x
            && p.x <= self.max.x
            && p.y >= self.min.y
            && p.y <= self.max.y
            && p.z >= self.min.z
            && p.z <= self.max.z
    }
}

/// Pushable/pullable prop (`propPushPullable=True` in `.AP`).
#[derive(Clone, Debug)]
pub struct PushableBox {
    pub center: Vec3,
    pub half_extents: Vec3,
    /// Scene node whose model and collision move with the box (`usize::MAX` in tests).
    pub node: usize,
    /// The node's position in the level file; the box has moved by `center - start_center`.
    pub base: Vec3,
    pub start_center: Vec3,
    /// This box's triangles inside `CollisionWorld::tris` (the dynamic tail), if any.
    pub tris: std::ops::Range<usize>,
}

impl PushableBox {
    /// A box with no scene node (unit tests).
    #[cfg(test)]
    pub fn bare(center: Vec3, half_extents: Vec3) -> Self {
        PushableBox {
            center,
            half_extents,
            node: usize::MAX,
            base: center,
            start_center: center,
            tris: 0..0,
        }
    }
}

pub struct CollisionWorld {
    pub tris: Vec<Tri>,
    origin: Vec2,
    nx: usize,
    nz: usize,
    cells: Vec<Vec<u32>>,
    /// Lowest corner of all triangles (falling far below it means "fell out of the level").
    pub min: Vec3,
    pub sidle_zones: Vec<SidleZone>,
    pub pushables: Vec<PushableBox>,
    pub ladders: Vec<LadderPath>,
    /// `tris[dynamic_start..]` are moving triangles (pushed props): not in the grid, every
    /// query checks them.
    dynamic_start: usize,
}

impl CollisionWorld {
    pub fn new(objects: &[CollisionObject]) -> Self {
        let tris: Vec<Tri> = objects
            .iter()
            .flat_map(|o| o.triangles.iter().map(move |t| (o.slot, t)))
            // Guess: `damage1` on layer 0, which nothing can switch off, isn't solid. In
            // `a1_subbasement` two such sheets (security scanner beams) close the only corridor
            // and hold the walk-in triggers that sound the alarm. The same surface on a
            // switchable layer (the lasers) stays solid. No damage is dealt yet.
            .filter(|(slot, t)| !(*slot == 0 && t.surface_type() == SURF_DAMAGE1))
            .map(|(_, t)| Tri {
                a: Vec3::from(t.vertices[0]),
                b: Vec3::from(t.vertices[1]),
                c: Vec3::from(t.vertices[2]),
                n: Vec3::from(t.normal),
                surface_type: t.surface_type(),
            })
            .collect();
        Self::from_tris(tris)
    }

    /// Level collision plus extra solid triangles (props), whose normals are worked out
    /// from the winding and turned to face up, so their tops can be stood on.
    pub fn with_props(objects: &[CollisionObject], props: &[[[f32; 3]; 3]]) -> Self {
        let mut world = Self::new(objects);
        if props.is_empty() {
            return world;
        }
        let mut tris = std::mem::take(&mut world.tris);
        tris.extend(props.iter().filter_map(|t| {
            let [a, b, c] = t.map(Vec3::from);
            let n = (b - a).cross(c - a);
            if n.length_squared() < 1e-12 {
                return None;
            }
            let n = n.normalize();
            Some(Tri {
                a,
                b,
                c,
                n: if n.y < 0.0 { -n } else { n },
                surface_type: 0,
            })
        }));
        Self::from_tris(tris)
    }

    /// Level collision plus per-node prop triangles, skipping hidden nodes and applying
    /// `(node_idx, base_pos, current_pos, rot_xyz)` transforms for moved nodes.
    pub fn with_node_props(
        objects: &[CollisionObject],
        node_props: &[(usize, Vec<[[f32; 3]; 3]>)],
        hidden: &[bool],
        moved: &[(usize, NodeXform)],
    ) -> Self {
        let mut world = Self::new(objects);
        if node_props.is_empty() {
            return world;
        }
        let mut tris = std::mem::take(&mut world.tris);
        for (ni, raw_tris) in node_props {
            if hidden.get(*ni).copied().unwrap_or(false) {
                continue;
            }
            let xform = moved.iter().find(|m| m.0 == *ni);
            for t in raw_tris {
                let [a, b, c] = xform.map_or(t.map(Vec3::from), |(_, x)| place(t, x));
                let n = (b - a).cross(c - a);
                if n.length_squared() < 1e-12 {
                    continue;
                }
                let n = n.normalize();
                tris.push(Tri {
                    a,
                    b,
                    c,
                    n: if n.y < 0.0 { -n } else { n },
                    surface_type: 0,
                });
            }
        }
        Self::from_tris(tris)
    }

    pub fn from_tris(tris: Vec<Tri>) -> Self {
        let (mut min, mut max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for t in &tris {
            for v in [t.a, t.b, t.c] {
                min = min.min(v);
                max = max.max(v);
            }
        }
        if tris.is_empty() {
            (min, max) = (Vec3::ZERO, Vec3::ZERO);
        }
        let origin = Vec2::new(min.x, min.z);
        let nx = (((max.x - min.x) / CELL).ceil() as usize).max(1);
        let nz = (((max.z - min.z) / CELL).ceil() as usize).max(1);
        let mut cells = vec![Vec::new(); nx * nz];
        let mut w = CollisionWorld {
            tris: Vec::new(),
            origin,
            nx,
            nz,
            cells: Vec::new(),
            min,
            sidle_zones: Vec::new(),
            pushables: Vec::new(),
            ladders: Vec::new(),
            dynamic_start: tris.len(),
        };
        for (i, t) in tris.iter().enumerate() {
            let lo = Vec2::new(t.a.x.min(t.b.x).min(t.c.x), t.a.z.min(t.b.z).min(t.c.z));
            let hi = Vec2::new(t.a.x.max(t.b.x).max(t.c.x), t.a.z.max(t.b.z).max(t.c.z));
            let ((x0, z0), (x1, z1)) = (w.cell(lo), w.cell(hi));
            for z in z0..=z1 {
                for x in x0..=x1 {
                    cells[z * nx + x].push(i as u32);
                }
            }
        }
        w.tris = tris;
        w.cells = cells;
        w
    }

    fn cell(&self, p: Vec2) -> (usize, usize) {
        let c = ((p - self.origin) / CELL).floor();
        (
            (c.x.max(0.0) as usize).min(self.nx - 1),
            (c.y.max(0.0) as usize).min(self.nz - 1),
        )
    }

    /// Indices of triangles whose cells overlap the ground-plane box [lo, hi] (deduplicated).
    fn near(&self, lo: Vec2, hi: Vec2) -> Vec<u32> {
        let ((x0, z0), (x1, z1)) = (self.cell(lo), self.cell(hi));
        let mut out: Vec<u32> = Vec::new();
        for z in z0..=z1 {
            for x in x0..=x1 {
                out.extend(&self.cells[z * self.nx + x]);
            }
        }
        out.sort_unstable();
        out.dedup();
        out.extend(self.dynamic_start as u32..self.tris.len() as u32);
        out
    }

    /// Adds moving triangles (a pushable prop) and returns their range in `tris`.
    pub fn add_dynamic(&mut self, tris: impl IntoIterator<Item = Tri>) -> std::ops::Range<usize> {
        let start = self.tris.len();
        self.tris.extend(tris);
        start..self.tris.len()
    }

    /// Moves a range of dynamic triangles by `delta`.
    pub fn translate_dynamic(&mut self, range: std::ops::Range<usize>, delta: Vec3) {
        let lo = range.start.max(self.dynamic_start);
        let hi = range.end.min(self.tris.len());
        for t in &mut self.tris[lo..hi] {
            t.a += delta;
            t.b += delta;
            t.c += delta;
        }
    }

    /// Whether a segment hits a static (non-moving) triangle.
    pub fn ray_static(&self, from: Vec3, to: Vec3) -> bool {
        let delta = to - from;
        let len = delta.length();
        if len < 1e-6 {
            return false;
        }
        let dir = delta / len;
        let (lo, hi) = (from.min(to), from.max(to));
        self.near(Vec2::new(lo.x, lo.z), Vec2::new(hi.x, hi.z))
            .into_iter()
            .filter(|&i| (i as usize) < self.dynamic_start)
            .any(|i| self.tris[i as usize].ray(from, dir, len).is_some())
    }

    /// Carries the traversal markers and moving props of `old` into a rebuilt world (the
    /// scripts rebuild collision when doors move; E9 review: zones and boxes were lost).
    pub fn carry_traversal_from(&mut self, old: &CollisionWorld) {
        self.sidle_zones = old.sidle_zones.clone();
        self.pushables = old.pushables.clone();
        self.ladders = old.ladders.clone();
        let dynamic = old.tris[old.dynamic_start..].to_vec();
        let start = self.tris.len();
        self.tris.extend(dynamic);
        for b in &mut self.pushables {
            if b.tris.end > b.tris.start {
                let off = b.tris.start - old.dynamic_start;
                b.tris = start + off..start + off + b.tris.len();
            }
        }
    }

    /// The highest walkable surface under (p.x, p.z) whose height is within
    /// [p.y - down, p.y + up], with its normal.
    /// A standing spot for levels with no spawn node: the centre of the walkable triangle
    /// closest (horizontally) to the area-weighted middle of all walkable floor, raised a
    /// little so the player settles onto it.
    pub fn central_floor(&self) -> Option<Vec3> {
        let floors: Vec<(Vec3, f32)> = self
            .tris
            .iter()
            .filter(|t| t.walkable())
            .map(|t| {
                (
                    (t.a + t.b + t.c) / 3.0,
                    (t.b - t.a).cross(t.c - t.a).length() * 0.5,
                )
            })
            .filter(|(_, area)| *area > 0.05)
            .collect();
        let total: f32 = floors.iter().map(|f| f.1).sum();
        if total <= 0.0 {
            return None;
        }
        let mid = floors.iter().fold(Vec3::ZERO, |acc, (c, a)| acc + *c * *a) / total;
        floors
            .iter()
            .min_by(|x, y| {
                let d = |p: Vec3| Vec2::new(p.x - mid.x, p.z - mid.z).length_squared();
                d(x.0).total_cmp(&d(y.0))
            })
            .map(|(c, _)| *c + Vec3::Y * 0.3)
    }

    pub fn floor(&self, p: Vec3, up: f32, down: f32) -> Option<(f32, Vec3)> {
        let q = Vec2::new(p.x, p.z);
        self.near(q, q)
            .into_iter()
            .map(|i| self.tris[i as usize])
            .filter(Tri::walkable)
            .filter_map(|t| t.height_at(p.x, p.z).map(|y| (y, t.n)))
            .filter(|(y, _)| *y <= p.y + up && *y >= p.y - down)
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// Moves a sphere out of non-walkable surfaces (walls), horizontally only.
    /// Returns the corrected centre.
    pub fn push_out(&self, mut center: Vec3, radius: f32) -> Vec3 {
        let r = Vec2::splat(radius);
        let q = Vec2::new(center.x, center.z);
        let near = self.near(q - r, q + r);
        for _ in 0..4 {
            let mut moved = false;
            for &i in &near {
                let t = self.tris[i as usize];
                if t.walkable() {
                    continue;
                }
                // Contact is decided in 3D (a low step's riser below the sphere doesn't
                // touch it); the push is horizontal only, so walls never lift or sink us.
                let cp = t.closest_point(center);
                let dist = center.distance(cp);
                if dist < radius {
                    let flat = Vec3::new(center.x - cp.x, 0.0, center.z - cp.z);
                    let dir = if flat.length() > 1e-6 {
                        flat.normalize()
                    } else {
                        // Exactly on the wall: use its own normal.
                        Vec3::new(t.n.x, 0.0, t.n.z).normalize_or_zero()
                    };
                    let overlap = radius - dist + 1e-4;
                    // Push far enough horizontally to clear the overlap in 3D.
                    let horizontal_share = (flat.length() / dist.max(1e-6)).max(0.2);
                    center += dir * (overlap / horizontal_share).min(radius);
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        center
    }

    /// Distance to the first triangle hit going from `from` to `to`, if any.
    pub fn ray(&self, from: Vec3, to: Vec3) -> Option<f32> {
        self.ray_hit(from, to).map(|(t, _)| t)
    }

    pub fn ray_hit(&self, from: Vec3, to: Vec3) -> Option<(f32, Tri)> {
        self.ray_hit_where(from, to, |_| true)
    }

    /// Like [`Self::ray_hit`], but only triangles `keep` accepts can stop the ray.
    pub fn ray_hit_where(
        &self,
        from: Vec3,
        to: Vec3,
        keep: impl Fn(&Tri) -> bool,
    ) -> Option<(f32, Tri)> {
        let delta = to - from;
        let len = delta.length();
        if len < 1e-6 {
            return None;
        }
        let dir = delta / len;
        let (lo, hi) = (from.min(to), from.max(to));
        self.near(Vec2::new(lo.x, lo.z), Vec2::new(hi.x, hi.z))
            .into_iter()
            .filter_map(|i| {
                let tri = self.tris[i as usize];
                if !keep(&tri) {
                    return None;
                }
                tri.ray(from, dir, len).map(|t| (t, tri))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn damage_beams_are_solid_only_on_a_switchable_layer() {
        let beam = |slot| CollisionObject {
            slot,
            flags: 0,
            bbox_min: [0.0; 3],
            bbox_max: [0.0; 3],
            sphere: [0.0; 4],
            unknown_34: 0,
            triangles: vec![mtr_formats::collision::Triangle {
                tag: u32::from(SURF_DAMAGE1) << 16,
                normal: [1.0, 0.0, 0.0],
                vertices: [[0.0, 0.0, -1.0], [0.0, 2.0, 0.0], [0.0, 0.0, 1.0]],
                unknown_34: 0,
            }],
        };
        let (from, to) = (Vec3::new(-1.0, 1.0, 0.0), Vec3::new(1.0, 1.0, 0.0));
        assert!(CollisionWorld::new(&[beam(0)]).ray(from, to).is_none());
        assert!(CollisionWorld::new(&[beam(17)]).ray(from, to).is_some());
    }

    #[test]
    fn a_moving_object_carries_only_what_stands_on_it() {
        let top = [[[-1.0, 1.0, -1.0], [1.0, 1.0, -1.0], [0.0, 1.0, 1.0]]];
        let moved = ([0.0; 3], [10.0, 0.0, 0.0], [0.0; 3]);
        assert!(stands_on(&top, &moved, Vec3::new(10.0, 1.1, 0.0)));
        assert!(!stands_on(&top, &moved, Vec3::new(12.0, 1.1, 0.0)));
        assert!(!stands_on(&top, &moved, Vec3::new(10.0, 0.0, 0.0)));
        assert!(!stands_on(&top, &moved, Vec3::new(0.0, 1.1, 0.0)));
    }

    /// A 20 m floor at y = 0 split in two triangles, normal up.
    pub fn floor(y: f32) -> Vec<Tri> {
        let (a, b, c, d) = (
            Vec3::new(-10.0, y, -10.0),
            Vec3::new(10.0, y, -10.0),
            Vec3::new(10.0, y, 10.0),
            Vec3::new(-10.0, y, 10.0),
        );
        vec![
            Tri {
                a,
                b: d,
                c: b,
                n: Vec3::Y,
                surface_type: 0,
            },
            Tri {
                a: b,
                b: d,
                c,
                n: Vec3::Y,
                surface_type: 0,
            },
        ]
    }

    /// A wall in the plane x = `x`, facing -X, 3 m tall.
    pub fn wall(x: f32) -> Vec<Tri> {
        let (a, b, c, d) = (
            Vec3::new(x, 0.0, -10.0),
            Vec3::new(x, 0.0, 10.0),
            Vec3::new(x, 3.0, 10.0),
            Vec3::new(x, 3.0, -10.0),
        );
        vec![
            Tri {
                a,
                b,
                c,
                n: Vec3::NEG_X,
                surface_type: 0,
            },
            Tri {
                a,
                b: c,
                c: d,
                n: Vec3::NEG_X,
                surface_type: 0,
            },
        ]
    }

    #[test]
    fn floor_query_finds_the_highest_walkable_surface_in_range() {
        let mut tris = floor(0.0);
        tris.extend(floor(2.0));
        let w = CollisionWorld::from_tris(tris);
        let (y, n) = w.floor(Vec3::new(1.0, 0.3, 1.0), 0.5, 1.0).unwrap();
        assert_eq!((y, n), (0.0, Vec3::Y), "the upper floor is out of reach");
        assert_eq!(w.floor(Vec3::new(1.0, 2.2, 1.0), 0.5, 3.0).unwrap().0, 2.0);
        assert!(
            w.floor(Vec3::new(50.0, 0.0, 0.0), 1.0, 1.0).is_none(),
            "off the map"
        );
    }

    #[test]
    fn walls_push_spheres_out_but_floors_do_not() {
        let mut tris = floor(0.0);
        tris.extend(wall(2.0));
        let w = CollisionWorld::from_tris(tris);
        let p = w.push_out(Vec3::new(1.9, 0.5, 0.0), 0.3);
        assert!(
            (p.x - 1.7).abs() < 1e-3,
            "pushed back to radius distance: {p}"
        );
        let free = Vec3::new(0.0, 0.5, 0.0);
        assert_eq!(w.push_out(free, 0.3), free, "the floor alone never pushes");
    }

    #[test]
    fn rays_hit_the_nearest_triangle() {
        let mut tris = wall(2.0);
        tris.extend(wall(5.0));
        let w = CollisionWorld::from_tris(tris);
        let t = w
            .ray(Vec3::new(0.0, 1.0, 0.0), Vec3::new(10.0, 1.0, 0.0))
            .unwrap();
        assert!((t - 2.0).abs() < 1e-4);
        assert!(w
            .ray(Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 1.0, 0.0))
            .is_none());
    }

    #[test]
    fn closest_point_on_triangle_regions() {
        let t = Tri {
            a: Vec3::ZERO,
            b: Vec3::X,
            c: Vec3::Z,
            n: Vec3::Y,
            surface_type: 0,
        };
        assert!(t
            .closest_point(Vec3::new(0.2, 1.0, 0.2))
            .abs_diff_eq(Vec3::new(0.2, 0.0, 0.2), 1e-6));
        assert_eq!(t.closest_point(Vec3::new(-1.0, 0.0, -1.0)), Vec3::ZERO);
        assert_eq!(t.closest_point(Vec3::new(2.0, 0.0, -1.0)), Vec3::X);
    }

    #[test]
    fn node_props_respect_hidden_and_moved_transforms() {
        let node_props = vec![(
            0usize,
            vec![[[0.0, 1.0, 0.0], [2.0, 1.0, 0.0], [0.0, 1.0, 2.0]]],
        )];
        let hidden = vec![false];
        let w = CollisionWorld::with_node_props(&[], &node_props, &hidden, &[]);
        assert!(w.floor(Vec3::new(0.5, 2.0, 0.5), 2.0, 1.0).is_some());

        let hidden_yes = vec![true];
        let w_hidden = CollisionWorld::with_node_props(&[], &node_props, &hidden_yes, &[]);
        assert!(w_hidden.floor(Vec3::new(0.5, 2.0, 0.5), 2.0, 1.0).is_none());

        let moved = vec![(0usize, ([0.0, 1.0, 0.0], [10.0, 1.0, 0.0], [0.0; 3]))];
        let w_moved = CollisionWorld::with_node_props(&[], &node_props, &hidden, &moved);
        assert!(w_moved.floor(Vec3::new(0.5, 2.0, 0.5), 2.0, 1.0).is_none());
        assert!(w_moved.floor(Vec3::new(10.5, 2.0, 0.5), 2.0, 1.0).is_some());
    }
}
