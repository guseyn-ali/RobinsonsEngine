//! Plays a level's driven-key animation (`.dbl` `0x98`/`0x99`/`0x9A`, see
//! `mtr_formats::driven`): `animatedinstancecontrol.sx` calls `TriggerAnimatedInstance`, a
//! driver runs from its start to its end value over some seconds, and every node with a
//! channel on that driver follows its curves (the `a1_egypt` pillars, floors and statues).
//!
//! Scene geometry is baked in level space at each node's rest pose, so a node is drawn moved by
//! `rest_world⁻¹ · world(t)`. Using the record's own rest pose (rather than the scene node's
//! matrix) keeps a node still until its driver moves, even for the few records whose rest pose
//! doesn't match the scene (`mtr driven scan`).

use std::collections::HashMap;

use mtr_formats::driven::{mat_mul, DrivenAnim};

/// A driver moving between two values.
#[derive(Debug, Clone, Copy)]
struct Run {
    from: f32,
    to: f32,
    duration: f32,
    elapsed: f32,
    looped: bool,
}

/// One animated node's current placement, in the form `Renderer::set_node_transform` takes:
/// `p' = base + R(rot) · (p - base) + (cur - base)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodePose {
    pub node: usize,
    pub base: [f32; 3],
    pub cur: [f32; 3],
    pub rot: [f32; 3],
    pub visible: bool,
}

pub struct DrivenPlayer {
    anim: DrivenAnim,
    /// `0x60` node matrices (level space).
    scene: Vec<[[f32; 4]; 4]>,
    values: Vec<f32>,
    runs: Vec<Option<Run>>,
    /// Record index animating each scene node (first record wins).
    record_of_node: HashMap<u32, usize>,
    /// Each record's level-space matrix at rest.
    rest_world: Vec<[[f32; 4]; 4]>,
    /// Records whose drivers changed since the last [`DrivenPlayer::take_poses`].
    dirty: bool,
}

impl DrivenPlayer {
    /// Reads the level's chunks; `None` when it has no driven animation.
    pub fn load(dbl: &mtr_formats::dbl::Dbl) -> Option<Self> {
        use mtr_formats::driven::{CHUNK_CURVES, CHUNK_DRIVERS, CHUNK_NODES};
        let find = |k: u16| dbl.chunks.iter().find(|c| c.kind == k).map(|c| c.data);
        let anim = DrivenAnim::parse(
            Some(find(CHUNK_NODES)?),
            find(CHUNK_CURVES),
            find(CHUNK_DRIVERS),
        )
        .ok()?;
        let scene: Vec<[[f32; 4]; 4]> = mtr_formats::node::parse_nodes(find(0x60)?)
            .ok()?
            .iter()
            .map(|n| n.transform)
            .collect();
        let mut record_of_node = HashMap::new();
        for (i, n) in anim.nodes.iter().enumerate() {
            record_of_node.entry(n.node).or_insert(i);
        }
        let mut p = DrivenPlayer {
            values: vec![0.0; anim.drivers.len()],
            runs: vec![None; anim.drivers.len()],
            anim,
            scene,
            record_of_node,
            rest_world: Vec::new(),
            dirty: false,
        };
        p.rest_world = (0..p.anim.nodes.len())
            .map(|i| p.world(i, true, 0))
            .collect();
        Some(p)
    }

