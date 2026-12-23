//! Combat, projectiles, and gadget impact detection (K4, K6).

use glam::Vec3;

use crate::collide::CollisionWorld;
use crate::player::{GadgetFire, GadgetKind};

// --- Weapon tuning from weapons.lib (see `mtr varlib weapons`) + guessed hitboxes ---
const CB1_SPEED: f32 = 25.0; // data: weapons.lib proj56.var launchSpeed=25
const CB1_FUSE: f32 = 0.30; // data: weapons.lib proj56.var fuse=0.3
const CB1_DAMAGE: f32 = 25.0; // data: weapons.lib proj56.var damage=25
const CB1_BOUNCES: i32 = 0; // data: weapons.lib proj56.var maxBounces=0

const CB2_SPEED: f32 = 30.0; // data: weapons.lib proj58.var launchSpeed=30
const CB2_FUSE: f32 = 1.00; // data: weapons.lib proj58.var fuse=1
const CB2_DAMAGE: f32 = 50.0; // data: weapons.lib proj58.var damage=50
const CB2_BOUNCES: i32 = 4; // data: weapons.lib proj58.var maxBounces=4

// The clap is weapon7 `havoc1` -> projectile proj6 `havoc1` (areaofeffect). It barely hurts;
// its job is the knock-back (hitReaction). weapon8 `havoc2` fires proj74, a separate slow shot
// (launchSpeed 2.5, fuse 4, damage 1000) that is not modelled here.
const HAVOC_RADIUS: f32 = 1.6; // data: weapons.lib proj6.var damageRadius=1.6
const HAVOC_DAMAGE: f32 = 0.01; // data: weapons.lib proj6.var damage=0.01
const HAVOC_HIT_REACTION: i32 = 1000; // data: weapons.lib proj6.var hitReaction=1000

// weapon2 `disassembler1` fires proj42 `disbeam1`, which flies this fast for this long (9 m) and
// spawns proj76 (msgprobe, message=Disassemble, maxRange 2) where it ends; the storage room's
// `Mechanism` is meant to be hit from 6.4 m. 🔍 The probe is taken to go on
// 2 m along the beam: the storage room's `DisChest2` hangs about 11 m from the crates it can be
// shot from.
const DISA_SPEED: f32 = 15.0; // data: weapons.lib proj42.var speed=15
const DISA_FUSE: f32 = 0.6; // data: weapons.lib proj42.var fuse=0.6
const DISA_PROBE: f32 = 2.0; // data: weapons.lib proj76.var maxRange=2
const SCAN_RANGE: f32 = 40.0; // data: weapons.lib proj80.var range=40
const DEFAULT_ACTOR_RADIUS: f32 = 0.75; // guessed fallback when node_bounds is absent

#[derive(Clone, Debug)]
pub struct HitTarget {
    pub handle: u32,
    pub pos: Vec3,
    pub radius: f32,
    pub bounds: Option<(Vec3, Vec3)>,
    pub priority: i32,
}

#[derive(Clone, Debug)]
pub struct Projectile {
    pub pos: Vec3,
    pub vel: Vec3,
    pub fuse: f32,
    pub bounces_left: i32,
    pub damage: f32,
    pub four_cc: &'static str,
    pub hit_reaction: i32,
    pub impact_particle: String,
    pub impact_sound: String,
    pub owner: u32,
    pub aoe_radius: f32,
    pub target_filter: Option<u32>,
    /// The model it flies as (enemy shots only), or empty.
    pub model: String,
}

#[derive(Clone, Debug)]
pub enum CombatHit {
    Actor {
        target: u32,
        four_cc: &'static str,
        point: Vec3,
        from_dir: Vec3,
        damage: f32,
        hit_reaction: i32,
        particle: String,
        sound: String,
    },
    Timeout {
        point: Vec3,
        particle: String,
        sound: String,
    },
    Message {
        target: u32,
        msg: &'static str,
        point: Vec3,
        particle: String,
        sound: String,
    },
}

#[derive(Default)]
pub struct CombatSystem {
    pub projectiles: Vec<Projectile>,
    pending_hits: Vec<CombatHit>,
}

