//! The player: a simple character controller (walk/run, steps, gravity, jump) against
//! the level's collision, plus which animation to show.

use glam::Vec3;

use crate::collide::CollisionWorld;

/// Body radius for wall collision, in metres.
pub const RADIUS: f32 = 0.3;
/// Heights that count as a step rather than a wall: walked up or down without falling.
pub const STEP: f32 = 0.45;
/// Walk and run speeds (m/s): the `MotionRate` of Wilbur's walk and run animations, so
/// his feet match the ground. The run speed is also Wilbur.exe's `maxControllerSpeed`
/// (`0x5452c0`, `controller.var`: 5.0).
pub const WALK_SPEED: f32 = 2.5;
pub const RUN_SPEED: f32 = 5.0;
/// Wilbur.exe `SimpleGroundController`: gravity -22 m/s² (`0x5d0e82`) and the fastest fall
/// -20 m/s (`0x5d0f47`).
const GRAVITY: f32 = -22.0;
const MAX_FALL_SPEED: f32 = -20.0;
/// Guessed: the game's jump speed comes from Wilbur's jump clips.
const JUMP_SPEED: f32 = 6.5;
/// `JumpTo` in `wilbur.sx`: forward speed 5 m/s, times 0.7 for jumps under 1.75 m.
const JUMP_TO_SPEED: f32 = 5.0;
const JUMP_TO_SHORT: f32 = 1.75;
/// The jump scanner (in the packed exe) is guessed: it looks this far ahead for a landing
/// spot past a gap, or a raised floor up to `JUMP_UP_MAX` above the feet.
const JUMP_SCAN_MAX: f32 = 7.0; // guessed: the sand-room bridge gap (`bigjump` hint) is 6 m
const JUMP_GAP_START_MAX: f32 = 1.5; // guessed: how near the edge he must be
const JUMP_UP_MAX: f32 = 1.0; // guessed
const JUMP_DROP_MAX: f32 = 1.0; // guessed: a drop deeper than this is a gap
/// A jump press is remembered this long, so pressing a little before the edge still jumps
/// (guessed; without it the owner had a 0.3 s window at a1_egypt Room 3's second gap).
const JUMP_BUFFER: f32 = 0.5;
/// A jump still counts this long after the floor is gone (guessed). a1_egypt's sand-room planks
/// drop 0.35 s after he steps on them, often before he has got near enough to the end to jump.
const LATE_JUMP: f32 = 0.25;
/// How fast he turns to face where he walks (radians per second).
const TURN_RATE: f32 = 12.0;
/// Heights above the feet of the two wall-collision spheres (body and chest).
const BODY_HEIGHTS: [f32; 2] = [STEP + RADIUS, 1.0];
/// Longest horizontal move per sub-step, so fast movement can't tunnel through walls.
const MAX_STEP_MOVE: f32 = RADIUS * 0.5;

// --- Ledge constants ---
const LEDGE_REACH_FWD: f32 = RADIUS + 0.55; // guessed
const LEDGE_MIN_GRAB_HEIGHT: f32 = 0.9; // guessed
const LEDGE_MAX_GRAB_HEIGHT: f32 = 2.2; // guessed
const LEDGE_HANG_DROP: f32 = 1.45; // guessed
const LEDGE_TOP_CLEAR: f32 = 1.3; // guessed
const LEDGE_SHIMMY_SPEED: f32 = 1.2; // guessed
const LEDGE_DROP_COOLDOWN: f32 = 0.35; // guessed
const LEDGE_GRAB_SETTLE: f32 = 0.15; // guessed
const LEDGE_PULLUP_TIME: f32 = 170.0 / 300.0; // data: wilbur.mdb clip 30 edge_hangpullup end=170 @ 300 ticks/s

// --- Climb constants ---
const CLIMB_LOW_MAX_H: f32 = 1.60; // data: wilbur.mdb clip 115 1-60mLedgeclimb
const CLIMB_MED_MAX_H: f32 = 2.00; // data: wilbur.mdb clip 116 _2-0mLedgeclimb
const CLIMB_HIGH_MAX_H: f32 = 2.50; // data: wilbur.mdb clip 117 _2-5mLedgeclimb
const CLIMB_LOW_TIME: f32 = 210.0 / 300.0; // data: wilbur.mdb clip 115 end=210 @ 300 ticks/s
const CLIMB_MED_TIME: f32 = 280.0 / 300.0; // data: wilbur.mdb clip 116 end=280 @ 300 ticks/s
const CLIMB_HIGH_TIME: f32 = 290.0 / 300.0; // data: wilbur.mdb clip 117 end=290 @ 300 ticks/s

// --- Ladder constants ---
const SURF_LADDER: u8 = 4; // data: SurfType.tbl line index 4 (ladder:static)
/// `climbable:static` (SurfType.tbl index 7). Ledge grabs and climbs only start on walls with
/// this tag. **Hypothesis**: the tag sits on ~19k triangles in 15 levels, but nothing in the
/// scripts names it; `Player::grab_any` (`--grab-anywhere`) switches the check off.
const SURF_CLIMBABLE: u8 = 7;
/// `nojump:dynamic`. The game's jump scanner skips these and, unlike a walk-in climb, asks
/// for no `climbable` tag (Wilbur.exe `0x443e82`, `0x44458d`).
const SURF_NOJUMP: u8 = 59; // data: SurfType.tbl line index
const LADDER_REACH: f32 = RADIUS + 0.45; // guessed
const LADDER_SPEED: f32 = 2.0; // data: wilbur.mdb clips 41-44 MotionRate=2.0
const LADDER_STEP_TIME: f32 = 90.0 / 300.0; // data: wilbur.mdb clip 41 end=90 @ 300 ticks/s

// --- Sidle & PushPull constants ---
const SIDLE_SPEED: f32 = 1.75; // data: wilbur.mdb clip 34 sidle_leftcycle MotionRate=1.75
const SIDLE_WALL_REACH: f32 = RADIUS + 0.45; // guessed
const PUSHPULL_SPEED: f32 = 0.8; // data: wilbur.mdb clips 77-78 MotionRate=0.8
const PUSHPULL_REACH: f32 = RADIUS + 0.55; // guessed

// --- Landing & fall damage constants ---
const FALL_LAND_MIN: f32 = 1.2; // guessed
const FALL_RECOVER_DISTANCE: f32 = 4.5; // guessed
/// Default for `Player::fall_death`: each level's `scene.var` sets `fallToDeathDistance`
/// (8 in most; read by the native `GetFallToDeathDistance`).
const FALL_DEATH_DISTANCE: f32 = 8.0;
const LAND_SMALL_TIME: f32 = 160.0 / 300.0; // data: wilbur.mdb clip 18 otion_landsmall end=160 @ 300 ticks/s
const LAND_RUN_TIME: f32 = 130.0 / 300.0; // data: wilbur.mdb clip 19 _motion_landrun end=130 @ 300 ticks/s
const LAND_RECOVER_TIME: f32 = 250.0 / 300.0; // data: wilbur.mdb clip 17 _motion_landbig end=250 @ 300 ticks/s

// --- Gadget & combat constants ---
const CHARGE_HOLD_THRESHOLD: f32 = 0.45; // guessed: hold fire >= 0.45s for charged shot
const FIRE_ANIM_TIME: f32 = 0.35; // guessed: duration of throw/clap/fire pose
const DEFAULT_MAX_HEALTH: f32 = 100.0; // data: WorldHost ActorState default max_health = 100.0

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GadgetKind {
    ChargeGlove,
    HavocGlove,
    Disassembler,
    Scanner,
}

