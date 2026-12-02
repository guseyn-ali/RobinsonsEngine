//! The player: a simple character controller (walk/run, steps, gravity, jump) against
//! the level's collision, plus which animation to show.

use glam::Vec3;

use crate::collide::CollisionWorld;

/// Body radius for wall collision, in metres.
pub const RADIUS: f32 = 0.3;
/// Heights that count as a step rather than a wall: walked up or down without falling.
pub const STEP: f32 = 0.45;
/// Walk and run speeds (m/s): the `MotionRate` of Wilbur's walk and run animations, so
/// his feet match the ground.
pub const WALK_SPEED: f32 = 2.5;
pub const RUN_SPEED: f32 = 5.0;
const GRAVITY: f32 = -20.0;
const JUMP_SPEED: f32 = 6.5;
/// How fast he turns to face where he walks (radians per second).
const TURN_RATE: f32 = 12.0;
/// Heights above the feet of the two wall-collision spheres (body and chest).
const BODY_HEIGHTS: [f32; 2] = [STEP + RADIUS, 1.0];
/// Longest horizontal move per sub-step, so fast movement can't tunnel through walls.
const MAX_STEP_MOVE: f32 = RADIUS * 0.5;

/// Height band for obstacle vault/clamber (`ClimbLow`, `ClimbMedium`, `ClimbHigh` in `wilbur.sx`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClimbBand {
    Low,
    Medium,
    High,
}

/// High-level traversal state machine, mirroring `wilbur.sx` states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerState {
    /// `Idle`, `SimpleGround_WalkLoop`, `StartWalk`, `StartRun`.
    Ground,
    /// `JumpSmall`, `JumpBig`, `SimpleGround_FallingLoop`, `StartFallMotion`.
    Air,
    /// `StartLedgeHang`, `LedgeLoop`, `LedgeGrab`, `FallGrabEdge`.
    LedgeHang,
    /// `StartLedgeLeft`, `StartLedgeRight`, `CheckLedgeTransition`.
    LedgeShimmy,
    /// `LedgePullup`.
    LedgePullup,
    /// `ClimbLow`, `ClimbMedium`, `ClimbHigh`.
    Climb(ClimbBand),
    /// `LadderOnBottom`, `LadderOnTop`, `LadderLoop`, `StartLadderUp/Down/Stop`, `LadderOff*`, `LadderForceExit`.
    Ladder,
    /// `SidleBeginLeft/Right`, `SidleLoop`, `StartSidleLeft/Right/Stop`.
    Sidle,
    /// `PushPullStart`, `PushPullLoop`, `PushPullStance`, `PushPullEnd`.
    PushPull,
    /// `Land`, `LandRun`, `FallRecover`, `CheckForDeathOnLand`.
    Landing,
}

impl PlayerState {
    pub fn name(self) -> &'static str {
        match self {
            PlayerState::Ground => "Ground",
            PlayerState::Air => "Air",
            PlayerState::LedgeHang => "LedgeHang",
            PlayerState::LedgeShimmy => "LedgeShimmy",
            PlayerState::LedgePullup => "LedgePullup",
            PlayerState::Climb(ClimbBand::Low) => "ClimbLow",
            PlayerState::Climb(ClimbBand::Medium) => "ClimbMedium",
            PlayerState::Climb(ClimbBand::High) => "ClimbHigh",
            PlayerState::Ladder => "Ladder",
            PlayerState::Sidle => "Sidle",
            PlayerState::PushPull => "PushPull",
            PlayerState::Landing => "Landing",
        }
    }
}

/// Animation request emitted by [`Player`] to [`crate::play::Play`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Idle,
    Walk,
    Run,
    Air,
    Land,
    LandRun,
    FallRecover,
    LedgeGrab,
    LedgeHang,
    LedgeLeft,
    LedgeRight,
    LedgePullup,
    ClimbLow,
    ClimbMedium,
    ClimbHigh,
    LadderGrab,
    LadderUpLeft,
    LadderUpRight,
    LadderDownLeft,
    LadderDownRight,
    LadderStop,
    LadderOffTop,
    LadderOffBottom,
    SidleLeft,
    SidleRight,
    SidleStop,
    PushPullStance,
    PushPullPush,
    PushPullPull,
}