impl CombatSystem {
    /// Fires a gadget with forward-cone (or target-locked) vertical/horizontal aim assist
    /// toward unoccluded hit targets.
    pub fn fire_aimed(
        &mut self,
        mut fire: GadgetFire,
        owner: u32,
        upgraded: bool,
        targets: &[HitTarget],
        world: &CollisionWorld,
        target_locked: bool,
    ) {
        let mut scan_lock = None;
        if fire.kind != GadgetKind::HavocGlove {
            let fwd_xz = Vec3::new(fire.dir.x, 0.0, fire.dir.z).normalize_or_zero();
            let min_dot = if target_locked { 0.5 } else { 0.85 };
            let mut best_prio = i32::MIN;
            let mut best_score = 0.0f32;
            let mut best_center = None;
            let mut best_handle = None;
            for tgt in targets {
                if tgt.handle == owner {
                    continue;
                }
                let center = tgt
                    .bounds
                    .map(|(lo, hi)| (lo + hi) * 0.5)
                    .unwrap_or(tgt.pos + Vec3::Y * 0.7);
                let delta = center - fire.origin;
                let dist = delta.length();
                if dist < 0.05 || dist > 25.0 {
                    continue;
                }
                let to_xz = Vec3::new(delta.x, 0.0, delta.z).normalize_or_zero();
                let dot = to_xz.dot(fwd_xz);
                if dot < min_dot {
                    continue;
                }
                if let Some((wt, _)) = world.ray_hit(fire.origin, center) {
                    let front_t = ray_hits_target(fire.origin, center, tgt).unwrap_or(dist);
                    if wt + 0.05 < front_t {
                        continue;
                    }
                }
                let score = dot / (1.0 + 0.1 * dist);
                if tgt.priority > best_prio || (tgt.priority == best_prio && score > best_score) {
                    best_prio = tgt.priority;
                    best_score = score;
                    best_center = Some(center);
                    best_handle = Some(tgt.handle);
                }
            }
            if let Some(center) = best_center {
                fire.dir = (center - fire.origin).normalize_or_zero();
                if fire.kind == GadgetKind::Scanner {
                    scan_lock = best_handle;
                }
            }
        }
        self.fire(fire, owner, upgraded);
        if let Some(h) = scan_lock {
            if let Some(p) = self.projectiles.last_mut() {
                p.target_filter = Some(h);
            }
        }
    }

    pub fn fire(&mut self, fire: GadgetFire, owner: u32, upgraded: bool) {
        let dir = fire.dir.normalize_or_zero();
        match fire.kind {
            GadgetKind::ChargeGlove => {
                let (speed, fuse, damage, bounces) = if fire.charged || upgraded {
                    (CB2_SPEED, CB2_FUSE, CB2_DAMAGE, CB2_BOUNCES)
                } else {
                    (CB1_SPEED, CB1_FUSE, CB1_DAMAGE, CB1_BOUNCES)
                };
                self.projectiles.push(Projectile {
                    pos: fire.origin,
                    vel: dir * speed,
                    fuse,
                    bounces_left: bounces,
                    damage,
                    four_cc: "cg",
                    hit_reaction: 0,
                    impact_particle: "CBallImpact".into(),
                    impact_sound: "cg_hit".into(),
                    owner,
                    aoe_radius: 0.0,
                    target_filter: None,
                    model: String::new(),
                });
            }
            GadgetKind::HavocGlove => {
                self.pending_hits.push(CombatHit::Timeout {
                    point: fire.origin + dir * 0.5,
                    particle: "HGloveUppercut".into(),
                    sound: "havochit".into(),
                });
                // Emit a short-lived melee/AoE probe represented as a pending area check
                // (vel only carries the direction; the probe resolves on the next step).
                self.projectiles.push(Projectile {
                    pos: fire.origin,
                    vel: dir,
                    fuse: 0.05,
                    bounces_left: 0,
                    damage: HAVOC_DAMAGE,
                    four_cc: "hg",
                    hit_reaction: HAVOC_HIT_REACTION,
                    impact_particle: "HGloveUppercut".into(),
                    impact_sound: "havochit".into(),
                    owner,
                    aoe_radius: HAVOC_RADIUS,
                    target_filter: None,
                    model: String::new(),
                });
            }
            GadgetKind::Disassembler => {
                self.projectiles.push(Projectile {
                    pos: fire.origin,
                    vel: dir * DISA_SPEED,
                    fuse: DISA_FUSE + DISA_PROBE / DISA_SPEED,
                    bounces_left: 0,
                    damage: 0.0,
                    four_cc: "disa",
                    hit_reaction: 0,
                    impact_particle: "Disa1Shot".into(),
                    impact_sound: "dafire".into(),
                    owner,
                    aoe_radius: 0.0,
                    target_filter: None,
                    model: String::new(),
                });
            }
            GadgetKind::Scanner => {
                self.projectiles.push(Projectile {
                    pos: fire.origin,
                    vel: dir * (SCAN_RANGE / 0.05),
                    fuse: 0.05,
                    bounces_left: 0,
                    damage: 0.0,
                    four_cc: "scan",
                    hit_reaction: 0,
                    impact_particle: String::new(),
                    impact_sound: "target_scan_loop".into(),
                    owner,
                    aoe_radius: 0.0,
                    target_filter: None,
                    model: String::new(),
                });
            }
        }
    }