impl GadgetKind {
    pub fn type_cc(self) -> &'static str {
        match self {
            GadgetKind::ChargeGlove => "cg",
            GadgetKind::HavocGlove => "hg",
            GadgetKind::Disassembler => "disa",
            GadgetKind::Scanner => "scan",
        }
    }

    /// Seconds between shots. Reading `rateOfFire` as a cooldown in seconds is a guess.
    pub fn rate_of_fire(self) -> f32 {
        match self {
            GadgetKind::ChargeGlove => 0.2, // data: weapons.lib weapon0.var rateOfFire=0.2
            GadgetKind::HavocGlove => 1.0,  // data: weapons.lib weapon8.var rateOfFire=1.0
            GadgetKind::Disassembler => 1.0, // data: weapons.lib weapon2.var rateOfFire=1.0
            GadgetKind::Scanner => 0.85,    // data: weapons.lib weapon10.var rateOfFire=0.85
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GadgetFire {
    pub kind: GadgetKind,
    pub origin: Vec3,
    pub dir: Vec3,
    pub charged: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LandingKind {
    Small,
    Run,
    Recover,
}

/// Height band for obstacle vault/clamber (`ClimbLow`, `ClimbMedium`, `ClimbHigh` in `wilbur.sx`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClimbBand {
    Low,
    Medium,
    High,
}

impl ClimbBand {
    pub fn from_height(dy: f32) -> Option<Self> {
        if dy <= STEP + 0.05 || dy > CLIMB_HIGH_MAX_H {
            None
        } else if dy <= CLIMB_LOW_MAX_H {
            Some(ClimbBand::Low)
        } else if dy <= CLIMB_MED_MAX_H {
            Some(ClimbBand::Medium)
        } else {
            Some(ClimbBand::High)
        }
    }

    pub fn duration(self) -> f32 {
        match self {
            ClimbBand::Low => CLIMB_LOW_TIME,
            ClimbBand::Medium => CLIMB_MED_TIME,
            ClimbBand::High => CLIMB_HIGH_TIME,
        }
    }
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
    ChargeBallPowerup,
    ChargeBallStance,
    ChargeBallThrow,
    HavocStance,
    HavocClap,
    DisassemblerStance,
    DisassemblerFire,
    ScannerStart,
    ReactHit,
    ReactHitBack,
    ReactShock,
    ReactDie,
}

impl Motion {
    pub const ALL: [Motion; 41] = [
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
        Motion::ChargeBallPowerup,
        Motion::ChargeBallStance,
        Motion::ChargeBallThrow,
        Motion::HavocStance,
        Motion::HavocClap,
        Motion::DisassemblerStance,
        Motion::DisassemblerFire,
        Motion::ScannerStart,
        Motion::ReactHit,
        Motion::ReactHitBack,
        Motion::ReactShock,
        Motion::ReactDie,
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
            // wilbur.mdb has no hand-over-hand shimmy action, so hold the hang pose while
            // moving along the edge (`CLIMBLEFT`/`CLIMBRIGHT` do not exist; E9 review).
            Motion::LedgeLeft => "LEDGEHANG",
            Motion::LedgeRight => "LEDGEHANG",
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
            Motion::ChargeBallPowerup => "CHARGEBALL_POWERUP",
            Motion::ChargeBallStance => "CHARGEBALL_STANCE",
            Motion::ChargeBallThrow => "CHARGEBALL_THROWC",
            Motion::HavocStance => "HAVOC_STANCE_GROUP",
            Motion::HavocClap => "HAVOC_CLAP",
            Motion::DisassemblerStance => "DISASSEMBLER_STANCE",
            Motion::DisassemblerFire => "DISASSEMBLER_FIRE",
            Motion::ScannerStart => "SCANNER_START",
            Motion::ReactHit => "REACT_HIT",
            Motion::ReactHitBack => "REACT_HIT_BACK",
            Motion::ReactShock => "REACT_SHOCK",
            Motion::ReactDie => "REACT_DIE",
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
                | Motion::ChargeBallPowerup
                | Motion::ChargeBallStance
                | Motion::HavocStance
                | Motion::DisassemblerStance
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
    pub interact: bool,
    pub fire: bool,
    pub cycle_gadget: bool,
    pub target_lock: bool,
}

#[derive(Clone, Debug)]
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
    /// Grab ledges and climb on any wall, not only `climbable` ones (testing aid).
    pub grab_any: bool,
    pub owned_gadgets: Vec<GadgetKind>,
    pub selected_gadget: usize,
    pub charging: bool,
    pub charge_time: f32,
    pub gadget_cooldown: f32,
    pub fire_anim_timer: f32,
    pub last_fired_kind: Option<GadgetKind>,
    pub pending_fire: Option<GadgetFire>,
    pub target_locked: bool,
    pub health: f32,
    pub max_health: f32,
    pub invuln_timer: f32,
    pub react_timer: f32,
    pub react_motion: Option<Motion>,
    prev_fire: bool,
    prev_cycle: bool,
    prev_lock: bool,
    /// After jumping off a ladder: for `away_time` seconds he can only move straight away
    /// from it (E9 review: jumping off the sciencefair gate top carried him out of the level).
    away_normal: Vec3,
    away_time: f32,
    ledge_normal: Vec3,
    ledge_top_y: f32,
    shimmy_dir: f32,
    state_timer: f32,
    drop_cooldown: f32,
    pullup_start: Vec3,
    pullup_end: Vec3,
    ladder_dir: i8,
    ladder_phase: bool,
    ladder_timer: f32,
    pushpull_idx: Option<usize>,
    pushpull_dir: i8,
    fall_start_y: f32,
    landing_kind: LandingKind,
    spawn: Vec3,
    /// Horizontal velocity of a `JumpTo` jump, kept until he lands.
    jump_vel: Option<Vec3>,
    /// Seconds left of the last jump press (`JUMP_BUFFER`).
    jump_buffer: f32,
    /// Seconds since he last stood on something.
    off_ground: f32,
    /// A fall this long kills him, and he won't walk over a drop this deep (the level's
    /// `scene.var` `fallToDeathDistance`).
    pub fall_death: f32,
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
            grab_any: false,
            owned_gadgets: Vec::new(),
            selected_gadget: 0,
            charging: false,
            charge_time: 0.0,
            gadget_cooldown: 0.0,
            fire_anim_timer: 0.0,
            last_fired_kind: None,
            pending_fire: None,
            target_locked: false,
            health: DEFAULT_MAX_HEALTH,
            max_health: DEFAULT_MAX_HEALTH,
            invuln_timer: 0.0,
            react_timer: 0.0,
            react_motion: None,
            prev_fire: false,
            prev_cycle: false,
            prev_lock: false,
            away_normal: Vec3::ZERO,
            away_time: 0.0,
            ledge_normal: Vec3::Z,
            ledge_top_y: 0.0,
            shimmy_dir: 0.0,
            state_timer: 0.0,
            drop_cooldown: 0.0,
            pullup_start: Vec3::ZERO,
            pullup_end: Vec3::ZERO,
            ladder_dir: 0,
            ladder_phase: false,
            ladder_timer: 0.0,
            pushpull_idx: None,
            pushpull_dir: 0,
            fall_start_y: spawn.y,
            landing_kind: LandingKind::Small,
            spawn,
            jump_vel: None,
            jump_buffer: 0.0,
            off_ground: 0.0,
            fall_death: FALL_DEATH_DISTANCE,
        }
    }

    pub fn forward(&self) -> Vec3 {
        Vec3::new(self.facing.sin(), 0.0, self.facing.cos())
    }

    pub fn state_name(&self) -> &'static str {
        self.state.name()
    }

    pub fn motion(&self) -> Motion {
        if self.react_timer > 0.0 {
            if let Some(m) = self.react_motion {
                return m;
            }
        }
        match self.state {
            PlayerState::Ground => {
                if self.fire_anim_timer > 0.0 {
                    match self.last_fired_kind {
                        Some(GadgetKind::ChargeGlove) => return Motion::ChargeBallThrow,
                        Some(GadgetKind::HavocGlove) => return Motion::HavocClap,
                        Some(GadgetKind::Disassembler) => return Motion::DisassemblerFire,
                        Some(GadgetKind::Scanner) => return Motion::ScannerStart,
                        None => {}
                    }
                }
                if self.charging && self.active_gadget() == Some(GadgetKind::ChargeGlove) {
                    return Motion::ChargeBallPowerup;
                }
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
            PlayerState::LedgeShimmy => {
                if self.shimmy_dir < 0.0 {
                    Motion::LedgeLeft
                } else {
                    Motion::LedgeRight
                }
            }
            PlayerState::LedgePullup => Motion::LedgePullup,
            PlayerState::Climb(ClimbBand::Low) => Motion::ClimbLow,
            PlayerState::Climb(ClimbBand::Medium) => Motion::ClimbMedium,
            PlayerState::Climb(ClimbBand::High) => Motion::ClimbHigh,
            PlayerState::Ladder => match (self.ladder_dir, self.ladder_phase) {
                (1, false) => Motion::LadderUpLeft,
                (1, true) => Motion::LadderUpRight,
                (-1, false) => Motion::LadderDownLeft,
                (-1, true) => Motion::LadderDownRight,
                _ => Motion::LadderStop,
            },
            PlayerState::Sidle => {
                if self.shimmy_dir < -0.1 {
                    Motion::SidleLeft
                } else if self.shimmy_dir > 0.1 {
                    Motion::SidleRight
                } else {
                    Motion::SidleStop
                }
            }
            PlayerState::PushPull => match self.pushpull_dir {
                1 => Motion::PushPullPush,
                -1 => Motion::PushPullPull,
                _ => Motion::PushPullStance,
            },
            PlayerState::Landing => match self.landing_kind {
                LandingKind::Small => Motion::Land,
                LandingKind::Run => Motion::LandRun,
                LandingKind::Recover => Motion::FallRecover,
            },
        }
    }

    /// Advances `dt` seconds against a read-only collision world (used by unit tests).
    #[cfg(test)]
    pub fn update(&mut self, dt: f32, intent: Intent, world: &CollisionWorld) {
        self.update_inner(dt, intent, world, None);
    }

    /// Advances `dt` seconds, allowing push/pull boxes in `world` to move.
    pub fn update_world(&mut self, dt: f32, intent: Intent, world: &mut CollisionWorld) {
        let mut boxes = std::mem::take(&mut world.pushables);
        self.update_inner(dt, intent, world, Some(&mut boxes));
        world.pushables = boxes;
    }

    fn update_inner(
        &mut self,
        dt: f32,
        intent: Intent,
        world: &CollisionWorld,
        mut pushables: Option<&mut Vec<crate::collide::PushableBox>>,
    ) {
        if self.drop_cooldown > 0.0 {
            self.drop_cooldown = (self.drop_cooldown - dt).max(0.0);
        }
        self.update_gadgets(dt, intent);
        self.jump_buffer = if intent.jump {
            JUMP_BUFFER
        } else {
            (self.jump_buffer - dt).max(0.0)
        };
        if self.on_ground || !matches!(self.state, PlayerState::Ground | PlayerState::Air) {
            self.jump_vel = None;
        }
        match self.state {
            PlayerState::LedgeHang | PlayerState::LedgeShimmy => {
                self.update_ledge_hang(dt, intent, world);
                return;
            }
            PlayerState::LedgePullup => {
                self.update_pullup_motion(dt, LEDGE_PULLUP_TIME);
                return;
            }
            PlayerState::Climb(band) => {
                self.update_pullup_motion(dt, band.duration());
                return;
            }
            PlayerState::Ladder => {
                self.update_ladder(dt, intent, world);
                return;
            }
            PlayerState::Sidle => {
                self.update_sidle(dt, intent, world);
                return;
            }
            PlayerState::PushPull => {
                self.update_pushpull(dt, intent, world, pushables.as_deref_mut());
                return;
            }
            PlayerState::Landing => {
                self.state_timer -= dt;
                // A big fall (`FallRecover`) roots him; small and running landings play while
                // he keeps moving, and any input ends a standing landing early (guessed).
                let moving = intent.direction.length() > 0.1 || intent.jump;
                if self.landing_kind == LandingKind::Recover {
                    self.speed = 0.0;
                    if self.state_timer <= 0.0 {
                        self.state = PlayerState::Ground;
                    }
                    return;
                }
                if self.state_timer <= 0.0 || (self.landing_kind == LandingKind::Small && moving) {
                    self.state = PlayerState::Ground;
                }
            }
            _ => {}
        }

        if self.on_ground && intent.interact && self.drop_cooldown <= 0.0 {
            if let Some(boxes) = pushables.as_deref() {
                if let Some((idx, push_n)) = probe_pushable(self.pos, self.forward(), boxes, world)
                {
                    self.state = PlayerState::PushPull;
                    self.pushpull_idx = Some(idx);
                    self.pushpull_dir = 0;
                    self.ledge_normal = push_n;
                    self.facing = (-push_n.x).atan2(-push_n.z);
                    self.drop_cooldown = 0.25; // guessed debounce
                    self.speed = 0.0;
                    return;
                }
            }
        }

        if self.on_ground && self.drop_cooldown <= 0.0 {
            if let Some(zone) = world.sidle_zones.iter().find(|z| z.contains(self.pos)) {
                let wn = if zone.wall_normal.length_squared() > 0.5 {
                    zone.wall_normal.normalize()
                } else if let Some((_, tri)) = world.ray_hit(
                    self.pos + Vec3::Y * 0.8,
                    self.pos + Vec3::Y * 0.8 + self.forward() * SIDLE_WALL_REACH,
                ) {
                    Vec3::new(tri.n.x, 0.0, tri.n.z).normalize_or_zero()
                } else {
                    // a1_egypt's sidle boxes sit at the ends of the ledge, beside the wall.
                    nearest_wall(self.pos, world).unwrap_or(Vec3::ZERO)
                };
                if wn.length_squared() > 0.5 {
                    self.state = PlayerState::Sidle;
                    self.ledge_normal = wn;
                    self.facing = (-wn.x).atan2(-wn.z);
                    self.shimmy_dir = 0.0;
                    self.speed = 0.0;
                    return;
                }
            }
        }

        // Horizontal movement, in sub-steps, each pushed out of walls.
        let mut dir = Vec3::new(intent.direction.x, 0.0, intent.direction.z);
        if self.away_time > 0.0 {
            self.away_time = (self.away_time - dt).max(0.0);
            // Only straight back from the ladder: sideways steering from the top of the
            // sciencefair gate carried him over the hedge beside it.
            dir = self.away_normal * dir.dot(self.away_normal).max(0.0);
        }
        if dir.length() > 1.0 {
            dir = dir.normalize();
        }
        let speed = if intent.run { RUN_SPEED } else { WALK_SPEED } * dir.length();
        let before = self.pos;
        let mut total = dir.normalize_or_zero() * speed * dt;
        if let Some(v) = self.jump_vel {
            // A `JumpTo` arc keeps its own heading and speed (`MoveForwardNormalized`).
            total = v * dt;
            dir = v.normalize_or_zero();
        }
        let steps = (total.length() / MAX_STEP_MOVE).ceil().max(1.0) as usize;
        let walking = self.on_ground && self.jump_vel.is_none();
        for _ in 0..steps {
            let step = total / steps as f32;
            if walking {
                // Edge guard (owner: in a1_egypt Room 3 invisible walls stop you at the
                // gaps and you must jump): he won't walk over a drop that would kill him.
                // Try the step, then each axis alone to slide along the edge.
                let ok = [
                    step,
                    Vec3::new(step.x, 0.0, 0.0),
                    Vec3::new(0.0, 0.0, step.z),
                ]
                .into_iter()
                .find(|&s| !deadly_drop(self.pos + s, s, self.fall_death, world));
                match ok {
                    Some(s) => self.pos += s,
                    // Held at the edge, but still falling if the floor under him has gone.
                    None => {}
                }
            } else {
                self.pos += step;
            }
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

        let dir_n = dir.normalize_or_zero();
        if self.drop_cooldown <= 0.0 && dir_n.length_squared() > 0.1 {
            if let Some((lad_pt, lad_n)) = probe_ladder(self.pos, dir_n, world) {
                self.state = PlayerState::Ladder;
                self.ledge_normal = lad_n;
                self.pos.x = lad_pt.x + lad_n.x * (RADIUS + 0.05);
                self.pos.z = lad_pt.z + lad_n.z * (RADIUS + 0.05);
                self.facing = (-lad_n.x).atan2(-lad_n.z);
                self.vel_y = 0.0;
                self.speed = 0.0;
                self.on_ground = false;
                self.ladder_dir = 0;
                self.ladder_phase = false;
                self.ladder_timer = 0.0;
                return;
            }
        }

        // Vertical: jump, climb obstacle, fall, land.
        self.off_ground = if self.on_ground {
            0.0
        } else {
            self.off_ground + dt
        };
        let slipped = !self.on_ground
            && self.off_ground < LATE_JUMP
            && self.vel_y <= 0.0
            && self.jump_vel.is_none();
        if slipped && self.jump_buffer > 0.0 {
            let fwd = if dir.length() > 0.1 {
                dir.normalize()
            } else {
                self.forward()
            };
            // Look from where he stood, not from where he has dropped to.
            let stood = Vec3::new(self.pos.x, self.fall_start_y, self.pos.z);
            if let Some(target) = scan_jump_target(stood, fwd, world) {
                self.start_jump_to(target);
            }
        }
        if self.on_ground && self.jump_buffer > 0.0 {
            if dir.length() > 0.1 {
                if let Some((_, wall_n, top_pt)) = probe_ledge_range(
                    self.pos,
                    dir.normalize(),
                    world,
                    self.grab_any,
                    STEP + 0.05,
                    CLIMB_HIGH_MAX_H,
                    &[0.5, 1.0, 1.6],
                ) {
                    if let Some(band) = ClimbBand::from_height(top_pt.y - self.pos.y) {
                        self.jump_buffer = 0.0;
                        self.start_climb(band, wall_n, top_pt);
                        return;
                    }
                }
            }
            // No free jump: the game's jump button sends `JumpTo` only when its scanner
            // finds somewhere to jump to (owner: pressing jump in the open does nothing).
            let fwd = if dir.length() > 0.1 {
                dir.normalize()
            } else {
                self.forward()
            };
            // `JumpToLedge`: a grabbable ledge above climbing height gets a jump straight up,
            // caught by the in-air ledge grab below.
            let ledge = probe_ledge_range(
                self.pos,
                fwd,
                world,
                self.grab_any,
                CLIMB_HIGH_MAX_H,
                LEDGE_MAX_GRAB_HEIGHT + 1.0, // guessed: about the jump's peak
                &[1.0, 1.6, 2.2],
            );
            if ledge.is_some() {
                self.jump_buffer = 0.0;
                self.vel_y = JUMP_SPEED;
                self.on_ground = false;
                self.fall_start_y = self.pos.y;
            } else if let Some(target) = scan_jump_target(self.pos, fwd, world) {
                self.start_jump_to(target);
            } else if let Some((_, wall_n, top_pt)) = probe_ledge_range(
                // Nothing else to jump to: up onto a ledge of any surface but `nojump`
                // (the storage room's Disassembler stand and the step back to its tube).
                self.pos,
                fwd,
                world,
                true,
                STEP + 0.05,
                CLIMB_HIGH_MAX_H,
                &[0.5, 1.0, 1.6],
            ) {
                // Only onto something to stand on: the hub's stair rail led to the drop
                // beyond it (owner). Guessed: 0.4 m further in must still be floor.
                let deep = world.floor(top_pt - wall_n * 0.4, 0.15, 0.15).is_some();
                if let Some(band) = ClimbBand::from_height(top_pt.y - self.pos.y).filter(|_| deep) {
                    self.jump_buffer = 0.0;
                    self.start_climb(band, wall_n, top_pt);
                    return;
                }
            }
        }
        if !self.on_ground {
            self.fall_start_y = self.fall_start_y.max(self.pos.y);
            let old_y = self.pos.y;
            self.vel_y = (self.vel_y + GRAVITY * dt).max(MAX_FALL_SPEED);
            self.pos.y += self.vel_y * dt;
            if self.vel_y <= 0.0 {
                // Land on the highest floor between where we were and where we are now.
                let probe = Vec3::new(self.pos.x, old_y, self.pos.z);
                if let Some((y, _)) = world.floor(probe, 0.05, old_y - self.pos.y + 0.05) {
                    self.pos.y = y;
                    self.vel_y = 0.0;
                    self.on_ground = true;
                    let fall_dist = self.fall_start_y - y;
                    self.fall_start_y = y;
                    if fall_dist >= self.fall_death {
                        self.respawn();
                        self.settle(world);
                        return;
                    } else if fall_dist >= FALL_RECOVER_DISTANCE {
                        self.state = PlayerState::Landing;
                        self.landing_kind = LandingKind::Recover;
                        self.state_timer = LAND_RECOVER_TIME;
                        self.speed = 0.0;
                        return;
                    } else if fall_dist >= FALL_LAND_MIN {
                        self.state = PlayerState::Landing;
                        if self.speed > 2.5 {
                            self.landing_kind = LandingKind::Run;
                            self.state_timer = LAND_RUN_TIME;
                        } else {
                            self.landing_kind = LandingKind::Small;
                            self.state_timer = LAND_SMALL_TIME;
                        }
                        return;
                    }
                }
            }
            // Fell out of the level: start again at the spawn point.
            if self.pos.y < world.min.y - 20.0 {
                let fall_death = self.fall_death;
                *self = Player::new(self.spawn, self.facing);
                self.fall_death = fall_death;
            }
        } else {
            self.fall_start_y = self.pos.y;
        }
        if !self.on_ground && self.vel_y <= 2.0 && self.drop_cooldown <= 0.0 {
            let fwd = if dir.length() > 0.1 {
                dir.normalize()
            } else {
                self.forward()
            };
            if let Some((wall_pt, wall_n, top_pt)) =
                probe_ledge(self.pos, fwd, world, self.grab_any)
            {
                self.state = PlayerState::LedgeHang;
                self.ledge_normal = wall_n;
                self.ledge_top_y = top_pt.y;
                self.state_timer = LEDGE_GRAB_SETTLE;
                self.pos = Vec3::new(
                    wall_pt.x + wall_n.x * (RADIUS + 0.05),
                    top_pt.y - LEDGE_HANG_DROP,
                    wall_pt.z + wall_n.z * (RADIUS + 0.05),
                );
                self.facing = (-wall_n.x).atan2(-wall_n.z);
                self.vel_y = 0.0;
                self.speed = 0.0;
                return;
            }
        }
        self.state = if !self.on_ground {
            PlayerState::Air
        } else if self.state == PlayerState::Landing {
            PlayerState::Landing
        } else {
            PlayerState::Ground
        };
    }

    fn start_climb(&mut self, band: ClimbBand, wall_n: Vec3, top: Vec3) {
        self.state = PlayerState::Climb(band);
        self.state_timer = band.duration();
        self.pullup_start = self.pos;
        self.pullup_end = top;
        self.facing = (-wall_n.x).atan2(-wall_n.z);
        self.vel_y = 0.0;
        self.speed = 0.0;
        self.on_ground = false;
    }

    fn update_ledge_hang(&mut self, dt: f32, intent: Intent, world: &CollisionWorld) {
        if self.state_timer > 0.0 {
            self.state_timer = (self.state_timer - dt).max(0.0);
            self.speed = 0.0;
            return;
        }
        let wall_n = self.ledge_normal;
        let into_wall = -wall_n;
        let right = Vec3::new(wall_n.z, 0.0, -wall_n.x);
        let dir = Vec3::new(intent.direction.x, 0.0, intent.direction.z);
        let fwd_dot = dir.dot(into_wall);
        let side_dot = dir.dot(right);

        if intent.jump || fwd_dot > 0.5 {
            if let Some((_, _, top_pt)) = probe_ledge(self.pos, into_wall, world, self.grab_any) {
                self.state = PlayerState::LedgePullup;
                self.state_timer = LEDGE_PULLUP_TIME;
                self.pullup_start = self.pos;
                self.pullup_end = top_pt;
                self.speed = 0.0;
                return;
            }
        }
        if fwd_dot < -0.5 {
            self.state = PlayerState::Air;
            self.on_ground = false;
            self.vel_y = 0.0;
            self.drop_cooldown = LEDGE_DROP_COOLDOWN;
            self.pos += wall_n * 0.15;
            return;
        }
        if side_dot.abs() > 0.2 {
            let sign = side_dot.signum();
            let cand = self.pos + right * (sign * LEDGE_SHIMMY_SPEED * dt);
            let side_blocked = world
                .ray(
                    self.pos + Vec3::Y * 1.0,
                    cand + right * (sign * RADIUS) + Vec3::Y * 1.0,
                )
                .is_some();
            if !side_blocked {
                if let Some((wall_pt, new_n, top_pt)) =
                    probe_ledge(cand, into_wall, world, self.grab_any)
                {
                    if (top_pt.y - self.ledge_top_y).abs() <= 0.15 {
                        self.pos = Vec3::new(
                            wall_pt.x + new_n.x * (RADIUS + 0.05),
                            top_pt.y - LEDGE_HANG_DROP,
                            wall_pt.z + new_n.z * (RADIUS + 0.05),
                        );
                        self.ledge_normal = new_n;
                        self.ledge_top_y = top_pt.y;
                        self.shimmy_dir = sign;
                        self.state = PlayerState::LedgeShimmy;
                        self.speed = LEDGE_SHIMMY_SPEED;
                        return;
                    }
                }
            }
        }
        self.state = PlayerState::LedgeHang;
        self.speed = 0.0;
    }

    fn update_pullup_motion(&mut self, dt: f32, total_dur: f32) {
        self.state_timer -= dt;
        let t = (1.0 - (self.state_timer / total_dur)).clamp(0.0, 1.0);
        // Rise vertically first, then move onto the ledge top.
        let y_t = (t * 1.5).min(1.0);
        let xz_t = ((t - 0.35) / 0.65).clamp(0.0, 1.0);
        self.pos = Vec3::new(
            self.pullup_start.x + (self.pullup_end.x - self.pullup_start.x) * xz_t,
            self.pullup_start.y + (self.pullup_end.y - self.pullup_start.y) * y_t,
            self.pullup_start.z + (self.pullup_end.z - self.pullup_start.z) * xz_t,
        );
        if self.state_timer <= 0.0 {
            self.pos = self.pullup_end;
            self.vel_y = 0.0;
            self.on_ground = true;
            self.state = PlayerState::Ground;
        }
    }

    fn update_ladder(&mut self, dt: f32, intent: Intent, world: &CollisionWorld) {
        let lad_n = self.ledge_normal;
        let into_ladder = -lad_n;
        if intent.jump {
            self.state = PlayerState::Air;
            self.on_ground = false;
            self.vel_y = JUMP_SPEED * 0.6; // guessed
            self.drop_cooldown = LEDGE_DROP_COOLDOWN;
            self.pos += lad_n * 0.25;
            self.away_normal = lad_n;
            self.away_time = 0.8; // guessed: about the jump's air time
            return;
        }
        let dir = Vec3::new(intent.direction.x, 0.0, intent.direction.z);
        let fwd_dot = dir.dot(into_ladder);
        if fwd_dot > 0.3 {
            self.ladder_dir = 1;
            self.pos.y += LADDER_SPEED * dt;
            self.speed = LADDER_SPEED;
            self.ladder_timer += dt;
            if self.ladder_timer >= LADDER_STEP_TIME {
                self.ladder_timer -= LADDER_STEP_TIME;
                self.ladder_phase = !self.ladder_phase;
            }
            // Exit at top if ladder surface ends above chest and there is walkable floor behind it.
            let still_on_ladder = probe_ladder(self.pos, into_ladder, world).is_some();
            if !still_on_ladder {
                // Farther reaches for path ladders, which Wilbur can hang on up to
                // LADDER_REACH out (a1_egypt `Ladder_room2`: 0.66 m, its ledge starts 0.2 m
                // past the path).
                let top = [RADIUS + 0.45, RADIUS + 0.8, RADIUS + 1.15]
                    .into_iter()
                    .map(|r| self.pos + into_ladder * r + Vec3::Y * 0.5)
                    .find_map(|p| world.floor(p, 0.5, 1.0).map(|(y, _)| (p, y)));
                if let Some((top_probe, top_y)) = top {
                    self.pos = Vec3::new(top_probe.x, top_y, top_probe.z);
                    self.vel_y = 0.0;
                    self.on_ground = true;
                    self.state = PlayerState::Ground;
                    self.speed = 0.0;
                    return;
                }
                // Thin ladder surfaces (the chain-link gate in a1_sciencefair) have no floor on
                // top: climb over and drop on the far side when there is floor there (guessed;
                // without it he hung at the top for ever, E9 review).
                let over = self.pos + into_ladder * (RADIUS * 2.0 + 0.35);
                let clear = world
                    .ray(self.pos + Vec3::Y * 1.2, over + Vec3::Y * 1.2)
                    .is_none();
                if clear && world.floor(over + Vec3::Y * 0.5, 0.5, 4.0).is_some() {
                    self.pos = Vec3::new(over.x, self.pos.y + 0.3, over.z);
                    self.vel_y = 0.0;
                    self.on_ground = false;
                    self.fall_start_y = self.pos.y;
                    self.state = PlayerState::Air;
                    self.drop_cooldown = LEDGE_DROP_COOLDOWN;
                    self.ladder_dir = 0;
                    self.speed = 0.0;
                    return;
                }
                self.pos.y -= LADDER_SPEED * dt;
                self.ladder_dir = 0;
                self.speed = 0.0;
            }
        } else if fwd_dot < -0.3 {
            self.ladder_dir = -1;
            self.pos.y -= LADDER_SPEED * dt;
            self.speed = LADDER_SPEED;
            self.ladder_timer += dt;
            if self.ladder_timer >= LADDER_STEP_TIME {
                self.ladder_timer -= LADDER_STEP_TIME;
                self.ladder_phase = !self.ladder_phase;
            }
            if let Some((floor_y, _)) = world.floor(self.pos, 0.1, 0.15) {
                self.pos.y = floor_y;
                self.vel_y = 0.0;
                self.on_ground = true;
                self.state = PlayerState::Ground;
                self.speed = 0.0;
            }
        } else {
            self.ladder_dir = 0;
            self.speed = 0.0;
        }
    }

    fn update_sidle(&mut self, dt: f32, intent: Intent, world: &CollisionWorld) {
        let wall_n = self.ledge_normal;
        let into_wall = -wall_n;
        let right = Vec3::new(wall_n.z, 0.0, -wall_n.x);
        let dir = Vec3::new(intent.direction.x, 0.0, intent.direction.z);
        // Sidle ledges are narrow: forward and jump do nothing, and stepping back only leaves
        // the wall when there is floor to step onto (E9 review: forward walked off the ledge).
        if dir.dot(into_wall) < -0.5 {
            let off = self.pos + wall_n * (RADIUS + 0.35);
            if world.floor(off, STEP, STEP).is_some() {
                self.state = PlayerState::Ground;
                self.drop_cooldown = LEDGE_DROP_COOLDOWN;
                self.shimmy_dir = 0.0;
                self.speed = 0.0;
                return;
            }
        }
        let side = dir.dot(right);
        if side.abs() > 0.2 {
            let sign = side.signum();
            let step = self.pos + right * (sign * SIDLE_SPEED * dt);
            // Between a1_egypt's sidle boxes (one at each end of the ledge) he keeps sidling
            // while the floor is a narrow ledge, turning with the wall round its bends. The
            // ledges are ~0.5 m wide and curve, so the step hugs inward to stay on them.
            let cand = [0.0, 0.1, 0.2, 0.3, 0.4, 0.5]
                .into_iter()
                .map(|k| step + into_wall * k)
                .find(|&c| world.floor(c, STEP, STEP).is_some())
                .unwrap_or(step);
            let on_ledge = world.floor(cand, STEP, STEP).is_some()
                && world
                    .floor(cand + wall_n * (RADIUS + 0.6), STEP, STEP)
                    .is_none();
            if world.sidle_zones.iter().any(|z| z.contains(cand)) || on_ledge {
                if let Some(n) = nearest_wall(cand, world) {
                    if n.dot(wall_n) > 0.5 {
                        self.ledge_normal = n;
                        self.facing = (-n.x).atan2(-n.z);
                    }
                }
                self.pos = cand;
                self.resolve_walls(world);
                if self.on_ground {
                    self.follow_ground(world);
                }
                self.shimmy_dir = sign;
                self.speed = SIDLE_SPEED;
                return;
            }
            // Stepped out of the sidle zone: back to Ground, but only onto floor.
            if world.floor(cand, STEP, STEP).is_some() {
                self.pos = cand;
                self.state = PlayerState::Ground;
                self.drop_cooldown = LEDGE_DROP_COOLDOWN;
                self.shimmy_dir = 0.0;
                return;
            }
        }
        self.shimmy_dir = 0.0;
        self.speed = 0.0;
    }

    fn update_pushpull(
        &mut self,
        dt: f32,
        intent: Intent,
        world: &CollisionWorld,
        pushables: Option<&mut Vec<crate::collide::PushableBox>>,
    ) {
        if intent.jump || (intent.interact && self.drop_cooldown <= 0.0) {
            self.state = PlayerState::Ground;
            self.pushpull_idx = None;
            self.pushpull_dir = 0;
            self.drop_cooldown = 0.25; // guessed
            self.speed = 0.0;
            return;
        }
        let Some(idx) = self.pushpull_idx else {
            self.state = PlayerState::Ground;
            return;
        };
        let into_box = -self.ledge_normal;
        let dir = Vec3::new(intent.direction.x, 0.0, intent.direction.z);
        let fwd_dot = dir.dot(into_box);
        if fwd_dot.abs() > 0.3 {
            let sign = fwd_dot.signum();
            self.pushpull_dir = if sign > 0.0 { 1 } else { -1 };
            let delta = into_box * (sign * PUSHPULL_SPEED * dt);
            self.pos += delta;
            self.resolve_walls(world);
            if self.on_ground {
                self.follow_ground(world);
            }
            if let Some(boxes) = pushables {
                if let Some(b) = boxes.get_mut(idx) {
                    // The box stops at walls: look ahead from its face along the move.
                    let along = delta.normalize_or_zero();
                    let reach = (b.half_extents * along.abs()).length() + 0.02;
                    let mid = b.center + along * reach;
                    if !world.ray_static(mid, mid + delta) {
                        b.center += delta;
                    }
                }
            }
            self.speed = PUSHPULL_SPEED;
        } else {
            self.pushpull_dir = 0;
            self.speed = 0.0;
        }
    }

    /// Keeps the feet on the floor when walking (stairs, ramps, small drops); starts a
    /// fall when the floor drops away by more than a step.
    fn follow_ground(&mut self, world: &CollisionWorld) {
        match world
            .floor(self.pos, STEP, STEP)
            .or_else(|| feet_floor(world, self.pos))
        {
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
        let fall_death = self.fall_death;
        *self = Player::new(self.spawn, self.facing);
        self.fall_death = fall_death;
        self.vel_y = 0.0;
    }

    /// Leaves the ground for `target`, a landing point from [`scan_jump_target`].
    fn start_jump_to(&mut self, target: Vec3) {
        let (vel, vy) = jump_to_velocity(self.pos, target);
        self.jump_buffer = 0.0;
        self.jump_vel = Some(vel);
        self.vel_y = vy;
        self.on_ground = false;
        self.facing = vel.x.atan2(vel.z);
        self.fall_start_y = self.pos.y;
    }

    /// Drops onto the floor below the spawn point (spawn markers sit a little above it).
    pub fn settle(&mut self, world: &CollisionWorld) {
        if let Some((y, _)) = world.floor(self.pos, 0.5, 5.0) {
            self.pos.y = y;
            self.on_ground = true;
            self.state = PlayerState::Ground;
        }
    }

    pub fn active_gadget(&self) -> Option<GadgetKind> {
        self.owned_gadgets.get(self.selected_gadget).copied()
    }

    pub fn give_gadget(&mut self, kind: GadgetKind) {
        if !self.owned_gadgets.contains(&kind) {
            self.owned_gadgets.push(kind);
        }
    }

    pub fn sync_owned_gadgets(
        &mut self,
        has_cg: bool,
        has_hg: bool,
        has_disa: bool,
        has_scan: bool,
    ) {
        let mut next = Vec::new();
        if has_cg {
            next.push(GadgetKind::ChargeGlove);
        }
        if has_hg {
            next.push(GadgetKind::HavocGlove);
        }
        if has_disa {
            next.push(GadgetKind::Disassembler);
        }
        if has_scan {
            next.push(GadgetKind::Scanner);
        }
        let prev = self.active_gadget();
        self.owned_gadgets = next;
        if let Some(p) = prev {
            if let Some(idx) = self.owned_gadgets.iter().position(|&g| g == p) {
                self.selected_gadget = idx;
                return;
            }
        }
        if self.selected_gadget >= self.owned_gadgets.len() {
            self.selected_gadget = 0;
        }
    }

    pub fn take_fired(&mut self) -> Option<GadgetFire> {
        self.pending_fire.take()
    }

    /// Applies damage directly to Wilbur's local health state and triggers a hit reaction.
    /// Returns `true` if damage was applied (not invulnerable).
    #[cfg(test)]
    pub fn take_damage(&mut self, amount: f32, from_dir: Vec3, shock: bool) -> bool {
        if self.invuln_timer > 0.0 || amount <= 0.0 {
            return false;
        }
        self.health = (self.health - amount).max(0.0);
        self.react_motion = Some(if self.health <= 0.0 {
            Motion::ReactDie
        } else if shock {
            Motion::ReactShock
        } else if from_dir.dot(self.forward()) > 0.3 {
            Motion::ReactHitBack
        } else {
            Motion::ReactHit
        });
        self.react_timer = if self.health <= 0.0 { 0.8 } else { 0.45 }; // guessed reaction duration
        self.invuln_timer = 1.0; // guessed post-hit invulnerability window
        true
    }

    /// Syncs Wilbur's health and invulnerability timer from VM `ScriptRuntime`.
    pub fn sync_health(&mut self, health: f32, max_health: f32, invuln: f32, shock: bool) {
        self.max_health = max_health.max(1.0);
        if health < self.health && self.invuln_timer <= 0.0 {
            self.react_motion = Some(if health <= 0.0 {
                Motion::ReactDie
            } else if shock {
                Motion::ReactShock
            } else {
                Motion::ReactHit
            });
            self.react_timer = if health <= 0.0 { 0.8 } else { 0.45 }; // guessed
            self.invuln_timer = 1.0; // guessed
        }
        self.health = health.max(0.0);
        self.invuln_timer = self.invuln_timer.max(invuln);
    }

    fn update_gadgets(&mut self, dt: f32, intent: Intent) {
        if self.gadget_cooldown > 0.0 {
            self.gadget_cooldown = (self.gadget_cooldown - dt).max(0.0);
        }
        if self.fire_anim_timer > 0.0 {
            self.fire_anim_timer = (self.fire_anim_timer - dt).max(0.0);
        }
        if self.invuln_timer > 0.0 {
            self.invuln_timer = (self.invuln_timer - dt).max(0.0);
        }
        if self.react_timer > 0.0 {
            self.react_timer = (self.react_timer - dt).max(0.0);
            if self.react_timer == 0.0 {
                self.react_motion = None;
            }
        }

        if intent.cycle_gadget && !self.prev_cycle && !self.owned_gadgets.is_empty() {
            self.selected_gadget = (self.selected_gadget + 1) % self.owned_gadgets.len();
            self.charging = false;
            self.charge_time = 0.0;
        }
        if intent.target_lock && !self.prev_lock {
            self.target_locked = !self.target_locked;
        }

        let can_fire = matches!(
            self.state,
            PlayerState::Ground | PlayerState::Air | PlayerState::Landing
        );
        if can_fire {
            if let Some(kind) = self.active_gadget() {
                if kind == GadgetKind::ChargeGlove {
                    if intent.fire {
                        self.charging = true;
                        self.charge_time += dt;
                    } else if self.charging {
                        let charged = self.charge_time >= CHARGE_HOLD_THRESHOLD;
                        self.charging = false;
                        self.charge_time = 0.0;
                        if self.gadget_cooldown <= 0.0 {
                            self.emit_fire(kind, charged);
                        }
                    }
                } else if intent.fire && !self.prev_fire && self.gadget_cooldown <= 0.0 {
                    self.emit_fire(kind, false);
                }
            }
        } else {
            self.charging = false;
            self.charge_time = 0.0;
        }

        self.prev_fire = intent.fire;
        self.prev_cycle = intent.cycle_gadget;
        self.prev_lock = intent.target_lock;
    }

    fn emit_fire(&mut self, kind: GadgetKind, charged: bool) {
        let origin = self.pos + Vec3::Y * 1.05 + self.forward() * 0.4;
        self.pending_fire = Some(GadgetFire {
            kind,
            origin,
            dir: self.forward(),
            charged,
        });
        self.last_fired_kind = Some(kind);
        self.fire_anim_timer = FIRE_ANIM_TIME;
        self.gadget_cooldown = kind.rate_of_fire();
    }
}

/// Probes for a grabbable ledge in front of `pos` along horizontal `forward`.
/// Returns `(wall_hit_point, wall_outward_normal, top_stand_point)`.
fn probe_ledge(
    pos: Vec3,
    forward: Vec3,
    world: &CollisionWorld,
    any_surface: bool,
) -> Option<(Vec3, Vec3, Vec3)> {
    probe_ledge_range(
        pos,
        forward,
        world,
        any_surface,
        LEDGE_MIN_GRAB_HEIGHT,
        LEDGE_MAX_GRAB_HEIGHT,
        &[1.0, 1.4, 1.8],
    )
}

fn probe_ledge_range(
    pos: Vec3,
    forward: Vec3,
    world: &CollisionWorld,
    any_surface: bool,
    min_dy: f32,
    max_dy: f32,
    probe_ys: &[f32],
) -> Option<(Vec3, Vec3, Vec3)> {
    let fwd = Vec3::new(forward.x, 0.0, forward.z).normalize_or_zero();
    if fwd.length_squared() < 0.5 {
        return None;
    }
    let mut best: Option<(f32, Vec3, Vec3)> = None;
    for &probe_y in probe_ys {
        let from = pos + Vec3::Y * probe_y;
        let to = from + fwd * LEDGE_REACH_FWD;
        if let Some((t, tri)) = world.ray_hit(from, to) {
            if tri.n.y.abs() < 0.3
                && tri.surface_type != SURF_NOJUMP
                && (any_surface || tri.surface_type == SURF_CLIMBABLE)
            {
                let wn = Vec3::new(tri.n.x, 0.0, tri.n.z).normalize_or_zero();
                if wn.dot(fwd) < -0.5 && best.as_ref().is_none_or(|b| t < b.0) {
                    best = Some((t, from + fwd * t, wn));
                }
            }
        }
    }
    let (_, wall_pt, wall_n) = best?;
    let top_x = wall_pt.x - wall_n.x * 0.35;
    let top_z = wall_pt.z - wall_n.z * 0.35;
    let probe_top = Vec3::new(top_x, pos.y + max_dy, top_z);
    let (top_y, _) = world.floor(probe_top, 0.3, max_dy - min_dy)?;
    let dy = top_y - pos.y;
    if !(min_dy..=max_dy).contains(&dy) {
        return None;
    }
    // Check that space above the ledge top is clear for Wilbur's body, and the edge isn't walled off.
    if world
        .ray(
            Vec3::new(top_x, top_y + 0.15, top_z),
            Vec3::new(top_x, top_y + 0.15 + LEDGE_TOP_CLEAR, top_z),
        )
        .is_some()
    {
        return None;
    }
    if world
        .ray(
            Vec3::new(
                wall_pt.x + wall_n.x * 0.2,
                top_y + 0.5,
                wall_pt.z + wall_n.z * 0.2,
            ),
            Vec3::new(top_x, top_y + 0.5, top_z),
        )
        .is_some()
    {
        return None;
    }
    Some((wall_pt, wall_n, Vec3::new(top_x, top_y, top_z)))
}

/// Wilbur's feet cover more than one point: with nothing right under him, he still stands
/// on floor within [`FEET_REACH`] of his centre. Small gaps don't drop him (`a1_egypt`
/// `R1_PressurePlate_2` sits in a pit 7 cm wider than the plate), and he leaves a ledge only
/// once his feet are past it. Takes the highest floor found.
const FEET_REACH: f32 = RADIUS * 0.5;

fn feet_floor(world: &CollisionWorld, pos: Vec3) -> Option<(f32, Vec3)> {
    const DIRS: [(f32, f32); 8] = [
        (1.0, 0.0),
        (-1.0, 0.0),
        (0.0, 1.0),
        (0.0, -1.0),
        (0.707, 0.707),
        (0.707, -0.707),
        (-0.707, 0.707),
        (-0.707, -0.707),
    ];
    DIRS.iter()
        .filter_map(|&(x, z)| world.floor(pos + Vec3::new(x, 0.0, z) * FEET_REACH, STEP, STEP))
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

/// True when there is no floor under `pos` within `fall_death` (and none a step
/// up), nor 0.6 m further along `step`: walking there would mean a fatal or bottomless fall.
/// Guessed rule for the engine's edge guard; shorter drops (Room 1's ledges, stairs) and
/// cracks under 0.6 m stay walkable. Room 3's gaps are 1-2 m wide.
fn deadly_drop(pos: Vec3, step: Vec3, fall_death: f32, world: &CollisionWorld) -> bool {
    let ahead = pos + step.normalize_or_zero() * 0.6;
    [pos, ahead]
        .iter()
        .all(|&p| world.floor(p, STEP, fall_death).is_none())
}

/// Outward normal of the nearest wall within `SIDLE_WALL_REACH` around `pos` (rays at
/// chest height in 16 directions).
fn nearest_wall(pos: Vec3, world: &CollisionWorld) -> Option<Vec3> {
    let from = pos + Vec3::Y * 0.8;
    (0..16)
        .filter_map(|i| {
            let a = i as f32 * std::f32::consts::TAU / 16.0;
            let d = Vec3::new(a.sin(), 0.0, a.cos());
            let (t, tri) = world.ray_hit(from, from + d * SIDLE_WALL_REACH)?;
            let n = Vec3::new(tri.n.x, 0.0, tri.n.z).normalize_or_zero();
            let n = if n.dot(d) > 0.0 { -n } else { n };
            (tri.n.y.abs() < 0.3 && n.length_squared() > 0.5).then_some((t, n))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, n)| n)
}

/// Stand-in for the engine's jump scanner: the landing point ahead along `fwd`, past a gap
/// (no floor within `JUMP_DROP_MAX` below the feet) that starts within `JUMP_GAP_START_MAX`,
/// or on a raised floor (more than a step, up to `JUMP_UP_MAX`) that close. The landing must
/// stay solid for 0.4 m and nothing may block the way at chest height. Guessed throughout.
fn scan_jump_target(pos: Vec3, fwd: Vec3, world: &CollisionWorld) -> Option<Vec3> {
    let fwd = Vec3::new(fwd.x, 0.0, fwd.z).normalize_or_zero();
    if fwd.length_squared() < 0.5 {
        return None;
    }
    let floor_at = |s: f32| {
        let p = pos + fwd * s + Vec3::Y * JUMP_UP_MAX;
        world
            .floor(p, 0.0, JUMP_UP_MAX + JUMP_DROP_MAX)
            .map(|(y, _)| y)
    };
    let mut gap = false;
    let mut s = 0.3;
    while s <= JUMP_SCAN_MAX {
        match floor_at(s) {
            None => {
                if !gap && s > JUMP_GAP_START_MAX {
                    return None;
                }
                gap = true;
            }
            Some(y) => {
                let raised = y > pos.y + STEP;
                // Jumping up onto something must start close to it; past a gap the far
                // side may be up to `JUMP_UP_MAX` higher (a1_egypt sand room ledges).
                if raised && !gap && s > JUMP_GAP_START_MAX {
                    return None;
                }
                if gap || raised {
                    let solid = floor_at(s + 0.4).is_some_and(|y2| (y2 - y).abs() < 0.3);
                    if !solid {
                        return None;
                    }
                    let target = Vec3::new(pos.x, y, pos.z) + fwd * (s + 0.3);
                    let chest = Vec3::Y * 1.0;
                    let from = pos + chest + Vec3::Y * (y - pos.y).max(0.0);
                    if world.ray(from, target + chest).is_some() {
                        return None;
                    }
                    return Some(target);
                }
                if s > JUMP_GAP_START_MAX {
                    return None;
                }
            }
        }
        s += 0.1;
    }
    None
}

/// `JumpTo` in `wilbur.sx`: forward at 5 m/s (3.5 under 1.75 m), timed to reach the target,
/// with the upward speed that lands at the same height (`0.5 * time * gravity`). The height
/// change term and the minimum time (still rising at the target misses a raised floor) are
/// ours: the script's arc assumes level ground.
fn jump_to_velocity(pos: Vec3, target: Vec3) -> (Vec3, f32) {
    let flat = Vec3::new(target.x - pos.x, 0.0, target.z - pos.z);
    let d = flat.length();
    let speed = JUMP_TO_SPEED * if d < JUMP_TO_SHORT { 0.7 } else { 1.0 };
    let dy = target.y - pos.y;
    let t_min = (2.0 * dy.max(0.0) / -GRAVITY).sqrt() + 0.05;
    let t = (d / speed).max(t_min);
    let vy = dy / t - 0.5 * GRAVITY * t;
    (flat / t, vy)
}

/// Probes for a climbable ladder in front of `pos`: a ladder path (`world.ladders`) or a
/// ladder wall (`surface_type == SURF_LADDER`). Returns the point on the ladder and its
/// outward normal.
fn probe_ladder(pos: Vec3, forward: Vec3, world: &CollisionWorld) -> Option<(Vec3, Vec3)> {
    let fwd = Vec3::new(forward.x, 0.0, forward.z).normalize_or_zero();
    if fwd.length_squared() < 0.5 {
        return None;
    }
    for l in &world.ladders {
        // Same height window as the wall rays below: grab from the foot, and let go once
        // the chest ray (feet + 0.6) would pass over the top.
        if pos.y < l.bottom.y - 0.5 || pos.y + 0.6 > l.top.y {
            continue;
        }
        let off = Vec3::new(pos.x - l.bottom.x, 0.0, pos.z - l.bottom.z);
        let dist = off.length();
        if dist > LADDER_REACH {
            continue;
        }
        let mut n = if dist > 0.05 { off / dist } else { -fwd };
        // A path has no facing. Take it from the wall the ladder leans on when there is one
        // (a1_egypt layer 31 runs through `Ladder_room2`, so the ray goes a little past the
        // path), else from where Wilbur stands.
        let line = Vec3::new(l.bottom.x, pos.y, l.bottom.z);
        let chest = Vec3::Y * 1.0;
        if let Some((_, tri)) = world.ray_hit(pos + chest, line + chest - n * 0.3) {
            let wn = Vec3::new(tri.n.x, 0.0, tri.n.z).normalize_or_zero();
            let wn = if wn.dot(n) < 0.0 { -wn } else { wn };
            if tri.n.y.abs() < 0.3 && wn.dot(n) > 0.3 {
                n = wn;
            }
        }
        if n.dot(fwd) < -0.5 {
            // Centred on the ladder, but never pulled closer than he stands: the path runs
            // through the ladder's middle, which can have collision in front of it.
            let back = off.dot(n).max(0.0) - (RADIUS + 0.05);
            return Some((line + n * back, n));
        }
    }
    for probe_y in [0.6, 1.2] {
        let from = pos + Vec3::Y * probe_y;
        let to = from + fwd * LADDER_REACH;
        if let Some((t, tri)) = world.ray_hit(from, to) {
            if tri.surface_type == SURF_LADDER && tri.n.y.abs() < 0.3 {
                let wn = Vec3::new(tri.n.x, 0.0, tri.n.z).normalize_or_zero();
                if wn.dot(fwd) < -0.5 {
                    return Some((from + fwd * t, wn));
                }
            }
        }
    }
    None
}

fn probe_pushable(
    pos: Vec3,
    forward: Vec3,
    boxes: &[crate::collide::PushableBox],
    world: &CollisionWorld,
) -> Option<(usize, Vec3)> {
    let fwd = Vec3::new(forward.x, 0.0, forward.z).normalize_or_zero();
    for (i, b) in boxes.iter().enumerate() {
        let dy = pos.y - (b.center.y - b.half_extents.y);
        if dy < -0.5 || dy > b.half_extents.y * 2.0 + 0.5 {
            continue;
        }
        let dx = pos.x - b.center.x;
        let dz = pos.z - b.center.z;
        let gap_x = dx.abs() - b.half_extents.x;
        let gap_z = dz.abs() - b.half_extents.z;
        if gap_x <= PUSHPULL_REACH && gap_z <= PUSHPULL_REACH {
            let n = if gap_x > gap_z {
                Vec3::new(dx.signum(), 0.0, 0.0)
            } else {
                Vec3::new(0.0, 0.0, dz.signum())
            };
            // Not through a wall (E9 review: the a1_subbasement test spot grabbed PP_Vase2
            // from the far side of the wall it stands against).
            let chest = pos + Vec3::Y * 1.0;
            let face = Vec3::new(
                b.center.x + n.x * b.half_extents.x,
                chest.y,
                b.center.z + n.z * b.half_extents.z,
            );
            if n.dot(fwd) < -0.2 && !world.ray_static(chest, face) {
                return Some((i, n));
            }
        }
    }
    None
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
            ..Default::default()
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
                ..Default::default()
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
                surface_type: 0,
            });
            t.push(Tri {
                a: b,
                b: d,
                c,
                n: Vec3::Y,
                surface_type: 0,
            });
            let (e, f) = (Vec3::new(-10.0, 0.0, 2.0), Vec3::new(10.0, 0.0, 2.0));
            t.push(Tri {
                a: e,
                b: a,
                c: f,
                n: Vec3::NEG_Z,
                surface_type: 0,
            });
            t.push(Tri {
                a: f,
                b: a,
                c: b,
                n: Vec3::NEG_Z,
                surface_type: 0,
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
            surface_type: 0,
        });
        tris.push(Tri {
            a: b,
            b: d,
            c,
            n: Vec3::Y,
            surface_type: 0,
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
    fn jump_in_the_open_does_nothing() {
        let w = CollisionWorld::from_tris(floor(0.0));
        let mut p = Player::new(Vec3::ZERO, 0.0);
        p.settle(&w);
        let jump = Intent {
            direction: Vec3::Z,
            run: true,
            jump: true,
            ..Default::default()
        };
        for _ in 0..60 {
            p.update(DT, jump, &w);
            assert!(p.on_ground && p.pos.y == 0.0, "left the floor at {}", p.pos);
        }
    }

    #[test]
    fn a_jump_still_counts_just_after_the_floor_drops_away() {
        // One slab each side of a gap; the near one is gone the moment he is on it.
        let slab = |z0: f32, z1: f32| {
            let v = |x: f32, z: f32| Vec3::new(x, 0.0, z);
            let tri = |a, b, c| Tri {
                a,
                b,
                c,
                n: Vec3::Y,
                surface_type: 0,
            };
            [
                tri(v(-5.0, z0), v(-5.0, z1), v(5.0, z0)),
                tri(v(5.0, z0), v(-5.0, z1), v(5.0, z1)),
            ]
        };
        let before = CollisionWorld::from_tris([slab(-5.0, 2.0), slab(3.0, 9.0)].concat());
        let mut tris = slab(3.0, 9.0).to_vec();
        tris.extend(floor(-10.0));
        let after = CollisionWorld::from_tris(tris);
        let walk = |jump| Intent {
            direction: Vec3::Z,
            run: true,
            jump,
            ..Default::default()
        };
        for (wait, makes_it) in [(0.1, true), (0.4, false)] {
            let mut p = Player::new(Vec3::new(0.0, 0.0, -0.5), 0.0);
            p.settle(&before);
            run_for(&mut p, &after, wait, walk(false));
            p.update(DT, walk(true), &after);
            // Short enough that he hasn't hit the bottom, which would put him back.
            run_for(&mut p, &after, 0.5, walk(false));
            let across = p.pos.y > -0.5;
            assert_eq!(across, makes_it, "after {wait} s: {}", p.pos);
        }
    }

    #[test]
    fn a_jump_pressed_just_before_the_edge_still_jumps() {
        let mut tris: Vec<Tri> = Vec::new();
        for (z0, z1) in [(-5.0f32, 2.0f32), (3.2, 9.0)] {
            let (a, b, c, d) = (
                Vec3::new(-5.0, 0.0, z0),
                Vec3::new(5.0, 0.0, z0),
                Vec3::new(5.0, 0.0, z1),
                Vec3::new(-5.0, 0.0, z1),
            );
            tris.push(Tri {
                a,
                b: d,
                c: b,
                n: Vec3::Y,
                surface_type: 0,
            });
            tris.push(Tri {
                a: b,
                b: d,
                c,
                n: Vec3::Y,
                surface_type: 0,
            });
        }
        tris.extend(floor(-10.0));
        let w = CollisionWorld::from_tris(tris);
        let mut p = Player::new(Vec3::new(0.0, 0.0, -1.5), 0.0);
        p.settle(&w);
        let run = |jump| Intent {
            direction: Vec3::Z,
            run: true,
            jump,
            ..Default::default()
        };
        // One frame of Space 2.0 m before the edge (too far to jump yet), then just running.
        run_for(&mut p, &w, 0.3, run(false));
        p.update(DT, run(true), &w);
        assert!(p.on_ground, "jumped too early at z {}", p.pos.z);
        run_for(&mut p, &w, 1.0, run(false));
        assert!(
            p.pos.y == 0.0 && p.pos.z > 3.2,
            "fell in: ended at {}",
            p.pos
        );
    }

    #[test]
    fn stops_at_a_bottomless_edge_and_slides_along_it() {
        // Floor only for z < 2: beyond it nothing at all.
        let (a, b, c, d) = (
            Vec3::new(-5.0, 0.0, -5.0),
            Vec3::new(5.0, 0.0, -5.0),
            Vec3::new(5.0, 0.0, 2.0),
            Vec3::new(-5.0, 0.0, 2.0),
        );
        let w = CollisionWorld::from_tris(vec![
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
        ]);
        let mut p = Player::new(Vec3::ZERO, 0.0);
        p.settle(&w);
        run_for(&mut p, &w, 2.0, walk(Vec3::Z));
        assert!(
            p.on_ground && p.pos.y == 0.0 && p.pos.z <= 2.0,
            "walked off: {}",
            p.pos
        );
        // Pushing diagonally into the edge still moves him along it.
        let x0 = p.pos.x;
        run_for(&mut p, &w, 0.5, walk(Vec3::new(1.0, 0.0, 1.0).normalize()));
        assert!(
            p.on_ground && p.pos.x > x0 + 0.5,
            "stuck at the edge: {}",
            p.pos
        );
    }

    #[test]
    fn jumps_a_gap_and_lands_on_the_far_side() {
        // Floor for z < 2 and z > 3.2: a 1.2 m gap with a deep drop.
        let slab = |z0: f32, z1: f32| {
            let (a, b, c, d) = (
                Vec3::new(-5.0, 0.0, z0),
                Vec3::new(5.0, 0.0, z0),
                Vec3::new(5.0, 0.0, z1),
                Vec3::new(-5.0, 0.0, z1),
            );
            [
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
        };
        let mut tris: Vec<Tri> = slab(-5.0, 2.0).into();
        tris.extend(slab(3.2, 9.0));
        tris.extend(floor(-10.0));
        let w = CollisionWorld::from_tris(tris);
        let mut p = Player::new(Vec3::new(0.0, 0.0, 0.0), 0.0);
        p.settle(&w);
        let jump = Intent {
            direction: Vec3::Z,
            run: true,
            jump: true,
            ..Default::default()
        };
        let mut jumped_at = None;
        for _ in 0..70 {
            p.update(DT, jump, &w);
            if !p.on_ground && jumped_at.is_none() {
                jumped_at = Some(p.pos.z);
            }
        }
        let z = jumped_at.expect("never jumped");
        assert!(z > 0.4 && z < 2.0, "jumped from z {z}, not near the edge");
        assert!(p.pos.y == 0.0 && p.pos.z > 3.5, "ended at {}", p.pos);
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

    fn ledge_world(
        x_min: f32,
        x_max: f32,
        z_wall: f32,
        h: f32,
        ceiling_y: Option<f32>,
    ) -> CollisionWorld {
        ledge_world_tagged(x_min, x_max, z_wall, h, ceiling_y, SURF_CLIMBABLE)
    }

    fn ledge_world_tagged(
        x_min: f32,
        x_max: f32,
        z_wall: f32,
        h: f32,
        ceiling_y: Option<f32>,
        wall_tag: u8,
    ) -> CollisionWorld {
        let mut tris = floor(0.0);
        let (a, b, c, d) = (
            Vec3::new(x_min, h, z_wall),
            Vec3::new(x_max, h, z_wall),
            Vec3::new(x_max, h, z_wall + 4.0),
            Vec3::new(x_min, h, z_wall + 4.0),
        );
        tris.push(Tri {
            a,
            b: d,
            c: b,
            n: Vec3::Y,
            surface_type: 0,
        });
        tris.push(Tri {
            a: b,
            b: d,
            c,
            n: Vec3::Y,
            surface_type: 0,
        });
        let (e, f) = (Vec3::new(x_min, 0.0, z_wall), Vec3::new(x_max, 0.0, z_wall));
        tris.push(Tri {
            a: e,
            b: a,
            c: f,
            n: Vec3::NEG_Z,
            surface_type: wall_tag,
        });
        tris.push(Tri {
            a: f,
            b: a,
            c: b,
            n: Vec3::NEG_Z,
            surface_type: wall_tag,
        });
        if let Some(cy) = ceiling_y {
            let (ca, cb, cc, cd) = (
                Vec3::new(x_min, cy, z_wall),
                Vec3::new(x_max, cy, z_wall),
                Vec3::new(x_max, cy, z_wall + 4.0),
                Vec3::new(x_min, cy, z_wall + 4.0),
            );
            tris.push(Tri {
                a: ca,
                b: cb,
                c: cd,
                n: Vec3::NEG_Y,
                surface_type: 0,
            });
            tris.push(Tri {
                a: cb,
                b: cc,
                c: cd,
                n: Vec3::NEG_Y,
                surface_type: 0,
            });
        }
        CollisionWorld::from_tris(tris)
    }

    #[test]
    fn grabs_ledge_and_pulls_up() {
        let w = ledge_world(-4.0, 4.0, 2.0, 2.7, None);
        let mut p = Player::new(Vec3::new(0.0, 0.0, 1.3), 0.0);
        p.settle(&w);
        p.update(
            DT,
            Intent {
                direction: Vec3::Z,
                run: false,
                jump: true,
                ..Default::default()
            },
            &w,
        );
        run_for(&mut p, &w, 0.25, walk(Vec3::Z));
        assert_eq!(
            p.state,
            PlayerState::LedgeHang,
            "should grab ledge: y={}",
            p.pos.y
        );

        // Wait out settle then pull up by pressing forward.
        run_for(&mut p, &w, 0.9, walk(Vec3::Z));
        assert_eq!(p.state, PlayerState::Ground);
        assert!(
            p.on_ground && (p.pos.y - 2.7).abs() < 1e-3 && p.pos.z > 2.0,
            "pulled up: {}",
            p.pos
        );
    }

    #[test]
    fn does_not_grab_too_high_wall() {
        let w = ledge_world(-4.0, 4.0, 2.0, 5.0, None);
        let mut p = Player::new(Vec3::new(0.0, 0.0, 1.3), 0.0);
        p.settle(&w);
        p.update(
            DT,
            Intent {
                direction: Vec3::Z,
                run: false,
                jump: true,
                ..Default::default()
            },
            &w,
        );
        run_for(&mut p, &w, 0.6, walk(Vec3::Z));
        assert_ne!(p.state, PlayerState::LedgeHang);
        assert!(p.pos.y < 2.0);
    }

    #[test]
    fn does_not_grab_blocked_top() {
        let w = ledge_world(-4.0, 4.0, 2.0, 2.5, Some(3.0));
        let mut p = Player::new(Vec3::new(0.0, 0.0, 1.3), 0.0);
        p.settle(&w);
        p.update(
            DT,
            Intent {
                direction: Vec3::Z,
                run: false,
                jump: true,
                ..Default::default()
            },
            &w,
        );
        run_for(&mut p, &w, 0.6, walk(Vec3::Z));
        assert_ne!(p.state, PlayerState::LedgeHang);
    }

    #[test]
    fn shimmies_along_ledge_and_stops_at_end() {
        let w = ledge_world(-1.5, 1.5, 2.0, 2.7, None);
        let mut p = Player::new(Vec3::new(0.0, 0.0, 1.3), 0.0);
        p.settle(&w);
        p.update(
            DT,
            Intent {
                direction: Vec3::Z,
                run: false,
                jump: true,
                ..Default::default()
            },
            &w,
        );
        run_for(&mut p, &w, 0.25, walk(Vec3::Z));
        assert_eq!(p.state, PlayerState::LedgeHang);

        run_for(&mut p, &w, 2.0, walk(Vec3::X));
        assert_eq!(p.state, PlayerState::LedgeHang, "stopped at edge end");
        assert!(p.pos.x > 0.8 && p.pos.x <= 1.5, "shimmied to x={}", p.pos.x);
    }

    #[test]
    fn drops_from_ledge_on_back_input() {
        let w = ledge_world(-4.0, 4.0, 2.0, 2.7, None);
        let mut p = Player::new(Vec3::new(0.0, 0.0, 1.3), 0.0);
        p.settle(&w);
        p.update(
            DT,
            Intent {
                direction: Vec3::Z,
                run: false,
                jump: true,
                ..Default::default()
            },
            &w,
        );
        run_for(&mut p, &w, 0.25, walk(Vec3::Z));
        assert_eq!(p.state, PlayerState::LedgeHang);

        run_for(&mut p, &w, 1.1, walk(Vec3::NEG_Z));
        assert_eq!(p.state, PlayerState::Ground);
        assert!((p.pos.y - 0.0).abs() < 1e-3 && p.pos.z < 2.0);
    }

    #[test]
    fn climbs_low_medium_high_obstacles() {
        for (h, expected_band) in [
            (1.1, ClimbBand::Low),
            (1.85, ClimbBand::Medium),
            (2.35, ClimbBand::High),
        ] {
            let w = ledge_world(-4.0, 4.0, 2.0, h, None);
            let mut p = Player::new(Vec3::new(0.0, 0.0, 1.5), 0.0);
            p.settle(&w);
            p.update(
                DT,
                Intent {
                    direction: Vec3::Z,
                    run: false,
                    jump: true,
                    ..Default::default()
                },
                &w,
            );
            assert_eq!(p.state, PlayerState::Climb(expected_band), "height {h}");
            run_for(&mut p, &w, 1.2, Intent::default());
            assert_eq!(p.state, PlayerState::Ground);
            assert!(
                p.on_ground && (p.pos.y - h).abs() < 1e-3 && p.pos.z > 2.0,
                "climbed {h}m: {}",
                p.pos
            );
        }
    }

    #[test]
    fn climbs_a_ladder_path_onto_the_ledge_above() {
        // A 4 m block (walls untagged) with its front face at z = 2.0, and a ladder path
        // standing just in front of it, like a1_egypt `Ladder_room2`.
        let mut w = ledge_world_tagged(-2.0, 2.0, 2.0, 4.0, None, 0);
        w.ladders.push(crate::collide::LadderPath {
            name: "ladder_test".into(),
            bottom: Vec3::new(0.0, 0.0, 1.9),
            top: Vec3::new(0.0, 4.0, 1.9),
        });
        let mut p = Player::new(Vec3::new(0.4, 0.0, 1.0), 0.0);
        p.settle(&w);
        run_for(&mut p, &w, 0.6, walk(Vec3::Z));
        assert_eq!(p.state, PlayerState::Ladder);
        run_for(&mut p, &w, 2.0, walk(Vec3::Z));
        assert_eq!(p.state, PlayerState::Ground);
        assert!(
            (p.pos.y - 4.0).abs() < 1e-3 && p.pos.z > 2.0,
            "ended at {}",
            p.pos
        );
        // Walking past a path without facing it never grabs it.
        let mut q = Player::new(Vec3::new(-1.5, 0.0, 1.2), 0.0);
        q.settle(&w);
        run_for(&mut q, &w, 1.2, walk(Vec3::X));
        assert_eq!(q.state, PlayerState::Ground);
    }

    #[test]
    fn climbs_ladder_up_down_and_exits_top_and_jump_off() {
        let mut tris = floor(0.0);
        // Top platform at y = 4.0, z in [2.0, 6.0].
        let (a, b, c, d) = (
            Vec3::new(-2.0, 4.0, 2.0),
            Vec3::new(2.0, 4.0, 2.0),
            Vec3::new(2.0, 4.0, 6.0),
            Vec3::new(-2.0, 4.0, 6.0),
        );
        tris.push(Tri {
            a,
            b: d,
            c: b,
            n: Vec3::Y,
            surface_type: 0,
        });
        tris.push(Tri {
            a: b,
            b: d,
            c,
            n: Vec3::Y,
            surface_type: 0,
        });
        // Ladder wall at z = 2.0, y in [0.0, 4.0], surface_type = SURF_LADDER.
        let (e, f) = (Vec3::new(-1.0, 0.0, 2.0), Vec3::new(1.0, 0.0, 2.0));
        let (g, h) = (Vec3::new(-1.0, 4.0, 2.0), Vec3::new(1.0, 4.0, 2.0));
        tris.push(Tri {
            a: e,
            b: g,
            c: f,
            n: Vec3::NEG_Z,
            surface_type: SURF_LADDER,
        });
        tris.push(Tri {
            a: f,
            b: g,
            c: h,
            n: Vec3::NEG_Z,
            surface_type: SURF_LADDER,
        });
        let w = CollisionWorld::from_tris(tris);

        let mut p = Player::new(Vec3::new(0.0, 0.0, 1.4), 0.0);
        p.settle(&w);
        // Walk into ladder -> enters Ladder state and climbs partway up.
        run_for(&mut p, &w, 0.8, walk(Vec3::Z));
        assert_eq!(p.state, PlayerState::Ladder);
        let mid_y = p.pos.y;
        assert!(mid_y > 0.5 && mid_y < 4.0, "climbed to {mid_y}");

        // Stop on ladder.
        run_for(&mut p, &w, 0.2, Intent::default());
        assert_eq!(p.state, PlayerState::Ladder);
        assert_eq!(p.motion(), Motion::LadderStop);

        // Climb down slightly, then back up to the top exit.
        run_for(&mut p, &w, 0.2, walk(Vec3::NEG_Z));
        assert!(p.pos.y < mid_y);
        run_for(&mut p, &w, 2.5, walk(Vec3::Z));
        assert_eq!(p.state, PlayerState::Ground);
        assert!(
            p.on_ground && (p.pos.y - 4.0).abs() < 1e-3 && p.pos.z > 2.0,
            "top exit: {}",
            p.pos
        );

        // Jump off mid-ladder.
        let mut p2 = Player::new(Vec3::new(0.0, 0.0, 1.4), 0.0);
        p2.settle(&w);
        run_for(&mut p2, &w, 0.6, walk(Vec3::Z));
        assert_eq!(p2.state, PlayerState::Ladder);
        p2.update(
            DT,
            Intent {
                jump: true,
                ..Default::default()
            },
            &w,
        );
        assert_eq!(p2.state, PlayerState::Air);
        assert!(p2.vel_y > 0.0);
        run_for(&mut p2, &w, 0.5, walk(Vec3::Z));
        assert!(
            p2.pos.z < 2.0,
            "jump-off can't steer back over the ladder: {}",
            p2.pos
        );
    }

    #[test]
    fn sidles_along_wall_in_sidle_zone() {
        let mut tris = floor(0.0);
        tris.extend(wall(2.0));
        let mut w = CollisionWorld::from_tris(tris);
        w.sidle_zones.push(crate::collide::SidleZone {
            min: Vec3::new(1.0, -0.5, -2.0),
            max: Vec3::new(2.2, 2.0, 2.0),
            wall_normal: Vec3::NEG_X,
        });
        let mut p = Player::new(Vec3::new(1.6, 0.0, 0.0), std::f32::consts::FRAC_PI_2);
        p.settle(&w);
        p.update(DT, Intent::default(), &w);
        assert_eq!(p.state, PlayerState::Sidle);
        run_for(&mut p, &w, 0.5, walk(Vec3::Z));
        assert_eq!(p.state, PlayerState::Sidle);
        assert!(p.pos.z > 0.5, "sidled along Z: {}", p.pos.z);
    }

    #[test]
    fn pushes_and_pulls_pushable_box() {
        let mut w = CollisionWorld::from_tris(floor(0.0));
        w.pushables.push(crate::collide::PushableBox::bare(
            Vec3::new(0.0, 0.5, 2.0),
            Vec3::splat(0.5),
        ));
        let mut p = Player::new(Vec3::new(0.0, 0.0, 1.0), 0.0);
        p.settle(&w);
        p.update_world(
            DT,
            Intent {
                interact: true,
                ..Default::default()
            },
            &mut w,
        );
        assert_eq!(p.state, PlayerState::PushPull);
        for _ in 0..30 {
            p.update_world(DT, walk(Vec3::Z), &mut w);
        }
        assert!(
            w.pushables[0].center.z > 2.2,
            "pushed box: {}",
            w.pushables[0].center.z
        );
        for _ in 0..30 {
            p.update_world(DT, walk(Vec3::NEG_Z), &mut w);
        }
        assert!(
            w.pushables[0].center.z < 2.2,
            "pulled box back: {}",
            w.pushables[0].center.z
        );
    }

    #[test]
    fn jump_press_climbs_an_untagged_ledge_but_not_a_nojump_one() {
        for (tag, up) in [(0, true), (SURF_NOJUMP, false)] {
            let w = ledge_world_tagged(-4.0, 4.0, 2.0, 1.85, None, tag);
            let mut p = Player::new(Vec3::new(0.0, 0.0, 1.4), 0.0);
            p.settle(&w);
            p.update(
                DT,
                Intent {
                    direction: Vec3::Z,
                    jump: true,
                    ..Default::default()
                },
                &w,
            );
            run_for(&mut p, &w, 3.0, Intent::default());
            assert_eq!(p.pos.y > 1.8, up, "tag {tag}: y={}", p.pos.y);
        }
    }

    #[test]
    fn jump_press_does_not_climb_onto_a_thin_rail() {
        let mut w = ledge_world_tagged(-4.0, 4.0, 2.0, 1.3, None, 0);
        // Cut the platform down to a 0.5 m rail.
        for t in &mut w.tris {
            for v in [&mut t.a, &mut t.b, &mut t.c] {
                if v.z > 2.0 && v.y > 1.0 {
                    v.z = 2.5;
                }
            }
        }
        let mut p = Player::new(Vec3::new(0.0, 0.0, 1.4), 0.0);
        p.settle(&w);
        let jump = Intent {
            direction: Vec3::Z,
            jump: true,
            ..Default::default()
        };
        p.update(DT, jump, &w);
        run_for(&mut p, &w, 2.0, Intent::default());
        assert!(p.pos.y < 0.5, "y={}", p.pos.y);
    }

    #[test]
    fn ignores_walls_not_tagged_climbable_unless_grab_any() {
        // Same 2.7 m ledge, and a 1.85 m obstacle walked into without jumping: the wall
        // carries the default surface tag.
        for (h, jump) in [(2.7, true), (1.85, false)] {
            let w = ledge_world_tagged(-4.0, 4.0, 2.0, h, None, 0);
            let mut p = Player::new(Vec3::new(0.0, 0.0, 1.4), 0.0);
            p.settle(&w);
            p.update(
                DT,
                Intent {
                    direction: Vec3::Z,
                    jump,
                    ..Default::default()
                },
                &w,
            );
            run_for(&mut p, &w, 0.6, walk(Vec3::Z));
            assert!(
                !matches!(
                    p.state,
                    PlayerState::LedgeHang | PlayerState::Climb(_) | PlayerState::LedgePullup
                ),
                "{h} m: untagged wall must not be grabbed, got {:?}",
                p.state
            );
            assert!(p.pos.y < 0.5, "{h} m: stayed below, y={}", p.pos.y);

            let mut q = Player::new(Vec3::new(0.0, 0.0, 1.4), 0.0);
            q.grab_any = true;
            q.settle(&w);
            q.update(
                DT,
                Intent {
                    direction: Vec3::Z,
                    jump: true,
                    ..Default::default()
                },
                &w,
            );
            run_for(&mut q, &w, 0.3, walk(Vec3::Z));
            assert!(
                matches!(q.state, PlayerState::LedgeHang | PlayerState::Climb(_)),
                "{h} m: grab_any grabs, got {:?}",
                q.state
            );
        }
    }

    #[test]
    fn shimmy_holds_the_hang_clip() {
        assert_eq!(Motion::LedgeLeft.action_name(), "LEDGEHANG");
        assert_eq!(Motion::LedgeRight.action_name(), "LEDGEHANG");
    }

    #[test]
    fn climbs_over_a_thin_ladder_and_drops_on_the_far_side() {
        // A 1.75 m chain-link panel (ladder tag) at z = 2.0 with floor on both sides.
        let mut tris = floor(0.0);
        let (e, f) = (Vec3::new(-1.0, 0.0, 2.0), Vec3::new(1.0, 0.0, 2.0));
        let (g, h) = (Vec3::new(-1.0, 1.75, 2.0), Vec3::new(1.0, 1.75, 2.0));
        tris.push(Tri {
            a: e,
            b: g,
            c: f,
            n: Vec3::NEG_Z,
            surface_type: SURF_LADDER,
        });
        tris.push(Tri {
            a: f,
            b: g,
            c: h,
            n: Vec3::NEG_Z,
            surface_type: SURF_LADDER,
        });
        let w = CollisionWorld::from_tris(tris);
        let mut p = Player::new(Vec3::new(0.0, 0.0, 1.4), 0.0);
        p.settle(&w);
        let mut over = false;
        for _ in 0..240 {
            p.update(DT, walk(Vec3::Z), &w);
            if p.on_ground && p.pos.z > 2.3 && p.pos.y.abs() < 1e-3 {
                over = true;
                break;
            }
        }
        assert!(over, "over the fence: {} {:?}", p.pos, p.state);
    }

    #[test]
    fn sidle_ledge_forward_and_back_do_not_drop_him() {
        // Narrow ledge: floor only for x in [1.0, 2.0], wall at x = 2.0, a drop behind.
        let mut tris = vec![];
        let (a, b, c, d) = (
            Vec3::new(1.0, 0.0, -10.0),
            Vec3::new(2.0, 0.0, -10.0),
            Vec3::new(2.0, 0.0, 10.0),
            Vec3::new(1.0, 0.0, 10.0),
        );
        tris.push(Tri {
            a,
            b: d,
            c: b,
            n: Vec3::Y,
            surface_type: 0,
        });
        tris.push(Tri {
            a: b,
            b: d,
            c,
            n: Vec3::Y,
            surface_type: 0,
        });
        tris.extend(floor(-8.0));
        tris.extend(wall(2.0));
        let mut w = CollisionWorld::from_tris(tris);
        w.sidle_zones.push(crate::collide::SidleZone {
            min: Vec3::new(1.0, -0.5, -2.0),
            max: Vec3::new(2.2, 2.0, 2.0),
            wall_normal: Vec3::NEG_X,
        });
        let mut p = Player::new(Vec3::new(1.6, 0.0, 0.0), std::f32::consts::FRAC_PI_2);
        p.settle(&w);
        p.update(DT, Intent::default(), &w);
        assert_eq!(p.state, PlayerState::Sidle);
        for dir in [Vec3::X, Vec3::NEG_X] {
            run_for(&mut p, &w, 1.0, walk(dir));
            assert_eq!(p.state, PlayerState::Sidle, "pressing {dir}");
            assert!(p.pos.y > -0.1, "still on the ledge: {}", p.pos);
        }
        run_for(
            &mut p,
            &w,
            1.0,
            Intent {
                jump: true,
                ..Default::default()
            },
        );
        assert_eq!(
            p.state,
            PlayerState::Sidle,
            "jump does nothing while sidling"
        );
    }

    #[test]
    fn running_landing_keeps_moving_but_big_fall_roots_him() {
        let mut tris = floor(0.0);
        tris.extend(floor(-1.6).into_iter().map(|mut t| {
            t.a.z += 20.5;
            t.b.z += 20.5;
            t.c.z += 20.5;
            t
        }));
        let w = CollisionWorld::from_tris(tris);
        let mut p = Player::new(Vec3::new(0.0, 0.0, 8.0), 0.0);
        p.settle(&w);
        let run = Intent {
            direction: Vec3::Z,
            run: true,
            ..Default::default()
        };
        let mut landed_at = None;
        for i in 0..120 {
            p.update(DT, run, &w);
            if p.state == PlayerState::Landing && landed_at.is_none() {
                landed_at = Some((i, p.pos.z));
            }
        }
        let (_, z0) = landed_at.expect("lands after the 1.6 m drop");
        assert!(
            p.pos.z > z0 + 3.0,
            "kept running after landing: {} -> {}",
            z0,
            p.pos.z
        );
    }

    #[test]
    fn pushed_box_stops_at_a_wall() {
        let mut tris = floor(0.0);
        tris.extend(wall(2.0).into_iter().map(|mut t| {
            // turn the x = 2 wall into a z = 3 wall
            for v in [&mut t.a, &mut t.b, &mut t.c] {
                *v = Vec3::new(v.z, v.y, v.x + 1.0);
            }
            t.n = Vec3::NEG_Z;
            t
        }));
        let mut w = CollisionWorld::from_tris(tris);
        w.pushables.push(crate::collide::PushableBox::bare(
            Vec3::new(0.0, 0.5, 2.0),
            Vec3::splat(0.5),
        ));
        let mut p = Player::new(Vec3::new(0.0, 0.0, 1.0), 0.0);
        p.settle(&w);
        p.update_world(
            DT,
            Intent {
                interact: true,
                ..Default::default()
            },
            &mut w,
        );
        assert_eq!(p.state, PlayerState::PushPull);
        for _ in 0..180 {
            p.update_world(DT, walk(Vec3::Z), &mut w);
        }
        assert!(
            w.pushables[0].center.z <= 2.52,
            "box stopped at the wall: {}",
            w.pushables[0].center.z
        );
    }

    #[test]
    fn hard_fall_enters_fall_recover_landing() {
        let w = CollisionWorld::from_tris(floor(0.0));
        let mut p = Player::new(Vec3::new(0.0, 6.0, 0.0), 0.0);
        p.on_ground = false;
        p.fall_start_y = 6.0;
        let mut saw_recover = false;
        for _ in 0..120 {
            p.update(DT, Intent::default(), &w);
            if p.state == PlayerState::Landing && p.motion() == Motion::FallRecover {
                saw_recover = true;
            }
        }
        assert!(saw_recover, "should enter FallRecover on 6m drop");
        assert_eq!(p.state, PlayerState::Ground);
    }

    #[test]
    fn lethal_fall_respawns_at_spawn() {
        let mut tris = floor(0.0);
        tris.extend(floor(-15.0));
        // Spawn on upper floor at y=0, walk off edge onto y=-15? Easier: spawn at (5,0,0), drop from y=0 at x=20?
        // Actually: start at spawn (0, 0, 0) on floor(0), teleport player to (0, 14, 0) and fall to y=0 -> respawns at (0, 0, 0) in Ground!
        let w = CollisionWorld::from_tris(floor(0.0));
        let mut p = Player::new(Vec3::new(3.0, 0.0, 3.0), 0.0);
        p.pos = Vec3::new(0.0, 14.0, 0.0);
        p.fall_start_y = 14.0;
        p.on_ground = false;
        run_for(&mut p, &w, 2.5, Intent::default());
        assert!(
            (p.pos.x - 3.0).abs() < 1e-3 && (p.pos.z - 3.0).abs() < 1e-3,
            "respawned at spawn: {}",
            p.pos
        );
    }

    #[test]
    fn owns_cycles_charges_and_fires_gadgets() {
        let w = CollisionWorld::from_tris(floor(0.0));
        let mut p = Player::new(Vec3::ZERO, 0.0);
        p.settle(&w);
        assert_eq!(p.active_gadget(), None);
        p.sync_owned_gadgets(true, true, false, false);
        assert_eq!(p.active_gadget(), Some(GadgetKind::ChargeGlove));

        // Hold fire for 0.5s -> charges, then release -> fires charged ChargeGlove.
        run_for(
            &mut p,
            &w,
            0.5,
            Intent {
                fire: true,
                ..Default::default()
            },
        );
        assert!(p.charging);
        assert_eq!(p.motion(), Motion::ChargeBallPowerup);
        p.update(DT, Intent::default(), &w);
        let fired = p.take_fired().expect("should fire on release");
        assert_eq!(fired.kind, GadgetKind::ChargeGlove);
        assert!(fired.charged);
        assert_eq!(p.motion(), Motion::ChargeBallThrow);

        // Cycle to HavocGlove and fire.
        p.update(
            DT,
            Intent {
                cycle_gadget: true,
                ..Default::default()
            },
            &w,
        );
        assert_eq!(p.active_gadget(), Some(GadgetKind::HavocGlove));
        run_for(&mut p, &w, 0.25, Intent::default());
        p.update(
            DT,
            Intent {
                fire: true,
                ..Default::default()
            },
            &w,
        );
        let fired2 = p.take_fired().expect("havoc fires on press");
        assert_eq!(fired2.kind, GadgetKind::HavocGlove);
        assert_eq!(p.motion(), Motion::HavocClap);
    }

    #[test]
    fn damage_invuln_and_hit_reactions() {
        let w = CollisionWorld::from_tris(floor(0.0));
        let mut p = Player::new(Vec3::new(0.0, 0.2, 0.0), 0.0);
        p.update(DT, Intent::default(), &w);

        // Front hit -> ReactHit and 1.0s i-frame
        assert!(p.take_damage(20.0, Vec3::NEG_Z, false));
        assert_eq!(p.health, 80.0);
        assert_eq!(p.motion(), Motion::ReactHit);

        // Immediate second hit blocked by invulnerability
        assert!(!p.take_damage(20.0, Vec3::NEG_Z, false));
        assert_eq!(p.health, 80.0);

        // Wait out i-frame, then fatal shock -> ReactDie
        run_for(&mut p, &w, 1.1, Intent::default());
        assert!(p.take_damage(100.0, Vec3::Z, true));
        assert_eq!(p.health, 0.0);
        assert_eq!(p.motion(), Motion::ReactDie);
    }
}