impl Motion {
    pub const ALL: [Motion; 29] = [
        Motion::Idle,
        Motion::Walk,
        Motion::Run,
        Motion::Air,
        Motion::Land,
        Motion::LandRun,
        Motion::FallRecover,
        Motion::LedgeGrab,
        Motion::LedgeHang,
        Motion::LedgeLeft,
        Motion::LedgeRight,
        Motion::LedgePullup,
        Motion::ClimbLow,
        Motion::ClimbMedium,
        Motion::ClimbHigh,
        Motion::LadderGrab,
        Motion::LadderUpLeft,
        Motion::LadderUpRight,
        Motion::LadderDownLeft,
        Motion::LadderDownRight,
        Motion::LadderStop,
        Motion::LadderOffTop,
        Motion::LadderOffBottom,
        Motion::SidleLeft,
        Motion::SidleRight,
        Motion::SidleStop,
        Motion::PushPullStance,
        Motion::PushPullPush,
        Motion::PushPullPull,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn action_name(self) -> &'static str {
        match self {
            Motion::Idle => "STANCE",
            Motion::Walk => "WALK",
            Motion::Run => "RUN",
            Motion::Air => "JUMPSMALL",
            Motion::Land => "LANDSMALL",
            Motion::LandRun => "LANDRUN",
            Motion::FallRecover => "FALLRECOVER",
            Motion::LedgeGrab => "LEDGEGRAB",
            Motion::LedgeHang => "LEDGEHANG",
            Motion::LedgeLeft => "CLIMBLEFT",
            Motion::LedgeRight => "CLIMBRIGHT",
            Motion::LedgePullup => "LEDGEPULLUP",
            Motion::ClimbLow => "CLIMB_LOW",
            Motion::ClimbMedium => "CLIMB_MEDIUM",
            Motion::ClimbHigh => "CLIMB_HIGH",
            Motion::LadderGrab => "LADDERGRAB",
            Motion::LadderUpLeft => "LADDERUPLEFT",
            Motion::LadderUpRight => "LADDERUPRIGHT",
            Motion::LadderDownLeft => "LADDERDOWNLEFT",
            Motion::LadderDownRight => "LADDERDOWNRIGHT",
            Motion::LadderStop => "LADDERSTOPLEFT",
            Motion::LadderOffTop => "LADDEROFFTOPRIGHT",
            Motion::LadderOffBottom => "LADDEROFFBOTTOMRIGHT",
            Motion::SidleLeft => "SIDLELEFT",
            Motion::SidleRight => "SIDLERIGHT",
            Motion::SidleStop => "SIDLELEFTSTOP",
            Motion::PushPullStance => "PUSHPULL_STANCE",
            Motion::PushPullPush => "PUSHPULL_PUSH",
            Motion::PushPullPull => "PUSHPULL_PULL",
        }
    }

    pub fn loops(self) -> bool {
        matches!(
            self,
            Motion::Idle
                | Motion::Walk
                | Motion::Run
                | Motion::LedgeHang
                | Motion::LedgeLeft
                | Motion::LedgeRight
                | Motion::LadderUpLeft
                | Motion::LadderUpRight
                | Motion::LadderDownLeft
                | Motion::LadderDownRight
                | Motion::SidleLeft
                | Motion::SidleRight
                | Motion::PushPullStance
                | Motion::PushPullPush
                | Motion::PushPullPull
        )
    }
}

/// What the player wants to do this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Intent {
    /// Desired direction on the ground plane, length 0–1.
    pub direction: Vec3,
    pub run: bool,
    pub jump: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Player {
    /// Feet position, level space.
    pub pos: Vec3,
    pub vel_y: f32,
    /// Facing angle around Y: 0 faces +Z (the model's forward).
    pub facing: f32,
    pub on_ground: bool,
    /// Current horizontal speed (m/s), for choosing walk vs run.
    pub speed: f32,
    pub state: PlayerState,
    spawn: Vec3,
}

impl Player {
    pub fn new(spawn: Vec3, facing: f32) -> Self {
        Player {
            pos: spawn,
            vel_y: 0.0,
            facing,
            on_ground: false,
            speed: 0.0,
            state: PlayerState::Air,
            spawn,
        }
    }