    /// Fires an enemy projectile using `weapons.lib` tuning (`speed`, `fuse`, `damage`).
    #[allow(clippy::too_many_arguments)]
    pub fn fire_enemy_projectile(
        &mut self,
        owner: u32,
        target_filter: Option<u32>,
        origin: Vec3,
        dir: Vec3,
        speed: f32,
        fuse: f32,
        damage: f32,
        hit_reaction: i32,
        particle: String,
        sound: String,
        model: String,
    ) {
        self.projectiles.push(Projectile {
            pos: origin,
            vel: dir.normalize_or_zero() * speed.max(1.0),
            fuse: fuse.max(0.1),
            bounces_left: 0,
            damage,
            four_cc: "ai",
            hit_reaction,
            impact_particle: particle,
            impact_sound: sound,
            owner,
            aoe_radius: 0.0,
            target_filter,
            model,
        });
    }

    /// Fires an enemy area-of-effect attack (`AiwCreateAoe`).
    #[allow(clippy::too_many_arguments)]
    pub fn fire_enemy_aoe(
        &mut self,
        owner: u32,
        target_filter: Option<u32>,
        pos: Vec3,
        radius: f32,
        damage: f32,
        hit_reaction: i32,
        particle: String,
        sound: String,
    ) {
        self.projectiles.push(Projectile {
            pos,
            vel: Vec3::ZERO,
            fuse: 0.05,
            bounces_left: 0,
            damage,
            four_cc: "ai",
            hit_reaction,
            impact_particle: particle,
            impact_sound: sound,
            owner,
            aoe_radius: radius.max(0.5),
            target_filter,
            model: String::new(),
        });
    }

    /// Every shot in flight: its model's name (or empty) and where it is.
    pub fn shots(&self) -> impl Iterator<Item = (&str, Vec3)> {
        self.projectiles.iter().map(|p| (p.model.as_str(), p.pos))
    }

