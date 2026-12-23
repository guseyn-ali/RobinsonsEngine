//! Walking routes for headless tests (`--goto "@node"`): a breadth-first search over a grid of
//! standing spots in the collision world. A test aid, not part of the game.

use std::collections::{HashMap, VecDeque};

use glam::Vec3;

use crate::collide::CollisionWorld;
use crate::player::{RADIUS, STEP};

const CELL: f32 = 0.3;
/// Tallest drop a route may take.
const DROP: f32 = 1.2;
/// Stop once this close (horizontally) to the target.
const NEAR: f32 = 1.5;
const MAX_SPOTS: usize = 400_000;

/// Grid cell plus a coarse height, so floors above one another stay apart.
type Key = (i32, i32, i32);

fn key(p: Vec3) -> Key {
    (
        (p.x / CELL).round() as i32,
        (p.y / 1.5).round() as i32,
        (p.z / CELL).round() as i32,
    )
}

fn step_to(world: &CollisionWorld, from: Vec3, dx: f32, dz: f32, radius: f32) -> Option<Vec3> {
    let mut to = from + Vec3::new(dx, 0.0, dz);
    to.y = world.floor(to, STEP, DROP)?.0;
    for h in [0.6, 1.2] {
        let c = to + Vec3::Y * h;
        if world.push_out(c, radius).distance_squared(c) > 1e-4
            || world.ray(from + Vec3::Y * h, c).is_some()
        {
            return None;
        }
    }
    Some(to)
}

fn search(world: &CollisionWorld, from: Vec3, to: Vec3, radius: f32) -> (Vec<Vec3>, bool) {
    let mut seen: HashMap<Key, (Vec3, Option<Key>)> = HashMap::from([(key(from), (from, None))]);
    let mut queue = VecDeque::from([key(from)]);
    let mut best = (f32::MAX, key(from));
    let mut found = false;
    while let Some(k) = queue.pop_front() {
        let p = seen[&k].0;
        let flat = Vec3::new(p.x - to.x, 0.0, p.z - to.z).length();
        let d = flat + (p.y - to.y).abs();
        if d < best.0 {
            best = (d, k);
        }
        if flat < NEAR && (p.y - to.y).abs() < 2.5 {
            best.1 = k;
            found = true;
            break;
        }
        if seen.len() > MAX_SPOTS {
            break;
        }
        for (dx, dz) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ] {
            let Some(n) = step_to(world, p, dx as f32 * CELL, dz as f32 * CELL, radius) else {
                continue;
            };
            seen.entry(key(n)).or_insert_with(|| {
                queue.push_back(key(n));
                (n, Some(k))
            });
        }
    }
    let mut path = Vec::new();
    let mut at = Some(best.1);
    while let Some(k) = at {
        let (p, prev) = seen[&k];
        path.push(p);
        at = prev;
    }
    path.reverse();
    (path, found)
}

/// Waypoints (x, z) from `from` to within [`NEAR`] of `to`, and whether it got there. When it
/// can't, the route ends at the reachable spot closest to `to`.
pub fn find(world: &CollisionWorld, from: Vec3, to: Vec3) -> (Vec<[f32; 2]>, bool) {
    let mut result = (Vec::new(), false);
    // Keep clear of walls where there is room.
    for radius in [RADIUS + 0.15, RADIUS + 0.03] {
        result = search(world, from, to, radius);
        if result.1 {
            break;
        }
    }
    let (path, found) = result;
    let mut out = Vec::new();
    for (i, p) in path.iter().enumerate() {
        let straight = i > 0
            && path
                .get(i + 1)
                .is_some_and(|n| ((*n - *p) - (*p - path[i - 1])).with_y(0.0).length() < 0.05);
        if !straight || i % 5 == 0 {
            out.push([p.x, p.z]);
        }
    }
    (out, found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collide::tests::{floor, wall};

    #[test]
    fn walks_across_open_floor_but_not_through_a_wall() {
        let open = CollisionWorld::from_tris(floor(0.0));
        let (from, to) = (Vec3::new(-4.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 0.0));
        let (path, ok) = find(&open, from, to);
        assert!(ok);
        assert!((path.last().unwrap()[0] - 4.0).abs() < NEAR);

        let mut tris = floor(0.0);
        tris.extend(wall(0.0));
        let (path, ok) = find(&CollisionWorld::from_tris(tris), from, to);
        assert!(!ok);
        assert!(path.iter().all(|p| p[0] < 0.0));
    }
}