    /// Scene nodes this level animates.
    pub fn animated_nodes(&self) -> impl Iterator<Item = usize> + '_ {
        self.record_of_node.keys().map(|&n| n as usize)
    }

    pub fn driver_count(&self) -> usize {
        self.anim.drivers.len()
    }

    /// Level-space matrix of record `i`, at rest or with the current driver values.
    fn world(&self, i: usize, rest: bool, depth: usize) -> [[f32; 4]; 4] {
        let n = &self.anim.nodes[i];
        let local = if rest {
            n.rest().matrix()
        } else {
            self.anim.local(n, &self.values).matrix()
        };
        let parent = match self.record_of_node.get(&n.parent) {
            Some(&pi) if pi != i && depth < 16 => self.world(pi, rest, depth + 1),
            _ => self
                .scene
                .get(n.parent as usize)
                .copied()
                .unwrap_or(IDENTITY),
        };
        mat_mul(&local, &parent)
    }

    /// Starts (or resets) a driver as `TriggerAnimatedInstance` asks; `instance_node` is the
    /// `ai/instanceName` scene node. `range` is `ai/driver_start_value`/`end_value`; `None`
    /// (`ai/driver_start_end_times=False`) plays each driver over its curves' key range. With
    /// no `driver` name every driver under the instance runs. Returns a log line.
    #[allow(clippy::too_many_arguments)]
    pub fn trigger(
        &mut self,
        instance: &str,
        instance_node: Option<u32>,
        driver: &str,
        duration: f32,
        range: Option<(f32, f32)>,
        kind: &str,
        action: &str,
        reset: bool,
        immediate: bool,
    ) -> String {
        let back = reset || action.eq_ignore_ascii_case("return_to_zero");
        let drivers = match self.anim.driver_by_name(driver) {
            Some(d) => vec![d],
            None if driver.is_empty() || back => instance_node
                .map(|n| self.drivers_under(n))
                .unwrap_or_default(),
            None => return format!("{instance}: no driver named {driver:?}"),
        };
        if back {
            // Back to rest at once (guessed: `ai/driver_return_to_zero_type` is `immediate`
            // in every controller that sets it).
            self.reset_drivers(&drivers);
            return format!("{instance}: reset {} drivers", drivers.len());
        }
        let mut parts = Vec::new();
        for &d in &drivers {
            let (start, end) = range.or_else(|| self.key_range(d)).unwrap_or((0.0, 0.0));
            if immediate || duration <= 1e-4 {
                self.values[d] = end;
                self.runs[d] = None;
            } else {
                self.values[d] = start;
                self.runs[d] = Some(Run {
                    from: start,
                    to: end,
                    duration,
                    elapsed: 0.0,
                    looped: kind.eq_ignore_ascii_case("loop"),
                });
            }
            parts.push(format!(
                "{} {start}->{end}",
                self.anim.drivers[d].attribute()
            ));
        }
        self.dirty = true;
        if parts.is_empty() {
            return format!("{instance}: no drivers to run");
        }
        format!(
            "{instance}: driver {} over {duration}s{}",
            parts.join(", "),
            if immediate { " (immediate)" } else { "" }
        )
    }

    /// Lowest and highest key time over every curve driver `d` feeds.
    fn key_range(&self, d: usize) -> Option<(f32, f32)> {
        let (lo, hi) = self
            .anim
            .nodes
            .iter()
            .flat_map(|n| n.channels.iter().filter(|c| c.driver as usize == d))
            .filter_map(|c| self.anim.curves.get(c.curve as usize))
            .flat_map(|c| c.keys.iter().map(|k| k.time))
            .fold((f32::MAX, f32::MIN), |(lo, hi), t| (lo.min(t), hi.max(t)));
        (lo <= hi).then_some((lo, hi))
    }

    /// Every driver that animates `node` or anything below it.
    pub fn drivers_under(&self, node: u32) -> Vec<usize> {
        let mut out = Vec::new();
        for (i, n) in self.anim.nodes.iter().enumerate() {
            let mut cur = Some(i);
            let mut depth = 0;
            let mut under = false;
            while let Some(c) = cur {
                let r = &self.anim.nodes[c];
                if r.node == node || r.parent == node {
                    under = true;
                    break;
                }
                cur = self
                    .record_of_node
                    .get(&r.parent)
                    .copied()
                    .filter(|&p| p != c);
                depth += 1;
                if depth > 16 {
                    break;
                }
            }
            if under {
                for ch in &n.channels {
                    if !out.contains(&(ch.driver as usize)) {
                        out.push(ch.driver as usize);
                    }
                }
            }
        }
        out
    }

    /// Resets these drivers to their rest value.
    pub fn reset_drivers(&mut self, drivers: &[usize]) {
        for &d in drivers {
            if let Some(v) = self.values.get_mut(d) {
                *v = 0.0;
                self.runs[d] = None;
            }
        }
        self.dirty = true;
    }

    /// Advances running drivers.
    pub fn step(&mut self, dt: f32) {
        for (d, run) in self.runs.iter_mut().enumerate() {
            let Some(r) = run else { continue };
            r.elapsed += dt;
            let mut s = r.elapsed / r.duration;
            if s >= 1.0 {
                if r.looped {
                    r.elapsed %= r.duration;
                    s = r.elapsed / r.duration;
                } else {
                    s = 1.0;
                }
            }
            self.values[d] = r.from + (r.to - r.from) * s;
            if s >= 1.0 && !r.looped {
                *run = None;
            }
            self.dirty = true;
        }
    }

    /// Poses of every node whose drivers aren't at rest, once per change (empty otherwise).
    /// Nodes back at rest are included so they can be put back.
    pub fn take_poses(&mut self) -> Vec<NodePose> {
        if !self.dirty {
            return Vec::new();
        }
        self.dirty = false;
        let mut out = Vec::new();
        for (i, n) in self.anim.nodes.iter().enumerate() {
            if self.record_of_node.get(&n.node) != Some(&i) {
                continue;
            }
            if !self.moves(i, 0) {
                continue;
            }
            let rest = self.rest_world[i];
            let now = self.world(i, false, 0);
            let visible = self.anim.local(n, &self.values).visible;
            out.push(pose(n.node as usize, &rest, &now, visible));
        }
        out
    }

    /// Whether record `i` or one of its driven ancestors has a channel on a driver that has
    /// left 0 (or is running).
    fn moves(&self, i: usize, depth: usize) -> bool {
        let n = &self.anim.nodes[i];
        let own = n.channels.iter().any(|c| {
            let d = c.driver as usize;
            self.values.get(d).is_some_and(|v| *v != 0.0)
                || self.runs.get(d).is_some_and(Option::is_some)
        });
        own || match self.record_of_node.get(&n.parent) {
            Some(&p) if p != i && depth < 16 => self.moves(p, depth + 1),
            _ => false,
        }
    }
}

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Turns "drawn at `rest`, now at `now`" (row-vector matrices) into the renderer's
/// base/cur/rot form. With `D = rest⁻¹ · now`, a vertex goes `v → v · D`.
fn pose(node: usize, rest: &[[f32; 4]; 4], now: &[[f32; 4]; 4], visible: bool) -> NodePose {
    // glam is column-vector, so the row-vector matrix M acts as Mᵀ: reading M's rows as
    // columns gives exactly that.
    let to_glam = |m: &[[f32; 4]; 4]| glam::Mat4::from_cols_array_2d(m);
    let d = to_glam(now) * to_glam(rest).inverse();
    let base = glam::Vec3::new(rest[3][0], rest[3][1], rest[3][2]);
    let cur = d.transform_point3(base);
    let m3 = glam::Mat3::from_mat4(d);
    let ortho = glam::Mat3::from_cols(
        m3.x_axis.normalize_or_zero(),
        m3.y_axis.normalize_or_zero(),
        m3.z_axis.normalize_or_zero(),
    );
    let (y, x, z) = glam::Quat::from_mat3(&ortho)
        .normalize()
        .to_euler(glam::EulerRot::YXZ);
    NodePose {
        node,
        base: base.to_array(),
        cur: cur.to_array(),
        rot: [x, y, z],
        visible,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pose_reproduces_a_turn_and_a_move() {
        let rest = IDENTITY;
        let mut now = mtr_formats::driven::Trs {
            translate: [1.0, 2.0, 3.0],
            rotate: [0.3, -0.7, 1.1],
            scale: [1.0; 3],
            visible: true,
        }
        .matrix();
        now[3] = [1.0, 2.0, 3.0, 1.0];
        let p = pose(0, &rest, &now, true);
        // The renderer's mapping must send any point where `v · now` sends it.
        let r = glam::Mat3::from_euler(glam::EulerRot::YXZ, p.rot[1], p.rot[0], p.rot[2]);
        for v in [[0.5f32, -1.0, 2.0], [3.0, 0.0, -4.0]] {
            let base = glam::Vec3::from(p.base);
            let got = base + r * (glam::Vec3::from(v) - base) + (glam::Vec3::from(p.cur) - base);
            let want: Vec<f32> = (0..3)
                .map(|j| v[0] * now[0][j] + v[1] * now[1][j] + v[2] * now[2][j] + now[3][j])
                .collect();
            for k in 0..3 {
                assert!((got[k] - want[k]).abs() < 1e-4, "{got:?} vs {want:?}");
            }
        }
    }
}