    pub fn state_name(&self) -> &'static str {
        self.state.name()
    }

    pub fn motion(&self) -> Motion {
        match self.state {
            PlayerState::Ground => {
                if self.speed < 0.1 {
                    Motion::Idle
                } else if self.speed < (WALK_SPEED + RUN_SPEED) * 0.5 {
                    Motion::Walk
                } else {
                    Motion::Run
                }
            }
            PlayerState::Air => Motion::Air,
            PlayerState::LedgeHang => Motion::LedgeHang,
            PlayerState::LedgeShimmy => Motion::LedgeLeft,
            PlayerState::LedgePullup => Motion::LedgePullup,
            PlayerState::Climb(ClimbBand::Low) => Motion::ClimbLow,
            PlayerState::Climb(ClimbBand::Medium) => Motion::ClimbMedium,
            PlayerState::Climb(ClimbBand::High) => Motion::ClimbHigh,
            PlayerState::Ladder => Motion::LadderGrab,
            PlayerState::Sidle => Motion::SidleStop,
            PlayerState::PushPull => Motion::PushPullStance,
            PlayerState::Landing => Motion::Land,
        }
    }

    /// Advances `dt` seconds.
    pub fn update(&mut self, dt: f32, intent: Intent, world: &CollisionWorld) {
        // Horizontal movement, in sub-steps, each pushed out of walls.
        let mut dir = Vec3::new(intent.direction.x, 0.0, intent.direction.z);
        if dir.length() > 1.0 {
            dir = dir.normalize();
        }
        let speed = if intent.run { RUN_SPEED } else { WALK_SPEED } * dir.length();
        let before = self.pos;
        let total = dir.normalize_or_zero() * speed * dt;
        let steps = (total.length() / MAX_STEP_MOVE).ceil().max(1.0) as usize;
        for _ in 0..steps {
            self.pos += total / steps as f32;
            self.resolve_walls(world);
            if self.on_ground {
                self.follow_ground(world);
            }
        }
        let moved = self.pos - before;
        self.speed = Vec3::new(moved.x, 0.0, moved.z).length() / dt.max(1e-6);

        // Face the direction of travel.
        if dir.length() > 0.1 {
            let target = dir.x.atan2(dir.z);
            let mut diff = target - self.facing;
            diff = (diff + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            self.facing += diff.clamp(-TURN_RATE * dt, TURN_RATE * dt);
        }

        // Vertical: jump, fall, land.
        if self.on_ground && intent.jump {
            self.vel_y = JUMP_SPEED;
            self.on_ground = false;
        }
        if !self.on_ground {
            let old_y = self.pos.y;
            self.vel_y += GRAVITY * dt;
            self.pos.y += self.vel_y * dt;
            if self.vel_y <= 0.0 {
                // Land on the highest floor between where we were and where we are now.
                let probe = Vec3::new(self.pos.x, old_y, self.pos.z);
                if let Some((y, _)) = world.floor(probe, 0.05, old_y - self.pos.y + 0.05) {
                    self.pos.y = y;
                    self.vel_y = 0.0;
                    self.on_ground = true;
                }
            }
            // Fell out of the level: start again at the spawn point.
            if self.pos.y < world.min.y - 20.0 {
                *self = Player::new(self.spawn, self.facing);
            }
        }
        self.state = if self.on_ground {
            PlayerState::Ground
        } else {
            PlayerState::Air
        };
    }

    /// Keeps the feet on the floor when walking (stairs, ramps, small drops); starts a
    /// fall when the floor drops away by more than a step.
    fn follow_ground(&mut self, world: &CollisionWorld) {
        match world.floor(self.pos, STEP, STEP) {
            Some((y, _)) => {
                self.pos.y = y;
                self.vel_y = 0.0;
            }
            None => self.on_ground = false,
        }
    }

    fn resolve_walls(&mut self, world: &CollisionWorld) {
        for h in BODY_HEIGHTS {
            let c = self.pos + Vec3::Y * h;
            let fixed = world.push_out(c, RADIUS);
            self.pos.x += fixed.x - c.x;
            self.pos.z += fixed.z - c.z;
        }
    }

    /// Back to the spawn point, standing still.
    pub fn respawn(&mut self) {
        *self = Player::new(self.spawn, self.facing);
        self.vel_y = 0.0;
    }

    /// Drops onto the floor below the spawn point (spawn markers sit a little above it).
    pub fn settle(&mut self, world: &CollisionWorld) {
        if let Some((y, _)) = world.floor(self.pos, 0.5, 5.0) {
            self.pos.y = y;
            self.on_ground = true;
            self.state = PlayerState::Ground;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collide::tests::{floor, wall};
    use crate::collide::{CollisionWorld, Tri};

    const DT: f32 = 1.0 / 60.0;

    fn run_for(p: &mut Player, w: &CollisionWorld, seconds: f32, intent: Intent) {
        for _ in 0..(seconds / DT).round() as usize {
            p.update(DT, intent, w);
        }
    }

    fn walk(dir: Vec3) -> Intent {
        Intent {
            direction: dir,
            run: false,
            jump: false,
        }
    }

    #[test]
    fn walks_at_walk_speed_and_runs_at_run_speed() {
        let w = CollisionWorld::from_tris(floor(0.0));
        let mut p = Player::new(Vec3::ZERO, 0.0);
        p.settle(&w);
        run_for(&mut p, &w, 1.0, walk(Vec3::Z));
        assert!((p.pos.z - WALK_SPEED).abs() < 0.05, "walked {}", p.pos.z);
        assert_eq!(p.motion(), Motion::Walk);
        let mut p = Player::new(Vec3::ZERO, 0.0);
        p.settle(&w);
        run_for(
            &mut p,
            &w,
            1.0,
            Intent {
                direction: Vec3::Z,
                run: true,
                jump: false,
            },
        );
        assert!((p.pos.z - RUN_SPEED).abs() < 0.05, "ran {}", p.pos.z);
        assert_eq!(p.motion(), Motion::Run);
        assert_eq!(p.pos.y, 0.0, "stayed on the floor");
    }

    #[test]
    fn walls_stop_him() {
        let mut tris = floor(0.0);
        tris.extend(wall(3.0));
        let w = CollisionWorld::from_tris(tris);
        let mut p = Player::new(Vec3::ZERO, 0.0);
        p.settle(&w);
        run_for(&mut p, &w, 3.0, walk(Vec3::X));
        assert!(
            (p.pos.x - (3.0 - RADIUS)).abs() < 0.01,
            "stopped at the wall: {}",
            p.pos.x
        );
    }

    #[test]
    fn climbs_small_steps_but_not_tall_ledges() {
        // A floor at 0 for z < 2, a raised floor beyond, joined by a vertical face.
        let riser = |h: f32| {
            let mut t = floor(0.0);
            let (a, b, c, d) = (
                Vec3::new(-10.0, h, 2.0),
                Vec3::new(10.0, h, 2.0),
                Vec3::new(10.0, h, 12.0),
                Vec3::new(-10.0, h, 12.0),
            );
            t.push(Tri {
                a,
                b: d,
                c: b,
                n: Vec3::Y,
            });
            t.push(Tri {
                a: b,
                b: d,
                c,
                n: Vec3::Y,
            });
            let (e, f) = (Vec3::new(-10.0, 0.0, 2.0), Vec3::new(10.0, 0.0, 2.0));
            t.push(Tri {
                a: e,
                b: a,
                c: f,
                n: Vec3::NEG_Z,
            });
            t.push(Tri {
                a: f,
                b: a,
                c: b,
                n: Vec3::NEG_Z,
            });
            CollisionWorld::from_tris(t)
        };
        let w = riser(0.3);
        let mut p = Player::new(Vec3::ZERO, 0.0);
        p.settle(&w);
        run_for(&mut p, &w, 2.0, walk(Vec3::Z));
        assert!(
            p.pos.z > 2.5 && (p.pos.y - 0.3).abs() < 1e-4,
            "stepped up: {}",
            p.pos
        );

        let w = riser(1.2);
        let mut p = Player::new(Vec3::ZERO, 0.0);
        p.settle(&w);
        run_for(&mut p, &w, 2.0, walk(Vec3::Z));
        assert!(
            p.pos.z < 2.0 && p.pos.y == 0.0,
            "blocked by the ledge: {}",
            p.pos
        );
    }

    #[test]
    fn falls_off_edges_and_lands() {
        let mut tris = floor(-3.0);
        // A small platform at y = 0 around the origin.
        let (a, b, c, d) = (
            Vec3::new(-1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(-1.0, 0.0, 1.0),
        );
        tris.push(Tri {
            a,
            b: d,
            c: b,
            n: Vec3::Y,
        });
        tris.push(Tri {
            a: b,
            b: d,
            c,
            n: Vec3::Y,
        });
        let w = CollisionWorld::from_tris(tris);
        let mut p = Player::new(Vec3::ZERO, 0.0);
        p.settle(&w);
        run_for(&mut p, &w, 1.0, walk(Vec3::X));
        run_for(&mut p, &w, 1.0, Intent::default());
        assert!(
            p.on_ground && (p.pos.y + 3.0).abs() < 1e-4,
            "landed below: {}",
            p.pos
        );
    }

    #[test]
    fn jumps_and_comes_back_down() {
        let w = CollisionWorld::from_tris(floor(0.0));
        let mut p = Player::new(Vec3::ZERO, 0.0);
        p.settle(&w);
        p.update(
            DT,
            Intent {
                jump: true,
                ..Default::default()
            },
            &w,
        );
        assert_eq!(p.motion(), Motion::Air);
        let mut peak = 0.0f32;
        for _ in 0..120 {
            p.update(DT, Intent::default(), &w);
            peak = peak.max(p.pos.y);
        }
        assert!(peak > 0.9 && peak < 1.2, "jump height {peak}");
        assert!(p.on_ground && p.pos.y == 0.0);
    }

    #[test]
    fn turns_to_face_the_direction_of_travel() {
        let w = CollisionWorld::from_tris(floor(0.0));
        let mut p = Player::new(Vec3::ZERO, 0.0);
        p.settle(&w);
        run_for(&mut p, &w, 1.0, walk(Vec3::X));
        assert!(
            (p.facing - std::f32::consts::FRAC_PI_2).abs() < 1e-3,
            "facing {}",
            p.facing
        );
    }
}