    pub fn step(
        &mut self,
        dt: f32,
        world: &CollisionWorld,
        targets: &[HitTarget],
    ) -> Vec<CombatHit> {
        let mut hits = std::mem::take(&mut self.pending_hits);
        let mut alive = Vec::with_capacity(self.projectiles.len());

        for mut p in self.projectiles.drain(..) {
            if p.aoe_radius > 0.0 {
                let center = if p.four_cc == "hg" {
                    p.pos + p.vel.normalize_or_zero() * 0.6
                } else {
                    p.pos
                };
                for tgt in targets {
                    if tgt.handle == p.owner || p.target_filter.is_some_and(|f| f != tgt.handle) {
                        continue;
                    }
                    let dist = target_distance(center, tgt);
                    if dist <= p.aoe_radius
                        && world.ray(p.pos, tgt.pos + Vec3::Y * 0.5).is_none()
                    {
                        hits.push(CombatHit::Actor {
                            target: tgt.handle,
                            four_cc: p.four_cc,
                            point: tgt.pos + Vec3::Y * 0.5,
                            from_dir: p.vel.normalize_or_zero(),
                            damage: p.damage,
                            hit_reaction: p.hit_reaction,
                            particle: p.impact_particle.clone(),
                            sound: p.impact_sound.clone(),
                        });
                    }
                }
                continue;
            }

            let step_dt = dt.min(p.fuse.max(0.0));
            let next = p.pos + p.vel * step_dt;
            // Guess: AI shots leave through the back of a collision wall. Gaston's cannons in
            // a1_robinson stand 1.5 m behind one that faces the course.
            let wall_hit = if p.four_cc == "ai" {
                world.ray_hit_where(p.pos, next, |tri| tri.n.dot(p.vel) < 0.0)
            } else {
                world.ray_hit(p.pos, next)
            };
            let wall_t = wall_hit.map(|(t, _)| t);

            let mut best_actor: Option<(f32, &HitTarget)> = None;
            for tgt in targets {
                if tgt.handle == p.owner || p.target_filter.is_some_and(|f| f != tgt.handle) {
                    continue;
                }
                if let Some(t) = ray_hits_target(p.pos, next, tgt) {
                    if wall_t.is_none_or(|wt| t < wt) && best_actor.as_ref().is_none_or(|b| t < b.0)
                    {
                        best_actor = Some((t, tgt));
                    }
                }
            }

            if let Some((t, tgt)) = best_actor {
                let dir = p.vel.normalize_or_zero();
                let pt = p.pos + dir * t;
                if p.four_cc == "disa" {
                    hits.push(CombatHit::Message {
                        target: tgt.handle,
                        msg: "Disassemble",
                        point: pt,
                        particle: p.impact_particle,
                        sound: p.impact_sound,
                    });
                } else {
                    hits.push(CombatHit::Actor {
                        target: tgt.handle,
                        four_cc: p.four_cc,
                        point: pt,
                        from_dir: dir,
                        damage: p.damage,
                        hit_reaction: p.hit_reaction,
                        particle: p.impact_particle,
                        sound: p.impact_sound,
                    });
                }
                continue;
            }

            if let Some((wt, tri)) = wall_hit {
                let dir = p.vel.normalize_or_zero();
                let pt = p.pos + dir * wt;
                if p.bounces_left > 0 {
                    p.bounces_left -= 1;
                    p.pos = pt + tri.n * 0.05;
                    p.vel -= 2.0 * p.vel.dot(tri.n) * tri.n;
                    p.fuse -= step_dt;
                    if p.fuse > 0.0 {
                        alive.push(p);
                    }
                } else {
                    hits.push(CombatHit::Timeout {
                        point: pt,
                        particle: p.impact_particle,
                        sound: p.impact_sound,
                    });
                }
                continue;
            }

            p.pos = next;
            p.fuse -= step_dt;
            if p.fuse > 0.0 {
                alive.push(p);
            } else {
                hits.push(CombatHit::Timeout {
                    point: p.pos,
                    particle: "CBallFizzle".into(),
                    sound: "cg_miss".into(),
                });
            }
        }
        self.projectiles = alive;
        hits
    }
}

fn target_distance(p: Vec3, tgt: &HitTarget) -> f32 {
    if let Some((bmin, bmax)) = tgt.bounds {
        let clamped = p.clamp(bmin, bmax);
        p.distance(clamped)
    } else {
        p.distance(tgt.pos + Vec3::Y * 0.7) - tgt.radius.max(DEFAULT_ACTOR_RADIUS)
    }
}

fn ray_hits_target(from: Vec3, to: Vec3, tgt: &HitTarget) -> Option<f32> {
    let delta = to - from;
    let len = delta.length();
    if len < 1e-6 {
        return None;
    }
    let dir = delta / len;
    if let Some((bmin, bmax)) = tgt.bounds {
        let pad = Vec3::splat(0.2);
        return ray_aabb(from, dir, len, bmin - pad, bmax + pad);
    }
    let center = tgt.pos + Vec3::Y * 0.7;
    let r = tgt.radius.max(DEFAULT_ACTOR_RADIUS);
    let m = from - center;
    let b = m.dot(dir);
    let c = m.dot(m) - r * r;
    if c > 0.0 && b > 0.0 {
        return None;
    }
    let discr = b * b - c;
    if discr < 0.0 {
        return None;
    }
    let t = (-b - discr.sqrt()).max(0.0);
    (t <= len).then_some(t)
}

fn ray_aabb(origin: Vec3, dir: Vec3, max_t: f32, min: Vec3, max: Vec3) -> Option<f32> {
    let mut tmin = 0.0f32;
    let mut tmax = max_t;
    for i in 0..3 {
        if dir[i].abs() < 1e-6 {
            if origin[i] < min[i] || origin[i] > max[i] {
                return None;
            }
        } else {
            let inv = 1.0 / dir[i];
            let mut t1 = (min[i] - origin[i]) * inv;
            let mut t2 = (max[i] - origin[i]) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmin > tmax {
                return None;
            }
        }
    }
    Some(tmin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collide::tests::{floor, wall};

    #[test]
    fn chargeball_hits_actor_and_is_blocked_by_walls() {
        let mut tris = floor(0.0);
        tris.extend(wall(3.0));
        let world = CollisionWorld::from_tris(tris);

        // Target in front of wall at x = 2.0 -> hits!
        let mut sys = CombatSystem::default();
        sys.fire(
            GadgetFire {
                kind: GadgetKind::ChargeGlove,
                origin: Vec3::new(0.0, 1.0, 0.0),
                dir: Vec3::X,
                charged: false,
            },
            1,
            false,
        );
        let targets = vec![HitTarget {
            handle: 42,
            pos: Vec3::new(2.0, 0.3, 0.0),
            radius: 0.75,
            bounds: None,
            priority: 0,
        }];
        let hits = sys.step(0.15, &world, &targets);
        assert!(matches!(
            hits.as_slice(),
            [CombatHit::Actor {
                target: 42,
                four_cc: "cg",
                ..
            }]
        ));

        // Target behind wall at x = 4.0 -> blocked by wall at x = 3.0!
        let mut sys2 = CombatSystem::default();
        sys2.fire(
            GadgetFire {
                kind: GadgetKind::ChargeGlove,
                origin: Vec3::new(0.0, 1.0, 0.0),
                dir: Vec3::X,
                charged: false,
            },
            1,
            false,
        );
        let behind = vec![HitTarget {
            handle: 43,
            pos: Vec3::new(4.0, 0.3, 0.0),
            radius: 0.75,
            bounds: None,
            priority: 0,
        }];
        let hits2 = sys2.step(0.25, &world, &behind);
        assert!(matches!(hits2.as_slice(), [CombatHit::Timeout { .. }]));
    }

    #[test]
    fn charged_shot_bounces_off_wall() {
        let mut tris = floor(0.0);
        tris.extend(wall(2.0));
        let world = CollisionWorld::from_tris(tris);
        let mut sys = CombatSystem::default();
        sys.fire(
            GadgetFire {
                kind: GadgetKind::ChargeGlove,
                origin: Vec3::new(0.0, 1.0, 0.0),
                dir: Vec3::X,
                charged: true,
            },
            1,
            false,
        );
        let hits = sys.step(0.1, &world, &[]);
        assert!(hits.is_empty(), "should bounce, not despawn");
        assert_eq!(sys.projectiles.len(), 1);
        assert!(sys.projectiles[0].vel.x < 0.0, "reflected velocity");
        assert_eq!(sys.projectiles[0].bounces_left, 3);
    }

    #[test]
    fn havoc_glove_aoe_hits_nearby_actors_and_ignores_occluded() {
        let mut tris = floor(0.0);
        tris.extend(wall(2.0));
        let world = CollisionWorld::from_tris(tris);
        let mut sys = CombatSystem::default();
        sys.fire(
            GadgetFire {
                kind: GadgetKind::HavocGlove,
                origin: Vec3::new(0.5, 1.0, 0.0),
                dir: Vec3::X,
                charged: false,
            },
            1,
            false,
        );
        let targets = vec![
            HitTarget {
                handle: 10,
                pos: Vec3::new(1.4, 0.0, 0.0),
                radius: 0.75,
                bounds: None,
                priority: 0,
            },
            HitTarget {
                handle: 11,
                pos: Vec3::new(2.5, 0.0, 0.0), // behind wall at x = 2.0
                radius: 0.75,
                bounds: None,
                priority: 0,
            },
        ];
        let hits = sys.step(0.016, &world, &targets);
        assert!(hits.iter().any(|h| matches!(
            h,
            CombatHit::Actor {
                target: 10,
                four_cc: "hg",
                damage,
                hit_reaction: 1000,
                ..
            } if *damage < 0.1
        )));
        assert!(!hits
            .iter()
            .any(|h| matches!(h, CombatHit::Actor { target: 11, .. })));
    }

    #[test]
    fn enemy_shots_pass_walls_from_behind_only() {
        let wall = |n: Vec3| {
            let (a, b, c) = (
                Vec3::new(-5.0, -5.0, 2.0),
                Vec3::new(5.0, -5.0, 2.0),
                Vec3::new(0.0, 8.0, 2.0),
            );
            crate::collide::CollisionWorld::from_tris(vec![crate::collide::Tri {
                a,
                b,
                c,
                n,
                surface_type: 0,
            }])
        };
        let target = HitTarget {
            handle: 2,
            pos: Vec3::new(0.0, -0.7, 5.0),
            radius: 0.75,
            bounds: None,
            priority: 0,
        };
        let hits_target = |world: &CollisionWorld| {
            let mut sys = CombatSystem::default();
            sys.fire_enemy_projectile(
                1,
                Some(2),
                Vec3::ZERO,
                Vec3::Z,
                10.0,
                30.0,
                100.0,
                0,
                String::new(),
                String::new(),
                "meatball".into(),
            );
            assert_eq!(sys.shots().next(), Some(("meatball", Vec3::ZERO)));
            (0..60)
                .flat_map(|_| sys.step(1.0 / 60.0, world, std::slice::from_ref(&target)))
                .any(|h| matches!(h, CombatHit::Actor { target: 2, .. }))
        };
        assert!(hits_target(&wall(Vec3::Z)));
        assert!(!hits_target(&wall(-Vec3::Z)));
    }

    #[test]
    fn disassembler_reaches_eleven_metres() {
        let world = CollisionWorld::from_tris(floor(0.0));
        for (x, reached) in [(6.4, true), (11.0, true), (13.0, false)] {
            let mut sys = CombatSystem::default();
            sys.fire(
                GadgetFire {
                    kind: GadgetKind::Disassembler,
                    origin: Vec3::new(0.0, 1.0, 0.0),
                    dir: Vec3::X,
                    charged: false,
                },
                1,
                false,
            );
            let targets = vec![HitTarget {
                handle: 77,
                pos: Vec3::new(x, 0.3, 0.0),
                radius: 0.75,
                bounds: None,
                priority: 0,
            }];
            let hits: Vec<_> = (0..20)
                .flat_map(|_| sys.step(0.05, &world, &targets))
                .filter(|h| {
                    matches!(
                        h,
                        CombatHit::Message {
                            target: 77,
                            msg: "Disassemble",
                            ..
                        }
                    )
                })
                .collect();
            assert_eq!(hits.len(), usize::from(reached), "target at {x} m");
        }
    }

    #[test]
    fn aim_assist_prefers_higher_priority_target() {
        let world = CollisionWorld::from_tris(floor(0.0));
        let mut sys = CombatSystem::default();
        let targets = vec![
            HitTarget {
                handle: 1,
                pos: Vec3::new(2.0, 0.0, 0.3),
                radius: 0.75,
                bounds: None,
                priority: 0,
            },
            HitTarget {
                handle: 2,
                pos: Vec3::new(5.0, 2.5, -0.3),
                radius: 0.75,
                bounds: None,
                priority: 1,
            },
        ];
        sys.fire_aimed(
            GadgetFire {
                kind: GadgetKind::ChargeGlove,
                origin: Vec3::new(0.0, 1.0, 0.0),
                dir: Vec3::X,
                charged: false,
            },
            99,
            false,
            &targets,
            &world,
            false,
        );
        assert!(sys.projectiles[0].vel.y > 0.5, "should pitch up toward priority=1 target");
    }

    #[test]
    fn enemy_projectile_and_aoe_hit_wilbur() {
        let world = CollisionWorld::from_tris(floor(0.0));
        let mut sys = CombatSystem::default();
        let wilbur = HitTarget {
            handle: 1,
            pos: Vec3::new(3.0, 0.0, 0.0),
            radius: 0.55,
            bounds: None,
            priority: 0,
        };
        let other_enemy = HitTarget {
            handle: 2,
            pos: Vec3::new(1.5, 0.0, 0.0),
            radius: 0.55,
            bounds: None,
            priority: 0,
        };
        let targets = vec![wilbur, other_enemy];

        // Enemy projectile with target_filter=Some(1) skips other_enemy (#2) and hits Wilbur (#1).
        sys.fire_enemy_projectile(
            99,
            Some(1),
            Vec3::new(0.0, 0.6, 0.0),
            Vec3::X,
            20.0,
            2.0,
            25.0,
            0,
            String::new(),
            String::new(),
            String::new(),
        );
        let hits = sys.step(0.2, &world, &targets);
        assert!(matches!(
            hits.as_slice(),
            [CombatHit::Actor {
                target: 1,
                four_cc: "ai",
                damage,
                ..
            }] if (*damage - 25.0).abs() < 1e-3
        ));

        // Enemy AoE hits Wilbur within radius.
        sys.fire_enemy_aoe(
            99,
            Some(1),
            Vec3::new(2.5, 0.5, 0.0),
            2.0,
            20.0,
            0,
            String::new(),
            String::new(),
        );
        let hits2 = sys.step(0.05, &world, &targets);
        assert!(matches!(
            hits2.as_slice(),
            [CombatHit::Actor {
                target: 1,
                four_cc: "ai",
                damage,
                ..
            }] if (*damage - 20.0).abs() < 1e-3
        ));
    }
}
