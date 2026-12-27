use std::collections::{BTreeMap, HashSet};

use crate::commands::{self, CmdTarget, Command, EventBlock, Interactable};
use crate::game_state::GameState;
use crate::natives::{Confidence, Host, NativeSig, RetType};
use crate::{ScriptWorld, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImplKind {
    Real,
    Stub,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SlaveLink {
    pub target_name: String,
    pub offset: [f32; 3],
    pub rot_offset: [f32; 3],
    pub lock_orient: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PathFollowerState {
    pub path_handle: u32,
    pub distance: f32,
    pub current_speed: f32,
    pub target_speed: f32,
    pub running: bool,
}

#[derive(Debug, Clone)]
pub struct ActorState {
    pub name: String,
    pub position: [f32; 3],
    pub facing: [f32; 3],
    pub hidden: bool,
    pub dead: bool,
    pub collision_enabled: bool,
    pub active: bool,
    pub current_action: Option<String>,
    pub current_motion: Option<String>,
    pub action_start_time: f32,
    pub params: BTreeMap<String, Value>,
    pub move_target: Option<([f32; 3], [f32; 3], f32, f32)>,
    pub vel: [f32; 3],
    pub vel_gravity: f32,
    pub vel_relative: bool,
    /// Rotation relative to the placed pose (radians; what the renderer applies about the
    /// actor's base position). `rot[1]` is added to [`Self::base_yaw`] for world yaw.
    pub rot: [f32; 3],
    /// World yaw of the placed pose (from the `0x60` node matrix); 0 for actors without one.
    pub base_yaw: f32,
    pub ang_vel: [f32; 3],
    pub rot_target: Option<([f32; 3], [f32; 3], f32, f32)>,
    pub slave_to: Option<SlaveLink>,
    pub health: f32,
    pub max_health: f32,
    pub invulnerable_timer: f32,
    pub ai: AiState,
    /// Actions started with `StartAction` that are still running (see [`RunningAction`]).
    pub running_actions: Vec<RunningAction>,
    /// `RegisterActionAnim(action, group, _, motion, _)`: lower-case action -> (group, motion).
    pub action_anims: BTreeMap<String, (String, String)>,
    /// When the motion started by the last `StartAction` / `StartMotion` ends (`MotionEnded`).
    /// `None` until the script starts one: `MotionEnded` then reports "ended".
    pub motion_ends_at: Option<f32>,
    /// The motion each channel (`MotionEnded`'s layer, see [`motion_channel`]) was last
    /// started with by `StartMotion`. Channel 0 falls back to [`Self::motion_ends_at`] after
    /// `StartAction`.
    pub channel_motions: BTreeMap<u32, ChannelMotion>,
    /// `ActorSetVelocity` / `ActorGetVelocity` (Wilbur.exe `actor+0x94`). The viewer moves the
    /// actor by it (see [`ActorState::velocity_controller`]).
    pub script_vel: [f32; 3],
    /// `VelocityController` is attached and active: it adds gravity while the actor is off the
    /// ground and moves it by `script_vel` (`0x5edb50`).
    pub velocity_controller: bool,
    /// `GroundFollower` is attached and active: landing zeroes the vertical velocity and sets
    /// the `onGround` property (`0x5eaea0`).
    pub ground_follower: bool,
    /// `ActorScale` / `ActorGetScale` (Wilbur.exe `actor+0xb8`). Stored only; not rendered.
    pub scale: [f32; 3],
    /// `AiCbTargets` component (`AicbtAddTarget` / `AicbtRemoveTarget` / `AicbtReset`):
    /// target handles; adding one already listed does nothing (Wilbur.exe `0x45ad40`).
    pub cb_targets: Vec<u32>,
    /// `SniperAntController` hover points (`SniperAntHoverPoint`, Wilbur.exe `0x450ea0`):
    /// (point, value compared with the squared XZ distance), at most 5.
    pub hover_points: Vec<([f32; 3], f32)>,
    /// Hover point selected by `SniperAntMoveToId`.
    pub hover_index: i32,
    /// Bounding-box change from an `overrideOBB` command.
    pub obb_override: Option<ObbOverride>,
}

/// `overrideOBB` `.AP` command: per-axis box size (replaced, or multiplied) and box centre.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ObbOverride {
    pub multiply: bool,
    pub size: [Option<f32>; 3],
    /// Centre relative to the actor.
    pub center: Option<[f32; 3]>,
}

/// Guessed: where AI shots leave an actor, above its feet. The meatball cannon's `gun` bone is
/// 0.614 m up.
const AI_MUZZLE_HEIGHT: f32 = 0.6;

/// What Wilbur.exe broadcasts once the player closes the last help page of a `Tutorial`
/// (names at 0x42e346, pages at 0x42ec5a). The port shows no help pages, so they count as read
/// at once; `a1_robinson.sx` only starts the cannon challenge on `LevelDodgeTutorialDone`.
fn tutorial_done_message(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "dodgeleft" => Some("LevelDodgeTutorialDone"),
        "chargeball" | "hamsterball" => Some("TutorialDone"),
        "quickswap" => Some("QuickSwapTutorialDone"),
        "pizmodig2" => Some("PismoTutorialDone"),
        _ => None,
    }
}

impl ObbOverride {
    /// Applies the change to a box given relative to the actor.
    pub fn apply(&self, min: [f32; 3], max: [f32; 3]) -> ([f32; 3], [f32; 3]) {
        let (mut lo, mut hi) = (min, max);
        for i in 0..3 {
            let old = max[i] - min[i];
            let size = match self.size[i] {
                Some(v) if self.multiply => old * v,
                Some(v) => v,
                None => old,
            };
            let c = self.center.map_or((min[i] + max[i]) * 0.5, |c| c[i]);
            (lo[i], hi[i]) = (c - size * 0.5, c + size * 0.5);
        }
        (lo, hi)
    }
}

/// Stand-in for the game's action layer. In the game an action runs in the actor's
/// animation script (`.AP` `anim1=characters\*.sx`), which ends it with `EndAction` once its
/// motion finishes. We don't run animation scripts yet, so an action counts as in progress
/// until its clip's length has passed (the viewer sets [`Self::ends_at`] from the clip it
/// plays), or `EndAction` / `EndGroupActions` ends it.
#[derive(Debug, Clone, PartialEq)]
pub struct RunningAction {
    /// Lower-case action name.
    pub name: String,
    /// Lower-case group from `RegisterActionAnim` (`""` if the action was never registered).
    pub group: String,
    pub ends_at: f32,
}

/// `AiwCreateAoe` radius and damage for an AOE name with no `weapons.lib` record. Guesses.
pub const AOE_FALLBACK_RADIUS: f32 = 2.0;
pub const AOE_FALLBACK_DAMAGE: f32 = 20.0;

/// How long an action with no known clip stays in progress, in seconds. Guess.
pub const DEFAULT_ACTION_SECONDS: f32 = 0.5;

/// Bits of `StartMotion`'s flag word (third argument) that the per-frame motion update acts on
/// (Wilbur.exe `0x4d2ae0` -> `0xf9a640`, `0x4d2ef0`, `0x4d3010`, `0x4d2fd0`).
pub mod motion_flags {
    /// Bit 2: at the end of the clip, fire its events and blend the channel out over 1/6 s.
    pub const ONCE: u32 = 0x4;
    /// Bit 6: at the end of the clip, wrap the time by one clip length (loop).
    pub const LOOP: u32 = 0x40;
    /// Bit 11: the time is not advanced (set from outside); `MotionEnded` stays 0.
    pub const TIME_SET: u32 = 0x800;
    /// Bit 13: hold at the end; the clip only counts as ended 1/30 s after its length.
    pub const HOLD: u32 = 0x2000;
    /// Blend-out time of [`ONCE`] (the `0x3e2aaaab` passed to `0x4d2a30`).
    pub const BLEND_OUT_SECONDS: f32 = 1.0 / 6.0;
}

/// A motion started on one channel by `StartMotion`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelMotion {
    pub start: f32,
    pub flags: u32,
    /// Clip length in seconds, once the viewer knows it (`DEFAULT_ACTION_SECONDS` until then).
    pub length: Option<f32>,
}

impl ChannelMotion {
    /// When it counts as ended (`f32::INFINITY` for never); see [`motion_end_time`].
    pub fn end(&self) -> f32 {
        let length = self.length.unwrap_or(DEFAULT_ACTION_SECONDS);
        motion_end_time(self.start, length, self.flags).unwrap_or(f32::INFINITY)
    }
}

/// Channel (layer) a `StartMotion` flag word selects: Wilbur.exe `0x4d2db0` -> `0x40e030`,
/// an exact match on `flags & 0x1f830100` (two channel bits together select channel 0).
pub fn motion_channel(flags: u32) -> u32 {
    match flags & 0x1f83_0100 {
        0x100 => 1,
        0x1_0000 => 2,
        0x2_0000 => 3,
        0x80_0000 => 4,
        0x100_0000 => 5,
        0x200_0000 => 6,
        0x400_0000 => 7,
        0x800_0000 => 8,
        0x1000_0000 => 9,
        _ => 0,
    }
}

/// When a motion of `length` seconds started at `start` with `flags` counts as ended
/// (Wilbur.exe `0x4d3010`: `time > length`, plus 1/30 s with [`motion_flags::HOLD`]).
/// `None` when it never ends: a looping clip wraps in the same update that would see the end,
/// and a [`motion_flags::TIME_SET`] clip is never "ended".
pub fn motion_end_time(start: f32, length: f32, flags: u32) -> Option<f32> {
    if flags & (motion_flags::LOOP | motion_flags::TIME_SET) != 0 {
        return None;
    }
    let hold = if flags & motion_flags::HOLD != 0 {
        1.0 / 30.0
    } else {
        0.0
    };
    Some(start + length + hold)
}

/// Eye-point offsets of `AiPerception` (Wilbur.exe `0x54a640`): six per side, cycled by the
/// sight scan so that a partly hidden target is found within a few scans.
const SELF_EYE_OFFSETS: [[f32; 3]; 6] = [
    [0.0, 0.0, 0.0],
    [0.0, 0.1, 0.0],
    [0.1, 0.0, 0.0],
    [-0.1, 0.0, 0.0],
    [0.1, -0.1, 0.0],
    [-0.1, -0.1, 0.0],
];
const TARGET_EYE_OFFSETS: [[f32; 3]; 6] = [
    [0.0, 0.0, 0.0],
    [0.0, 0.4, 0.0],
    [0.3, 0.0, 0.0],
    [-0.3, 0.0, 0.0],
    [0.3, -0.4, 0.0],
    [-0.3, -0.4, 0.0],
];
/// Height above the feet where the eye-point offsets start. The exe adds them to `actor+0xac`,
/// which we haven't identified. Guess.
const EYE_HEIGHT: f32 = 0.8;

/// `_stricmp`: compares ASCII-lower-cased bytes; the sign of the first difference.
fn stricmp(a: &str, b: &str) -> i32 {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).map_or(0, u8::to_ascii_lowercase);
        let y = b.get(i).map_or(0, u8::to_ascii_lowercase);
        if x != y {
            return i32::from(x) - i32::from(y);
        }
    }
    0
}

fn dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
}

#[derive(Debug, Clone)]
pub struct AiState {
    pub alert: i32,
    pub perception_deactive: bool,
    pub visual_radius_idle: f32,
    pub visual_radius_alert: f32,
    pub hearing_radius: f32,
    pub min_aggro_radius: f32,
    pub fov_cos_idle: f32,
    pub fov_cos_alert: f32,
    /// The actor the perception last spotted (`AiPerception+0x128`); 0 after a reset.
    pub target_handle: u32,
    /// Whether the target is in sight (`+0x11c`), kept by the per-frame perception update.
    pub in_sight: bool,
    /// The actor has an `AiPerception` component. We switch it on at the first `Aip*` call.
    pub has_perception: bool,
    /// Stimulus A (`+0x12c` time, `+0x144` point): the last sighting.
    pub sight_stim: Option<(f32, [f32; 3])>,
    /// Stimulus B (`+0x130`, `+0x150`): heard shots, teammate alerts, `GiveAvatarPosition`,
    /// `born_knowing`.
    pub other_stim: Option<(f32, [f32; 3])>,
    /// Seconds to the next full sight scan (`+0x208`; scans run every 0.1 s).
    pub scan_timer: f32,
    /// Which of the six eye-point offsets the next scan uses (`+0x16c`).
    pub eye_index: usize,
    /// `AttackForce` target (`+0x218`): scanned instead of Wilbur.
    pub forced_target: u32,
    pub last_collision_time: f32,
    pub last_enemy_collision_time: f32,
    /// Whether the actor touched Wilbur last frame: contact is counted once when it starts.
    pub touching_enemy: bool,
    pub nav_mode: i32,
    pub nav_speed: f32,
    pub non_stop_wander: bool,
    pub start_pos: Option<[f32; 3]>,
    pub navmesh_active: bool,
    pub nav_target: Option<[f32; 3]>,
    pub nav_target_actor: Option<u32>,
    pub goal_range: f32,
    pub waypoint_range: f32,
    pub terrain_collisions: bool,
    /// The actor's script drives an AI body (`Aib*` or `AicSetTerrainCollisions`): ants,
    /// hoplights, sentries, bugs, bots... Such actors are solid to Wilbur and each other.
    pub has_body: bool,
    pub body_deactive: bool,
    /// `AiBodyControl`'s active flag (`AibSetDeactive(0)` sets it; Wilbur.exe `0x549170`). An
    /// active body with no turn command faces its perception target while not moving forward
    /// (R1 K4b, `0x5493d0`).
    pub body_turning: bool,
    /// Turn rate of the navmesh follower (guessed rad/s; set by `SetGroundMaxTurnSpeed`).
    pub turn_speed: f32,
    /// `SimpleGroundController` turn clamp in rad/s (axis 3, default ±1200 from `0x5d0dc0`):
    /// the rate of body turns. 1200 rad/s lands on the heading within one frame.
    pub max_turn_speed: f32,
    /// The explicit `AiBodyControl` turn command (`AibTurnToPoint` / `AibTurnAtSpeed`).
    pub body_turn: BodyTurn,
    /// `max_turn_speed` before `AibTurnAtSpeed` raised it; restored when the turn ends.
    pub saved_max_turn: Option<f32>,
    /// The point a `MoveToPoint` move faces: Wilbur.exe's move method (`0x5d1a70`) ends with
    /// a face-point call at full turn input, so a moving actor turns toward where it goes.
    pub move_face: Option<[f32; 3]>,
    /// `SimpleGroundController` limits (Wilbur.exe, R1 K4b): the forward and side inputs are
    /// clamped to ±these; defaults 5 / 5 / 5 from the constructor at `0x5d0dc0`.
    pub max_forward_speed: f32,
    pub max_side_speed: f32,
    pub max_speed: f32,
    pub move_forward_speed: f32,
    pub weapons: Vec<String>,
    pub selected_weapon: Option<String>,
    pub weapon_control_enabled: bool,
    pub fire_rounds: i32,
    pub fire_at_will: bool,
    pub fire_cooldown: f32,
    pub weapon_target_actor: Option<u32>,
    pub weapon_target_offset: [f32; 3],
    pub weapon_target_pos: Option<[f32; 3]>,
    pub spy_text: String,
}

/// An explicit `AiBodyControl` turn (Wilbur.exe R1 K4b).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum BodyTurn {
    #[default]
    None,
    /// `AibTurnToPoint`: face the point at the ground controller's max turn speed; done when
    /// the heading is reached.
    ToPoint([f32; 3]),
    /// `AibTurnAtSpeed(v)`: spin at v rad/s (positive = towards +X from +Z) until
    /// `AibStopTurning`.
    AtSpeed(f32),
}

impl Default for AiState {
    fn default() -> Self {
        Self {
            alert: 0,
            perception_deactive: false,
            // `AiPerception` defaults (Wilbur.exe `0x54a640`, stored squared there: 800, 1600,
            // 400, 0.1; both FOV thresholds -1, i.e. all round).
            visual_radius_idle: 800f32.sqrt(),
            visual_radius_alert: 40.0,
            hearing_radius: 20.0,
            min_aggro_radius: 0.1f32.sqrt(),
            fov_cos_idle: -1.0,
            fov_cos_alert: -1.0,
            target_handle: 0,
            in_sight: false,
            has_perception: false,
            sight_stim: None,
            other_stim: None,
            scan_timer: 0.0,
            eye_index: 0,
            forced_target: 0,
            last_collision_time: 0.0,
            last_enemy_collision_time: 0.0,
            touching_enemy: false,
            nav_mode: 0,
            nav_speed: 0.0,
            non_stop_wander: false,
            start_pos: None,
            navmesh_active: false,
            nav_target: None,
            nav_target_actor: None,
            goal_range: 1.0,     // guessed default
            waypoint_range: 1.0, // guessed default
            terrain_collisions: true,
            has_body: false,
            body_deactive: false,
            body_turning: false,
            turn_speed: 6.0, // guessed rad/s
            max_turn_speed: 1200.0,
            body_turn: BodyTurn::None,
            saved_max_turn: None,
            move_face: None,
            max_forward_speed: 5.0,
            max_side_speed: 5.0,
            max_speed: 5.0,
            move_forward_speed: 0.0,
            weapons: Vec::new(),
            selected_weapon: None,
            weapon_control_enabled: false,
            fire_rounds: 0,
            fire_at_will: false,
            fire_cooldown: 0.0,
            weapon_target_actor: None,
            weapon_target_offset: [0.0; 3],
            weapon_target_pos: None,
            spy_text: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MunitionImpact {
    pub four_cc: String,
    pub point: [f32; 3],
    pub from_dir: [f32; 3],
    pub damage: f32,
    pub hit_reaction: i32,
    /// Actor that caused the impact (Wilbur for his gadgets).
    pub sender: u32,
}

impl ActorState {
    /// Moves an airborne actor, or one its `VelocityController` drives, for `dt`: gravity
    /// (property `gravity`, default -22: `0x547216`), then position (`0x5edb50`,
    /// `0x5d1a12`), then landing on `floor` (`0x5eaea0`). `SimpleGroundController` sets the
    /// horizontal velocity from its own inputs, so only the vertical part counts without a
    /// `VelocityController`. 🔍 Any upward velocity leaves the ground; the exe has an escape
    /// speed (`GroundFollower_SetGroundEscapeVelocity`) whose default isn't read.
    pub fn step_velocity(&mut self, dt: f32, floor: f32) {
        const DEFAULT_GRAVITY: f32 = -22.0;
        let mut grounded = self.on_ground() && self.script_vel[1] <= 0.0;
        if !grounded {
            let gravity = self.params.get("gravity").map(parse_param_float);
            self.script_vel[1] += gravity.unwrap_or(DEFAULT_GRAVITY) * dt;
        }
        let v = self.script_vel;
        if self.velocity_controller {
            self.position[0] += v[0] * dt;
            self.position[2] += v[2] * dt;
        }
        self.position[1] += v[1] * dt;
        if v[1] <= 0.0 && self.position[1] <= floor {
            self.position[1] = floor;
            self.script_vel[1] = 0.0;
            grounded = true;
        }
        self.params
            .insert("onground".into(), Value::Int(i32::from(grounded)));
    }

    /// The `onGround` property (off until the first landing: `0x5e90c0`).
    pub fn on_ground(&self) -> bool {
        self.params
            .get("onground")
            .is_some_and(|v| parse_param_int(v) != 0)
    }

    pub fn new(name: impl Into<String>, position: [f32; 3]) -> Self {
        Self {
            name: name.into(),
            position,
            facing: [0.0, 0.0, 1.0],
            hidden: false,
            dead: false,
            collision_enabled: true,
            active: true,
            current_action: None,
            current_motion: None,
            action_start_time: 0.0,
            params: BTreeMap::new(),
            move_target: None,
            vel: [0.0; 3],
            vel_gravity: 0.0,
            vel_relative: false,
            rot: [0.0; 3],
            base_yaw: 0.0,
            ang_vel: [0.0; 3],
            rot_target: None,
            slave_to: None,
            health: 100.0,
            max_health: 100.0,
            invulnerable_timer: 0.0,
            ai: AiState::default(),
            running_actions: Vec::new(),
            action_anims: BTreeMap::new(),
            motion_ends_at: None,
            channel_motions: BTreeMap::new(),
            script_vel: [0.0; 3],
            velocity_controller: false,
            ground_follower: false,
            scale: [1.0; 3],
            cb_targets: Vec::new(),
            hover_points: Vec::new(),
            hover_index: 0,
            obb_override: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum HostAction {
    RouteMessage {
        actor: u32,
        msg: String,
        function: String,
    },
    SendToActor {
        target: u32,
        sender: u32,
        msg: String,
        data: Value,
    },
    SendToAll {
        sender: u32,
        msg: String,
        data: Value,
    },
    PlaySfx {
        caller: u32,
        name: String,
    },
    StopSfx {
        caller: u32,
        name: String,
    },
    SetSfxVolume {
        name: String,
        volume: f32,
    },
    StopAllSfx,
    /// `EnableCollisionLayer` / `DisableCollisionLayer(layer)` (`collisiontoggle.sx`): turn a
    /// `.dbl` `0x280` collision object (by slot, `ai/nLayer`) on or off.
    CollisionLayer {
        layer: u32,
        on: bool,
    },
    PlayCutScene {
        name: String,
    },
    /// `TriggerAnimatedInstance(reset, immediate)` from `animatedinstancecontrol.sx`: run a
    /// driven-key driver (`.dbl` `0x9A`) using the caller's `ai/driver_*` parameters.
    TriggerAnimatedInstance {
        actor: u32,
        /// `ai/instanceName`: the animated hierarchy's root node.
        instance: String,
        /// `ai/driver_name` (e.g. `fall1`); empty for the `return_to_zero` resets.
        driver: String,
        /// Seconds to go from `start` to `end`.
        duration: f32,
        start: f32,
        end: f32,
        /// `ai/driver_start_end_times`: use `start`/`end`. When false (24 controllers, which
        /// give no values) the driver plays over its curves' whole key range.
        start_end_times: bool,
        /// `ai/driver_type`: `oneshot`, `oneshotanddone`, `loop`.
        kind: String,
        /// `ai/driver_action`: `start` or `return_to_zero`.
        action: String,
        /// First argument: put the instance back to its rest pose.
        reset: bool,
        /// Second argument: jump straight to the end (checkpoint restore).
        immediate: bool,
    },
    ParticleEffectCreate {
        name: String,
        pos: [f32; 3],
    },
    ParticleEmitterCreate {
        handle: u32,
        name: String,
        pos: [f32; 3],
        lod_override: Option<f32>,
        /// Name of the actor the emitter was created from (`ParticleEmitterCreateFromActor*`).
        actor_name: Option<String>,
    },
    ParticleEmitterActive {
        handle: u32,
        active: bool,
    },
    ParticleEmitterSetPosition {
        handle: u32,
        pos: [f32; 3],
    },
    ParticleEmitterKill {
        handle: u32,
    },
    Speak {
        actor: u32,
        line: String,
    },
    StartAction {
        actor: u32,
        action: String,
    },
    StartMotion {
        actor: u32,
        motion: String,
        /// The flag word (third argument); see [`motion_flags`].
        flags: u32,
    },
    LoadMotion {
        actor: u32,
        mdb_path: String,
    },
    ActorHidden {
        actor: u32,
        hidden: bool,
    },
    ActorCollision {
        actor: u32,
        enabled: bool,
    },
    ActorActive {
        actor: u32,
        active: bool,
    },
    ActorMoved {
        actor: u32,
        position: [f32; 3],
    },
    ActorRotated {
        actor: u32,
        rot: [f32; 3],
    },
    SetWarpPoint {
        warp_name: String,
    },
    SwitchLevel {
        level: String,
    },
    HealthChanged {
        actor: u32,
        health: f32,
        max_health: f32,
    },
    ActorDied {
        actor: u32,
    },
    SetCheckpoint {
        pos: [f32; 3],
        /// World yaw to come back facing, when the checkpoint gives one.
        yaw: Option<f32>,
    },
    /// `InstanceSetAlpha`: fades a placed level instance (1 = as drawn).
    InstanceAlpha {
        actor: u32,
        alpha: f32,
    },
    /// The engine's own message `ResetAnimationDrivers`: every driven-key driver under this
    /// scene node goes back to its start.
    ResetAnimationDrivers {
        node: String,
    },
    SpawnPickups {
        actor: u32,
        position: [f32; 3],
        model: String,
        pickup_type: String,
        /// Inventory name, when the command gives one; else it follows from the model.
        item: Option<String>,
        /// How many each pickup is worth.
        amount: i32,
        /// They fly to Wilbur when he is near.
        magnetize: bool,
        count: usize,
    },
    ChangeMusic {
        track: String,
        looped: bool,
        queued: bool,
        fade_out: f32,
        fade_in: f32,
    },
    TeleportAvatar {
        pos: [f32; 3],
        yaw: f32,
    },
    SetPathCam {
        caller: u32,
        path_name: Option<String>,
        target_actor: Option<u32>,
        target_point: Option<[f32; 3]>,
        time_active: Option<f32>,
    },
    /// `ActorActivatePathFollowerCam(actor)`: a `pathfollowercam.sx` camera takes over.
    ActivatePathCam {
        actor: u32,
    },
    /// `ActorDeactivatePathFollowerCam(actor)`: it hands the view back.
    DeactivatePathCam {
        actor: u32,
    },
    SetMainCamera {
        name: String,
    },
    SetGeneralCam {
        eye: [f32; 3],
        target: [f32; 3],
    },
    SetBossCamTarget {
        target: u32,
    },
    AiWeaponFire {
        owner: u32,
        origin: [f32; 3],
        dir: [f32; 3],
        weapon: String,
    },
    AiAoe {
        owner: u32,
        pos: [f32; 3],
        radius: f32,
        damage: f32,
        hit_reaction: i32,
        particle: String,
        sound: String,
    },
    SetBossCamDistance {
        distance: f32,
    },
    CameraShake {
        duration: f32,
        amplitude: f32,
        frequency: f32,
        axes: [f32; 3],
    },
    SpawnScriptActor {
        handle: u32,
        name: String,
        ai_script: String,
        mdb_path: String,
        pos: [f32; 3],
        yaw: f32,
    },
}

struct LosChecker(Box<dyn Fn([f32; 3], [f32; 3]) -> bool + Send + Sync>);

/// Height of the first static collision surface straight below a point, if any.
struct GroundChecker(Box<dyn Fn([f32; 3]) -> Option<f32> + Send + Sync>);

impl std::fmt::Debug for GroundChecker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GroundChecker(..)")
    }
}

impl std::fmt::Debug for LosChecker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LosChecker(..)")
    }
}

/// Guess: how far (m, horizontal) a camera bot's spotlight catches Wilbur.
const SPOTLIGHT_RANGE: f32 = 6.0;

/// Real-world simulation host implementing time, RNG, sprintf, Vector3 math,
/// persistent globals, parameters, actor positions/visibility, and message routing.
#[derive(Debug)]
pub struct WorldHost {
    pub time: f32,
    pub last_dt: f32,
    rng_state: u64,
    /// Script float arrays (`ArrayCreate`..): id -> values; ids start at 1.
    arrays: BTreeMap<i32, Vec<f32>>,
    next_array: i32,
    /// Script hash tables (`HashCreate`..): id -> string key -> float; ids start at 1.
    hashes: BTreeMap<i32, BTreeMap<String, f32>>,
    next_hash: i32,
    pub world_name: String,
    pub avatar_handle: u32,
    pub game_state: GameState,
    pub params: BTreeMap<String, Value>,
    pub actors: BTreeMap<u32, ActorState>,
    pub name_to_handle: BTreeMap<String, u32>,
    pub trigger_occupants: BTreeMap<u32, Vec<u32>>,
    pub pending_actions: Vec<HostAction>,
    pub real_calls: usize,
    pub stub_calls: usize,
    pub unknown_calls: usize,
    pub parm_hits: usize,
    pub parm_misses: usize,
    pub calls_by_name: BTreeMap<String, (ImplKind, usize)>,
    /// Interactable components from `.AP` (`AddComponent_Interactable=True`), by actor.
    pub interactables: BTreeMap<u32, Interactable>,
    pub events: BTreeMap<u32, Vec<EventBlock>>,
    /// `.AP` commands waiting for their `commandDelay`: (seconds left, owner, triggering actor).
    pub delayed_commands: Vec<(f32, u32, u32, Command)>,
    /// Name of the last checkpoint a `checkpointStart` command began, lower-case.
    pub checkpoint: String,
    /// Checkpoints left behind: their objects stay as they are when Wilbur dies.
    pub checkpoints_finished: HashSet<String>,
    /// Every actor as the level placed it, for [`WorldHost::reset_to_checkpoint`].
    placed: BTreeMap<u32, ActorState>,
    /// How often each `.AP` command type ran (`sendMsg`, `kill`, ...) and how often a type had
    /// no implementation yet (`unhandled:<type>`).
    pub command_counts: BTreeMap<String, usize>,
    /// Every message sent so far (lower-case) with the order it was last sent in.
    pub seen_messages: BTreeMap<String, u64>,
    message_serial: u64,
    teleporter_actor: Option<u32>,
    teleporter_selected: i32,
    teleporter_items: Vec<(String, i32, bool)>,
    pub teleporter_dest_override: Option<String>,
    active_screen: Option<(String, u8)>,
    pub paths: Vec<mtr_formats::campath::PathSpline>,
    pub path_followers: BTreeMap<u32, PathFollowerState>,
    pub camera_eye: [f32; 3],
    pub camera_target: [f32; 3],
    pub camera_facing: [f32; 3],
    pub cutscene_playing: bool,
    /// Messages for everyone, to be sent once no cutscene plays.
    pub after_cutscene: Vec<String>,
    /// The host plays cutscenes and clears `cutscene_playing` when they end (the viewer does,
    /// `mtr vm scan` doesn't).
    pub cutscene_player: bool,
    particle_emitters: BTreeMap<u32, (bool, f32)>,
    next_particle_handle: u32,
    pub target_locked: bool,
    munition_impacts: BTreeMap<i32, MunitionImpact>,
    next_impact_id: i32,
    los_checker: Option<LosChecker>,
    ground_checker: Option<GroundChecker>,
    pub nav_world: crate::nav::NavWorld,
    pub weapon_lib: Option<mtr_formats::varlib::VarLib>,
    pub named_points: BTreeMap<String, [f32; 3]>,
    vector_lists: BTreeMap<i32, Vec<[f32; 3]>>,
    next_vector_list: i32,
    actor_lists: BTreeMap<u32, Vec<u32>>,
    next_spawn_handle: u32,
    /// Copies made by `ActorGetParamaterSetCopy`, by the handle scripts hold.
    param_sets: BTreeMap<u32, BTreeMap<String, Value>>,
}

pub fn four_cc_int(s: &str) -> i32 {
    let b = s.as_bytes();
    let mut fcc = [0u8; 4];
    for (i, dst) in fcc.iter_mut().enumerate() {
        if let Some(&ch) = b.get(i) {
            *dst = ch;
        }
    }
    i32::from_le_bytes(fcc)
}

impl Default for WorldHost {
    fn default() -> Self {
        Self::new("a1_robinson")
    }
}

impl WorldHost {
    pub fn new(world_name: impl Into<String>) -> Self {
        Self {
            time: 0.0,
            last_dt: 1.0 / 30.0,
            rng_state: 0x9E37_79B9_7F4A_7C15,
            arrays: BTreeMap::new(),
            next_array: 1,
            hashes: BTreeMap::new(),
            next_hash: 1,
            world_name: world_name.into(),
            avatar_handle: 0,
            game_state: GameState::new(),
            params: BTreeMap::new(),
            actors: BTreeMap::new(),
            name_to_handle: BTreeMap::new(),
            trigger_occupants: BTreeMap::new(),
            pending_actions: Vec::new(),
            real_calls: 0,
            stub_calls: 0,
            unknown_calls: 0,
            parm_hits: 0,
            parm_misses: 0,
            calls_by_name: BTreeMap::new(),
            interactables: BTreeMap::new(),
            events: BTreeMap::new(),
            delayed_commands: Vec::new(),
            checkpoint: String::new(),
            checkpoints_finished: HashSet::new(),
            placed: BTreeMap::new(),
            command_counts: BTreeMap::new(),
            seen_messages: BTreeMap::new(),
            message_serial: 0,
            teleporter_actor: None,
            teleporter_selected: 0,
            teleporter_items: Vec::new(),
            teleporter_dest_override: None,
            active_screen: None,
            paths: Vec::new(),
            path_followers: BTreeMap::new(),
            camera_eye: [0.0, 2.0, -3.5],
            camera_target: [0.0, 1.0, 0.0],
            camera_facing: [0.0, 0.0, 1.0],
            cutscene_playing: false,
            after_cutscene: Vec::new(),
            cutscene_player: false,
            particle_emitters: BTreeMap::new(),
            next_particle_handle: 1,
            target_locked: false,
            munition_impacts: BTreeMap::new(),
            next_impact_id: 1,
            los_checker: None,
            ground_checker: None,
            nav_world: crate::nav::NavWorld::default(),
            weapon_lib: None,
            named_points: BTreeMap::new(),
            vector_lists: BTreeMap::new(),
            next_vector_list: 1,
            actor_lists: BTreeMap::new(),
            next_spawn_handle: 200_000,
            param_sets: BTreeMap::new(),
        }
    }

    pub fn set_los_checker<F>(&mut self, f: F)
    where
        F: Fn([f32; 3], [f32; 3]) -> bool + Send + Sync + 'static,
    {
        self.los_checker = Some(LosChecker(Box::new(f)));
    }

    fn spotlight_sees_avatar(&self, bot: u32) -> bool {
        let (Some(bot), Some(av)) = (self.actors.get(&bot), self.actors.get(&self.avatar_handle))
        else {
            return false;
        };
        let (b, a) = (bot.position, av.position);
        (a[0] - b[0]).hypot(a[2] - b[2]) <= SPOTLIGHT_RANGE
            && self.check_los(b, [a[0], a[1] + 1.0, a[2]])
    }

    /// Sets the downward ray used by `GetGroundHeightBelowPointExclude` (the viewer passes
    /// its collision world; without one the native returns the point's own height).
    pub fn set_ground_checker<F>(&mut self, f: F)
    where
        F: Fn([f32; 3]) -> Option<f32> + Send + Sync + 'static,
    {
        self.ground_checker = Some(GroundChecker(Box::new(f)));
    }

    pub fn check_los(&self, from: [f32; 3], to: [f32; 3]) -> bool {
        self.los_checker.as_ref().is_none_or(|f| (f.0)(from, to))
    }

    fn spawn_from_prefix(
        &mut self,
        spawner_h: u32,
        prefix: &str,
        pos: [f32; 3],
        yaw: f32,
        inst_name: &str,
    ) -> u32 {
        let Some(spawner_params) = self.actors.get(&spawner_h).map(|a| a.params.clone()) else {
            return 0;
        };
        let mut child_params = BTreeMap::new();
        for (k, v) in &spawner_params {
            if let Some(rest) = k.strip_prefix(prefix) {
                child_params.insert(rest.to_string(), v.clone());
            }
        }
        self.spawn_with_params(child_params, pos, yaw, inst_name)
    }

    /// Creates an actor from the parameter set `set` (0 or unknown set: no actor).
    fn spawn_from_param_set(&mut self, args: &[Value], inst_name: &str) -> u32 {
        let set = args.first().map(Value::as_handle).unwrap_or(0);
        let Some(params) = self.param_sets.get(&set).cloned() else {
            return 0;
        };
        let yaw = args.get(5).map(Value::as_f32).unwrap_or(0.0);
        self.spawn_with_params(params, read_vec3(args, 2), yaw, inst_name)
    }

    /// Creates an actor with `child_params` and asks the viewer to start its `ai` script.
    fn spawn_with_params(
        &mut self,
        child_params: BTreeMap<String, Value>,
        pos: [f32; 3],
        yaw: f32,
        inst_name: &str,
    ) -> u32 {
        let ai_script = child_params
            .get("ai")
            .map(Value::as_str)
            .unwrap_or_default();
        if ai_script.is_empty() {
            return 0;
        }
        let mdb_path = child_params
            .get("mdb1")
            .or_else(|| child_params.get("model_name"))
            .map(Value::as_str)
            .unwrap_or_default();
        let h = self.next_spawn_handle;
        self.next_spawn_handle += 1;
        let name = if inst_name.is_empty() {
            format!("spawn_{h}")
        } else {
            inst_name.to_owned()
        };
        self.register_actor(h, &name, pos);
        if let Some(a) = self.actors.get_mut(&h) {
            a.params = child_params;
            a.base_yaw = yaw;
            a.facing = [yaw.sin(), 0.0, yaw.cos()];
        }
        self.pending_actions.push(HostAction::SpawnScriptActor {
            handle: h,
            name: name.clone(),
            ai_script: ai_script.clone(),
            mdb_path: mdb_path.clone(),
            pos,
            yaw,
        });
        h
    }

    fn set_component_active(&mut self, h: u32, component: &str, on: bool) {
        if let Some(a) = self.actors.get_mut(&h) {
            match component.to_ascii_lowercase().as_str() {
                "velocitycontroller" => a.velocity_controller = on,
                "groundfollower" => a.ground_follower = on,
                _ => {}
            }
        }
    }

    // ---- AiPerception (Wilbur.exe, R1 K4b) ----
    //
    // Each frame (`0x54be00`, skipped while deactivated) a 0.1 s timer runs down; when it
    // passes 0 a sight scan (`0x54bb90`) runs; between scans a target in sight is re-spotted
    // at its live position. A sighting (`0x532f60`) is stimulus A and sets alert; heard shots,
    // teammate alerts and `GiveAvatarPosition` write stimulus B. The target point is the newer
    // stimulus (A while in sight).

    /// Turns the perception component on for `h` the first time a script uses it. The
    /// component's init ends with a reset (`0x54a640` → `0x54b440`), which applies
    /// `born_knowing`.
    fn ensure_perception(&mut self, h: u32) {
        if self.actors.get(&h).is_some_and(|a| !a.ai.has_perception) {
            if let Some(a) = self.actors.get_mut(&h) {
                a.ai.has_perception = true;
            }
            self.perception_reset(h);
        }
    }

    /// `0x54b440`: clears the stimuli, target, sight flag, alert, deactivation, timer and
    /// `AttackForce` target. With the actor parameter `born_knowing` = 1 it then gets stimulus
    /// B at Wilbur's position.
    fn perception_reset(&mut self, h: u32) {
        let now = self.time;
        let avatar = self.actors.get(&self.avatar_handle).map(|a| a.position);
        if let Some(a) = self.actors.get_mut(&h) {
            let ai = &mut a.ai;
            ai.sight_stim = None;
            ai.other_stim = None;
            ai.in_sight = false;
            ai.target_handle = 0;
            ai.perception_deactive = false;
            ai.scan_timer = 0.0;
            ai.alert = 0;
            ai.forced_target = 0;
            let born_knowing = a.params.get("born_knowing").is_some_and(|v| {
                parse_param_int(v) == 1 || v.as_str().eq_ignore_ascii_case("true")
            });
            if born_knowing {
                a.ai.other_stim = avatar.map(|p| (now, p));
            }
        }
    }

    /// `0x54aa70`: none while deactivated or with no stimulus; stimulus A while the target is
    /// in sight; else the newer of A and B (B on a tie).
    fn perceived_point(&self, h: u32) -> Option<[f32; 3]> {
        let ai = &self.actors.get(&h)?.ai;
        if ai.perception_deactive {
            return None;
        }
        match (ai.sight_stim, ai.other_stim) {
            (Some((_, p)), _) if ai.in_sight => Some(p),
            (Some((ta, pa)), Some((tb, pb))) => Some(if ta > tb { pa } else { pb }),
            (Some((_, p)), None) | (None, Some((_, p))) => Some(p),
            (None, None) => None,
        }
    }

    /// The newer stimulus time, unless perception is deactivated (`0x54ab10`).
    fn latest_stimulus_time(&self, h: u32) -> Option<f32> {
        let ai = &self.actors.get(&h)?.ai;
        if ai.perception_deactive {
            return None;
        }
        match (ai.sight_stim, ai.other_stim) {
            (Some((ta, _)), Some((tb, _))) => Some(ta.max(tb)),
            (Some((t, _)), None) | (None, Some((t, _))) => Some(t),
            (None, None) => None,
        }
    }

    /// The readable body of the sighting routine (`0x532f60`, reached from `0x54ade0`
    /// through SecuROM): stimulus A at the target's position, target id, sight flag and
    /// alert. A new sighting without an `AttackForce` target also tells teammates
    /// (`TeammateAlerted`). The exe skips that when there was "recent contact" within a time
    /// filled in at run time; we always send it (guess).
    fn perception_spotted(&mut self, h: u32, target: u32) {
        let Some(tpos) = self.actors.get(&target).map(|t| t.position) else {
            return;
        };
        let now = self.time;
        let Some(a) = self.actors.get_mut(&h) else {
            return;
        };
        let newly = !a.ai.in_sight && a.ai.forced_target == 0;
        a.ai.sight_stim = Some((now, tpos));
        a.ai.target_handle = target;
        a.ai.in_sight = true;
        a.ai.alert = 1;
        if newly {
            self.perception_teammate_alerted(h, target);
        }
    }

    /// `TeammateAlerted` (`0x54b1c0`): every other perceiving actor that doesn't have the
    /// target in sight and has the sender within its hearing radius gets stimulus B at the
    /// target's position.
    fn perception_teammate_alerted(&mut self, sender: u32, target: u32) {
        let (Some(spos), Some(tpos)) = (
            self.actors.get(&sender).map(|a| a.position),
            self.actors.get(&target).map(|a| a.position),
        ) else {
            return;
        };
        let now = self.time;
        let av = self.avatar_handle;
        for (&h, a) in self.actors.iter_mut() {
            let ai = &mut a.ai;
            if h == sender || h == target || !ai.has_perception || a.dead || ai.in_sight {
                continue;
            }
            if sender == av || sender == ai.forced_target {
                continue;
            }
            let d2 = dist_sq(a.position, spos);
            if d2 <= ai.hearing_radius * ai.hearing_radius {
                ai.other_stim = Some((now, tpos));
            }
        }
    }

    /// The sight scan (`0x54bb90`).
    fn perception_scan(&mut self, h: u32) {
        let Some(me) = self.actors.get(&h) else {
            return;
        };
        let cand = if me.ai.forced_target != 0 {
            me.ai.forced_target
        } else {
            // The exe picks the candidate through SecuROM (`0x54acc0`); Wilbur is our guess.
            self.avatar_handle
        };
        let lost = |host: &mut Self| {
            if let Some(a) = host.actors.get_mut(&h) {
                a.ai.in_sight = false;
            }
        };
        let Some(t) = self
            .actors
            .get(&cand)
            .filter(|t| cand != h && !t.dead && t.health > 0.0)
        else {
            return lost(self);
        };
        let d = [
            t.position[0] - me.position[0],
            t.position[1] - me.position[1],
            t.position[2] - me.position[2],
        ];
        let d2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        let alert = me.ai.alert != 0;
        let r = if alert {
            me.ai.visual_radius_alert
        } else {
            me.ai.visual_radius_idle
        };
        if d2 > r * r {
            return lost(self);
        }
        if d2 < me.ai.min_aggro_radius * me.ai.min_aggro_radius {
            // Inside the min-aggro radius: seen with no FOV or line-of-sight test.
            return self.perception_spotted(h, cand);
        }
        let len = d2.sqrt();
        // View direction: the actor's forward axis (`0x54b6d0`; a view override or a head
        // component would replace it).
        let dot = if len > 1e-6 {
            (d[0] * me.facing[0] + d[1] * me.facing[1] + d[2] * me.facing[2]) / len
        } else {
            1.0
        };
        let fov = if alert {
            me.ai.fov_cos_alert
        } else {
            me.ai.fov_cos_idle
        };
        if dot < fov {
            return lost(self);
        }
        // Eye points: base + one of six fixed offsets, the index stepping while the target is
        // not in sight (`0x54af40` target, `0x54aeb0` self). The base is `actor+0xac`, not
        // identified; we use the feet plus EYE_HEIGHT (guess).
        let mut idx = me.ai.eye_index;
        let in_sight = me.ai.in_sight;
        if !in_sight {
            idx = (idx + 1) % 6;
        }
        let to_off = TARGET_EYE_OFFSETS[idx];
        if !in_sight {
            idx = (idx + 1) % 6;
        }
        let from_off = SELF_EYE_OFFSETS[idx];
        let from = [
            me.position[0] + from_off[0],
            me.position[1] + EYE_HEIGHT + from_off[1],
            me.position[2] + from_off[2],
        ];
        let to = [
            t.position[0] + to_off[0],
            t.position[1] + EYE_HEIGHT + to_off[1],
            t.position[2] + to_off[2],
        ];
        if let Some(a) = self.actors.get_mut(&h) {
            a.ai.eye_index = idx;
        }
        if self.check_los(from, to) {
            self.perception_spotted(h, cand);
        } else {
            lost(self);
        }
    }

    /// The per-frame perception update (`0x54be00`) for every perceiving actor.
    fn perception_update(&mut self, dt: f32) {
        let handles: Vec<u32> = self
            .actors
            .iter()
            .filter(|(_, a)| a.ai.has_perception && !a.dead)
            .map(|(&h, _)| h)
            .collect();
        for h in handles {
            let Some(ai) = self.actors.get(&h).map(|a| a.ai.clone()) else {
                continue;
            };
            // `ActorDied`/`ManDown` from the current target reset the perception (`0x54abc0`);
            // we check for a dead target here instead of listening for the message.
            if ai.target_handle != 0
                && self
                    .actors
                    .get(&ai.target_handle)
                    .is_some_and(|t| t.dead || t.health <= 0.0)
            {
                self.perception_reset(h);
                continue;
            }
            if ai.perception_deactive {
                continue;
            }
            let timer = ai.scan_timer - dt;
            if timer < 0.0 {
                self.perception_scan(h);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.ai.scan_timer = 0.1;
                }
            } else {
                if let Some(a) = self.actors.get_mut(&h) {
                    a.ai.scan_timer = timer;
                }
                if ai.in_sight && ai.target_handle != 0 {
                    self.perception_spotted(h, ai.target_handle);
                }
            }
        }
    }

    /// Wilbur fired a munition (`MunitionFired`, `0x54b020`): perceiving actors that don't have
    /// him in sight and have him within hearing radius get stimulus B at his position.
    pub fn perception_munition_fired(&mut self, shooter: u32) {
        let Some(spos) = self.actors.get(&shooter).map(|a| a.position) else {
            return;
        };
        let now = self.time;
        let av = self.avatar_handle;
        for (&h, a) in self.actors.iter_mut() {
            let ai = &mut a.ai;
            if h == shooter || !ai.has_perception || a.dead || ai.in_sight {
                continue;
            }
            if shooter != av && shooter != ai.forced_target {
                continue;
            }
            if dist_sq(a.position, spos) <= ai.hearing_radius * ai.hearing_radius {
                ai.other_stim = Some((now, spos));
            }
        }
    }

    /// `MunitionImpactActor`/`MunitionImpactBlocked` reached `target` (`0x54b110`): a shot
    /// from Wilbur makes it spot him, wherever he is.
    pub fn perception_impact(&mut self, target: u32, shooter: u32) {
        let Some(ai) = self
            .actors
            .get(&target)
            .filter(|a| a.ai.has_perception && !a.dead)
            .map(|a| a.ai.clone())
        else {
            return;
        };
        if ai.in_sight && ai.target_handle == shooter {
            return;
        }
        if shooter != self.avatar_handle && shooter != ai.forced_target {
            return;
        }
        if target != shooter {
            self.perception_spotted(target, shooter);
        }
    }

    /// `ActorDied`/`ManDown` (`0x54abc0`): perceiving actors whose spotted target is `actor`
    /// reset (so alert drops to 0). That the engine sends `ActorDied` when Wilbur dies is our
    /// reading of the message name.
    pub fn perception_actor_died(&mut self, actor: u32) {
        let watchers: Vec<u32> = self
            .actors
            .iter()
            .filter(|(_, a)| a.ai.has_perception && a.ai.target_handle == actor)
            .map(|(&h, _)| h)
            .collect();
        for h in watchers {
            self.perception_reset(h);
        }
    }

    /// Messages the perception component subscribes to (`0x54a640`).
    fn perception_message(&mut self, target: Option<u32>, msg: &str, data: &Value) {
        let receivers: Vec<u32> = self
            .actors
            .iter()
            .filter(|(&h, a)| target.is_none_or(|t| t == h) && a.ai.has_perception && !a.dead)
            .map(|(&h, _)| h)
            .collect();
        let av = self.avatar_handle;
        for h in receivers {
            match msg {
                "SuspendPerception" => {
                    if let Some(a) = self.actors.get_mut(&h) {
                        a.ai.in_sight = false;
                        a.ai.perception_deactive = true;
                    }
                }
                "ResumePerception" => {
                    if let Some(a) = self.actors.get_mut(&h) {
                        a.ai.perception_deactive = false;
                    }
                }
                "AttackCease" => {
                    if let Some(a) = self.actors.get_mut(&h) {
                        a.ai.forced_target = 0;
                        a.ai.in_sight = false;
                    }
                }
                "GiveAvatarPosition" => {
                    // `0x54b280`: stimulus B at Wilbur, then a sighting of him.
                    let Some(apos) = self.actors.get(&av).map(|a| a.position) else {
                        continue;
                    };
                    if self.actors.get(&h).is_some_and(|a| a.ai.in_sight) {
                        continue;
                    }
                    let now = self.time;
                    if let Some(a) = self.actors.get_mut(&h) {
                        a.ai.other_stim = Some((now, apos));
                    }
                    self.perception_spotted(h, av);
                }
                "AttackForce" => {
                    // `0x54b3a0`: the data names the actor to attack; it becomes the scan
                    // candidate and is spotted. The exe also checks the actor's class
                    // (`0x719368` mask), which we skip.
                    let name = data.as_str();
                    let Some(t) = self
                        .actors
                        .iter()
                        .find(|(_, a)| a.name.eq_ignore_ascii_case(&name))
                        .map(|(&th, _)| th)
                    else {
                        continue;
                    };
                    if let Some(a) = self.actors.get_mut(&h) {
                        a.ai.forced_target = t;
                        a.ai.in_sight = false;
                    }
                    self.perception_spotted(h, t);
                }
                _ => {}
            }
        }
    }

    fn ai_last_known_dot(&self, caller: u32) -> f32 {
        // `AipGetLastKnownDot` runs through SecuROM; we use the target point (guess).
        let Some(me) = self.actors.get(&caller) else {
            return 1.0;
        };
        let Some(tp) = self.perceived_point(caller) else {
            return 1.0;
        };
        let dx = tp[0] - me.position[0];
        let dz = tp[2] - me.position[2];
        let d = (dx * dx + dz * dz).sqrt();
        let f = (me.facing[0] * me.facing[0] + me.facing[2] * me.facing[2]).sqrt();
        if d < 1e-4 || f < 1e-4 {
            return 1.0;
        }
        ((dx * me.facing[0] + dz * me.facing[2]) / (d * f)).clamp(-1.0, 1.0)
    }

    /// Sets how long `action` (started on `actor` at its `action_start_time`) runs: the
    /// viewer calls this with the length of the clip it plays for the action.
    pub fn set_action_length(&mut self, actor: u32, action: &str, seconds: f32) {
        let key = action.to_ascii_lowercase();
        if let Some(a) = self.actors.get_mut(&actor) {
            let start = a.action_start_time;
            let end = start + seconds.max(0.1);
            for r in a.running_actions.iter_mut().filter(|r| r.name == key) {
                r.ends_at = end;
            }
            a.motion_ends_at = Some(end);
        }
    }

    /// Sets the clip length of the motion `StartMotion` started on `actor` with `flags` (the
    /// channel they select): the viewer's clip length.
    pub fn set_motion_length(&mut self, actor: u32, flags: u32, seconds: f32) {
        if let Some(a) = self.actors.get_mut(&actor) {
            if let Some(m) = a.channel_motions.get_mut(&motion_channel(flags)) {
                m.length = Some(seconds.max(0.1));
            }
        }
    }

    pub fn record_munition_impact(&mut self, impact: MunitionImpact) -> i32 {
        let id = self.next_impact_id;
        self.next_impact_id = self.next_impact_id.wrapping_add(1).max(1);
        self.munition_impacts.insert(id, impact);
        // Scripts read an impact only inside the MunitionImpactActor handler that receives it,
        // so keep just the recent ones.
        while self.munition_impacts.len() > 64 {
            self.munition_impacts.pop_first();
        }
        id
    }

    pub fn set_camera_pose(&mut self, eye: [f32; 3], target: [f32; 3]) {
        self.camera_eye = eye;
        self.camera_target = target;
        let dx = target[0] - eye[0];
        let dy = target[1] - eye[1];
        let dz = target[2] - eye[2];
        let len = (dx * dx + dy * dy + dz * dz).sqrt();
        self.camera_facing = if len > 1e-6 {
            [dx / len, dy / len, dz / len]
        } else {
            [0.0, 0.0, 1.0]
        };
    }

    pub fn load_paths(&mut self, paths: Vec<mtr_formats::campath::PathSpline>) {
        self.paths = paths;
    }

    pub fn register_actor(&mut self, handle: u32, name: impl Into<String>, position: [f32; 3]) {
        let name = name.into();
        self.name_to_handle
            .insert(name.to_ascii_lowercase(), handle);
        self.actors.insert(handle, ActorState::new(name, position));
    }

    pub fn set_actor_param(&mut self, handle: u32, key: &str, val: Value) {
        let norm = normalize_param_key(key);
        if let Some(a) = self.actors.get_mut(&handle) {
            a.params.insert(norm, val);
        }
    }

    pub fn load_ap_section(&mut self, handle: u32, entries: &[(String, String)]) {
        let Some(a) = self.actors.get_mut(&handle) else {
            return;
        };
        for (k, v) in entries {
            a.params
                .insert(normalize_param_key(k), Value::Str(v.clone()));
        }
        if a.params.get("startactive").is_some_and(|v| !v.as_bool()) {
            a.active = false;
        }
        if let Some(i) = Interactable::from_params(&a.params) {
            self.interactables.insert(handle, i);
        }
        let evs = commands::parse_event_blocks(&a.params);
        if !evs.is_empty() {
            self.events.insert(handle, evs);
        }
    }

    /// Keeps the actors' present state as the one checkpoints go back to.
    pub fn remember_placed(&mut self) {
        self.placed = self.actors.clone();
    }

    /// Where the level placed an actor.
    pub fn placed(&self, handle: u32) -> Option<&ActorState> {
        self.placed.get(&handle)
    }

    /// Whether dying puts this object back (Wilbur.exe `0x5bc130`): never without a `cpName` or
    /// with `neverReset`, always with `alwaysReset`, else until its checkpoint is finished.
    fn resets_at_checkpoint(&self, params: &BTreeMap<String, Value>) -> bool {
        let Some(name) = params
            .get("cpname")
            .map(|v| v.as_str().trim().to_lowercase())
        else {
            return false;
        };
        match name.as_str() {
            "" | "neverreset" => false,
            "alwaysreset" => true,
            name => !self.checkpoints_finished.contains(name),
        }
    }

    /// Puts every object of the unfinished checkpoints back as the level placed it, as the
    /// engine does by making them anew: state, `.AP` components and waiting commands. The
    /// caller restarts their scripts. Returns their handles.
    pub fn reset_to_checkpoint(&mut self) -> Vec<u32> {
        let mut reset = Vec::new();
        for (&h, a) in &self.placed {
            let pickup = (a.params.get("ai"))
                .is_some_and(|v| v.as_str().trim().eq_ignore_ascii_case("pickup.sx"));
            // The port's pickups live outside the actor, so one taken stays taken.
            if h != self.avatar_handle && !pickup && self.resets_at_checkpoint(&a.params) {
                reset.push(h);
            }
        }
        for h in &reset {
            let a = self.placed[h].clone();
            if let Some(i) = Interactable::from_params(&a.params) {
                self.interactables.insert(*h, i);
            }
            let evs = commands::parse_event_blocks(&a.params);
            if !evs.is_empty() {
                self.events.insert(*h, evs);
            }
            self.trigger_occupants.remove(h);
            self.actors.insert(*h, a);
        }
        self.delayed_commands
            .retain(|(_, owner, _, _)| !reset.contains(owner));
        reset
    }

    /// Runs the `.AP` command block `prefix` of `owner` (as `ProcessCommand` does).
    /// Returns false if the owner has no such block.
    pub fn run_command_block(&mut self, owner: u32, prefix: &str, triggering: u32) -> bool {
        let Some(cmd) = self
            .actors
            .get(&owner)
            .and_then(|a| commands::parse_command(&a.params, prefix))
        else {
            return false;
        };
        self.exec_command(owner, triggering, cmd);
        true
    }

    /// Runs every `initialcmd` block whose object sets `initialCommandEnabled=True`.
    /// No script runs these, so the engine must do it when the level starts (inferred).
    pub fn run_initial_commands(&mut self) -> usize {
        self.run_initial_commands_of(|_| true)
    }

    /// The same for the actors `which` picks.
    pub fn run_initial_commands_of(&mut self, which: impl Fn(u32) -> bool) -> usize {
        let owners: Vec<u32> = self
            .actors
            .iter()
            .filter(|(&h, a)| {
                which(h)
                    && a.params
                        .get("initialcommandenabled")
                        .is_some_and(|v| parse_param_int(v) != 0)
            })
            .map(|(&h, _)| h)
            .collect();
        let mut n = 0;
        for h in owners {
            if self.run_command_block(h, "initialcmd", 0) {
                n += 1;
            }
        }
        n
    }

    /// Best guess whether a trigger script would act on `ActorEntered` right now, from its
    /// `.AP` on/off parameters and the messages sent so far. `querytrigger.sx` starts from
    /// `active` and routes `onMessage`/`offMessage` to its activate/deactivate handlers;
    /// `walkintrigger.sx` uses `ai/activeMessage`/`ai/offMessage` the same way (inferred from
    /// the names). `None` when the object has none of these keys.
    pub fn trigger_active_guess(&self, handle: u32) -> Option<(bool, String)> {
        let a = self.actors.get(&handle)?;
        let get = |k: &str| a.params.get(k).map(|v| v.as_str().trim().to_owned());
        let on = get("onmessage")
            .or_else(|| get("ai/activemessage"))
            .filter(|m| !m.is_empty());
        let off = get("offmessage")
            .or_else(|| get("ai/offmessage"))
            .filter(|m| !m.is_empty());
        let start = a.params.get("active").map(|v| parse_param_int(v) != 0);
        if on.is_none() && off.is_none() && start.is_none() {
            return None;
        }
        let last = |m: &Option<String>| {
            m.as_ref()
                .and_then(|m| self.seen_messages.get(&m.to_ascii_lowercase()).copied())
        };
        let (on_at, off_at) = (last(&on), last(&off));
        let active = match (on_at, off_at) {
            (Some(a), Some(b)) => a > b,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => start.unwrap_or(true),
        };
        let why = if active {
            String::new()
        } else {
            match on {
                Some(m) => format!("inactive until message {m:?}"),
                None => "inactive".to_owned(),
            }
        };
        Some((active, why))
    }

    /// The player uses an interactable: runs its `interactcmd` if it is enabled.
    pub fn interact(&mut self, handle: u32) -> bool {
        let Some(i) = self.interactables.get_mut(&handle) else {
            return false;
        };
        if !i.usable() {
            return false;
        }
        i.used = true;
        let avatar = self.avatar_handle;
        self.run_command_block(handle, "interactcmd", avatar);
        true
    }

    /// Evaluates mission task conditions for the current world and queues any resulting cutscenes.
    pub fn sync_missions(&mut self) -> Vec<crate::game_state::MissionEvent> {
        let events = self.game_state.evaluate_missions(&self.world_name);
        for ev in &events {
            println!(
                "mission: completed [{}] ({}) -> earned={:?}{}",
                ev.section,
                ev.name,
                ev.earned_item,
                ev.cutscene
                    .as_deref()
                    .map(|c| format!(" cutscene={c:?}"))
                    .unwrap_or_default()
            );
            self.queue_mission_event_actions(ev);
        }
        events
    }

    /// Queues an event's cutscene and broadcasts (`SendMessageToAll` from the engine; a
    /// `"SwitchLevel"` broadcast switches level, as a script's would).
    fn queue_mission_event_actions(&mut self, ev: &crate::game_state::MissionEvent) {
        if let Some(ref cut) = ev.cutscene {
            self.pending_actions
                .push(HostAction::PlayCutScene { name: cut.clone() });
        }
        for (msg, data) in &ev.broadcasts {
            println!("mission: broadcast {msg} {data:?}");
            if msg.eq_ignore_ascii_case("SwitchLevel") {
                self.pending_actions.push(HostAction::SwitchLevel {
                    level: data.clone().unwrap_or_default(),
                });
            }
            self.pending_actions.push(HostAction::SendToAll {
                sender: 0,
                msg: msg.clone(),
                data: data.clone().map_or(Value::Int(0), Value::Str),
            });
        }
    }

    /// Returns the `ai/missionName` parameter (or actor name) for `handle`.
    pub fn actor_mission_name(&self, handle: u32) -> Option<String> {
        let a = self.actors.get(&handle)?;
        if let Some(v) = a.params.get("ai/missionname") {
            let s = v.as_str();
            if !s.is_empty() {
                return Some(s);
            }
        }
        Some(a.name.clone())
    }

    /// Interacts with an encounter NPC to advance their active `talkto` mission task.
    pub fn talk_to_npc(&mut self, handle: u32) -> bool {
        let Some(mname) = self.actor_mission_name(handle) else {
            return false;
        };
        let Some(ev) = self.game_state.talk_to_npc(&self.world_name, &mname) else {
            return self.start_cannon_challenge(&mname);
        };
        println!(
            "mission: talked to {mname} -> completed [{}] earned={:?}{}",
            ev.section,
            ev.earned_item,
            ev.cutscene
                .as_deref()
                .map(|c| format!(" cutscene={c:?}"))
                .unwrap_or_default()
        );
        if let Some(cut) = ev.cutscene {
            self.pending_actions
                .push(HostAction::PlayCutScene { name: cut });
        }
        self.start_cannon_challenge(&mname);
        self.sync_missions();
        true
    }

    /// Queues `cannonchallenge_go` if a talk with `mission_name` leads to it.
    fn start_cannon_challenge(&mut self, mission_name: &str) -> bool {
        let starts = self
            .game_state
            .starts_cannon_challenge(&self.world_name, mission_name);
        if starts {
            self.after_cutscene.push("cannonchallenge_go".to_owned());
        }
        starts
    }

    fn resolve_targets(&self, owner: u32, triggering: u32, target: &CmdTarget) -> Vec<u32> {
        match target {
            CmdTarget::SelfActor => vec![owner],
            CmdTarget::TriggeringActor => vec![triggering],
            CmdTarget::OtherActor(name) => self
                .name_to_handle
                .get(&name.to_ascii_lowercase())
                .copied()
                .into_iter()
                .collect(),
            CmdTarget::All | CmdTarget::Unknown(_) => Vec::new(),
        }
    }

    fn count_command(&mut self, key: String) {
        *self.command_counts.entry(key).or_insert(0) += 1;
    }

    /// Slides an actor to `end` in `dur` seconds, or puts it there at once.
    fn move_actor_to(&mut self, h: u32, end: [f32; 3], dur: f32) {
        let Some(a) = self.actors.get_mut(&h) else {
            return;
        };
        if dur <= 1e-4 {
            a.position = end;
            a.move_target = None;
            self.pending_actions.push(HostAction::ActorMoved {
                actor: h,
                position: end,
            });
        } else {
            a.move_target = Some((a.position, end, 0.0, dur));
        }
    }

    /// Wilbur.exe `MoveRel` (0x55feb0) and the `moveRel` command (0x5b4fd3): the offset is in
    /// the actor's own axes. 🔍 Only its yaw is used here; a tilted actor's pitch and roll
    /// are not.
    fn move_actor_rel(&mut self, h: u32, by: [f32; 3], dur: f32) {
        let Some(a) = self.actors.get(&h) else {
            return;
        };
        let (sin, cos) = (a.base_yaw + a.rot[1]).sin_cos();
        let end = [
            a.position[0] + by[0] * cos + by[2] * sin,
            a.position[1] + by[1],
            a.position[2] - by[0] * sin + by[2] * cos,
        ];
        self.move_actor_to(h, end, dur);
    }

    /// Turns an actor by `by` (radians, about its own axes). The exe interpolates quaternions
    /// the short way round (0x560680), so each angle is wrapped to half a turn. 🔍 Turns about
    /// more than one axis at once are added per axis here, not composed.
    fn rotate_actor_rel(&mut self, h: u32, by: [f32; 3], dur: f32) {
        let Some(a) = self.actors.get_mut(&h) else {
            return;
        };
        let pi = std::f32::consts::PI;
        let end: [f32; 3] = std::array::from_fn(|i| {
            // Just over half a turn stays as written: scripts ask for exact 180s.
            let short = if by[i].abs() <= pi + 1e-3 {
                by[i]
            } else {
                (by[i] + pi).rem_euclid(2.0 * pi) - pi
            };
            a.rot[i] + short
        });
        if dur <= 1e-4 {
            a.rot = end;
            a.rot_target = None;
            let yaw = a.base_yaw + end[1];
            a.facing = [yaw.sin(), 0.0, yaw.cos()];
            self.pending_actions
                .push(HostAction::ActorRotated { actor: h, rot: end });
        } else {
            a.rot_target = Some((a.rot, end, 0.0, dur));
        }
    }

    fn exec_command(&mut self, owner: u32, triggering: u32, mut cmd: Command) {
        if cmd.delay > 0.0 {
            let d = cmd.delay;
            cmd.delay = 0.0;
            // Only the command itself waits: Wilbur.exe goes straight on to its sub-commands,
            // each with its own delay (`0x5b4221`). `Sand_Trigger` in a1_egypt arms the death
            // box at once and starts the sand 4 s later.
            let subs = std::mem::take(&mut cmd.subs);
            self.delayed_commands.push((d, owner, triggering, cmd));
            for sub in subs {
                self.exec_command(owner, triggering, sub);
            }
            return;
        }
        let kind = cmd.kind.to_ascii_lowercase();
        let targets = self.resolve_targets(owner, triggering, &cmd.target);
        let handled = match kind.as_str() {
            "constvel" => {
                let vx = cmd.f32("velx").unwrap_or(0.0);
                let vy = cmd.f32("vely").unwrap_or(0.0);
                let vz = cmd.f32("velz").unwrap_or(0.0);
                let grav = cmd.f32("gravity").unwrap_or(0.0);
                let rel = cmd.bool("velrelative").unwrap_or(false);
                for t in targets {
                    if let Some(a) = self.actors.get_mut(&t) {
                        a.vel = [vx, vy, vz];
                        a.vel_gravity = grav;
                        a.vel_relative = rel;
                    }
                }
                true
            }
            "constrot" => {
                let rx = cmd.f32("rotatex").unwrap_or(0.0);
                let ry = cmd.f32("rotatey").unwrap_or(0.0);
                let rz = cmd.f32("rotatez").unwrap_or(0.0);
                for t in targets {
                    if let Some(a) = self.actors.get_mut(&t) {
                        a.ang_vel = [rx, ry, rz];
                    }
                }
                true
            }
            "moverel" => {
                let dx = cmd.f32("distancex").unwrap_or(0.0);
                let dy = cmd.f32("distancey").unwrap_or(0.0);
                let dz = cmd.f32("distancez").unwrap_or(0.0);
                let dur = if cmd
                    .str("speedtype")
                    .is_some_and(|s| s.eq_ignore_ascii_case("movespeed"))
                {
                    let speed = cmd.f32("speed").unwrap_or(1.0).abs().max(1e-4);
                    (dx * dx + dy * dy + dz * dz).sqrt() / speed
                } else {
                    cmd.f32("duration").unwrap_or(0.0)
                };
                for t in targets {
                    self.move_actor_rel(t, [dx, dy, dz], dur);
                }
                true
            }
            "rotrel" => {
                let rx = cmd.f32("rotx").unwrap_or(0.0);
                let ry = cmd.f32("roty").unwrap_or(0.0);
                let rz = cmd.f32("rotz").unwrap_or(0.0);
                let dur = cmd.f32("duration").unwrap_or(0.0);
                // Wilbur.exe 0x5b5384 scales all three by pi/180.
                let by = [rx.to_radians(), ry.to_radians(), rz.to_radians()];
                for t in targets {
                    self.rotate_actor_rel(t, by, dur);
                }
                true
            }
            "slaveto" => {
                if let Some(target_name) = cmd.str("slavetoactor").map(str::to_owned) {
                    let offset = [
                        cmd.f32("posx").unwrap_or(0.0),
                        cmd.f32("posy").unwrap_or(0.0),
                        cmd.f32("posz").unwrap_or(0.0),
                    ];
                    let rot_offset = [
                        cmd.f32("xrot").unwrap_or(0.0),
                        cmd.f32("yrot").unwrap_or(0.0),
                        cmd.f32("zrot").unwrap_or(0.0),
                    ];
                    let lock_orient = cmd.bool("lockorient").unwrap_or(false);
                    for t in targets {
                        if let Some(a) = self.actors.get_mut(&t) {
                            a.slave_to = Some(SlaveLink {
                                target_name: target_name.clone(),
                                offset,
                                rot_offset,
                                lock_orient,
                            });
                        }
                    }
                }
                true
            }
            "collisionon" | "collisionoff" => {
                let enabled = kind == "collisionon";
                for t in targets {
                    if let Some(a) = self.actors.get_mut(&t) {
                        a.collision_enabled = enabled;
                    }
                    self.pending_actions
                        .push(HostAction::ActorCollision { actor: t, enabled });
                }
                true
            }
            "visibilityinstance" => {
                let hidden = cmd.i32("ai/visstate").unwrap_or(0) == 0;
                if let Some(name) = cmd.str("visinstancename") {
                    let matching: Vec<u32> = self
                        .actors
                        .iter()
                        .filter(|(_, a)| a.name.eq_ignore_ascii_case(name))
                        .map(|(&h, _)| h)
                        .collect();
                    for t in matching {
                        if let Some(a) = self.actors.get_mut(&t) {
                            a.hidden = hidden;
                        }
                        self.pending_actions
                            .push(HostAction::ActorHidden { actor: t, hidden });
                    }
                }
                true
            }
            "actoractivate" | "actordeactivate" => {
                let active = kind == "actoractivate";
                for t in targets {
                    if let Some(a) = self.actors.get_mut(&t) {
                        a.active = active;
                    }
                    self.pending_actions
                        .push(HostAction::ActorActive { actor: t, active });
                    // All the exe does is send this (0x5b42e4, 0x5b4341), from the triggering
                    // actor or else the target itself. The flag above is the port's own.
                    self.pending_actions.push(HostAction::SendToActor {
                        target: t,
                        sender: if triggering != 0 { triggering } else { t },
                        msg: if active { "Activate" } else { "Deactivate" }.to_owned(),
                        data: Value::Int(0),
                    });
                }
                true
            }
            // Wilbur.exe 0x5b63ea -> 0x5b7750: type 1 multiplies the box size, any other type
            // replaces it, axis by axis; `nAdjustCenter` moves the box centre to an offset
            // from the actor. 🔍 The size is taken to be the full extent, not the half.
            "overrideobb" => {
                let flag = |k: &str| cmd.bool(k).unwrap_or(false);
                let num = |k: &str| cmd.f32(k).unwrap_or(0.0);
                let ov = ObbOverride {
                    multiply: cmd.i32("ai/noverridetype") == Some(1),
                    size: [
                        flag("ai/noverridex").then(|| num("ai/fnewobbx")),
                        flag("ai/noverridey").then(|| num("ai/fnewobby")),
                        flag("ai/noverridez").then(|| num("ai/fnewobbz")),
                    ],
                    center: flag("ai/nadjustcenter").then(|| {
                        [
                            num("ai/fnewoffsetx"),
                            num("ai/fnewoffsety"),
                            num("ai/fnewoffsetz"),
                        ]
                    }),
                };
                for t in targets {
                    if let Some(a) = self.actors.get_mut(&t) {
                        a.obb_override = Some(ov);
                    }
                }
                true
            }
            "setsurfacetype" => true,
            "addinventory" => {
                if let Some(item) = cmd.str("inventoryname") {
                    let amount = cmd.i32("inventoryamount").unwrap_or(1);
                    self.game_state.add_inventory(item, amount);
                }
                true
            }
            "spawnpickups" => {
                let model = cmd
                    .str("spawned/model_name")
                    .or_else(|| cmd.str("spawned/inventoryname"))
                    .unwrap_or("objects/pickup_battery.dbl")
                    .to_owned();
                let pickup_type = cmd
                    .str("spawned/pickuptype")
                    .unwrap_or("battery")
                    .to_owned();
                // What it adds to the inventory: `inventoryPickup`, or with `custom` the name in
                // `inventoryName` (Lazlo's chest: `skeleton_alloy` in a transponder's model).
                let item = match cmd.str("spawned/inventorypickup") {
                    Some(i) if i.eq_ignore_ascii_case("custom") => cmd.str("spawned/inventoryname"),
                    other => other,
                }
                .filter(|i| !i.is_empty() && !i.eq_ignore_ascii_case("none"))
                .map(str::to_owned);
                let amount = cmd.i32("spawned/amount").unwrap_or(1).max(1);
                let magnetize = cmd.bool("spawned/magnetize").unwrap_or(false);
                let count = cmd.i32("ai/nnumpickups").unwrap_or(1).clamp(1, 16) as usize;
                let has_offset = cmd.bool("hasoffset").unwrap_or(false);
                let off = if has_offset {
                    [
                        cmd.f32("posx").unwrap_or(0.0),
                        cmd.f32("posy").unwrap_or(0.0),
                        cmd.f32("posz").unwrap_or(0.0),
                    ]
                } else {
                    [0.0; 3]
                };
                for t in targets {
                    let base_pos = self.actors.get(&t).map(|a| a.position).unwrap_or([0.0; 3]);
                    let pos = [
                        base_pos[0] + off[0],
                        base_pos[1] + off[1],
                        base_pos[2] + off[2],
                    ];
                    self.pending_actions.push(HostAction::SpawnPickups {
                        actor: t,
                        position: pos,
                        model: model.clone(),
                        pickup_type: pickup_type.clone(),
                        item: item.clone(),
                        amount,
                        magnetize,
                        count,
                    });
                }
                true
            }
            "changemusic" => {
                let track = cmd.str("strtrackname").unwrap_or("none").to_owned();
                let looped = cmd.bool("ntracklooped").unwrap_or(true);
                let queued = cmd.bool("ntrackqueued").unwrap_or(false);
                let fade_out = cmd.f32("ffadeoutprev").unwrap_or(1.0);
                let fade_in = cmd.f32("ffadeinthis").unwrap_or(1.0);
                self.pending_actions.push(HostAction::ChangeMusic {
                    track,
                    looped,
                    queued,
                    fade_out,
                    fade_in,
                });
                true
            }
            "none" => true,
            // `.AP` checkpoints (a1_egypt `CP1`, `CP2_Start`, ...). Where the player comes back:
            // `ai/nCurrentLoc` where he is now, `ai/nWorldLoc` `worldPosX/Y/Z`, `ai/nNamedPtLoc`
            // the point `strNamedPtRespawn` (12 / 3 / 21 uses across the levels).
            "checkpointstart" => {
                let here = self.actors.get(&self.avatar_handle).map(|a| a.position);
                let pos = match cmd
                    .str("ai/nrespawnlocation")
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "ai/nworldloc" => match (
                        cmd.f32("worldposx"),
                        cmd.f32("worldposy"),
                        cmd.f32("worldposz"),
                    ) {
                        (Some(x), Some(y), Some(z)) => Some([x, y, z]),
                        _ => here,
                    },
                    "ai/nnamedptloc" => cmd
                        .str("strnamedptrespawn")
                        .map(str::to_ascii_lowercase)
                        .and_then(|n| {
                            self.named_points.get(&n).copied().or_else(|| {
                                self.name_to_handle
                                    .get(&n)
                                    .and_then(|h| self.actors.get(h))
                                    .map(|a| a.position)
                            })
                        })
                        .or(here),
                    _ => here,
                };
                let name = cmd.str("checkpointname").unwrap_or_default();
                let previous = std::mem::replace(&mut self.checkpoint, name.to_ascii_lowercase());
                if cmd.bool("finishprevious").unwrap_or(false) && !previous.is_empty() {
                    self.checkpoints_finished.insert(previous);
                }
                let yaw = cmd.f32("ai/respawnheading").map(f32::to_radians);
                if let Some(pos) = pos {
                    self.pending_actions
                        .push(HostAction::SetCheckpoint { pos, yaw });
                }
                true
            }
            "checkpointfinish" => {
                if let Some(name) = cmd.str("checkpointname") {
                    self.checkpoints_finished.insert(name.to_ascii_lowercase());
                }
                true
            }
            // a1_egypt `R5_WalkinTrigger2`: puts the player at `R5_port1`, past the death
            // trigger the chase then sends after him. No level gives it a `commandTarget` and
            // every destination is a player port (`MR_PlayerPort1`, `LO_Avatarport3`), so it
            // places the player (inferred).
            "placeactorattarget" => {
                let dest = cmd
                    .str("nameofinstance")
                    .and_then(|n| self.name_to_handle.get(&n.to_ascii_lowercase()))
                    .and_then(|h| self.actors.get(h))
                    .map(|a| (a.position, a.base_yaw + a.rot[1]));
                if let Some((pos, yaw)) = dest {
                    let t = self.avatar_handle;
                    if let Some(a) = self.actors.get_mut(&t) {
                        a.position = pos;
                    }
                    self.pending_actions.push(HostAction::ActorMoved {
                        actor: t,
                        position: pos,
                    });
                    self.pending_actions
                        .push(HostAction::TeleportAvatar { pos, yaw });
                }
                dest.is_some()
            }
            "sendmsg" => {
                let msg = cmd.message.clone().unwrap_or_default();
                let data = cmd.data.clone().map(Value::Str).unwrap_or(Value::Int(0));
                if !msg.is_empty() {
                    if cmd.target == CmdTarget::All {
                        self.pending_actions.push(HostAction::SendToAll {
                            sender: owner,
                            msg,
                            data,
                        });
                    } else {
                        for t in &targets {
                            self.pending_actions.push(HostAction::SendToActor {
                                target: *t,
                                sender: owner,
                                msg: msg.clone(),
                                data: data.clone(),
                            });
                        }
                    }
                }
                true
            }
            "visibilityon" | "visibilityoff" => {
                let hidden = kind == "visibilityoff";
                for t in targets {
                    if let Some(a) = self.actors.get_mut(&t) {
                        a.hidden = hidden;
                    }
                    self.pending_actions
                        .push(HostAction::ActorHidden { actor: t, hidden });
                }
                true
            }
            "kill" => {
                let mut killed_others = Vec::new();
                for t in targets {
                    if t == self.avatar_handle {
                        if let Some(a) = self.actors.get_mut(&t) {
                            a.health = 0.0;
                            self.pending_actions.push(HostAction::HealthChanged {
                                actor: t,
                                health: 0.0,
                                max_health: a.max_health,
                            });
                        }
                        self.pending_actions
                            .push(HostAction::ActorDied { actor: t });
                    } else if let Some(a) = self.actors.get_mut(&t) {
                        if !a.dead {
                            a.dead = true;
                            killed_others.push(t);
                        }
                        a.hidden = true;
                        self.pending_actions.push(HostAction::ActorHidden {
                            actor: t,
                            hidden: true,
                        });
                    }
                }
                for t in killed_others {
                    self.run_command_block(t, "deathcmd", owner);
                    let exp_on_death = self
                        .actors
                        .get(&t)
                        .and_then(|a| a.params.get("exp/ondeathcommands"))
                        .is_some_and(|v| v.as_str().trim().eq_ignore_ascii_case("true"));
                    if exp_on_death {
                        self.run_command_block(t, "expcmd", owner);
                    }
                }
                true
            }
            _ => false,
        };
        if handled {
            self.count_command(cmd.kind.clone());
        } else {
            self.count_command(format!("unhandled:{}", cmd.kind));
        }
        for sub in cmd.subs {
            self.exec_command(owner, triggering, sub);
        }
    }

    /// Lets `.AP` components react to a message (interactables + `eventN` `messageEvent`).
    pub fn component_message(&mut self, target: Option<u32>, msg: &str) {
        self.message_serial += 1;
        self.seen_messages
            .insert(msg.to_ascii_lowercase(), self.message_serial);
        for (h, i) in self.interactables.iter_mut() {
            if target.is_none_or(|t| t == *h) {
                i.on_message(msg);
            }
        }
        let mut to_run = Vec::new();
        for (&h, evs) in &mut self.events {
            if target.is_some_and(|t| t != h) {
                continue;
            }
            for ev in evs.iter_mut() {
                if ev.event_type == "messageevent"
                    && ev.event_message.eq_ignore_ascii_case(msg)
                    && !(ev.once && ev.fired)
                {
                    ev.fired = true;
                    to_run.push((h, h, ev.cmd.clone()));
                }
            }
        }
        for (owner, trig, cmd) in to_run {
            self.exec_command(owner, trig, cmd);
        }
    }

    fn lookup_param(&mut self, caller: u32, key: &str) -> Option<Value> {
        let norm = normalize_param_key(key);
        let found = self
            .actors
            .get(&caller)
            .and_then(|a| a.params.get(&norm))
            .or_else(|| self.params.get(&norm))
            .cloned();
        if found.is_some() {
            self.parm_hits += 1;
        } else {
            self.parm_misses += 1;
        }
        found
    }

    pub fn set_avatar(&mut self, handle: u32) {
        self.avatar_handle = handle;
    }

    pub fn advance(&mut self, dt: f32) {
        let dt = dt.max(0.0);
        if dt > 0.0 {
            self.last_dt = dt;
        }
        self.time += dt;
        if let Some((_, ref mut frames)) = self.active_screen {
            *frames = frames.saturating_sub(1);
            if *frames == 0 {
                self.active_screen = None;
            }
        }
        if dt <= 0.0 {
            return;
        }
        for a in self.actors.values_mut() {
            if a.invulnerable_timer > 0.0 {
                a.invulnerable_timer = (a.invulnerable_timer - dt).max(0.0);
            }
        }
        if !self.delayed_commands.is_empty() {
            let mut due = Vec::new();
            self.delayed_commands
                .retain_mut(|(left, owner, trig, cmd)| {
                    *left -= dt;
                    if *left <= 0.0 {
                        due.push((*owner, *trig, cmd.clone()));
                        false
                    } else {
                        true
                    }
                });
            for (owner, trig, cmd) in due {
                self.exec_command(owner, trig, cmd);
            }
        }
        let pre_positions: BTreeMap<u32, [f32; 3]> =
            self.actors.iter().map(|(&h, a)| (h, a.position)).collect();
        self.perception_update(dt);
        // `AiBodyControl` turning (Wilbur.exe, R1 K4b). Explicit commands: `AibTurnAtSpeed`
        // spins, `AibTurnToPoint` faces a point at the ground controller's max turn speed. With
        // no command, an active body (`AibSetDeactive(0)`) faces its perception target while
        // its forward input is 0 (`0x5493d0`); hoplight.sx's "Pivot" state relies on this.
        // A `MoveToPoint` move faces its point at the same rate (`0x5d1a70`).
        // Which command channel blocks the automatic turn is simplified: any command does.
        let body_turns: Vec<(u32, BodyTurn, Option<[f32; 3]>)> = self
            .actors
            .iter()
            .filter(|(_, a)| !a.dead)
            .filter_map(|(&h, a)| match a.ai.body_turn {
                BodyTurn::None if a.move_target.is_some() && a.ai.move_face.is_some() => {
                    Some((h, BodyTurn::None, a.ai.move_face))
                }
                BodyTurn::None => {
                    let still = a.move_target.is_none()
                        && a.ai.move_forward_speed == 0.0
                        && !a.ai.navmesh_active;
                    (a.ai.body_turning && still)
                        .then(|| self.perceived_point(h))
                        .flatten()
                        .map(|p| (h, BodyTurn::None, Some(p)))
                }
                BodyTurn::ToPoint(p) => Some((h, a.ai.body_turn, Some(p))),
                BodyTurn::AtSpeed(_) => Some((h, a.ai.body_turn, None)),
            })
            .collect();
        for (handle, cmd, point) in body_turns {
            let Some(actor) = self.actors.get_mut(&handle) else {
                continue;
            };
            let cur_yaw = actor.base_yaw + actor.rot[1];
            let new_yaw = match (cmd, point) {
                (BodyTurn::AtSpeed(v), _) => cur_yaw + v * dt,
                (_, Some(tp)) => {
                    let dx = tp[0] - actor.position[0];
                    let dz = tp[2] - actor.position[2];
                    let diff = if dx == 0.0 && dz == 0.0 {
                        0.0
                    } else {
                        wrap_angle(dx.atan2(dz) - cur_yaw)
                    };
                    let step = actor.ai.max_turn_speed.abs() * dt;
                    if diff.abs() <= step {
                        // The controller lands exactly on the heading; a finished turn
                        // command clears and restores the saved max turn (`0x549640`).
                        if matches!(cmd, BodyTurn::ToPoint(_)) {
                            actor.ai.body_turn = BodyTurn::None;
                            if let Some(m) = actor.ai.saved_max_turn.take() {
                                // Only ever lowered back (`0x549640`).
                                actor.ai.max_turn_speed = actor.ai.max_turn_speed.min(m);
                            }
                        }
                        if diff == 0.0 {
                            continue;
                        }
                        cur_yaw + diff
                    } else {
                        cur_yaw + step * diff.signum()
                    }
                }
                _ => continue,
            };
            actor.rot[1] = new_yaw - actor.base_yaw;
            actor.facing = [new_yaw.sin(), 0.0, new_yaw.cos()];
            self.pending_actions.push(HostAction::ActorRotated {
                actor: handle,
                rot: actor.rot,
            });
        }
        for (&handle, actor) in &mut self.actors {
            if actor.ai.navmesh_active && !actor.dead {
                let goal = actor
                    .ai
                    .nav_target_actor
                    .and_then(|h| pre_positions.get(&h).copied())
                    .or(actor.ai.nav_target);
                if let Some(goal) = goal {
                    let gdx = goal[0] - actor.position[0];
                    let gdz = goal[2] - actor.position[2];
                    if (gdx * gdx + gdz * gdz).sqrt() > actor.ai.goal_range {
                        let wp = self
                            .nav_world
                            .next_waypoint(actor.position, goal, actor.ai.waypoint_range)
                            .unwrap_or([goal[0], goal[2]]);
                        let dx = wp[0] - actor.position[0];
                        let dz = wp[1] - actor.position[2];
                        let dist = (dx * dx + dz * dz).sqrt();
                        if dist > 1e-3 {
                            let target_yaw = dx.atan2(dz);
                            let cur_yaw = actor.facing[0].atan2(actor.facing[2]);
                            let diff = (target_yaw - cur_yaw + std::f32::consts::PI)
                                .rem_euclid(std::f32::consts::TAU)
                                - std::f32::consts::PI;
                            let max_turn = actor.ai.turn_speed.max(1.0) * dt;
                            let new_yaw = cur_yaw + diff.clamp(-max_turn, max_turn);
                            actor.facing = [new_yaw.sin(), 0.0, new_yaw.cos()];
                            actor.rot[1] = new_yaw - actor.base_yaw;
                            self.pending_actions.push(HostAction::ActorRotated {
                                actor: handle,
                                rot: actor.rot,
                            });
                        }
                    }
                }
            }
            if actor.vel[0].abs() > 1e-5
                || actor.vel[1].abs() > 1e-5
                || actor.vel[2].abs() > 1e-5
                || actor.vel_gravity.abs() > 1e-5
            {
                actor.vel[1] -= actor.vel_gravity * dt;
                let (vx, vy, vz) = if actor.vel_relative {
                    let (s, c) = actor.rot[1].sin_cos();
                    (
                        actor.vel[0] * c + actor.vel[2] * s,
                        actor.vel[1],
                        -actor.vel[0] * s + actor.vel[2] * c,
                    )
                } else {
                    (actor.vel[0], actor.vel[1], actor.vel[2])
                };
                actor.position[0] += vx * dt;
                actor.position[1] += vy * dt;
                actor.position[2] += vz * dt;
                self.pending_actions.push(HostAction::ActorMoved {
                    actor: handle,
                    position: actor.position,
                });
            }
            if actor.ai.move_forward_speed.abs() > 1e-4 && !actor.dead {
                let spd = actor.ai.move_forward_speed;
                actor.position[0] += actor.facing[0] * spd * dt;
                actor.position[2] += actor.facing[2] * spd * dt;
                self.pending_actions.push(HostAction::ActorMoved {
                    actor: handle,
                    position: actor.position,
                });
            }
            if let Some((start, end, mut elapsed, dur)) = actor.move_target {
                elapsed += dt;
                let t = if dur <= 1e-4 {
                    1.0
                } else {
                    (elapsed / dur).clamp(0.0, 1.0)
                };
                actor.position = [
                    start[0] + (end[0] - start[0]) * t,
                    start[1] + (end[1] - start[1]) * t,
                    start[2] + (end[2] - start[2]) * t,
                ];
                self.pending_actions.push(HostAction::ActorMoved {
                    actor: handle,
                    position: actor.position,
                });
                if t >= 1.0 {
                    actor.move_target = None;
                } else {
                    actor.move_target = Some((start, end, elapsed, dur));
                }
            }
            if let Some((start_r, end_r, mut elapsed, dur)) = actor.rot_target {
                elapsed += dt;
                let t = if dur <= 1e-4 {
                    1.0
                } else {
                    (elapsed / dur).clamp(0.0, 1.0)
                };
                actor.rot = [
                    start_r[0] + (end_r[0] - start_r[0]) * t,
                    start_r[1] + (end_r[1] - start_r[1]) * t,
                    start_r[2] + (end_r[2] - start_r[2]) * t,
                ];
                let yaw = actor.base_yaw + actor.rot[1];
                actor.facing = [yaw.sin(), 0.0, yaw.cos()];
                self.pending_actions.push(HostAction::ActorRotated {
                    actor: handle,
                    rot: actor.rot,
                });
                if t >= 1.0 {
                    actor.rot_target = None;
                } else {
                    actor.rot_target = Some((start_r, end_r, elapsed, dur));
                }
            } else if actor.ang_vel[0].abs() > 1e-5
                || actor.ang_vel[1].abs() > 1e-5
                || actor.ang_vel[2].abs() > 1e-5
            {
                actor.rot[0] += actor.ang_vel[0] * dt;
                actor.rot[1] += actor.ang_vel[1] * dt;
                actor.rot[2] += actor.ang_vel[2] * dt;
                let yaw = actor.base_yaw + actor.rot[1];
                actor.facing = [yaw.sin(), 0.0, yaw.cos()];
                self.pending_actions.push(HostAction::ActorRotated {
                    actor: handle,
                    rot: actor.rot,
                });
            }
        }
        // Step AI weapon firing (`AiwUseWeaponForRounds` / `AiwUseWeaponAtWill`).
        let av = self.avatar_handle;
        let av_pos = self.actors.get(&av).map(|a| a.position);
        let mut weapon_fires = Vec::new();
        let actor_positions: BTreeMap<u32, [f32; 3]> =
            self.actors.iter().map(|(&h, a)| (h, a.position)).collect();
        for (&handle, actor) in &mut self.actors {
            if actor.dead
                || !actor.ai.weapon_control_enabled
                || (actor.ai.fire_rounds <= 0 && !actor.ai.fire_at_will)
            {
                continue;
            }
            actor.ai.fire_cooldown = (actor.ai.fire_cooldown - dt).max(0.0);
            if actor.ai.fire_cooldown > 0.0 {
                continue;
            }
            let Some(wname) = actor.ai.selected_weapon.clone() else {
                continue;
            };
            let rof = self
                .weapon_lib
                .as_ref()
                .and_then(|vl| vl.lookup_weapon(&wname))
                .map(|s| s.rate_of_fire)
                // Guess: used only when the weapon has no weapons.lib record.
                .unwrap_or(0.75);
            actor.ai.fire_cooldown = rof;
            if actor.ai.fire_rounds > 0 {
                actor.ai.fire_rounds -= 1;
            }
            let origin = [
                actor.position[0],
                actor.position[1] + AI_MUZZLE_HEIGHT,
                actor.position[2],
            ];
            let tgt_pos = actor
                .ai
                .weapon_target_actor
                .and_then(|th| actor_positions.get(&th).copied())
                .map(|p| {
                    [
                        p[0] + actor.ai.weapon_target_offset[0],
                        p[1] + actor.ai.weapon_target_offset[1],
                        p[2] + actor.ai.weapon_target_offset[2],
                    ]
                })
                .or(actor.ai.weapon_target_pos)
                .or_else(|| av_pos.map(|p| [p[0], p[1] + 0.6, p[2]]));
            let dir = if let Some(tp) = tgt_pos {
                let dx = tp[0] - origin[0];
                let dy = tp[1] - origin[1];
                let dz = tp[2] - origin[2];
                let len = (dx * dx + dy * dy + dz * dz).sqrt();
                if len > 1e-4 {
                    [dx / len, dy / len, dz / len]
                } else {
                    actor.facing
                }
            } else {
                actor.facing
            };
            weapon_fires.push(HostAction::AiWeaponFire {
                owner: handle,
                origin,
                dir,
                weapon: wname,
            });
        }
        self.pending_actions.extend(weapon_fires);
        for (&handle, pf) in &mut self.path_followers {
            if !pf.running || pf.path_handle == 0 {
                continue;
            }
            let Some(sp) = self.paths.get(pf.path_handle as usize - 1) else {
                continue;
            };
            let len = sp.length();
            let speed = if pf.current_speed.abs() > 1e-4 {
                pf.current_speed
            } else {
                pf.target_speed
            };
            if speed.abs() > 1e-4 && len > 1e-4 {
                pf.distance += speed * dt;
                // A periodic (closed) path loops; an open one stops at its ends. Looping is our
                // reading of the closed flag, not something the data states.
                let reached_end = !sp.is_periodic() && pf.distance >= len;
                pf.distance = if sp.is_periodic() {
                    pf.distance.rem_euclid(len)
                } else {
                    pf.distance.clamp(0.0, len)
                };
                if reached_end {
                    pf.running = false;
                }
                let t = sp.t_from_distance(pf.distance);
                let pos = sp.eval(t);
                if let Some(a) = self.actors.get_mut(&handle) {
                    a.position = pos;
                }
                self.pending_actions.push(HostAction::ActorMoved {
                    actor: handle,
                    position: pos,
                });
            }
        }
        // Second pass: update `slaveTo` followers.
        let has_slaves = self.actors.values().any(|a| a.slave_to.is_some());
        if has_slaves {
            let mut snapshots: Vec<(u32, SlaveLink)> = Vec::new();
            for (&h, a) in &self.actors {
                if let Some(link) = &a.slave_to {
                    snapshots.push((h, link.clone()));
                }
            }
            for (h, link) in snapshots {
                let Some((tpos, trot)) = self
                    .actors
                    .values()
                    .find(|t| t.name.eq_ignore_ascii_case(&link.target_name))
                    .map(|t| (t.position, t.rot))
                else {
                    continue;
                };
                if let Some(a) = self.actors.get_mut(&h) {
                    let (s, c) = trot[1].sin_cos();
                    let new_pos = if link.lock_orient {
                        [
                            tpos[0] + link.offset[0] * c + link.offset[2] * s,
                            tpos[1] + link.offset[1],
                            tpos[2] - link.offset[0] * s + link.offset[2] * c,
                        ]
                    } else {
                        [
                            tpos[0] + link.offset[0],
                            tpos[1] + link.offset[1],
                            tpos[2] + link.offset[2],
                        ]
                    };
                    if new_pos != a.position {
                        a.position = new_pos;
                        self.pending_actions.push(HostAction::ActorMoved {
                            actor: h,
                            position: new_pos,
                        });
                    }
                    if link.lock_orient {
                        let new_rot = [
                            trot[0] + link.rot_offset[0],
                            trot[1] + link.rot_offset[1],
                            trot[2] + link.rot_offset[2],
                        ];
                        if new_rot != a.rot {
                            a.rot = new_rot;
                            a.facing = [new_rot[1].sin(), 0.0, new_rot[1].cos()];
                            self.pending_actions.push(HostAction::ActorRotated {
                                actor: h,
                                rot: new_rot,
                            });
                        }
                    }
                }
            }
        }
        // Third pass: check `eventN` proximity triggers.
        if !self.events.is_empty() {
            let mut prox_fire = Vec::new();
            for (&h, evs) in &mut self.events {
                let Some(owner_pos) = self.actors.get(&h).map(|a| a.position) else {
                    continue;
                };
                for ev in evs.iter_mut() {
                    if ev.event_type != "proximity" || (ev.once && ev.fired) {
                        continue;
                    }
                    let target_handle = if ev.prox_actor.is_empty()
                        || ev.prox_actor.eq_ignore_ascii_case("player")
                    {
                        Some(self.avatar_handle)
                    } else {
                        self.name_to_handle
                            .get(&ev.prox_actor.to_ascii_lowercase())
                            .copied()
                    };
                    let inside = target_handle
                        .and_then(|th| self.actors.get(&th))
                        .is_some_and(|ta| {
                            let dx = ta.position[0] - owner_pos[0];
                            let dy = ta.position[1] - owner_pos[1];
                            let dz = ta.position[2] - owner_pos[2];
                            dx * dx + dy * dy + dz * dz <= ev.prox_dist * ev.prox_dist
                        });
                    if inside && !ev.fired {
                        ev.fired = true;
                        prox_fire.push((h, target_handle.unwrap_or(h), ev.cmd.clone()));
                    } else if !inside && !ev.once {
                        ev.fired = false;
                    }
                }
            }
            for (owner, trig, cmd) in prox_fire {
                self.exec_command(owner, trig, cmd);
            }
        }
    }

    pub fn coverage(&self) -> (usize, usize, usize) {
        (self.real_calls, self.stub_calls, self.unknown_calls)
    }

    /// Applies queued message/routing actions to `world` and returns remaining
    /// visual/audio actions (PlaySfx, Speak, StartAction, StartMotion, ActorHidden).
    pub fn apply_to_world(&mut self, world: &mut ScriptWorld) -> Vec<HostAction> {
        let mut external = Vec::new();
        let pending = std::mem::take(&mut self.pending_actions);
        for action in &pending {
            match action {
                HostAction::SendToActor {
                    target, msg, data, ..
                } => {
                    self.component_message(Some(*target), msg);
                    self.perception_message(Some(*target), msg, data);
                }
                HostAction::SendToAll { msg, data, .. } => {
                    self.component_message(None, msg);
                    self.perception_message(None, msg, data);
                }
                _ => {}
            }
            // No script handles a `PlayCutScene` message: the engine does, playing the `.cut`
            // named by the command's `data` (5 `.AP` commands, e.g. `a1_egypt`
            // `CutsceneTrigger2` → `cutscene/egy001.cut`).
            if let HostAction::SendToAll { msg, data, .. } | HostAction::SendToActor { msg, data, .. } =
                action
            {
                if let Value::Str(node) = data {
                    if msg.eq_ignore_ascii_case("ResetAnimationDrivers") {
                        external.push(HostAction::ResetAnimationDrivers {
                            node: node.trim().to_owned(),
                        });
                    }
                }
                if let Value::Str(cut) = data {
                    if msg.eq_ignore_ascii_case("PlayCutScene") && !cut.trim().is_empty() {
                        external.push(HostAction::PlayCutScene {
                            name: cut.trim().to_owned(),
                        });
                    }
                }
            }
            if let HostAction::ActorDied { actor } = action {
                self.perception_actor_died(*actor);
            }
        }
        for action in pending {
            match action {
                HostAction::RouteMessage {
                    actor,
                    msg,
                    function,
                } => {
                    if let Some(inst) = world.instances.iter_mut().find(|i| i.self_handle == actor)
                    {
                        inst.add_route(msg, function);
                    }
                }
                HostAction::SendToActor {
                    target,
                    sender,
                    msg,
                    data,
                } => {
                    if msg == "Teleport" && target == self.avatar_handle {
                        if let Value::Handle(dest_h) = data {
                            if let Some((pos, yaw)) =
                                self.actors.get(&dest_h).map(|a| (a.position, a.rot[1]))
                            {
                                if let Some(a) = self.actors.get_mut(&target) {
                                    a.position = pos;
                                    a.rot[1] = yaw;
                                    a.facing = [yaw.sin(), 0.0, yaw.cos()];
                                }
                                external.push(HostAction::TeleportAvatar { pos, yaw });
                                world.send_to_actor(
                                    sender,
                                    target,
                                    "TeleportComplete".to_owned(),
                                    Value::Int(0),
                                );
                            }
                        }
                    }
                    world.send_to_actor(target, sender, msg, data);
                }
                HostAction::SendToAll { sender, msg, data } => {
                    let done = if msg.eq_ignore_ascii_case("Tutorial") {
                        tutorial_done_message(&data.as_str())
                    } else {
                        None
                    };
                    world.send_to_all(sender, msg, data);
                    if let Some(done) = done {
                        world.send_to_all(sender, done.to_owned(), Value::Int(0));
                    }
                }
                other => external.push(other),
            }
        }
        external
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        x
    }

    fn next_unit_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    fn record_call(&mut self, name: &str, kind: ImplKind) {
        match kind {
            ImplKind::Real => self.real_calls += 1,
            ImplKind::Stub => self.stub_calls += 1,
            ImplKind::Unknown => self.unknown_calls += 1,
        }
        let entry = self
            .calls_by_name
            .entry(name.to_owned())
            .or_insert((kind, 0));
        entry.1 += 1;
    }

    fn default_returns(sig: &NativeSig) -> Vec<Value> {
        let mut out = Vec::with_capacity(sig.ret);
        for i in 0..sig.ret {
            let ty = sig.ret_types.get(i).copied().unwrap_or(RetType::Int);
            let val = match ty {
                RetType::Int => Value::Int(0),
                RetType::Float => Value::Float(0.0),
                RetType::Str => Value::Str(String::new()),
                RetType::Handle => Value::Handle(0),
            };
            out.push(val);
        }
        out
    }
}

impl Host for WorldHost {
    fn call_native(
        &mut self,
        caller: u32,
        name: &str,
        args: &[Value],
        sig: &NativeSig,
    ) -> Result<Vec<Value>, String> {
        if name.starts_with("Aib") || name == "AicSetTerrainCollisions" {
            if let Some(a) = self.actors.get_mut(&caller) {
                a.ai.has_body = true;
            }
        }
        if name.starts_with("Aip") {
            self.ensure_perception(caller);
        }
        let out = match name {
            "GameTime" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Float(self.time)]
            }
            "GetWorldName" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Str(self.world_name.clone())]
            }
            "Players_GetAvatar" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Handle(self.avatar_handle)]
            }
            "Players_GetActor" | "Players_GetActorHandle" => {
                self.record_call(name, ImplKind::Real);
                let idx = args.first().map(Value::as_i32).unwrap_or(0);
                let h = if idx == 0 { self.avatar_handle } else { 0 };
                vec![Value::Handle(h)]
            }
            "GetRandomReal" => {
                self.record_call(name, ImplKind::Real);
                let lo = args.first().map(Value::as_f32).unwrap_or(0.0);
                let hi = args.get(1).map(Value::as_f32).unwrap_or(1.0);
                let u = self.next_unit_f32();
                vec![Value::Float(lo + (hi - lo) * u)]
            }
            "GetRandomInt" => {
                self.record_call(name, ImplKind::Real);
                let lo = args.first().map(Value::as_i32).unwrap_or(0);
                let hi = args.get(1).map(Value::as_i32).unwrap_or(lo);
                let val = if hi <= lo {
                    lo
                } else {
                    let span = (hi as i64 - lo as i64 + 1) as u64;
                    lo + (self.next_u64() % span) as i32
                };
                vec![Value::Int(val)]
            }
            "sprintf" => {
                self.record_call(name, ImplKind::Real);
                let fmt = args.first().map(Value::as_str).unwrap_or_default();
                let rest = if args.len() > 1 { &args[1..] } else { &[] };
                vec![Value::Str(format_sprintf(&fmt, rest))]
            }
            // Math natives below: formulas read from their Wilbur.exe handlers and checked by
            // running the handlers in an emulator (R2, docs/exe-notes.md).
            "min" | "max" => {
                self.record_call(name, ImplKind::Real);
                let a = args.first().map(Value::as_f32).unwrap_or(0.0);
                let b = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let r = if name == "min" {
                    if a < b {
                        a
                    } else {
                        b
                    }
                } else if a > b {
                    a
                } else {
                    b
                };
                vec![Value::Float(r)]
            }
            "Clamp" => {
                self.record_call(name, ImplKind::Real);
                let x = args.first().map(Value::as_f32).unwrap_or(0.0);
                let lo = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let hi = args.get(2).map(Value::as_f32).unwrap_or(0.0);
                let r = if x < lo {
                    lo
                } else if x > hi {
                    hi
                } else {
                    x
                };
                vec![Value::Float(r)]
            }
            "SameSign" => {
                self.record_call(name, ImplKind::Real);
                let a = args.first().map(Value::as_f32).unwrap_or(0.0);
                let b = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                vec![Value::Int(i32::from((a < 0.0) == (b < 0.0)))]
            }
            "MoveToZero" => {
                self.record_call(name, ImplKind::Real);
                let v = args.first().map(Value::as_f32).unwrap_or(0.0);
                let d = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                vec![Value::Float(move_to_zero(v, d))]
            }
            "LinearMap" | "LinearMapClamped" | "SmoothMap" => {
                self.record_call(name, ImplKind::Real);
                let f = |i: usize| args.get(i).map(Value::as_f32).unwrap_or(0.0);
                let (x, in0, in1, out0, out1) = (f(0), f(1), f(2), f(3), f(4));
                let mut t = (x - in0) / (in1 - in0);
                if name == "SmoothMap" {
                    t = smoothstep(t.clamp(0.0, 1.0));
                }
                let mut r = out0 + t * (out1 - out0);
                if name == "LinearMapClamped" {
                    let (lo, hi) = if out0 < out1 {
                        (out0, out1)
                    } else {
                        (out1, out0)
                    };
                    r = if r < lo {
                        lo
                    } else if r > hi {
                        hi
                    } else {
                        r
                    };
                }
                vec![Value::Float(r)]
            }
            "InterpolateCubic" => {
                self.record_call(name, ImplKind::Real);
                let f = |i: usize| args.get(i).map(Value::as_f32).unwrap_or(0.0);
                let (a, b, t) = (f(0), f(1), f(2));
                vec![Value::Float(a + (b - a) * smoothstep(t))]
            }
            "InterpolateCubicVec3" | "InterpolateCubicDerivativeVec3" => {
                self.record_call(name, ImplKind::Real);
                let (a, b) = read_two_vec3(args);
                let t = args.get(6).map(Value::as_f32).unwrap_or(0.0);
                let k = if name == "InterpolateCubicVec3" {
                    smoothstep(t)
                } else {
                    6.0 * t * (1.0 - t)
                };
                let base = if name == "InterpolateCubicVec3" {
                    a
                } else {
                    [0.0; 3]
                };
                vec3_values([
                    base[0] + (b[0] - a[0]) * k,
                    base[1] + (b[1] - a[1]) * k,
                    base[2] + (b[2] - a[2]) * k,
                ])
            }
            "Vector3CrossProduct" => {
                self.record_call(name, ImplKind::Real);
                let (a, b) = read_two_vec3(args);
                vec3_values([
                    a[1] * b[2] - a[2] * b[1],
                    a[2] * b[0] - a[0] * b[2],
                    a[0] * b[1] - a[1] * b[0],
                ])
            }
            "Vector3Rotate" => {
                self.record_call(name, ImplKind::Real);
                let (v, ang) = read_two_vec3(args);
                vec3_values(vec_mul_mat(v, &euler_matrix(ang)))
            }
            "Vector3RotateAxisAngle" => {
                self.record_call(name, ImplKind::Real);
                let (v, axis) = read_two_vec3(args);
                let deg = args.get(6).map(Value::as_f32).unwrap_or(0.0);
                vec3_values(vec_mul_mat(v, &axis_angle_matrix(axis, deg)))
            }
            "Matrix3x3Multiply" => {
                self.record_call(name, ImplKind::Real);
                let (m, n) = (read_mat3(args, 0), read_mat3(args, 9));
                let mut r = [[0.0f32; 3]; 3];
                for (i, row) in r.iter_mut().enumerate() {
                    *row = vec_mul_mat(m[i], &n);
                }
                mat3_values(&r)
            }
            "Matrix3x3MultiplyVector" => {
                self.record_call(name, ImplKind::Real);
                let m = read_mat3(args, 0);
                vec3_values(vec_mul_mat(read_vec3(args, 9), &m))
            }
            "Matrix3x3SetRow0" | "Matrix3x3SetRow1" | "Matrix3x3SetRow2" => {
                self.record_call(name, ImplKind::Real);
                let mut m = read_mat3(args, 0);
                let row = (name.as_bytes()[name.len() - 1] - b'0') as usize;
                m[row] = read_vec3(args, 9);
                mat3_values(&m)
            }
            "Matrix3x3GetFacingVector" => {
                self.record_call(name, ImplKind::Real);
                vec3_values(read_mat3(args, 0)[2])
            }
            "Matrix3x3Rotate" => {
                self.record_call(name, ImplKind::Real);
                // M x (Ry . Rx . Rz): a different order from Vector3Rotate's builder; found by
                // running the handler on random inputs (only order that matches).
                let m = read_mat3(args, 0);
                let a = read_vec3(args, 9);
                let r = mat_mul(
                    &mat_mul(&axis_rot(1, a[1]), &axis_rot(0, a[0])),
                    &axis_rot(2, a[2]),
                );
                let mut out = [[0.0f32; 3]; 3];
                for (i, row) in out.iter_mut().enumerate() {
                    *row = vec_mul_mat(m[i], &r);
                }
                mat3_values(&out)
            }
            // Its handler calls engine helpers outside plain math (1 script call): returns the
            // matrix unrotated, like before the signature fix.
            "Matrix3x3RotateAxisAngle" => {
                self.record_call(name, ImplKind::Stub);
                mat3_values(&read_mat3(args, 0))
            }
            "StrChar" => {
                self.record_call(name, ImplKind::Real);
                let s = args.first().map(Value::as_str).unwrap_or_default();
                let i = args.get(1).map(Value::as_i32).unwrap_or(0);
                let c = usize::try_from(i)
                    .ok()
                    .and_then(|i| s.as_bytes().get(i))
                    .map_or(0, |&b| b as i8 as i32);
                vec![Value::Int(c)]
            }
            "SpawnerGetHeadingFromLookAtPoint" => {
                self.record_call(name, ImplKind::Real);
                let (from, to) = read_two_vec3(args);
                vec![Value::Float((to[0] - from[0]).atan2(to[2] - from[2]))]
            }
            // Orientation as a 3x3 row matrix: right, up, forward. Built from the actor's
            // facing (yaw only), matching the exe's Euler matrix for a pure yaw.
            "ActorGetOrientation" | "ActorGetBodyToWorld" | "InstanceGetBodyToWorld" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let f = self.actors.get(&h).map_or([0.0, 0.0, 1.0], |a| a.facing);
                let len = (f[0] * f[0] + f[2] * f[2]).sqrt();
                let fw = if len > 1e-6 {
                    [f[0] / len, 0.0, f[2] / len]
                } else {
                    [0.0, 0.0, 1.0]
                };
                mat3_values(&[[fw[2], 0.0, -fw[0]], [0.0, 1.0, 0.0], fw])
            }
            // Float arrays (handlers 0x4A2870..0x4A2C30). ArrayCreate/Destroy/Remove run
            // through SecuROM code, so their details are guesses: ids from 1, ordered removal.
            "ArrayCreate" => {
                self.record_call(name, ImplKind::Real);
                let id = self.next_array;
                self.next_array += 1;
                self.arrays.insert(id, Vec::new());
                vec![Value::Int(id)]
            }
            "ArrayDestroy" | "ArrayClear" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                if name == "ArrayDestroy" {
                    self.arrays.remove(&id);
                } else if let Some(a) = self.arrays.get_mut(&id) {
                    a.clear();
                }
                Vec::new()
            }
            "ArrayAdd" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let v = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let ok = self.arrays.get_mut(&id).map(|a| a.push(v)).is_some();
                vec![Value::Int(i32::from(ok))]
            }
            "ArrayGet" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let i = args.get(1).map(Value::as_i32).unwrap_or(-1);
                let v = self
                    .arrays
                    .get(&id)
                    .and_then(|a| usize::try_from(i).ok().and_then(|i| a.get(i)))
                    .copied();
                vec![
                    Value::Int(i32::from(v.is_some())),
                    Value::Float(v.unwrap_or(0.0)),
                ]
            }
            "ArraySize" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let n = self.arrays.get(&id).map_or(0, Vec::len);
                vec![Value::Int(n as i32)]
            }
            "ArrayRemove" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let i = args.get(1).map(Value::as_i32).unwrap_or(-1);
                let ok = match (self.arrays.get_mut(&id), usize::try_from(i)) {
                    (Some(a), Ok(i)) if i < a.len() => {
                        a.remove(i);
                        true
                    }
                    _ => false,
                };
                vec![Value::Int(i32::from(ok))]
            }
            // Hash tables (handlers 0x4a2d40..0x4a2f70). The handlers are plain stack code;
            // the table itself runs through SecuROM, so these are guesses: ids from 1,
            // case-sensitive keys, `HashAdd` overwrites an existing key.
            "HashCreate" => {
                self.record_call(name, ImplKind::Real);
                let id = self.next_hash;
                self.next_hash += 1;
                self.hashes.insert(id, BTreeMap::new());
                vec![Value::Int(id)]
            }
            "HashDestroy" | "HashClear" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                if name == "HashDestroy" {
                    self.hashes.remove(&id);
                } else if let Some(h) = self.hashes.get_mut(&id) {
                    h.clear();
                }
                Vec::new()
            }
            "HashAdd" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let key = args.get(1).map(Value::as_str).unwrap_or_default();
                let v = args.get(2).map(Value::as_f32).unwrap_or(0.0);
                let ok = self.hashes.get_mut(&id).map(|h| h.insert(key, v)).is_some();
                vec![Value::Int(i32::from(ok))]
            }
            "HashFind" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let key = args.get(1).map(Value::as_str).unwrap_or_default();
                let v = self.hashes.get(&id).and_then(|h| h.get(&key)).copied();
                vec![
                    Value::Int(i32::from(v.is_some())),
                    Value::Float(v.unwrap_or(0.0)),
                ]
            }
            "HashRemove" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let key = args.get(1).map(Value::as_str).unwrap_or_default();
                let ok = self
                    .hashes
                    .get_mut(&id)
                    .is_some_and(|h| h.remove(&key).is_some());
                vec![Value::Int(i32::from(ok))]
            }
            "Vector3Add" => {
                self.record_call(name, ImplKind::Real);
                let (a, b) = read_two_vec3(args);
                vec![
                    Value::Float(a[0] + b[0]),
                    Value::Float(a[1] + b[1]),
                    Value::Float(a[2] + b[2]),
                ]
            }
            "Vector3Sub" => {
                self.record_call(name, ImplKind::Real);
                let (a, b) = read_two_vec3(args);
                vec![
                    Value::Float(a[0] - b[0]),
                    Value::Float(a[1] - b[1]),
                    Value::Float(a[2] - b[2]),
                ]
            }
            "Vector3Cross" => {
                self.record_call(name, ImplKind::Real);
                let (a, b) = read_two_vec3(args);
                vec![
                    Value::Float(a[1] * b[2] - a[2] * b[1]),
                    Value::Float(a[2] * b[0] - a[0] * b[2]),
                    Value::Float(a[0] * b[1] - a[1] * b[0]),
                ]
            }
            "Vector3Scale" => {
                self.record_call(name, ImplKind::Real);
                let v = read_vec3(args, 0);
                let s = args.get(3).map(Value::as_f32).unwrap_or(1.0);
                vec![
                    Value::Float(v[0] * s),
                    Value::Float(v[1] * s),
                    Value::Float(v[2] * s),
                ]
            }
            "Vector3Normalize" => {
                self.record_call(name, ImplKind::Real);
                let v = read_vec3(args, 0);
                let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                if len > 1e-8 {
                    vec![
                        Value::Float(v[0] / len),
                        Value::Float(v[1] / len),
                        Value::Float(v[2] / len),
                    ]
                } else {
                    vec![Value::Float(0.0), Value::Float(0.0), Value::Float(0.0)]
                }
            }
            "Vector3Length" => {
                self.record_call(name, ImplKind::Real);
                let v = read_vec3(args, 0);
                vec![Value::Float(
                    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt(),
                )]
            }
            "Vector3LengthSquared" => {
                self.record_call(name, ImplKind::Real);
                let v = read_vec3(args, 0);
                vec![Value::Float(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])]
            }
            "ActorGetRotationY" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let yaw = self
                    .actors
                    .get(&h)
                    .map_or(0.0, |a| wrap_angle(a.base_yaw + a.rot[1]));
                vec![Value::Float(yaw)]
            }
            "AngleDelta" => {
                self.record_call(name, ImplKind::Real);
                let a = args.first().map(Value::as_f32).unwrap_or(0.0);
                let b = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                // `AngleDelta(from, to)` = signed turn from `from` to `to`: Prometheus and
                // robotscrewball compute `end = start + AngleDelta(start, end)`.
                vec![Value::Float(wrap_angle(b - a))]
            }
            "NormalAngle" => {
                self.record_call(name, ImplKind::Real);
                let a = args.first().map(Value::as_f32).unwrap_or(0.0);
                vec![Value::Float(wrap_angle(a))]
            }
            "Sign" => {
                self.record_call(name, ImplKind::Real);
                let v = args.first().map(Value::as_f32).unwrap_or(0.0);
                let s = if v > 0.0 {
                    1.0
                } else if v < 0.0 {
                    -1.0
                } else {
                    0.0
                };
                vec![Value::Float(s)]
            }
            // swingingDoor.sx: RotateToYVel(self, world yaw, rad/s) turns the door the short
            // way round to that yaw at that angular speed.
            "RotateToYVel" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let yaw = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let speed = args.get(2).map(Value::as_f32).unwrap_or(0.0).abs();
                if let Some(a) = self.actors.get_mut(&h) {
                    let diff = wrap_angle(yaw - (a.base_yaw + a.rot[1]));
                    let end = [a.rot[0], a.rot[1] + diff, a.rot[2]];
                    let dur = if speed > 1e-6 {
                        diff.abs() / speed
                    } else {
                        0.0
                    };
                    a.ang_vel = [0.0; 3];
                    a.rot_target = Some((a.rot, end, 0.0, dur));
                }
                Vec::new()
            }
            "Vector3DotProduct" => {
                self.record_call(name, ImplKind::Real);
                let (a, b) = read_two_vec3(args);
                vec![Value::Float(a[0] * b[0] + a[1] * b[1] + a[2] * b[2])]
            }
            "SetPersistentGlobalData" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                let val = args.get(1).cloned().unwrap_or(Value::Int(0));
                let existing = self
                    .game_state
                    .persistent_global
                    .keys()
                    .find(|k| k.eq_ignore_ascii_case(&key))
                    .cloned();
                let k = existing.unwrap_or(key);
                self.game_state.persistent_global.insert(k, val);
                self.sync_missions();
                Vec::new()
            }
            "GetPersistentGlobalData" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                let val = self
                    .game_state
                    .persistent_global
                    .get(&key)
                    .or_else(|| {
                        self.game_state
                            .persistent_global
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case(&key))
                            .map(|(_, v)| v)
                    })
                    .cloned()
                    .unwrap_or(Value::Int(0));
                vec![val]
            }
            "UnsetPersistentGlobalData" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                self.game_state.persistent_global.remove(&key);
                Vec::new()
            }
            "IsSetPersistentGlobalData" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                vec![Value::Int(i32::from(
                    self.game_state.persistent_global.contains_key(&key),
                ))]
            }
            "SetPersistentWorldData" => {
                self.record_call(name, ImplKind::Real);
                let cat = args.first().map(Value::as_str).unwrap_or_default();
                let key = args.get(1).map(Value::as_str).unwrap_or_default();
                let val = args.get(2).cloned().unwrap_or(Value::Int(0));
                let world = self.world_name.clone();
                self.game_state.set_world_data(&world, &cat, &key, val);
                Vec::new()
            }
            "GetPersistentWorldData" => {
                self.record_call(name, ImplKind::Real);
                let cat = args.first().map(Value::as_str).unwrap_or_default();
                let key = args.get(1).map(Value::as_str).unwrap_or_default();
                let val = self
                    .game_state
                    .get_world_data(&self.world_name, &cat, &key)
                    .cloned()
                    .unwrap_or(Value::Int(0));
                vec![val]
            }
            "AddInventory" => {
                self.record_call(name, ImplKind::Real);
                let item = args.get(1).map(Value::as_str).unwrap_or_default();
                let count = args.get(2).map(Value::as_i32).unwrap_or(1);
                self.game_state.add_inventory(&item, count);
                self.sync_missions();
                Vec::new()
            }
            "GetInventory" => {
                self.record_call(name, ImplKind::Real);
                let item = args.get(1).map(Value::as_str).unwrap_or_default();
                vec![Value::Int(self.game_state.get_inventory(&item))]
            }
            // Wilbur.exe 0x4293c0: completes the first active sub/side task (or main task with
            // no submissions) and runs the exe's hard-coded story steps; see GameState.
            "MissionTaskComplete" => {
                self.record_call(name, ImplKind::Real);
                if let Some(ev) = self.game_state.mission_task_complete(&self.world_name) {
                    println!(
                        "mission: MissionTaskComplete -> [{}] earned={:?}",
                        ev.section, ev.earned_item
                    );
                    self.queue_mission_event_actions(&ev);
                }
                self.sync_missions();
                Vec::new()
            }
            // StartMission (0x427150) starts the first not-started main task that has
            // submissions; RestoreMissionStates (0x427eb0) resets every task and rebuilds the
            // states from the items you hold. The port has no stored task state: it derives
            // "started" and "done" from held items each time, so both only re-check
            // completion. 🔍 The exe's task-start method itself is behind SecuROM.
            "StartMission" | "RestoreMissionStates" => {
                self.record_call(name, ImplKind::Real);
                self.sync_missions();
                Vec::new()
            }
            // ❓ Return values 1 = has an open task, 2 = all done, 0 = none are the port's
            // choice; the exe's encoding is unread.
            "GetMissionState" => {
                self.record_call(name, ImplKind::Stub);
                let state = match args.first() {
                    Some(Value::Handle(h)) => {
                        let m = self.actor_mission_name(*h).unwrap_or_default();
                        self.game_state.npc_mission_state(&self.world_name, &m)
                    }
                    Some(v) => {
                        let m = v.as_str();
                        self.game_state.npc_mission_state(&self.world_name, &m)
                    }
                    None => 0,
                };
                vec![Value::Int(state)]
            }
            "GetMissionSayExt" => {
                self.record_call(name, ImplKind::Stub);
                vec![Value::Str(String::new())]
            }
            "ShowMissionMessage"
            | "ViewUnlock"
            | "ClearActorsForAllCollectibles"
            | "LookUpActorsForAllCollectibles" => {
                self.record_call(name, ImplKind::Stub);
                Vec::new()
            }
            "GetNearestActorByMissionName" => {
                self.record_call(name, ImplKind::Real);
                let from = args.first().map(Value::as_handle).unwrap_or(caller);
                let wanted = args.get(1).map(Value::as_str).unwrap_or_default();
                let origin = self.actors.get(&from).map_or([0.0; 3], |a| a.position);
                let nearest = self
                    .actors
                    .iter()
                    .filter(|(h, a)| {
                        **h != from
                            && !a.dead
                            && a.params
                                .get("ai/missionname")
                                .is_some_and(|v| v.as_str().eq_ignore_ascii_case(&wanted))
                    })
                    .map(|(h, a)| {
                        let d: f32 = (0..3).map(|i| (a.position[i] - origin[i]).powi(2)).sum();
                        (*h, d)
                    })
                    .min_by(|x, y| x.1.total_cmp(&y.1))
                    .map_or(0, |(h, _)| h);
                vec![Value::Handle(nearest)]
            }
            "GetCollectibleStateByName" => {
                self.record_call(name, ImplKind::Real);
                let cname = args.first().map(Value::as_str).unwrap_or_default();
                vec![Value::Int(i32::from(
                    self.game_state.is_collectible_collected(&cname),
                ))]
            }
            "RewardCollectibleByName" | "RewardCollectiblesForBeatingChargeBallOpponent" => {
                self.record_call(name, ImplKind::Real);
                let cname = args.first().map(Value::as_str).unwrap_or_default();
                let world = self.world_name.clone();
                self.game_state.reward_collectible(&world, &cname);
                Vec::new()
            }
            "ActorCheckPersistentDeath" => {
                // Records the death so a later visit could skip the actor. 🔍 Nothing reads it
                // yet (spawning doesn't check it), hence Stub.
                self.record_call(name, ImplKind::Stub);
                let actor = args.first().map(Value::as_handle).unwrap_or(caller);
                if let Some(aname) = self.actors.get(&actor).map(|a| a.name.clone()) {
                    let world = self.world_name.clone();
                    self.game_state.set_world_data(
                        &world,
                        "persistent_death",
                        &aname,
                        Value::Int(1),
                    );
                }
                Vec::new()
            }
            "ParameterSetString" | "ParmSetString" => {
                self.record_call(name, ImplKind::Real);
                if args.len() >= 3 {
                    let target = args[0].as_handle();
                    let key = normalize_param_key(&args[1].as_str());
                    let val = args[2].clone();
                    if let Some(set) = self.param_sets.get_mut(&target) {
                        set.insert(key, val);
                    } else if let Some(a) = self.actors.get_mut(&target) {
                        a.params.insert(key, val);
                    } else {
                        self.params.insert(key, val);
                    }
                } else {
                    let key =
                        normalize_param_key(&args.first().map(Value::as_str).unwrap_or_default());
                    let val = args.get(1).cloned().unwrap_or(Value::Str(String::new()));
                    self.set_actor_param(caller, &key, val.clone());
                    self.params.insert(key, val);
                }
                Vec::new()
            }
            "ParmGetString" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                let val = self
                    .lookup_param(caller, &key)
                    .map(|v| Value::Str(v.as_str()))
                    .unwrap_or_else(|| Value::Str(String::new()));
                vec![val]
            }
            "ParmGetInt" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                let val = self
                    .lookup_param(caller, &key)
                    .map(|v| Value::Int(parse_param_int(&v)))
                    .unwrap_or(Value::Int(0));
                vec![val]
            }
            "ParmGetFloat" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                let val = self
                    .lookup_param(caller, &key)
                    .map(|v| Value::Float(parse_param_float(&v)))
                    .unwrap_or(Value::Float(0.0));
                vec![val]
            }
            "ActorGetPosition" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let pos = self.actors.get(&h).map(|a| a.position).unwrap_or([0.0; 3]);
                vec![
                    Value::Float(pos[0]),
                    Value::Float(pos[1]),
                    Value::Float(pos[2]),
                ]
            }
            "ActorSetPosition" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let pos = read_vec3(args, 1);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.position = pos;
                    a.move_target = None;
                }
                self.pending_actions.push(HostAction::ActorMoved {
                    actor: h,
                    position: pos,
                });
                Vec::new()
            }
            "PathFollower_SetPosition" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let pos = read_vec3(args, 1);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.position = pos;
                    a.move_target = None;
                }
                if let Some(pf) = self.path_followers.get_mut(&h) {
                    if let Some(sp) = pf
                        .path_handle
                        .checked_sub(1)
                        .and_then(|i| self.paths.get(i as usize))
                    {
                        pf.distance = sp.nearest_distance(pos);
                    }
                }
                self.pending_actions.push(HostAction::ActorMoved {
                    actor: h,
                    position: pos,
                });
                Vec::new()
            }
            "Path_GetPathByName" => {
                self.record_call(name, ImplKind::Real);
                let pname = args.first().map(Value::as_str).unwrap_or_default();
                let h = self
                    .paths
                    .iter()
                    .position(|p| p.name.eq_ignore_ascii_case(&pname))
                    .map_or(0, |i| i as u32 + 1);
                vec![Value::Handle(h)]
            }
            "Path_Length" => {
                self.record_call(name, ImplKind::Real);
                let ph = args.first().map(Value::as_handle).unwrap_or(0);
                let len = ph
                    .checked_sub(1)
                    .and_then(|i| self.paths.get(i as usize))
                    .map_or(0.0, |p| p.length());
                vec![Value::Float(len)]
            }
            "Path_PointFromT" => {
                self.record_call(name, ImplKind::Real);
                let ph = args.first().map(Value::as_handle).unwrap_or(0);
                let t = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let pt = ph
                    .checked_sub(1)
                    .and_then(|i| self.paths.get(i as usize))
                    .map_or([0.0; 3], |p| p.eval(t));
                vec![
                    Value::Float(pt[0]),
                    Value::Float(pt[1]),
                    Value::Float(pt[2]),
                ]
            }
            "Path_PointFromDistance" => {
                self.record_call(name, ImplKind::Real);
                let ph = args.first().map(Value::as_handle).unwrap_or(0);
                let d = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let pt = ph
                    .checked_sub(1)
                    .and_then(|i| self.paths.get(i as usize))
                    .map_or([0.0; 3], |p| p.eval(p.t_from_distance(d)));
                vec![
                    Value::Float(pt[0]),
                    Value::Float(pt[1]),
                    Value::Float(pt[2]),
                ]
            }
            "Path_NearestDistance" => {
                self.record_call(name, ImplKind::Real);
                let ph = args.first().map(Value::as_handle).unwrap_or(0);
                let pt = read_vec3(args, 1);
                let d = ph
                    .checked_sub(1)
                    .and_then(|i| self.paths.get(i as usize))
                    .map_or(0.0, |p| p.nearest_distance(pt));
                vec![Value::Float(d)]
            }
            "Path_TangentFromT" => {
                self.record_call(name, ImplKind::Real);
                let ph = args.first().map(Value::as_handle).unwrap_or(0);
                let t = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let tan = ph
                    .checked_sub(1)
                    .and_then(|i| self.paths.get(i as usize))
                    .map_or([0.0, 0.0, 1.0], |p| p.tangent(t));
                vec![
                    Value::Float(tan[0]),
                    Value::Float(tan[1]),
                    Value::Float(tan[2]),
                ]
            }
            "Path_TangentFromDistance" => {
                self.record_call(name, ImplKind::Real);
                let ph = args.first().map(Value::as_handle).unwrap_or(0);
                let d = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let tan = ph
                    .checked_sub(1)
                    .and_then(|i| self.paths.get(i as usize))
                    .map_or([0.0, 0.0, 1.0], |p| p.tangent(p.t_from_distance(d)));
                vec![
                    Value::Float(tan[0]),
                    Value::Float(tan[1]),
                    Value::Float(tan[2]),
                ]
            }
            "PathFollower_SetPath" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let ph = args.get(1).map(Value::as_handle).unwrap_or(0);
                self.path_followers.entry(h).or_default().path_handle = ph;
                Vec::new()
            }
            "PathFollower_GetPath" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let ph = self.path_followers.get(&h).map_or(0, |pf| pf.path_handle);
                vec![Value::Handle(ph)]
            }
            "PathFollower_Go" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                self.path_followers.entry(h).or_default().running = true;
                Vec::new()
            }
            "PathFollower_Stop" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                self.path_followers.entry(h).or_default().running = false;
                Vec::new()
            }
            "PathFollower_SetDistance" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let d = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                self.path_followers.entry(h).or_default().distance = d;
                Vec::new()
            }
            "PathFollower_GetDistance" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let d = self.path_followers.get(&h).map_or(0.0, |pf| pf.distance);
                vec![Value::Float(d)]
            }
            "PathFollower_SetCurrentSpeed" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let s = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                self.path_followers.entry(h).or_default().current_speed = s;
                Vec::new()
            }
            "PathFollower_GetCurrentSpeed" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let s = self
                    .path_followers
                    .get(&h)
                    .map_or(0.0, |pf| pf.current_speed);
                vec![Value::Float(s)]
            }
            "PathFollower_SetTargetSpeed" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let s = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                self.path_followers.entry(h).or_default().target_speed = s;
                Vec::new()
            }
            "PathFollower_GetPoint" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let d = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let pt = self
                    .path_followers
                    .get(&h)
                    .and_then(|pf| pf.path_handle.checked_sub(1))
                    .and_then(|i| self.paths.get(i as usize))
                    .map_or([0.0; 3], |p| p.eval(p.t_from_distance(d)));
                vec![
                    Value::Float(pt[0]),
                    Value::Float(pt[1]),
                    Value::Float(pt[2]),
                ]
            }
            "PathFollower_GetT" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let t = self
                    .path_followers
                    .get(&h)
                    .and_then(|pf| {
                        pf.path_handle
                            .checked_sub(1)
                            .and_then(|i| self.paths.get(i as usize))
                            .map(|p| p.t_from_distance(pf.distance))
                    })
                    .unwrap_or(0.0);
                vec![Value::Float(t)]
            }
            "PathFollower_GetTangent" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let tan = self
                    .path_followers
                    .get(&h)
                    .and_then(|pf| {
                        pf.path_handle
                            .checked_sub(1)
                            .and_then(|i| self.paths.get(i as usize))
                            .map(|p| p.tangent(p.t_from_distance(pf.distance)))
                    })
                    .unwrap_or([0.0, 0.0, 1.0]);
                vec![
                    Value::Float(tan[0]),
                    Value::Float(tan[1]),
                    Value::Float(tan[2]),
                ]
            }
            "PathFollower_IsAtEndPoint" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let at_end = self
                    .path_followers
                    .get(&h)
                    .and_then(|pf| {
                        pf.path_handle
                            .checked_sub(1)
                            .and_then(|i| self.paths.get(i as usize))
                            .map(|p| pf.distance >= p.length() - 1e-3)
                    })
                    .unwrap_or(false);
                vec![Value::Int(i32::from(at_end))]
            }
            "PathFollower_PlaceActor" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                if let Some(pos) = self.path_followers.get(&h).and_then(|pf| {
                    pf.path_handle
                        .checked_sub(1)
                        .and_then(|i| self.paths.get(i as usize))
                        .map(|p| p.eval(p.t_from_distance(pf.distance)))
                }) {
                    if let Some(a) = self.actors.get_mut(&h) {
                        a.position = pos;
                    }
                    self.pending_actions.push(HostAction::ActorMoved {
                        actor: h,
                        position: pos,
                    });
                }
                Vec::new()
            }
            "AttachComponent" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let comp = args.get(1).map(Value::as_str).unwrap_or_default();
                self.set_component_active(h, &comp, true);
                if comp.eq_ignore_ascii_case("PathFollower") {
                    let (pname, speed) = self
                        .actors
                        .get(&h)
                        .map(|a| {
                            let p = a
                                .params
                                .get("orien_path")
                                .or_else(|| a.params.get("path_name"))
                                .map(Value::as_str)
                                .unwrap_or_default();
                            let s = a
                                .params
                                .get("path_target_speed")
                                .map(Value::as_f32)
                                .filter(|&v| v > 0.0)
                                .unwrap_or(5.0);
                            (p, s)
                        })
                        .unwrap_or_default();
                    if !pname.is_empty() {
                        if let Some(idx) = self
                            .paths
                            .iter()
                            .position(|p| p.name.eq_ignore_ascii_case(&pname))
                        {
                            let pf = self.path_followers.entry(h).or_default();
                            if pf.path_handle == 0 {
                                pf.path_handle = idx as u32 + 1;
                            }
                            if pf.target_speed <= 0.0 {
                                pf.target_speed = speed;
                            }
                            if pf.current_speed <= 0.0 {
                                pf.current_speed = speed;
                            }
                        }
                    }
                }
                Vec::new()
            }
            "SetPathCamProperties" => {
                self.record_call(name, ImplKind::Real);
                Vec::new()
            }
            "SetPathCamTarget" => {
                self.record_call(name, ImplKind::Real);
                let target = args
                    .first()
                    .map(Value::as_handle)
                    .unwrap_or(self.avatar_handle);
                let path_name = self
                    .actors
                    .get(&caller)
                    .and_then(|a| a.params.get("path_name"))
                    .map(Value::as_str)
                    .filter(|s| !s.is_empty());
                self.pending_actions.push(HostAction::SetPathCam {
                    caller,
                    path_name,
                    target_actor: Some(target),
                    target_point: None,
                    time_active: None,
                });
                Vec::new()
            }
            "SetPathCamTargetPoint" => {
                self.record_call(name, ImplKind::Real);
                let pt = read_vec3(args, 0);
                self.pending_actions.push(HostAction::SetPathCam {
                    caller,
                    path_name: None,
                    target_actor: None,
                    target_point: Some(pt),
                    time_active: None,
                });
                Vec::new()
            }
            "SetPathCamTimeActive" => {
                self.record_call(name, ImplKind::Real);
                let t = args.first().map(Value::as_f32).unwrap_or(0.0);
                self.pending_actions.push(HostAction::SetPathCam {
                    caller,
                    path_name: None,
                    target_actor: None,
                    target_point: None,
                    time_active: (t > 0.0).then_some(t),
                });
                Vec::new()
            }
            "SetPathCamSpeed"
            | "SetPathCamTargetSpeed"
            | "SetPathCamAccel"
            | "SetPathCamDecel"
            | "SetPathCamEndDelay"
            | "SetPathCamTargetingBehavior"
            | "SetPathTextMessage" => {
                self.record_call(name, ImplKind::Real);
                Vec::new()
            }
            "ActorActivatePathFollowerCam" | "ActorDeactivatePathFollowerCam" => {
                self.record_call(name, ImplKind::Real);
                let actor = args.first().map(Value::as_handle).unwrap_or(caller);
                self.pending_actions
                    .push(if name == "ActorActivatePathFollowerCam" {
                        HostAction::ActivatePathCam { actor }
                    } else {
                        HostAction::DeactivatePathCam { actor }
                    });
                Vec::new()
            }
            "SetMainCameraByName" => {
                self.record_call(name, ImplKind::Real);
                let cam_name = args.get(1).map(Value::as_str).unwrap_or_default();
                self.pending_actions
                    .push(HostAction::SetMainCamera { name: cam_name });
                Vec::new()
            }
            "SetGeneralCamPositionAndTarget" => {
                self.record_call(name, ImplKind::Real);
                let eye = read_vec3(args, 2);
                let target = read_vec3(args, 5);
                self.pending_actions
                    .push(HostAction::SetGeneralCam { eye, target });
                Vec::new()
            }
            "CameraSetBossCamTarget" => {
                self.record_call(name, ImplKind::Real);
                let target = args.get(1).map(Value::as_handle).unwrap_or(0);
                self.pending_actions
                    .push(HostAction::SetBossCamTarget { target });
                Vec::new()
            }
            "CameraGetPosition" => {
                self.record_call(name, ImplKind::Real);
                vec![
                    Value::Float(self.camera_eye[0]),
                    Value::Float(self.camera_eye[1]),
                    Value::Float(self.camera_eye[2]),
                ]
            }
            "CameraGetFacingVector" => {
                self.record_call(name, ImplKind::Real);
                vec![
                    Value::Float(self.camera_facing[0]),
                    Value::Float(self.camera_facing[1]),
                    Value::Float(self.camera_facing[2]),
                ]
            }
            "CameraGetFocalPoint" => {
                self.record_call(name, ImplKind::Real);
                vec![
                    Value::Float(self.camera_target[0]),
                    Value::Float(self.camera_target[1]),
                    Value::Float(self.camera_target[2]),
                ]
            }
            "CameraShake" => {
                self.record_call(name, ImplKind::Real);
                let duration = args.first().map(Value::as_f32).unwrap_or(0.3).max(0.1);
                let amplitude = args.get(1).map(Value::as_f32).unwrap_or(0.2);
                let frequency = args.get(2).map(Value::as_f32).unwrap_or(15.0);
                let axes = [
                    if args.get(3).map(Value::as_f32).unwrap_or(1.0) != 0.0 {
                        1.0
                    } else {
                        0.0
                    },
                    if args.get(4).map(Value::as_f32).unwrap_or(1.0) != 0.0 {
                        1.0
                    } else {
                        0.0
                    },
                    if args.get(5).map(Value::as_f32).unwrap_or(1.0) != 0.0 {
                        1.0
                    } else {
                        0.0
                    },
                ];
                self.pending_actions.push(HostAction::CameraShake {
                    duration,
                    amplitude,
                    frequency,
                    axes,
                });
                Vec::new()
            }
            "CameraShakeSimple" => {
                self.record_call(name, ImplKind::Real);
                let duration = args.first().map(Value::as_f32).unwrap_or(0.3).max(0.1);
                let amplitude = args.get(1).map(Value::as_f32).unwrap_or(0.2);
                let frequency = args.get(2).map(Value::as_f32).unwrap_or(20.0);
                self.pending_actions.push(HostAction::CameraShake {
                    duration,
                    amplitude,
                    frequency,
                    axes: [1.0, 1.0, 1.0],
                });
                Vec::new()
            }
            "CameraSetBossCamSourceDistance" => {
                self.record_call(name, ImplKind::Real);
                let distance = args.get(1).map(Value::as_f32).unwrap_or(3.5);
                self.pending_actions
                    .push(HostAction::SetBossCamDistance { distance });
                Vec::new()
            }
            "MoveToPoint" => {
                // `MoveToPoint(x, y, z, speed)`. From Wilbur.exe (R1 K4b, `SimpleGroundController`
                // method `0x5d1a70`): the direction is horizontal (the height difference is
                // dropped); within 0.5 of the point (d² < 0.25) the speed is scaled by 4·d²; the
                // speed is a controller input clamped to ±max forward speed (default 5, raised by
                // `SetGroundMaxForwardSpeed`). The real call sets that frame's input; scripts
                // re-issue it every frame. Ours starts a move at that speed that carries on until
                // the next call. Height: the ground controller follows terrain, which we don't
                // model, so the height is still interpolated toward the point (stand-in).
                self.record_call(name, ImplKind::Real);
                let target = read_vec3(args, 0);
                let speed = args.get(3).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    let dx = target[0] - a.position[0];
                    let dz = target[2] - a.position[2];
                    let d2 = dx * dx + dz * dz;
                    let mut eff = speed.abs().min(a.ai.max_forward_speed.abs());
                    if d2 < 0.25 {
                        eff *= 4.0 * d2;
                    }
                    let dist = d2.sqrt();
                    // Speed 0 is a zero input: the actor stops (before K4b we snapped to the point).
                    if dist <= 1e-3 || eff <= 1e-6 {
                        a.move_target = None;
                        a.ai.move_face = None;
                    } else {
                        a.move_target = Some((a.position, target, 0.0, dist / eff));
                        // Which point the exe faces is simplified: the target (its second path)
                        // or the position plus a travel direction (its first path).
                        a.ai.move_face = Some(target);
                    }
                }
                Vec::new()
            }
            "SetGroundMaxForwardSpeed" | "SetGroundMaxSideSpeed" | "SetGroundMaxSpeed" => {
                // `(actor, v)`: forward range (axis 1), side range (axis 0), and the scalar cap at
                // `+0x60` of the `SimpleGroundController` (Wilbur.exe `0x5d0b60`/`0x5d0b90`/`0x5d0bf0`).
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let v = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&h) {
                    match name {
                        "SetGroundMaxForwardSpeed" => a.ai.max_forward_speed = v,
                        "SetGroundMaxSideSpeed" => a.ai.max_side_speed = v,
                        _ => a.ai.max_speed = v,
                    }
                }
                Vec::new()
            }
            "SetGroundMaxSpeeds" => {
                // `(actor, forward, side, max)` (Wilbur.exe `0x5d0c10`).
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let f = |i: usize| args.get(i).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.ai.max_forward_speed = f(1);
                    a.ai.max_side_speed = f(2);
                    a.ai.max_speed = f(3);
                }
                Vec::new()
            }
            // Wilbur.exe 0x5beb20: which kinds of object may touch this one. The port only tells
            // "nothing" (dead, decorative or switched-off objects) from the rest.
            "ActorSetPositiveInclude" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let mask = args.get(1).map(Value::as_str).unwrap_or_default();
                let enabled = !mask.trim().eq_ignore_ascii_case("NO_CATEGORY");
                if let Some(a) = self.actors.get_mut(&h) {
                    if a.collision_enabled != enabled {
                        a.collision_enabled = enabled;
                        self.pending_actions
                            .push(HostAction::ActorCollision { actor: h, enabled });
                    }
                }
                Vec::new()
            }
            // Wilbur.exe 0x55feb0..0x5601b0, 0x5609c0..0x560e20: angles in radians, durations in
            // seconds.
            "MoveRel" | "MoveRelX" | "MoveRelY" | "MoveRelZ" | "MoveRelWithSpeed" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let f = |i: usize| args.get(i).map(Value::as_f32).unwrap_or(0.0);
                let (by, last) = match name {
                    "MoveRelX" => ([f(1), 0.0, 0.0], f(2)),
                    "MoveRelY" => ([0.0, f(1), 0.0], f(2)),
                    "MoveRelZ" => ([0.0, 0.0, f(1)], f(2)),
                    _ => (read_vec3(args, 1), f(4)),
                };
                let dur = if name == "MoveRelWithSpeed" && last > 1e-4 {
                    by.iter().map(|v| v * v).sum::<f32>().sqrt() / last
                } else {
                    last
                };
                self.move_actor_rel(h, by, dur);
                Vec::new()
            }
            "RotateRel" | "RotateRelX" | "RotateRelY" | "RotateRelZ" | "RotateTo" | "RotateToX"
            | "RotateToY" | "RotateToZ" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let f = |i: usize| args.get(i).map(Value::as_f32).unwrap_or(0.0);
                let (mut by, dur) = match name.as_bytes()[name.len() - 1] {
                    b'X' => ([f(1), 0.0, 0.0], f(2)),
                    b'Y' => ([0.0, f(1), 0.0], f(2)),
                    b'Z' => ([0.0, 0.0, f(1)], f(2)),
                    _ => (read_vec3(args, 1), f(4)),
                };
                // `RotateTo…` gives the whole world orientation. 🔍 The placed pose is taken to
                // be a pure yaw.
                if name.starts_with("RotateTo") {
                    if let Some(a) = self.actors.get(&h) {
                        let now = [a.rot[0], a.rot[1] + a.base_yaw, a.rot[2]];
                        let pi = std::f32::consts::PI;
                        by = std::array::from_fn(|i| {
                            (by[i] - now[i] + pi).rem_euclid(2.0 * pi) - pi
                        });
                    }
                }
                self.rotate_actor_rel(h, by, dur);
                Vec::new()
            }
            "MoveTo" | "MoveToWithSpeed" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let target = read_vec3(args, 1);
                let val = args.get(4).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&h) {
                    let dur = if name == "MoveToWithSpeed" && val > 1e-4 {
                        let dx = target[0] - a.position[0];
                        let dy = target[1] - a.position[1];
                        let dz = target[2] - a.position[2];
                        (dx * dx + dy * dy + dz * dz).sqrt() / val
                    } else {
                        val
                    };
                    if dur <= 1e-4 {
                        a.position = target;
                        a.move_target = None;
                        self.pending_actions.push(HostAction::ActorMoved {
                            actor: h,
                            position: target,
                        });
                    } else {
                        a.move_target = Some((a.position, target, 0.0, dur));
                    }
                }
                Vec::new()
            }
            "ActorHideGeometry" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let hidden = args.get(2).map(Value::as_bool).unwrap_or(false);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.hidden = hidden;
                }
                self.pending_actions
                    .push(HostAction::ActorHidden { actor: h, hidden });
                Vec::new()
            }
            "ActorGetFacingVector" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let f = self
                    .actors
                    .get(&h)
                    .map(|a| a.facing)
                    .unwrap_or([0.0, 0.0, 1.0]);
                vec![Value::Float(f[0]), Value::Float(f[1]), Value::Float(f[2])]
            }
            // `InstanceHide(instance, hide)`: the same for a placed level instance (a scene
            // node, registered as an actor), e.g. a2_prometheus.sx hiding the static
            // `ANIM_CHAINS_HOT_*` meshes at load.
            "ActorHide" | "InstanceHide" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let hidden = args.get(1).map(Value::as_bool).unwrap_or(false);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.hidden = hidden;
                }
                self.pending_actions
                    .push(HostAction::ActorHidden { actor: h, hidden });
                Vec::new()
            }
            // Writes the alpha of the instance's draw state (Wilbur.exe 0x6774c0).
            "InstanceSetAlpha" => {
                self.record_call(name, ImplKind::Real);
                let actor = args.first().map(Value::as_handle).unwrap_or(0);
                let alpha = args.get(1).map(Value::as_f32).unwrap_or(1.0);
                self.pending_actions
                    .push(HostAction::InstanceAlpha { actor, alpha });
                Vec::new()
            }
            "ProcessCommand" => {
                // ProcessCommand(prefix, triggeringActor): run the caller's .AP command block.
                self.record_call(name, ImplKind::Real);
                let prefix = args.first().map(Value::as_str).unwrap_or_default();
                let trig = args.get(1).map(Value::as_handle).unwrap_or(0);
                self.run_command_block(caller, &prefix, trig);
                Vec::new()
            }
            "ActorEnableInteraction" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let on = args.get(1).map(Value::as_bool).unwrap_or(true);
                if let Some(i) = self.interactables.get_mut(&h) {
                    i.enabled = on;
                }
                Vec::new()
            }
            "ActorIsInteractionEnabled" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let on = self.interactables.get(&h).is_some_and(Interactable::usable);
                vec![Value::Int(on as i32)]
            }
            "FindActorByInstanceName" | "FindActorByInstanceNameNoAssert" => {
                self.record_call(name, ImplKind::Real);
                let key = args
                    .first()
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let h = self.name_to_handle.get(&key).copied().unwrap_or(0);
                vec![Value::Handle(h)]
            }
            "RouteMessageToFunction" => {
                self.record_call(name, ImplKind::Real);
                let msg = args.first().map(Value::as_str).unwrap_or_default();
                let function = args.get(1).map(Value::as_str).unwrap_or_default();
                self.pending_actions.push(HostAction::RouteMessage {
                    actor: caller,
                    msg,
                    function,
                });
                Vec::new()
            }
            "SendMessageToActor" => {
                self.record_call(name, ImplKind::Real);
                let msg = args.first().map(Value::as_str).unwrap_or_default();
                let data = args.get(1).cloned().unwrap_or(Value::Int(0));
                let target = args.get(2).map(Value::as_handle).unwrap_or(0);
                self.pending_actions.push(HostAction::SendToActor {
                    target,
                    sender: caller,
                    msg,
                    data,
                });
                Vec::new()
            }
            "SendMessageToAll" => {
                self.record_call(name, ImplKind::Real);
                let msg = args.first().map(Value::as_str).unwrap_or_default();
                let data = args.get(1).cloned().unwrap_or(Value::Int(0));
                if msg.eq_ignore_ascii_case("SwitchLevel") {
                    self.pending_actions.push(HostAction::SwitchLevel {
                        level: data.as_str(),
                    });
                }
                self.pending_actions.push(HostAction::SendToAll {
                    sender: caller,
                    msg,
                    data,
                });
                Vec::new()
            }
            "TriggerBox_ActorCount" => {
                self.record_call(name, ImplKind::Real);
                let box_h = args.first().map(Value::as_handle).unwrap_or(caller);
                let count = self
                    .trigger_occupants
                    .get(&box_h)
                    .map(|v| v.len() as i32)
                    .unwrap_or(0);
                vec![Value::Int(count)]
            }
            "TriggerBox_GetActor" => {
                self.record_call(name, ImplKind::Real);
                let box_h = args.first().map(Value::as_handle).unwrap_or(caller);
                let idx = args.get(1).map(Value::as_i32).unwrap_or(0).max(0) as usize;
                let h = self
                    .trigger_occupants
                    .get(&box_h)
                    .and_then(|v| v.get(idx))
                    .copied()
                    .unwrap_or(0);
                vec![Value::Handle(h)]
            }
            "Players_SetLevelWarpPoint" => {
                self.record_call(name, ImplKind::Real);
                let warp_name = args.get(1).map(Value::as_str).unwrap_or_default();
                self.pending_actions
                    .push(HostAction::SetWarpPoint { warp_name });
                Vec::new()
            }
            "SfxInit" => {
                self.record_call(name, ImplKind::Real);
                Vec::new()
            }
            "SfxPlay" | "AieSfxPlay" => {
                self.record_call(name, ImplKind::Real);
                let sfx = args.first().map(Value::as_str).unwrap_or_default();
                self.pending_actions
                    .push(HostAction::PlaySfx { caller, name: sfx });
                Self::default_returns(sig)
            }
            "SfxPlayOnActor" => {
                self.record_call(name, ImplKind::Real);
                let actor = args.first().map(Value::as_handle).unwrap_or(caller);
                let sfx = args.get(1).map(Value::as_str).unwrap_or_default();
                self.pending_actions.push(HostAction::PlaySfx {
                    caller: actor,
                    name: sfx,
                });
                Vec::new()
            }
            "SfxStop" | "AieSfxStop" => {
                self.record_call(name, ImplKind::Real);
                let sfx = args.first().map(Value::as_str).unwrap_or_default();
                self.pending_actions
                    .push(HostAction::StopSfx { caller, name: sfx });
                Self::default_returns(sig)
            }
            "SfxStopOnActor" => {
                self.record_call(name, ImplKind::Real);
                let actor = args.first().map(Value::as_handle).unwrap_or(caller);
                let sfx = args.get(1).map(Value::as_str).unwrap_or_default();
                self.pending_actions.push(HostAction::StopSfx {
                    caller: actor,
                    name: sfx,
                });
                Vec::new()
            }
            "EnableCollisionLayer" | "DisableCollisionLayer" => {
                self.record_call(name, ImplKind::Real);
                let layer = args.first().map(Value::as_i32).unwrap_or(-1);
                if let Ok(layer) = u32::try_from(layer) {
                    self.pending_actions.push(HostAction::CollisionLayer {
                        layer,
                        on: name == "EnableCollisionLayer",
                    });
                }
                Vec::new()
            }
            "AieSfxStopAll" => {
                self.record_call(name, ImplKind::Real);
                self.pending_actions.push(HostAction::StopAllSfx);
                Vec::new()
            }
            "SfxChangeVolume" => {
                self.record_call(name, ImplKind::Real);
                let sfx = args.first().map(Value::as_str).unwrap_or_default();
                let vol = args.get(1).map(Value::as_f32).unwrap_or(1.0);
                self.pending_actions.push(HostAction::SetSfxVolume {
                    name: sfx,
                    volume: vol,
                });
                Vec::new()
            }
            "PlayCutScene" => {
                self.record_call(name, ImplKind::Real);
                let cs = args.first().map(Value::as_str).unwrap_or_default();
                // Scripts test `IsCutScenePlaying()` right after this call, in the same step
                // (frog.sx waits for FK_001 to end that way).
                self.cutscene_playing |= self.cutscene_player;
                self.pending_actions
                    .push(HostAction::PlayCutScene { name: cs });
                Vec::new()
            }
            "TriggerAnimatedInstance" => {
                self.record_call(name, ImplKind::Real);
                let flag = |i: usize| args.get(i).map(Value::as_i32).unwrap_or(0) != 0;
                let text = |host: &mut Self, k: &str| {
                    host.lookup_param(caller, k)
                        .map(|v| v.as_str().trim().to_owned())
                        .unwrap_or_default()
                };
                let num = |host: &mut Self, k: &str, d: f32| {
                    host.lookup_param(caller, k)
                        .map(|v| parse_param_float(&v))
                        .unwrap_or(d)
                };
                let truthy = |host: &mut Self, k: &str| {
                    host.lookup_param(caller, k)
                        .map(|v| v.as_str().trim().eq_ignore_ascii_case("true"))
                };
                let (reset, immediate) = (flag(0), flag(1));
                let instance = text(self, "ai/instanceName");
                // `ai/driver_*`, then the optional second driver `ai/driver2_*` on the same
                // instance (the `a2_altfuture_warehouse` cranes: swing back, then drop).
                for prefix in ["ai/driver", "ai/driver2"] {
                    if prefix == "ai/driver2"
                        && truthy(self, "ai/driver2_enable") != Some(true)
                    {
                        break;
                    }
                    let key = |k: &str| format!("{prefix}_{k}");
                    let has_values = self
                        .lookup_param(caller, &key("start_value"))
                        .is_some()
                        || self.lookup_param(caller, &key("end_value")).is_some();
                    let action = HostAction::TriggerAnimatedInstance {
                        actor: caller,
                        instance: instance.clone(),
                        driver: text(self, &key("name")),
                        duration: num(self, &key("duration"), 1.0),
                        start: num(self, &key("start_value"), 0.0),
                        end: num(self, &key("end_value"), 0.0),
                        start_end_times: truthy(self, &key("start_end_times"))
                            .unwrap_or(has_values),
                        kind: text(self, &key("type")),
                        action: text(self, &key("action")),
                        reset,
                        immediate,
                    };
                    self.pending_actions.push(action);
                }
                Vec::new()
            }
            "IsCutScenePlaying" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Int(i32::from(self.cutscene_playing))]
            }
            "ParticleEffectCreate" => {
                self.record_call(name, ImplKind::Real);
                let fx = args.first().map(Value::as_str).unwrap_or_default();
                let x = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let y = args.get(2).map(Value::as_f32).unwrap_or(0.0);
                let z = args.get(3).map(Value::as_f32).unwrap_or(0.0);
                if !fx.is_empty() {
                    self.pending_actions.push(HostAction::ParticleEffectCreate {
                        name: fx,
                        pos: [x, y, z],
                    });
                }
                Vec::new()
            }
            "ParticleEmitterCreate" => {
                self.record_call(name, ImplKind::Real);
                let fx = args.first().map(Value::as_str).unwrap_or_default();
                let x = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let y = args.get(2).map(Value::as_f32).unwrap_or(0.0);
                let z = args.get(3).map(Value::as_f32).unwrap_or(0.0);
                let handle = self.next_particle_handle;
                self.next_particle_handle += 1;
                self.particle_emitters.insert(handle, (false, 0.0));
                if !fx.is_empty() {
                    self.pending_actions
                        .push(HostAction::ParticleEmitterCreate {
                            handle,
                            name: fx,
                            pos: [x, y, z],
                            lod_override: None,
                            actor_name: None,
                        });
                }
                vec![Value::Handle(handle)]
            }
            "ParticleEmitterCreateFromActor" | "ParticleEmitterCreateFromActorWithScale" => {
                self.record_call(name, ImplKind::Real);
                let fx = args.first().map(Value::as_str).unwrap_or_default();
                let actor = args.get(1).map(Value::as_handle).unwrap_or(caller);
                let (pos, actor_name) = self
                    .actors
                    .get(&actor)
                    .map(|a| (a.position, Some(a.name.clone())))
                    .unwrap_or(([0.0; 3], None));
                let handle = self.next_particle_handle;
                self.next_particle_handle += 1;
                self.particle_emitters.insert(handle, (false, 0.0));
                if !fx.is_empty() {
                    self.pending_actions
                        .push(HostAction::ParticleEmitterCreate {
                            handle,
                            name: fx,
                            pos,
                            lod_override: None,
                            actor_name,
                        });
                }
                vec![Value::Handle(handle)]
            }
            "ParticleEmitterActivate" => {
                self.record_call(name, ImplKind::Real);
                let handle = args.first().map(Value::as_handle).unwrap_or(0);
                if let Some(st) = self.particle_emitters.get_mut(&handle) {
                    st.0 = true;
                }
                self.pending_actions
                    .push(HostAction::ParticleEmitterActive {
                        handle,
                        active: true,
                    });
                Vec::new()
            }
            "ParticleEmitterDeactivate" | "ParticleEmitterEnd" => {
                self.record_call(name, ImplKind::Real);
                let handle = args.first().map(Value::as_handle).unwrap_or(0);
                if let Some(st) = self.particle_emitters.get_mut(&handle) {
                    st.0 = false;
                }
                self.pending_actions
                    .push(HostAction::ParticleEmitterActive {
                        handle,
                        active: false,
                    });
                Vec::new()
            }
            "ParticleEmitterKill" => {
                self.record_call(name, ImplKind::Real);
                let handle = args.first().map(Value::as_handle).unwrap_or(0);
                self.particle_emitters.remove(&handle);
                self.pending_actions
                    .push(HostAction::ParticleEmitterKill { handle });
                Vec::new()
            }
            "ParticleEmitterIsActive" => {
                self.record_call(name, ImplKind::Real);
                let handle = args.first().map(Value::as_handle).unwrap_or(0);
                let active = self.particle_emitters.get(&handle).is_some_and(|st| st.0);
                vec![Value::Int(i32::from(active))]
            }
            "ParticleEmitterSetPosition" => {
                self.record_call(name, ImplKind::Real);
                let handle = args.first().map(Value::as_handle).unwrap_or(0);
                let x = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let y = args.get(2).map(Value::as_f32).unwrap_or(0.0);
                let z = args.get(3).map(Value::as_f32).unwrap_or(0.0);
                self.pending_actions
                    .push(HostAction::ParticleEmitterSetPosition {
                        handle,
                        pos: [x, y, z],
                    });
                Vec::new()
            }
            "ParticleEmitterSetDelay" => {
                self.record_call(name, ImplKind::Real);
                let handle = args.first().map(Value::as_handle).unwrap_or(0);
                let delay = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                if let Some(st) = self.particle_emitters.get_mut(&handle) {
                    st.1 = delay;
                }
                Vec::new()
            }
            "ParticleEmitterGetDelay" => {
                self.record_call(name, ImplKind::Real);
                let handle = args.first().map(Value::as_handle).unwrap_or(0);
                let delay = self.particle_emitters.get(&handle).map_or(0.0, |st| st.1);
                vec![Value::Float(delay)]
            }
            "ParticleEmitterSetLOD"
            | "ParticleEmitterUseMyMatrix"
            | "ParticleEmitterSetPath"
            | "ParticleEmitterSetOrientation" => {
                self.record_call(name, ImplKind::Real);
                Vec::new()
            }
            // Only the two components the port models have an effect.
            "ActivateComponent" | "DeactivateComponent" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let comp = args.get(1).map(Value::as_str).unwrap_or_default();
                self.set_component_active(h, &comp, name.starts_with('A'));
                Vec::new()
            }
            "IsComponentActive"
                if args
                    .get(1)
                    .is_some_and(|c| c.as_str().eq_ignore_ascii_case("VelocityController")) =>
            {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let on = self.actors.get(&h).is_some_and(|a| a.velocity_controller);
                vec![Value::Int(i32::from(on))]
            }
            "IsMultiPlayer" | "IsComponentActive" => {
                self.record_call(name, ImplKind::Stub);
                vec![Value::Int(0)]
            }
            "MoveForwardAllowed"
            | "MoveSideAllowed"
            | "AreBlastersFullyEnergized"
            | "ActorGetNetMaster" => {
                self.record_call(name, ImplKind::Stub);
                vec![Value::Int(1)]
            }
            "GetFrameSec" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Float(self.last_dt)]
            }
            "GetHealth" => {
                self.record_call(name, ImplKind::Real);
                let h = args
                    .first()
                    .map(Value::as_handle)
                    .unwrap_or(self.avatar_handle);
                let hp = self.actors.get(&h).map(|a| a.health).unwrap_or(100.0);
                vec![Value::Float(hp)]
            }
            // Wilbur.exe 0x539b70: hands the value to the health component. Scripts that call
            // it poll `GetHealth` for 0 themselves, so no death is announced here.
            "SetMyHealth" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let to = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.health = to.clamp(0.0, a.max_health);
                    self.pending_actions.push(HostAction::HealthChanged {
                        actor: h,
                        health: a.health,
                        max_health: a.max_health,
                    });
                }
                Vec::new()
            }
            "GetMaxHealth" => {
                self.record_call(name, ImplKind::Real);
                let h = args
                    .first()
                    .map(Value::as_handle)
                    .unwrap_or(self.avatar_handle);
                let max_hp = self.actors.get(&h).map(|a| a.max_health).unwrap_or(100.0);
                vec![Value::Float(max_hp)]
            }
            "AddHealth" => {
                self.record_call(name, ImplKind::Real);
                let h = args
                    .first()
                    .map(Value::as_handle)
                    .unwrap_or(self.avatar_handle);
                let delta = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.health = (a.health + delta).clamp(0.0, a.max_health);
                    self.pending_actions.push(HostAction::HealthChanged {
                        actor: h,
                        health: a.health,
                        max_health: a.max_health,
                    });
                    if a.health <= 0.0 {
                        self.pending_actions
                            .push(HostAction::ActorDied { actor: h });
                    }
                }
                Vec::new()
            }
            "Kill" => {
                self.record_call(name, ImplKind::Real);
                let h = args
                    .first()
                    .map(Value::as_handle)
                    .unwrap_or(self.avatar_handle);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.health = 0.0;
                    self.pending_actions.push(HostAction::HealthChanged {
                        actor: h,
                        health: 0.0,
                        max_health: a.max_health,
                    });
                    self.pending_actions
                        .push(HostAction::ActorDied { actor: h });
                }
                Vec::new()
            }
            "DamageRadius" => {
                self.record_call(name, ImplKind::Real);
                // DamageRadius(source, x, y, z, radius, damage, ""): the only caller
                // (robotscrewball.sx) passes its explosion radius and damage in that order.
                let center = read_vec3(args, 1);
                let radius = args.get(4).map(Value::as_f32).unwrap_or(0.0);
                let dmg = args.get(5).map(Value::as_f32).unwrap_or(0.0);
                let av = self.avatar_handle;
                if let Some(a) = self.actors.get_mut(&av) {
                    let dx = a.position[0] - center[0];
                    let dy = a.position[1] - center[1];
                    let dz = a.position[2] - center[2];
                    if dx * dx + dy * dy + dz * dz <= radius * radius
                        && dmg > 0.0
                        && a.invulnerable_timer <= 0.0
                    {
                        a.health = (a.health - dmg).max(0.0);
                        self.pending_actions.push(HostAction::HealthChanged {
                            actor: av,
                            health: a.health,
                            max_health: a.max_health,
                        });
                        if a.health <= 0.0 {
                            self.pending_actions
                                .push(HostAction::ActorDied { actor: av });
                        }
                    }
                }
                Vec::new()
            }
            "SetupCheckpoint" => {
                self.record_call(name, ImplKind::Real);
                // SetupCheckpoint(0, position xyz, facing xyz): checkpoint.sx pushes 0, then
                // ActorGetPosition(self), then ActorGetFacingVector(self).
                let pos = read_vec3(args, 1);
                let f = read_vec3(args, 4);
                let yaw = (f[0] != 0.0 || f[2] != 0.0).then(|| f[0].atan2(f[2]));
                self.pending_actions
                    .push(HostAction::SetCheckpoint { pos, yaw });
                Vec::new()
            }
            "StartCheckpoint" => {
                self.record_call(name, ImplKind::Real);
                Vec::new()
            }
            // Perception natives (Wilbur.exe, R1 K4b): setters write the `AiPerception` fields
            // (radii are stored squared there); getters read the state kept by
            // `perception_update`.
            "AipSetAlert" => {
                // `0x536cf0`: alert = (x != 0).
                self.record_call(name, ImplKind::Real);
                let alert = args.first().map(Value::as_i32).unwrap_or(0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.alert = i32::from(alert != 0);
                }
                Vec::new()
            }
            "AipSetVisualRadius" => {
                // `0x536ba0`: (idle, alert).
                self.record_call(name, ImplKind::Real);
                let idle = args.first().map(Value::as_f32).unwrap_or(0.0);
                let alert = args.get(1).map(Value::as_f32).unwrap_or(idle);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.visual_radius_idle = idle.abs();
                    a.ai.visual_radius_alert = alert.abs();
                }
                Vec::new()
            }
            "AipSetHearingRadius" => {
                self.record_call(name, ImplKind::Real);
                let r = args.first().map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.hearing_radius = r.abs();
                }
                Vec::new()
            }
            "AipSetMinAggroRadius" => {
                self.record_call(name, ImplKind::Real);
                let r = args.first().map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.min_aggro_radius = r.abs();
                }
                Vec::new()
            }
            "AipSetFov" => {
                // `0x536cb0` → `0x54a370`: (idle, alert) dot thresholds, stored as given.
                self.record_call(name, ImplKind::Real);
                let idle = args.first().map(Value::as_f32).unwrap_or(-1.0);
                let alert = args.get(1).map(Value::as_f32).unwrap_or(-1.0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.fov_cos_idle = idle;
                    a.ai.fov_cos_alert = alert;
                }
                Vec::new()
            }
            "AipSetDeactive" => {
                // `0x536d20`: the flag only; the update and target point honour it.
                self.record_call(name, ImplKind::Real);
                let deactive = args.first().is_some_and(Value::as_bool);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.perception_deactive = deactive;
                }
                Vec::new()
            }
            "AipReset" => {
                self.record_call(name, ImplKind::Real);
                self.perception_reset(caller);
                Vec::new()
            }
            "AipInsight" => {
                // `0x536b20`: the sight flag, 0 while deactivated. It computes nothing.
                self.record_call(name, ImplKind::Real);
                let seen = self
                    .actors
                    .get(&caller)
                    .is_some_and(|a| a.ai.in_sight && !a.ai.perception_deactive);
                vec![Value::Int(i32::from(seen))]
            }
            "AipDistanceSqrd" => {
                // `0x536c70` → `0x54ad30`: 3D distance² to the target point, else 10000.
                self.record_call(name, ImplKind::Real);
                let d2 = match (self.perceived_point(caller), self.actors.get(&caller)) {
                    (Some(p), Some(a)) => dist_sq(p, a.position),
                    _ => 10000.0,
                };
                vec![Value::Float(d2)]
            }
            "AipGetTargetPosition" => {
                // `0x53c470`: the target point, or (0, 0, 0) when there is none.
                self.record_call(name, ImplKind::Real);
                let p = self.perceived_point(caller).unwrap_or([0.0; 3]);
                vec![Value::Float(p[0]), Value::Float(p[1]), Value::Float(p[2])]
            }
            "AipTargetHandle" => {
                // `0x53a280`: the spotted actor (`+0x128`).
                self.record_call(name, ImplKind::Real);
                let h = self
                    .actors
                    .get(&caller)
                    .map(|a| a.ai.target_handle)
                    .unwrap_or(0);
                vec![Value::Handle(h)]
            }
            "AipGetLastKnownDot" => {
                self.record_call(name, ImplKind::Real);
                let dot = self.ai_last_known_dot(caller);
                vec![Value::Float(dot)]
            }
            "AipGetRecentContact" => {
                // `0x536d50` → `0x54ab10`: the newer stimulus is at most `t` seconds old.
                self.record_call(name, ImplKind::Real);
                let max_age = args.first().map(Value::as_f32).unwrap_or(0.0);
                let recent = self
                    .latest_stimulus_time(caller)
                    .is_some_and(|t| self.time - t <= max_age);
                vec![Value::Int(i32::from(recent))]
            }
            "AipGetHeadingTo" => {
                // `0x536df0` → `0x54afd0`: atan2(dx, dz) to the target point, else 0.
                self.record_call(name, ImplKind::Real);
                let yaw = match (self.perceived_point(caller), self.actors.get(&caller)) {
                    (Some(p), Some(a)) => (p[0] - a.position[0]).atan2(p[2] - a.position[2]),
                    _ => 0.0,
                };
                vec![Value::Float(yaw)]
            }
            "AipGetAtLeastOneStimulis" => {
                // `0x54a300`: there is a target point.
                self.record_call(name, ImplKind::Real);
                let stim = self.perceived_point(caller).is_some();
                vec![Value::Int(i32::from(stim))]
            }
            "AipLastCollisionTime" => {
                self.record_call(name, ImplKind::Real);
                let t = self
                    .actors
                    .get(&caller)
                    .map(|a| a.ai.last_collision_time)
                    .unwrap_or(-1.0);
                vec![Value::Float(t)]
            }
            "AipLastEnemyCollisionTime" => {
                self.record_call(name, ImplKind::Real);
                let t = self
                    .actors
                    .get(&caller)
                    .map(|a| a.ai.last_enemy_collision_time)
                    .unwrap_or(0.0);
                vec![Value::Float(t)]
            }
            "MoveForward" => {
                self.record_call(name, ImplKind::Real);
                let spd = args.first().map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.move_forward_speed = spd;
                }
                Vec::new()
            }
            "MoveStop" => {
                self.record_call(name, ImplKind::Real);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.move_forward_speed = 0.0;
                    a.vel = [0.0; 3];
                    a.move_target = None;
                }
                Vec::new()
            }
            "AinmSetNavMode" => {
                self.record_call(name, ImplKind::Real);
                let mode = args.first().map(Value::as_i32).unwrap_or(0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.nav_mode = mode;
                }
                Vec::new()
            }
            "AinmGetNavMode" => {
                self.record_call(name, ImplKind::Real);
                let mode = self.actors.get(&caller).map(|a| a.ai.nav_mode).unwrap_or(0);
                vec![Value::Int(mode)]
            }
            "AinmSetNavSpeed" => {
                self.record_call(name, ImplKind::Real);
                let spd = args.first().map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.nav_speed = spd;
                }
                Vec::new()
            }
            "AinmSetNonStopWander" => {
                self.record_call(name, ImplKind::Real);
                let b = args.first().is_some_and(Value::as_bool);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.non_stop_wander = b;
                }
                Vec::new()
            }
            "AinmReset" => {
                self.record_call(name, ImplKind::Real);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.nav_speed = 0.0;
                    a.ai.move_forward_speed = 0.0;
                    a.ai.navmesh_active = false;
                    a.ai.nav_target = None;
                    a.ai.nav_target_actor = None;
                }
                Vec::new()
            }
            "AinmSetStartPosition" => {
                self.record_call(name, ImplKind::Real);
                let pos = read_vec3(args, 0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.start_pos = Some(pos);
                }
                Vec::new()
            }
            "UseNavMesh_Init" => {
                self.record_call(name, ImplKind::Real);
                Vec::new()
            }
            "UseNavMesh_Activate" => {
                self.record_call(name, ImplKind::Real);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.navmesh_active = true;
                }
                Vec::new()
            }
            "UseNavMesh_Deactivate" => {
                self.record_call(name, ImplKind::Real);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.navmesh_active = false;
                }
                Vec::new()
            }
            "UseNavMesh_SetTarget" => {
                self.record_call(name, ImplKind::Real);
                let pos = read_vec3(args, 0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.nav_target = Some(pos);
                    a.ai.nav_target_actor = None;
                }
                Vec::new()
            }
            "UseNavMesh_SetTargetActor" => {
                self.record_call(name, ImplKind::Real);
                let tgt = args.first().map(Value::as_handle).unwrap_or(0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.nav_target_actor = (tgt != 0).then_some(tgt);
                }
                Vec::new()
            }
            "UseNavMesh_SetGoalRange" => {
                self.record_call(name, ImplKind::Real);
                let r = args.first().map(Value::as_f32).unwrap_or(1.0).max(0.1);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.goal_range = r;
                }
                Vec::new()
            }
            "UseNavMesh_SetWaypointRange" => {
                self.record_call(name, ImplKind::Real);
                let r = args.first().map(Value::as_f32).unwrap_or(1.0).max(0.1);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.waypoint_range = r;
                }
                Vec::new()
            }
            "UseNavMesh_GetPointOnMesh" => {
                self.record_call(name, ImplKind::Real);
                let p = read_vec3(args, 0);
                let ok = if self.nav_world.is_empty() {
                    true
                } else {
                    self.nav_world.point_on_mesh(p, 3.0).is_some()
                };
                vec![Value::Int(i32::from(ok))]
            }
            "UseNavMesh_GetPointOnMesh_Y" => {
                self.record_call(name, ImplKind::Real);
                let p = read_vec3(args, 0);
                let max_dy = args.get(3).map(Value::as_f32).unwrap_or(2.0).abs();
                let ok = if self.nav_world.is_empty() {
                    true
                } else {
                    self.nav_world.point_on_mesh(p, max_dy).is_some()
                };
                vec![Value::Int(i32::from(ok))]
            }
            "UseNavMesh_Follow" => {
                self.record_call(name, ImplKind::Real);
                let lookahead = args.first().map(Value::as_f32).unwrap_or(1.0).max(0.25);
                let me_pos = self
                    .actors
                    .get(&caller)
                    .map(|a| a.position)
                    .unwrap_or([0.0; 3]);
                let goal_range = self
                    .actors
                    .get(&caller)
                    .map(|a| a.ai.goal_range)
                    .unwrap_or(1.0);
                let target_pos = self
                    .actors
                    .get(&caller)
                    .and_then(|a| {
                        a.ai.nav_target_actor
                            .and_then(|h| self.actors.get(&h).map(|t| t.position))
                            .or(a.ai.nav_target)
                    })
                    .unwrap_or(me_pos);
                let dx = target_pos[0] - me_pos[0];
                let dz = target_pos[2] - me_pos[2];
                if dx * dx + dz * dz <= goal_range * goal_range {
                    vec![
                        Value::Int(0),
                        Value::Float(target_pos[0]),
                        Value::Float(target_pos[2]),
                    ]
                } else if let Some(wp) = self.nav_world.next_waypoint(me_pos, target_pos, lookahead)
                {
                    vec![Value::Int(1), Value::Float(wp[0]), Value::Float(wp[1])]
                } else {
                    vec![
                        Value::Int(1),
                        Value::Float(target_pos[0]),
                        Value::Float(target_pos[2]),
                    ]
                }
            }
            "AibTurnToPoint" => {
                // Wilbur.exe `0x5494b0` (part of it runs through SecuROM; the readable end calls
                // `0x5492b0`): face the point through the ground controller at its full turn
                // input, i.e. at `max_turn_speed`. Skipped when the point is the actor's own x/z.
                self.record_call(name, ImplKind::Real);
                let pt = read_vec3(args, 0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.rot_target = None;
                    if pt[0] != a.position[0] || pt[2] != a.position[2] {
                        a.ai.body_turn = BodyTurn::ToPoint(pt);
                    }
                }
                Vec::new()
            }
            "AibStopTurning" => {
                // Wilbur.exe `0x549130(0)`: zeroes every ground-controller input (so the forward
                // drive stops too) and clears the turn command. The saved max turn stays.
                self.record_call(name, ImplKind::Real);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ang_vel = [0.0; 3];
                    a.rot_target = None;
                    a.ai.body_turn = BodyTurn::None;
                    a.move_target = None;
                    a.ai.move_face = None;
                    a.ai.move_forward_speed = 0.0;
                }
                Vec::new()
            }
            "AibTurnAtSpeed" => {
                // Wilbur.exe `0x549590(v, 0, 0)`: turn input = v (rad/s) until `AibStopTurning`;
                // raises the max turn to |v| first if it is lower, saving the old value.
                self.record_call(name, ImplKind::Real);
                let v = args.first().map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    if a.ai.max_turn_speed < v.abs() {
                        a.ai.saved_max_turn = Some(a.ai.max_turn_speed);
                        a.ai.max_turn_speed = v.abs();
                    }
                    a.ai.body_turn = BodyTurn::AtSpeed(v);
                }
                Vec::new()
            }
            "SetGroundMaxTurnSpeed" => {
                // `SetGroundMaxTurnSpeed(actor, speed)`: scripts pass 0.01 to 1000. Wilbur.exe
                // (`0x5d0bc0`) sets the clamp range ±speed of the ground controller's turn input
                // (axis 3, default ±1200), in rad/s (R1 K4b). Our navmesh follower also uses it.
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let spd = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.ai.max_turn_speed = spd.abs();
                    if spd > 0.0 {
                        a.ai.turn_speed = spd;
                    }
                }
                Vec::new()
            }
            "AibSetDeactive" => {
                self.record_call(name, ImplKind::Real);
                let b = args.first().is_some_and(Value::as_bool);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.body_deactive = b;
                    a.ai.body_turning = !b;
                    // Guess: a deactivated body also stops its forward drive.
                    if b {
                        a.ai.move_forward_speed = 0.0;
                    }
                }
                Vec::new()
            }
            "AicSetTerrainCollisions" => {
                self.record_call(name, ImplKind::Real);
                let b = args.first().is_some_and(Value::as_bool);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.terrain_collisions = b;
                }
                Vec::new()
            }
            "AinsSetType" => {
                self.record_call(name, ImplKind::Stub);
                Vec::new()
            }
            "AinsGetPointInsideShape" => {
                self.record_call(name, ImplKind::Stub);
                let p = read_vec3(args, 0);
                let ok = if self.nav_world.is_empty() {
                    true
                } else {
                    self.nav_world.point_on_mesh(p, 3.0).is_some()
                };
                vec![Value::Int(i32::from(ok))]
            }
            "AinsMoveToPoint" => {
                self.record_call(name, ImplKind::Real);
                let pt = read_vec3(args, 0);
                let spd = args.get(3).map(Value::as_f32).unwrap_or(2.0).max(0.1);
                if let Some(a) = self.actors.get_mut(&caller) {
                    let dx = pt[0] - a.position[0];
                    let dy = pt[1] - a.position[1];
                    let dz = pt[2] - a.position[2];
                    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
                    if dist > 0.05 {
                        a.move_target = Some((a.position, pt, 0.0, dist / spd));
                    }
                }
                vec![Value::Int(1)]
            }
            "AiwAddWeapon" | "AiwAddSecondaryWeapon" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let w = args.get(1).map(Value::as_str).unwrap_or_default();
                if let Some(a) = self.actors.get_mut(&h) {
                    if !w.is_empty() && !a.ai.weapons.iter().any(|x| x.eq_ignore_ascii_case(&w)) {
                        a.ai.weapons.push(w.clone());
                    }
                    if a.ai.selected_weapon.is_none() && !w.is_empty() {
                        a.ai.selected_weapon = Some(w);
                    }
                }
                Vec::new()
            }
            "AiwSelectWeapon" => {
                self.record_call(name, ImplKind::Real);
                if let Some(a) = self.actors.get_mut(&caller) {
                    // By name, or by place in the order they were added (meatballcannon2.sx).
                    let w = match args.first() {
                        Some(Value::Int(i)) => usize::try_from(*i)
                            .ok()
                            .and_then(|i| a.ai.weapons.get(i).cloned())
                            .unwrap_or_default(),
                        other => other.map(Value::as_str).unwrap_or_default(),
                    };
                    if !w.is_empty() {
                        a.ai.selected_weapon = Some(w);
                    }
                }
                Vec::new()
            }
            "AiwWeaponControlEnabled" => {
                self.record_call(name, ImplKind::Real);
                let en = args.first().is_some_and(Value::as_bool);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.weapon_control_enabled = en;
                }
                Vec::new()
            }
            "AiwUseWeaponForRounds" => {
                self.record_call(name, ImplKind::Real);
                let rounds = args.first().map(Value::as_i32).unwrap_or(0).max(0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.fire_rounds = rounds;
                }
                Vec::new()
            }
            "AiwUseWeaponAtWill" => {
                self.record_call(name, ImplKind::Real);
                let en = args.first().is_some_and(Value::as_bool);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.fire_at_will = en;
                }
                Vec::new()
            }
            "AiwResetWeapon" => {
                self.record_call(name, ImplKind::Real);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.fire_rounds = 0;
                    a.ai.fire_at_will = false;
                    a.ai.fire_cooldown = 0.0;
                }
                Vec::new()
            }
            "AiwSetTargetActorWithOffset" | "AiwSetTargetActorPredictWithOffset" => {
                self.record_call(name, ImplKind::Real);
                let tgt = args.first().map(Value::as_handle).unwrap_or(0);
                let off = read_vec3(args, 1);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.weapon_target_actor = (tgt != 0).then_some(tgt);
                    a.ai.weapon_target_offset = off;
                    a.ai.weapon_target_pos = None;
                }
                Vec::new()
            }
            "AiwSetTargetPosition" => {
                self.record_call(name, ImplKind::Real);
                let pos = read_vec3(args, 0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.ai.weapon_target_pos = Some(pos);
                    a.ai.weapon_target_actor = None;
                }
                Vec::new()
            }
            "AiwGetSelectedWeaponsMaxRange" => {
                self.record_call(name, ImplKind::Real);
                let range = self
                    .actors
                    .get(&caller)
                    .and_then(|a| a.ai.selected_weapon.as_deref())
                    .and_then(|w| self.weapon_lib.as_ref()?.lookup_weapon(w))
                    .map(|s| (s.speed * s.fuse).max(s.radius))
                    // Guess for weapons without a weapons.lib record.
                    .unwrap_or(14.0);
                vec![Value::Float(range)]
            }
            "AiwCreateAoe" => {
                self.record_call(name, ImplKind::Real);
                let aoe_name = args.first().map(Value::as_str).unwrap_or_default();
                let pos = read_vec3(args, 1);
                let owner = args.get(7).map(Value::as_handle).unwrap_or(caller);
                let spec = self
                    .weapon_lib
                    .as_ref()
                    .and_then(|vl| vl.lookup_weapon(&aoe_name));
                // `damageRadius` / `damage` from the AOE's `weapons.lib` record (`antsidespin`:
                // 0.6 m, 20). The fallbacks for a name with no record are guesses.
                let radius = spec
                    .as_ref()
                    .map(|s| s.radius)
                    .filter(|r| *r > 0.0)
                    .unwrap_or(AOE_FALLBACK_RADIUS);
                let damage = spec
                    .as_ref()
                    .map(|s| s.damage)
                    .unwrap_or(AOE_FALLBACK_DAMAGE);
                let hit_reaction = spec.as_ref().map(|s| s.hit_reaction).unwrap_or(0);
                let particle = spec
                    .as_ref()
                    .map(|s| s.particle.clone())
                    .unwrap_or_default();
                let sound = spec.as_ref().map(|s| s.sound.clone()).unwrap_or_default();
                self.pending_actions.push(HostAction::AiAoe {
                    owner,
                    pos,
                    radius,
                    damage,
                    hit_reaction,
                    particle,
                    sound,
                });
                Vec::new()
            }
            "AiwAllowFriendlyFire" | "SniperAntSetMode" => {
                self.record_call(name, ImplKind::Stub);
                Vec::new()
            }
            "AieSfxSetVolume" => {
                self.record_call(name, ImplKind::Real);
                let sname = args.first().map(Value::as_str).unwrap_or_default();
                let volume = args.get(1).map(Value::as_f32).unwrap_or(1.0);
                self.pending_actions.push(HostAction::SetSfxVolume {
                    name: sname,
                    volume,
                });
                Vec::new()
            }
            "AieLoopedSoundPlay" => {
                self.record_call(name, ImplKind::Real);
                let sname = args.first().map(Value::as_str).unwrap_or_default();
                self.pending_actions.push(HostAction::PlaySfx {
                    caller,
                    name: sname,
                });
                Vec::new()
            }
            "AieLoopedSoundStop" => {
                self.record_call(name, ImplKind::Real);
                let sname = args.first().map(Value::as_str).unwrap_or_default();
                self.pending_actions.push(HostAction::StopSfx {
                    caller,
                    name: sname,
                });
                Vec::new()
            }
            "AieSetParticle" => {
                self.record_call(name, ImplKind::Real);
                let pname = args.first().map(Value::as_str).unwrap_or_default();
                let pos = self
                    .actors
                    .get(&caller)
                    .map(|a| a.position)
                    .unwrap_or([0.0; 3]);
                let h = self.next_particle_handle;
                self.next_particle_handle += 1;
                self.particle_emitters.insert(h, (true, 0.0));
                self.pending_actions
                    .push(HostAction::ParticleEmitterCreate {
                        handle: h,
                        name: pname,
                        pos,
                        lod_override: None,
                        actor_name: self.actors.get(&caller).map(|a| a.name.clone()),
                    });
                vec![Value::Int(h as i32)]
            }
            "AieParticleKill" | "AieSetVelocitySound" | "AieKillVelocitySound" => {
                self.record_call(name, ImplKind::Stub);
                Vec::new()
            }
            "AimSetAiSpyText" | "AimSetAiSpySubText" => {
                self.record_call(name, ImplKind::Real);
                let txt = args.first().map(Value::as_str).unwrap_or_default();
                if let Some(a) = self.actors.get_mut(&caller) {
                    if name == "AimSetAiSpyText" {
                        a.ai.spy_text = txt;
                    } else if !txt.is_empty() {
                        a.ai.spy_text = format!("{} ({txt})", a.ai.spy_text);
                    }
                }
                Vec::new()
            }
            "VectorList_Create" => {
                self.record_call(name, ImplKind::Real);
                let id = self.next_vector_list;
                self.next_vector_list += 1;
                self.vector_lists.insert(id, Vec::new());
                vec![Value::Int(id)]
            }
            "VectorList_Free" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                self.vector_lists.remove(&id);
                Vec::new()
            }
            "VectorList_Add" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let pt = read_vec3(args, 1);
                if let Some(list) = self.vector_lists.get_mut(&id) {
                    list.push(pt);
                }
                Vec::new()
            }
            "VectorList_Count" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let n = self.vector_lists.get(&id).map_or(0, Vec::len) as i32;
                vec![Value::Int(n)]
            }
            "VectorList_Get" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let idx = args.get(1).map(Value::as_i32).unwrap_or(0).max(0) as usize;
                let p = self
                    .vector_lists
                    .get(&id)
                    .and_then(|v| v.get(idx))
                    .copied()
                    .unwrap_or([0.0; 3]);
                vec![Value::Float(p[0]), Value::Float(p[1]), Value::Float(p[2])]
            }
            "ActorList_Add" => {
                self.record_call(name, ImplKind::Real);
                let list_h = args.first().map(Value::as_handle).unwrap_or(caller);
                let act = args.get(1).map(Value::as_handle).unwrap_or(0);
                if act != 0 {
                    let list = self.actor_lists.entry(list_h).or_default();
                    if !list.contains(&act) {
                        list.push(act);
                    }
                }
                vec![Value::Handle(list_h)]
            }
            "ActorList_Count" => {
                self.record_call(name, ImplKind::Real);
                let list_h = args.first().map(Value::as_handle).unwrap_or(caller);
                let n = self.actor_lists.get(&list_h).map_or(0, Vec::len) as i32;
                vec![Value::Int(n)]
            }
            "ActorList_Get" => {
                self.record_call(name, ImplKind::Real);
                let list_h = args.first().map(Value::as_handle).unwrap_or(caller);
                let idx = args.get(1).map(Value::as_i32).unwrap_or(0).max(0) as usize;
                let h = self
                    .actor_lists
                    .get(&list_h)
                    .and_then(|v| v.get(idx))
                    .copied()
                    .unwrap_or(0);
                vec![Value::Handle(h)]
            }
            "ActorList_Remove" => {
                self.record_call(name, ImplKind::Real);
                let list_h = args.first().map(Value::as_handle).unwrap_or(caller);
                let act = args.get(1).map(Value::as_handle).unwrap_or(0);
                let mut removed = false;
                if let Some(list) = self.actor_lists.get_mut(&list_h) {
                    if let Some(pos) = list.iter().position(|&x| x == act) {
                        list.remove(pos);
                        removed = true;
                    }
                }
                vec![Value::Int(i32::from(removed))]
            }
            "ActorList_Contains" => {
                self.record_call(name, ImplKind::Real);
                let list_h = args.first().map(Value::as_handle).unwrap_or(caller);
                let act = args.get(1).map(Value::as_handle).unwrap_or(0);
                let has = self
                    .actor_lists
                    .get(&list_h)
                    .is_some_and(|v| v.contains(&act));
                vec![Value::Int(i32::from(has))]
            }
            "DoesNamedPointExistByName" => {
                self.record_call(name, ImplKind::Real);
                let key = args
                    .first()
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let exists =
                    self.named_points.contains_key(&key) || self.name_to_handle.contains_key(&key);
                vec![Value::Int(i32::from(exists))]
            }
            "SetActorIntData" | "SetPropertyInt" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let k = args
                    .get(1)
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let v = args.get(2).map(Value::as_i32).unwrap_or(0);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.params.insert(k, Value::Int(v));
                }
                Vec::new()
            }
            "GetActorIntData" | "GetPropertyInt" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let k = args
                    .get(1)
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let v = self
                    .actors
                    .get(&h)
                    .and_then(|a| a.params.get(&k))
                    .map(Value::as_i32)
                    .unwrap_or(0);
                vec![Value::Int(v)]
            }
            "SpawnerGetModelName" => {
                self.record_call(name, ImplKind::Real);
                let spawner_h = args.first().map(Value::as_handle).unwrap_or(caller);
                let prefix = args
                    .get(2)
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let key = if prefix.is_empty() {
                    "mdb1".to_string()
                } else {
                    format!("{}/mdb1", prefix.trim_end_matches('/'))
                };
                let model = self
                    .actors
                    .get(&spawner_h)
                    .and_then(|a| a.params.get(&key))
                    .map(Value::as_str)
                    .unwrap_or_default();
                vec![Value::Str(model)]
            }
            "IsActorEligibleForStreaming" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Int(-1)]
            }
            "IsStreamedActorDataReady" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Int(1)]
            }
            "ActorGetParamaterSetCopy" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let Some(params) = self.actors.get(&h).map(|a| a.params.clone()) else {
                    return Ok(vec![Value::Handle(0)]);
                };
                // Shares the spawned actors' numbers, so a set never looks like an actor.
                let set = self.next_spawn_handle;
                self.next_spawn_handle += 1;
                self.param_sets.insert(set, params);
                vec![Value::Handle(set)]
            }
            "ParamaterSet_Free" => {
                self.record_call(name, ImplKind::Real);
                let set = args.first().map(Value::as_handle).unwrap_or(0);
                self.param_sets.remove(&set);
                Vec::new()
            }
            "StartStreamedActorCreation" | "EndStreamedActorCreation" => {
                self.record_call(name, ImplKind::Stub);
                Vec::new()
            }
            "RegisterSpawnedActor" | "SpawnerGetRandomSpawnLocation" => {
                self.record_call(name, ImplKind::Stub);
                vec![Value::Int(0)]
            }
            "ActorMarkForDeath" | "ActorMarkForDeathForced" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let already = self
                    .actors
                    .get_mut(&h)
                    .is_some_and(|a| std::mem::replace(&mut a.dead, true));
                if !already {
                    self.pending_actions
                        .push(HostAction::ActorDied { actor: h });
                    // Wilbur.exe 0x5b1720 tells everyone just before deleting the actor;
                    // spawners count their spawns down with it.
                    if h != self.avatar_handle {
                        self.pending_actions.push(HostAction::SendToAll {
                            sender: h,
                            msg: "ActorDied".to_owned(),
                            data: Value::Int(0),
                        });
                    }
                }
                Vec::new()
            }
            "ActorCreateFromParametersWithPrefixWithScale" => {
                self.record_call(name, ImplKind::Real);
                let spawner_h = args.first().map(Value::as_handle).unwrap_or(caller);
                let prefix = args
                    .get(1)
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let pos = read_vec3(args, 2);
                let yaw = args.get(5).map(Value::as_f32).unwrap_or(0.0);
                let inst_name = args.get(9).map(Value::as_str).unwrap_or_default();
                let h = self.spawn_from_prefix(spawner_h, &prefix, pos, yaw, &inst_name);
                vec![Value::Handle(h)]
            }
            "ActorCreateFromParameterSetWithScale" | "ActorCreateFromParameterSet" => {
                self.record_call(name, ImplKind::Real);
                let name_arg = if name.ends_with("WithScale") { 9 } else { 6 };
                let inst_name = args.get(name_arg).map(Value::as_str).unwrap_or_default();
                vec![Value::Handle(self.spawn_from_param_set(args, &inst_name))]
            }
            "ActorIsHidden" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let hidden = self.actors.get(&h).is_some_and(|a| a.hidden);
                vec![Value::Int(i32::from(hidden))]
            }
            "FindClosestActor" => {
                self.record_call(name, ImplKind::Real);
                let origin = self
                    .actors
                    .get(&caller)
                    .map(|a| a.position)
                    .unwrap_or([0.0; 3]);
                let mut best: Option<(u32, f32)> = None;
                for (&h, a) in &self.actors {
                    if h == caller {
                        continue;
                    }
                    let d2 = (a.position[0] - origin[0]).powi(2)
                        + (a.position[1] - origin[1]).powi(2)
                        + (a.position[2] - origin[2]).powi(2);
                    if best.is_none_or(|(_, bd)| d2 < bd) {
                        best = Some((h, d2));
                    }
                }
                vec![Value::Handle(best.map(|(h, _)| h).unwrap_or(0))]
            }
            "InstanceGetPosition" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(0);
                let p = self.actors.get(&h).map_or([0.0; 3], |a| a.position);
                vec![Value::Float(p[0]), Value::Float(p[1]), Value::Float(p[2])]
            }
            "FindInstanceByName" | "FindInstanceByNameNoAssert" => {
                self.record_call(name, ImplKind::Real);
                let key = args
                    .first()
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let h = self.name_to_handle.get(&key).copied().unwrap_or(0);
                vec![Value::Handle(h)]
            }
            "ActorGetAngularVelocity" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Float(0.0), Value::Float(0.0), Value::Float(0.0)]
            }
            "ActorGetSideVector" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let f = self
                    .actors
                    .get(&h)
                    .map(|a| a.facing)
                    .unwrap_or([0.0, 0.0, 1.0]);
                // Right/side = cross(up, forward) = (fz, 0, -fx).
                vec![Value::Float(f[2]), Value::Float(0.0), Value::Float(-f[0])]
            }
            "ActorGetUpVector" => {
                // Actors here only turn about Y, so up is world up. Before this the default
                // (0, 0, 0) put the ant's `antsidespin` hit (pos + facing + up) on the floor.
                self.record_call(name, ImplKind::Real);
                vec![Value::Float(0.0), Value::Float(1.0), Value::Float(0.0)]
            }
            "SetPropertyBool" => {
                // DisassemblerTarget.sx: SetPropertyBool(self, "IsDisassembling", 1) when taken
                // apart, 0 when reassembled. Stored as an actor param so GetPropertyBool reads it.
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let key = normalize_param_key(&args.get(1).map(Value::as_str).unwrap_or_default());
                let on = args.get(2).map(parse_param_int).unwrap_or(0) != 0;
                if let Some(a) = self.actors.get_mut(&h) {
                    a.params.insert(key, Value::Int(i32::from(on)));
                }
                Vec::new()
            }
            "GetPropertyBool" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let key = normalize_param_key(&args.get(1).map(Value::as_str).unwrap_or_default());
                let b = self
                    .actors
                    .get(&h)
                    .and_then(|a| a.params.get(&key))
                    .map(|v| i32::from(parse_param_int(v) != 0))
                    .unwrap_or(0);
                vec![Value::Int(b)]
            }
            "GetPersistentWorldSpecificData" => {
                self.record_call(name, ImplKind::Real);
                let cat = args.first().map(Value::as_str).unwrap_or_default();
                let key = args.get(1).map(Value::as_str).unwrap_or_default();
                let idx = args.get(2).map(Value::as_i32).unwrap_or(0);
                let val = self
                    .game_state
                    .get_world_specific(&self.world_name, &cat, &key, idx)
                    .cloned()
                    .unwrap_or(Value::Int(0));
                vec![val]
            }
            "SetPersistentWorldSpecificData" => {
                self.record_call(name, ImplKind::Real);
                let cat = args.first().map(Value::as_str).unwrap_or_default();
                let key = args.get(1).map(Value::as_str).unwrap_or_default();
                let idx = args.get(2).map(Value::as_i32).unwrap_or(0);
                let val = args.get(3).cloned().unwrap_or(Value::Int(0));
                let world = self.world_name.clone();
                self.game_state
                    .set_world_specific(&world, &cat, &key, idx, val);
                Vec::new()
            }
            "IsStringNull" => {
                self.record_call(name, ImplKind::Real);
                let s = args.first().map(Value::as_str).unwrap_or_default();
                vec![Value::Int(i32::from(s.is_empty()))]
            }
            "atoi" => {
                self.record_call(name, ImplKind::Real);
                let s = args.first().map(Value::as_str).unwrap_or_default();
                let off = args.get(1).map(Value::as_i32).unwrap_or(0).max(0) as usize;
                let n = s
                    .get(off..)
                    .map(|sub| {
                        let t = sub.trim_start();
                        let end = t
                            .char_indices()
                            .take_while(|&(i, c)| {
                                c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+'))
                            })
                            .last()
                            .map_or(0, |(i, c)| i + c.len_utf8());
                        t[..end].parse::<i32>().unwrap_or(0)
                    })
                    .unwrap_or(0);
                vec![Value::Int(n)]
            }
            "ParmExists" => {
                self.record_call(name, ImplKind::Real);
                let key = normalize_param_key(&args.first().map(Value::as_str).unwrap_or_default());
                let exists = self
                    .actors
                    .get(&caller)
                    .is_some_and(|a| a.params.contains_key(&key))
                    || self.params.contains_key(&key);
                vec![Value::Int(i32::from(exists))]
            }
            "ParmSetInt" | "ParmSetFloat" => {
                // Every call site passes (actor, key, value), e.g. camerabot2.sx's
                // ParmSetInt(self, "propTargetable", 0) when it dies; same shape as ParmSetString.
                self.record_call(name, ImplKind::Real);
                let to_val = |v: Option<&Value>| {
                    if name == "ParmSetInt" {
                        Value::Int(v.map(Value::as_i32).unwrap_or(0))
                    } else {
                        Value::Float(v.map(Value::as_f32).unwrap_or(0.0))
                    }
                };
                if args.len() >= 3 {
                    let target = args[0].as_handle();
                    let key = normalize_param_key(&args[1].as_str());
                    let val = to_val(args.get(2));
                    if let Some(a) = self.actors.get_mut(&target) {
                        a.params.insert(key, val);
                    } else {
                        self.params.insert(key, val);
                    }
                } else {
                    let key =
                        normalize_param_key(&args.first().map(Value::as_str).unwrap_or_default());
                    let val = to_val(args.get(1));
                    self.set_actor_param(caller, &key, val.clone());
                    self.params.insert(key, val);
                }
                Vec::new()
            }
            "Deg2Rad" => {
                self.record_call(name, ImplKind::Real);
                let deg = args.first().map(Value::as_f32).unwrap_or(0.0);
                vec![Value::Float(deg.to_radians())]
            }
            "Rad2Deg" => {
                self.record_call(name, ImplKind::Real);
                let rad = args.first().map(Value::as_f32).unwrap_or(0.0);
                vec![Value::Float(rad.to_degrees())]
            }
            "atan2" => {
                self.record_call(name, ImplKind::Real);
                let y = args.first().map(Value::as_f32).unwrap_or(0.0);
                let x = args.get(1).map(Value::as_f32).unwrap_or(1.0);
                vec![Value::Float(y.atan2(x))]
            }
            // One-float math (handlers 0x682ad0..0x682da0; checked in an emulator where the
            // CRT stays in .text). Radians. asin/acos clamp to [-1, 1]: acos(-1.25) gave pi;
            // asin's out-of-range path enters the CRT error code (clamp is a guess there).
            "sin" | "cos" | "asin" | "acos" | "sqrt" | "exp" | "floor" | "ceil" | "round"
            | "trunc" | "frac" => {
                self.record_call(name, ImplKind::Real);
                // The x87 works in extended precision and rounds once to f32: use f64.
                let x = f64::from(args.first().map(Value::as_f32).unwrap_or(0.0));
                let r = match name {
                    "sin" => x.sin(),
                    "cos" => x.cos(),
                    "asin" => x.clamp(-1.0, 1.0).asin(),
                    "acos" => x.clamp(-1.0, 1.0).acos(),
                    "sqrt" => x.sqrt(),
                    "exp" => x.exp(),
                    "floor" => x.floor(),
                    "ceil" => x.ceil(),
                    // floor(x + 0.5): the constant at 0x6a662c is 0.5.
                    "round" => (x + 0.5).floor(),
                    "trunc" => x.trunc(),
                    _ => x - x.trunc(),
                };
                vec![Value::Float(r as f32)]
            }
            "sincos" => {
                self.record_call(name, ImplKind::Real);
                let x = f64::from(args.first().map(Value::as_f32).unwrap_or(0.0));
                vec![Value::Float(x.sin() as f32), Value::Float(x.cos() as f32)]
            }
            "pow" | "mod" => {
                self.record_call(name, ImplKind::Real);
                let a = f64::from(args.first().map(Value::as_f32).unwrap_or(0.0));
                let b = f64::from(args.get(1).map(Value::as_f32).unwrap_or(1.0));
                // `mod` is C fmod: the result takes the dividend's sign.
                let r = if name == "pow" { a.powf(b) } else { a % b };
                vec![Value::Float(r as f32)]
            }
            // Case-insensitive compare (handler 0x536660 calls the CRT at 0x63599d; read as
            // _stricmp): <0, 0 or >0 by the first differing lower-cased byte.
            "StrCmpI" => {
                self.record_call(name, ImplKind::Real);
                let a = args.first().map(Value::as_str).unwrap_or_default();
                let b = args.get(1).map(Value::as_str).unwrap_or_default();
                vec![Value::Int(stricmp(&a, &b))]
            }
            // `ActorValid` (exe handler 0x5be110) and `ActorIsValid` (0x5bff80) both take a
            // handle and return an int (exe arity table); `walkintrigger.sx` `HandleD_Activate`
            // needs it to fire for an actor already inside when the trigger turns on.
            "ActorIsValid" | "ActorValid" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(0);
                vec![Value::Int(i32::from(self.actors.contains_key(&h)))]
            }
            "ActorGetInstanceName" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let n = self
                    .actors
                    .get(&h)
                    .map(|a| a.name.clone())
                    .unwrap_or_default();
                vec![Value::Str(n)]
            }
            "ActorGetPositionY" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let y = self.actors.get(&h).map_or(0.0, |a| a.position[1]);
                vec![Value::Float(y)]
            }
            "ActorGetVelocity" | "ActorGetScale" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let v = self.actors.get(&h).map_or([0.0; 3], |a| {
                    if name == "ActorGetVelocity" {
                        a.script_vel
                    } else {
                        a.scale
                    }
                });
                vec![Value::Float(v[0]), Value::Float(v[1]), Value::Float(v[2])]
            }
            // AiCbTargets (handlers 0x41d790 / 0x41d8a0 / 0x41d920). Add skips a target already
            // listed and always pushes 0. Remove runs through SecuROM: returning whether the
            // target was listed is a guess.
            "AicbtAddTarget" => {
                self.record_call(name, ImplKind::Real);
                let t = args.first().map(Value::as_handle).unwrap_or(0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    if !a.cb_targets.contains(&t) {
                        a.cb_targets.push(t);
                    }
                }
                vec![Value::Int(0)]
            }
            "AicbtRemoveTarget" => {
                self.record_call(name, ImplKind::Real);
                let t = args.first().map(Value::as_handle).unwrap_or(0);
                let removed = self.actors.get_mut(&caller).is_some_and(|a| {
                    let n = a.cb_targets.len();
                    a.cb_targets.retain(|&x| x != t);
                    a.cb_targets.len() != n
                });
                vec![Value::Int(i32::from(removed))]
            }
            "AicbtReset" => {
                self.record_call(name, ImplKind::Real);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.cb_targets.clear();
                }
                Vec::new()
            }
            // SniperAntController (handlers 0x41d1c0 / 0x41d250 / 0x41d280). The id argument
            // is only checked (< 5); points are stored in call order. The last argument is
            // compared with the squared XZ distance as it is (scripts pass 1.5).
            "SniperAntHoverPoint" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let point = read_vec3(args, 1);
                let value = args.get(7).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    if id < 5 && a.hover_points.len() < 5 {
                        a.hover_points.push((point, value));
                    }
                }
                Vec::new()
            }
            "SniperAntMoveToId" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.hover_index = id;
                }
                Vec::new()
            }
            "SniperAntIsAtHoverPoint" => {
                self.record_call(name, ImplKind::Real);
                let at = self.actors.get(&caller).is_none_or(|a| {
                    let Some(&(p, value)) = usize::try_from(a.hover_index)
                        .ok()
                        .and_then(|i| a.hover_points.get(i))
                    else {
                        return a.hover_points.is_empty();
                    };
                    let (dx, dz) = (p[0] - a.position[0], p[2] - a.position[2]);
                    dx * dx + dz * dz <= value
                });
                vec![Value::Int(i32::from(at))]
            }
            // Ray from the point 1000 m straight down (handler 0x53fc10); the hit height, or
            // the point's own height on a miss. We test static collision only and ignore the
            // excluded category.
            "GetGroundHeightBelowPointExclude" => {
                self.record_call(name, ImplKind::Real);
                let p = read_vec3(args, 0);
                let y = self
                    .ground_checker
                    .as_ref()
                    .and_then(|g| (g.0)(p))
                    .unwrap_or(p[1]);
                vec![Value::Float(y)]
            }
            // Needs the navigation mesh, which we don't load: report the point as valid and
            // unchanged (the exe returns the input point when the test fails).
            "NavMeshTestPoint" => {
                self.record_call(name, ImplKind::Stub);
                let p = read_vec3(args, 0);
                vec![
                    Value::Int(1),
                    Value::Float(p[0]),
                    Value::Float(p[1]),
                    Value::Float(p[2]),
                ]
            }
            // Needs the skeleton: the actor's position stands in for the bone's.
            "GetBonePosition" | "GetBoneEndPosition" => {
                self.record_call(name, ImplKind::Stub);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let p = self.actors.get(&h).map_or([0.0; 3], |a| a.position);
                // A "gun" bone is where the port's AI shots leave from, so they fly level.
                let gun = args
                    .get(1)
                    .is_some_and(|b| b.as_str().eq_ignore_ascii_case("gun"));
                let lift = if gun { AI_MUZZLE_HEIGHT } else { 0.0 };
                vec![
                    Value::Float(p[0]),
                    Value::Float(p[1] + lift),
                    Value::Float(p[2]),
                ]
            }
            // Likewise: the way the actor faces stands in for the bone's direction.
            "GetBoneDirection" => {
                self.record_call(name, ImplKind::Stub);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let f = self.actors.get(&h).map_or([0.0, 0.0, 1.0], |a| a.facing);
                vec![Value::Float(f[0]), Value::Float(f[1]), Value::Float(f[2])]
            }
            // Positional audio stream update and the camera-bot spotlight: no effect here.
            "StreamUpdatePosition" => {
                self.record_call(name, ImplKind::Stub);
                Vec::new()
            }
            // Returns 1 when the spotlight has caught Wilbur; camerabot2.sx then raises its
            // alarm. The exe's test can't be read, so this is a stand-in (guessed range):
            // within [`SPOTLIGHT_RANGE`] on the ground and in line of sight.
            "CameraBotUpdateSpotlight" => {
                self.record_call(name, ImplKind::Stub);
                let seen = self.spotlight_sees_avatar(caller);
                vec![Value::Int(i32::from(seen))]
            }
            "ActorSetVelocity" | "ActorScale" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let v = read_vec3(args, 1);
                if let Some(a) = self.actors.get_mut(&h) {
                    if name == "ActorSetVelocity" {
                        a.script_vel = v;
                    } else {
                        a.scale = v;
                    }
                }
                Vec::new()
            }
            "GetFourCCIntFromString" => {
                self.record_call(name, ImplKind::Real);
                let s = args.first().map(Value::as_str).unwrap_or_default();
                vec![Value::Int(four_cc_int(&s))]
            }
            "ActorIsWeaponSelectedAndVisible" => {
                self.record_call(name, ImplKind::Real);
                let wanted = args.get(1).map(Value::as_str).unwrap_or_default();
                let selected = self
                    .game_state
                    .selected_gadget
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&wanted));
                vec![Value::Int(i32::from(selected))]
            }
            "TargetSelectActive" | "TargetRelativeModeActive" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Int(i32::from(self.target_locked))]
            }
            "SetInvulnerable" => {
                // wilbur.sx: SetInvulnerable(self, 1, 4, 0, ""); a3_industries.sx:
                // SetInvulnerable(Players_GetAvatar(), 1, 10, 0, 0).
                self.record_call(name, ImplKind::Real);
                let target = match args.first().map(Value::as_handle) {
                    Some(h) if h != 0 => h,
                    _ => caller,
                };
                let enable = args.get(1).map(Value::as_i32).unwrap_or(0) != 0;
                let dur = args.get(2).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&target) {
                    a.invulnerable_timer = if enable { dur.max(0.1) } else { 0.0 };
                }
                Vec::new()
            }
            "GetMunitionImpactFourCCInt" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let fcc = self
                    .munition_impacts
                    .get(&id)
                    .map(|m| four_cc_int(&m.four_cc))
                    .unwrap_or(0);
                vec![Value::Int(fcc)]
            }
            "GetMunitionImpactIntersection" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let pt = self
                    .munition_impacts
                    .get(&id)
                    .map(|m| m.point)
                    .unwrap_or([0.0; 3]);
                vec![
                    Value::Float(pt[0]),
                    Value::Float(pt[1]),
                    Value::Float(pt[2]),
                ]
            }
            "GetMunitionImpactDamage" => {
                self.record_call(name, ImplKind::Real);
                let id = args.first().map(Value::as_i32).unwrap_or(0);
                let dmg = self
                    .munition_impacts
                    .get(&id)
                    .map(|m| m.damage)
                    .unwrap_or(0.0);
                vec![Value::Float(dmg)]
            }
            "GetHitReactParameters" => {
                // `GetHitReactParameters(data)` (Wilbur.exe 0x41DF00) reads the hit record the
                // message's data points to and pushes reactType, angle, velMag, vel (xyz),
                // sender; wilbur.sx's React*Msg handlers store all seven. We read the latest
                // impact instead of the record; angle and speed are guesses (no data yet).
                self.record_call(name, ImplKind::Real);
                let (dir, sender, react) = self
                    .munition_impacts
                    .values()
                    .next_back()
                    .map(|m| (m.from_dir, m.sender, m.hit_reaction))
                    .unwrap_or(([0.0, 0.0, 1.0], 0, 0));
                vec![
                    Value::Int(react),
                    Value::Float(0.0),
                    Value::Float(1.0),
                    Value::Float(dir[0]),
                    Value::Float(dir[1]),
                    Value::Float(dir[2]),
                    Value::Handle(sender),
                ]
            }
            "GetCurrentWorldID" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Int(self.game_state.world_id(&self.world_name))]
            }
            // Wilbur.exe 0x53b100: is this the current world's name?
            "IsWorldName" => {
                self.record_call(name, ImplKind::Real);
                let w = args.first().map(Value::as_str).unwrap_or_default();
                let same = w.trim().eq_ignore_ascii_case(&self.world_name);
                vec![Value::Int(i32::from(same))]
            }
            "ActorLoadMotion" => {
                self.record_call(name, ImplKind::Real);
                let (actor, path) = if args.len() >= 3 {
                    (args[0].as_handle(), args[1].as_str())
                } else {
                    (caller, args.first().map(Value::as_str).unwrap_or_default())
                };
                self.pending_actions.push(HostAction::LoadMotion {
                    actor,
                    mdb_path: path,
                });
                Vec::new()
            }
            "SetProceduralPosition" => {
                self.record_call(name, ImplKind::Real);
                if args.len() >= 4 {
                    let h = args[0].as_handle();
                    let pos = read_vec3(args, 1);
                    if let Some(a) = self.actors.get_mut(&h) {
                        a.position = pos;
                    }
                }
                Vec::new()
            }
            "RotateToPoint" => {
                self.record_call(name, ImplKind::Real);
                let target = read_vec3(args, 0);
                let dur = args.get(3).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    let yaw = (target[0] - a.position[0]).atan2(target[2] - a.position[2]);
                    if dur <= 1e-4 {
                        a.rot[1] = yaw;
                        a.rot_target = None;
                        a.facing = [yaw.sin(), 0.0, yaw.cos()];
                        self.pending_actions.push(HostAction::ActorRotated {
                            actor: caller,
                            rot: a.rot,
                        });
                    } else {
                        let end = [a.rot[0], yaw, a.rot[2]];
                        a.rot_target = Some((a.rot, end, 0.0, dur));
                    }
                }
                Vec::new()
            }
            "RotateAtConstantVelocity" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let rx = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let ry = args.get(2).map(Value::as_f32).unwrap_or(0.0);
                let rz = args.get(3).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.ang_vel = [rx, ry, rz];
                }
                Vec::new()
            }
            "GetNamedPoint" => {
                self.record_call(name, ImplKind::Real);
                let pt_name = args
                    .first()
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let pos = self
                    .named_points
                    .get(&pt_name)
                    .copied()
                    .or_else(|| {
                        self.name_to_handle
                            .get(&pt_name)
                            .and_then(|h| self.actors.get(h))
                            .map(|a| a.position)
                    })
                    .unwrap_or([0.0; 3]);
                vec![
                    Value::Float(pos[0]),
                    Value::Float(pos[1]),
                    Value::Float(pos[2]),
                ]
            }
            "Teleporter_SkipIfCloseEnough" | "CallNamedFunction" | "ActorSetForceAnimation" => {
                self.record_call(name, ImplKind::Real);
                Vec::new()
            }
            "Teleporter_TeleportActor" => {
                self.record_call(name, ImplKind::Real);
                let target = args
                    .first()
                    .map(Value::as_handle)
                    .unwrap_or(self.avatar_handle);
                let pos = read_vec3(args, 1);
                let heading = args.get(4).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&target) {
                    a.position = pos;
                    a.rot[1] = heading;
                    a.facing = [heading.sin(), 0.0, heading.cos()];
                }
                self.pending_actions.push(HostAction::ActorMoved {
                    actor: target,
                    position: pos,
                });
                if target == self.avatar_handle {
                    self.pending_actions
                        .push(HostAction::TeleportAvatar { pos, yaw: heading });
                }
                // Wilbur.exe 0x5d9c2a, 0x5d9c4a: both sides hear about it once he has arrived.
                // `teleport.sx` runs its `arrivalCmd` on this.
                for (to, from) in [(target, caller), (caller, target)] {
                    self.pending_actions.push(HostAction::SendToActor {
                        target: to,
                        sender: from,
                        msg: "TeleportComplete".to_owned(),
                        data: Value::Int(0),
                    });
                }
                Vec::new()
            }
            "TeleporterMenu_Clear" => {
                self.record_call(name, ImplKind::Real);
                self.teleporter_items.clear();
                Vec::new()
            }
            "TeleporterMenu_AddItem" => {
                self.record_call(name, ImplKind::Real);
                let label = args.get(1).map(Value::as_str).unwrap_or_default();
                let id = args.get(2).map(Value::as_i32).unwrap_or(1);
                let enabled = args.get(4).is_none_or(Value::as_bool);
                self.teleporter_items.push((label, id, enabled));
                Vec::new()
            }
            "TeleporterMenu_SelectItem" => {
                self.record_call(name, ImplKind::Real);
                self.teleporter_selected = args.get(1).map(Value::as_i32).unwrap_or(0);
                Vec::new()
            }
            "TeleporterMenu_SetTeleporter" => {
                self.record_call(name, ImplKind::Real);
                self.teleporter_actor = args.get(1).map(Value::as_handle);
                Vec::new()
            }
            "FrontEnd_StartScreen" => {
                self.record_call(name, ImplKind::Stub);
                let screen = args.first().map(Value::as_str).unwrap_or_default();
                // ❓ Stand-in: `WilburInventoryPg2` is the screen transmogrofier.sx opens. Until
                // the inventory UI exists (F12/E10) it crafts the first affordable blueprint.
                if screen.eq_ignore_ascii_case("WilburInventoryPg2") {
                    match self.game_state.craft_next_blueprint() {
                        Ok((bp_id, item)) => {
                            println!("transmogrifier: crafted {item} from {bp_id}");
                            self.sync_missions();
                        }
                        Err(Some(shortage)) => {
                            println!("transmogrifier: cannot craft yet ({shortage})");
                        }
                        Err(None) => {
                            println!("transmogrifier: no uncrafted blueprints owned");
                        }
                    }
                } else if (screen.to_ascii_lowercase().contains("transport")
                    || screen.to_ascii_lowercase().contains("teleport"))
                    && !self.teleporter_items.is_empty()
                {
                    let pick = if let Some(ref wanted) = self.teleporter_dest_override {
                        if let Some((_, id, en)) = self
                            .teleporter_items
                            .iter()
                            .find(|(lbl, _, _)| lbl.eq_ignore_ascii_case(wanted))
                        {
                            if *en {
                                Some(*id)
                            } else {
                                eprintln!("teleporter: destination {wanted:?} is locked");
                                None
                            }
                        } else {
                            eprintln!("teleporter: destination {wanted:?} not in menu");
                            None
                        }
                    } else {
                        self.teleporter_items
                            .iter()
                            .find(|(_, _, en)| *en)
                            .or_else(|| self.teleporter_items.first())
                            .map(|(_, id, _)| *id)
                    };
                    if let Some(pick_id) = pick {
                        let target = self.teleporter_actor.unwrap_or(caller);
                        self.active_screen = Some((screen, 2));
                        self.pending_actions.push(HostAction::SendToActor {
                            target,
                            sender: caller,
                            msg: "TeleporterMenuFinished".to_owned(),
                            data: Value::Int(pick_id),
                        });
                    }
                }
                Vec::new()
            }
            "FrontEnd_IsScreenActiveScreen" => {
                self.record_call(name, ImplKind::Real);
                let screen = args.first().map(Value::as_str).unwrap_or_default();
                let active = self
                    .active_screen
                    .as_ref()
                    .is_some_and(|(s, _)| s.eq_ignore_ascii_case(&screen));
                vec![Value::Int(i32::from(active))]
            }
            "Speak" => {
                self.record_call(name, ImplKind::Real);
                let actor = args.first().map(Value::as_handle).unwrap_or(caller);
                let line = args.get(1).map(Value::as_str).unwrap_or_default();
                self.pending_actions.push(HostAction::Speak { actor, line });
                Vec::new()
            }
            "StartAction" | "SetAction" => {
                self.record_call(name, ImplKind::Real);
                // `StartAction(name, flags)` and `SetAction(name)` act on the caller (608 and
                // 751 call sites). An `(actor, name)` form is accepted as well.
                let (actor, action) = match args {
                    [Value::Handle(h), Value::Str(a), ..] => (*h, a.clone()),
                    _ => (caller, args.first().map(Value::as_str).unwrap_or_default()),
                };
                let now = self.time;
                if let Some(a) = self.actors.get_mut(&actor) {
                    a.current_action = Some(action.clone());
                    a.action_start_time = now;
                    if name == "StartAction" {
                        a.motion_ends_at = Some(now + DEFAULT_ACTION_SECONDS);
                        a.channel_motions.remove(&0);
                        let key = action.to_ascii_lowercase();
                        let group = a
                            .action_anims
                            .get(&key)
                            .map(|(g, _)| g.clone())
                            .unwrap_or_default();
                        a.running_actions.retain(|r| r.name != key);
                        a.running_actions.push(RunningAction {
                            name: key,
                            group,
                            ends_at: now + DEFAULT_ACTION_SECONDS,
                        });
                    }
                }
                self.pending_actions
                    .push(HostAction::StartAction { actor, action });
                Vec::new()
            }
            "GetAction" => {
                self.record_call(name, ImplKind::Real);
                let actor = args.first().map(Value::as_handle).unwrap_or(caller);
                let action = self
                    .actors
                    .get(&actor)
                    .and_then(|a| a.current_action.clone())
                    .unwrap_or_default();
                vec![Value::Str(action)]
            }
            "AnimFrame" => {
                // `AnimFrame(layer)`. Wilbur.exe (`0x677100`): the layer's time × 30 + 0.5,
                // truncated, so 30 fps rounded to the nearest frame. We use the time since the
                // current action started for every layer (layers aren't modelled).
                self.record_call(name, ImplKind::Real);
                let frame = self
                    .actors
                    .get(&caller)
                    .map(|a| ((self.time - a.action_start_time).max(0.0) * 30.0 + 0.5) as i32)
                    .unwrap_or(0);
                vec![Value::Int(frame)]
            }
            "StartMotion" => {
                self.record_call(name, ImplKind::Real);
                // `StartMotion(name, start_frame, flags)`: the third argument is a flag word
                // (Wilbur.exe `0x5b0a10`), not blend frames. The start frame is not modelled.
                let motion = args.first().map(Value::as_str).unwrap_or_default();
                let flags = args.get(2).map_or(0, Value::as_i32) as u32;
                let now = self.time;
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.current_motion = Some(motion.clone());
                    a.action_start_time = now;
                    let m = ChannelMotion {
                        start: now,
                        flags,
                        length: None,
                    };
                    a.channel_motions.insert(motion_channel(flags), m);
                }
                self.pending_actions.push(HostAction::StartMotion {
                    actor: caller,
                    motion,
                    flags,
                });
                Vec::new()
            }
            "RegisterActionAnim" => {
                self.record_call(name, ImplKind::Real);
                let action = args.first().map(Value::as_str).unwrap_or_default();
                let group = args.get(1).map(Value::as_str).unwrap_or_default();
                let motion = args.get(3).map(Value::as_str).unwrap_or_default();
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.action_anims.insert(
                        action.to_ascii_lowercase(),
                        (group.to_ascii_lowercase(), motion),
                    );
                }
                Vec::new()
            }
            "ActionInProgress" => {
                self.record_call(name, ImplKind::Real);
                let key = args
                    .first()
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let now = self.time;
                let running = self.actors.get(&caller).is_some_and(|a| {
                    a.running_actions
                        .iter()
                        .any(|r| r.name == key && r.ends_at > now)
                });
                vec![Value::Int(i32::from(running))]
            }
            "EndAction" => {
                self.record_call(name, ImplKind::Real);
                let key = args
                    .first()
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.running_actions.retain(|r| r.name != key);
                }
                Vec::new()
            }
            "EndGroupActions" => {
                self.record_call(name, ImplKind::Real);
                let group = args
                    .first()
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                // Unregistered actions have no known group; they end with any group (guess).
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.running_actions
                        .retain(|r| !(r.group == group || r.group.is_empty()));
                }
                Vec::new()
            }
            "MotionEnded" => {
                // Ended once the clip of the caller's last `StartAction` / `StartMotion` has
                // played (length set by the viewer, else `DEFAULT_ACTION_SECONDS`): strictly
                // past the end, as Wilbur.exe `0x4d3010` (`time > length`). Was a stub
                // that always said "ended": hoplight.sx restarted its swing every few frames
                // and never reached the `AnimFrame() >= 10` hit frame. The argument is the
                // layer (motion channel, `0x676e70` -> `0x4d3010`); a layer with no motion
                // has ended.
                self.record_call(name, ImplKind::Real);
                let now = self.time;
                let layer = args.first().map_or(0, Value::as_i32) as u32;
                let ended = self
                    .actors
                    .get(&caller)
                    .and_then(|a| {
                        a.channel_motions
                            .get(&layer)
                            .map(ChannelMotion::end)
                            .or(if layer == 0 { a.motion_ends_at } else { None })
                    })
                    .is_none_or(|t| now > t);
                vec![Value::Int(i32::from(ended))]
            }
            _ => {
                let kind = if matches!(sig.confidence, Confidence::High | Confidence::Proven) {
                    ImplKind::Stub
                } else {
                    ImplKind::Unknown
                };
                self.record_call(name, kind);
                Self::default_returns(sig)
            }
        };
        Ok(out)
    }
}

fn read_vec3(args: &[Value], offset: usize) -> [f32; 3] {
    [
        args.get(offset).map(Value::as_f32).unwrap_or(0.0),
        args.get(offset + 1).map(Value::as_f32).unwrap_or(0.0),
        args.get(offset + 2).map(Value::as_f32).unwrap_or(0.0),
    ]
}

fn read_two_vec3(args: &[Value]) -> ([f32; 3], [f32; 3]) {
    (read_vec3(args, 0), read_vec3(args, 3))
}

fn vec3_values(v: [f32; 3]) -> Vec<Value> {
    v.iter().map(|&x| Value::Float(x)).collect()
}

fn read_mat3(args: &[Value], offset: usize) -> [[f32; 3]; 3] {
    [
        read_vec3(args, offset),
        read_vec3(args, offset + 3),
        read_vec3(args, offset + 6),
    ]
}

fn mat3_values(m: &[[f32; 3]; 3]) -> Vec<Value> {
    m.iter().flatten().map(|&x| Value::Float(x)).collect()
}

/// Row vector times row-major 3x3 matrix.
fn vec_mul_mat(v: [f32; 3], m: &[[f32; 3]; 3]) -> [f32; 3] {
    let mut r = [0.0; 3];
    for (j, out) in r.iter_mut().enumerate() {
        *out = v[0] * m[0][j] + v[1] * m[1][j] + v[2] * m[2][j];
    }
    r
}

/// Rotation matrix from angles (radians) as built by Wilbur.exe 0x4F2530.
fn euler_matrix(ang: [f32; 3]) -> [[f32; 3]; 3] {
    let (sa, ca) = ang[0].sin_cos();
    let (sb, cb) = ang[1].sin_cos();
    let (sc, cc) = ang[2].sin_cos();
    [
        [cc * cb, sc, -cc * sb],
        [sa * sb - ca * cb * sc, ca * cc, sa * cb + ca * sb * sc],
        [ca * sb + sa * sc * cb, -sa * cc, ca * cb - sa * sb * sc],
    ]
}

/// `Vector3RotateAxisAngle`: quaternion (axis * sin(θ/2), cos(θ/2)) with θ in degrees and
/// the axis used as given (not normalised), through the unit-quaternion matrix formula.
fn axis_angle_matrix(axis: [f32; 3], deg: f32) -> [[f32; 3]; 3] {
    let (s, w) = (deg.to_radians() * 0.5).sin_cos();
    let (x, y, z) = (axis[0] * s, axis[1] * s, axis[2] * s);
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + w * z),
            2.0 * (x * z - w * y),
        ],
        [
            2.0 * (x * y - w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + w * x),
        ],
        [
            2.0 * (x * z + w * y),
            2.0 * (y * z - w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

fn mat_mul(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    [
        vec_mul_mat(a[0], b),
        vec_mul_mat(a[1], b),
        vec_mul_mat(a[2], b),
    ]
}

/// Single-axis rotation (0 = x, 1 = y, 2 = z), same sign convention as `euler_matrix`.
fn axis_rot(axis: usize, ang: f32) -> [[f32; 3]; 3] {
    let (s, c) = ang.sin_cos();
    match axis {
        0 => [[1.0, 0.0, 0.0], [0.0, c, s], [0.0, -s, c]],
        1 => [[c, 0.0, -s], [0.0, 1.0, 0.0], [s, 0.0, c]],
        _ => [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0]],
    }
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Moves `v` toward 0 by `d` without crossing it (Wilbur.exe 0x498B60).
fn move_to_zero(v: f32, d: f32) -> f32 {
    if v > 0.0 {
        (v - d).max(0.0)
    } else if v < 0.0 {
        (v + d).min(0.0)
    } else {
        v
    }
}

/// Minimal `sprintf` formatter supporting `%%`, `%d`, `%i`, `%u`, `%x`, `%X`, `%f`, `%.Nf`, `%s`.
pub fn format_sprintf(fmt: &str, args: &[Value]) -> String {
    let mut out = String::with_capacity(fmt.len());
    let mut chars = fmt.chars().peekable();
    let mut arg_idx = 0usize;

    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            out.push('%');
            continue;
        }
        // Parse optional flags/width/precision.
        let mut precision: Option<usize> = None;
        while let Some(&c) = chars.peek() {
            if matches!(c, '-' | '+' | ' ' | '#' | '0'..='9') {
                chars.next();
            } else {
                break;
            }
        }
        if chars.peek() == Some(&'.') {
            chars.next();
            let mut p = 0usize;
            while let Some(&c) = chars.peek() {
                if let Some(d) = c.to_digit(10) {
                    p = p * 10 + d as usize;
                    chars.next();
                } else {
                    break;
                }
            }
            precision = Some(p);
        }
        let Some(spec) = chars.next() else {
            out.push('%');
            break;
        };
        let val = args.get(arg_idx);
        arg_idx += 1;
        match spec {
            'd' | 'i' => out.push_str(&format!("{}", val.map(Value::as_i32).unwrap_or(0))),
            'u' => out.push_str(&format!("{}", val.map(Value::as_i32).unwrap_or(0) as u32)),
            'x' => out.push_str(&format!("{:x}", val.map(Value::as_i32).unwrap_or(0) as u32)),
            'X' => out.push_str(&format!("{:X}", val.map(Value::as_i32).unwrap_or(0) as u32)),
            'f' | 'g' => {
                let f = val.map(Value::as_f32).unwrap_or(0.0);
                if let Some(p) = precision {
                    out.push_str(&format!("{f:.p$}"));
                } else {
                    out.push_str(&format!("{f}"));
                }
            }
            's' => out.push_str(&val.map(Value::as_str).unwrap_or_default()),
            other => {
                out.push('%');
                out.push(other);
            }
        }
    }
    out
}

/// Wraps an angle to (-π, π].
fn wrap_angle(a: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let mut r = a.rem_euclid(tau);
    if r > std::f32::consts::PI {
        r -= tau;
    }
    r
}

fn normalize_param_key(key: &str) -> String {
    key.trim().replace('\\', "/").to_ascii_lowercase()
}

fn parse_param_int(v: &Value) -> i32 {
    match v {
        Value::Int(i) => *i,
        Value::Float(f) => *f as i32,
        Value::Handle(h) => *h as i32,
        Value::Str(s) => {
            let t = s.trim();
            if t.eq_ignore_ascii_case("true") {
                1
            } else if t.eq_ignore_ascii_case("false") {
                0
            } else if let Ok(i) = t.parse::<i32>() {
                i
            } else if let Ok(f) = t.parse::<f32>() {
                f as i32
            } else {
                0
            }
        }
        Value::Unknown => 0,
    }
}

fn parse_param_float(v: &Value) -> f32 {
    match v {
        Value::Float(f) => *f,
        Value::Int(i) => *i as f32,
        Value::Handle(h) => *h as f32,
        Value::Str(s) => {
            let t = s.trim();
            if t.eq_ignore_ascii_case("true") {
                1.0
            } else if t.eq_ignore_ascii_case("false") {
                0.0
            } else {
                t.trim_end_matches(['f', 'F']).parse::<f32>().unwrap_or(0.0)
            }
        }
        Value::Unknown => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::natives::signature;

    fn kv(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn delay_holds_back_only_the_command_itself() {
        let mut host = WorldHost::new("test");
        host.register_actor(1, "Sand", [0.0; 3]);
        host.load_ap_section(
            1,
            &kv(&[
                ("entrycmd/commandDelayed", "True"),
                ("entrycmd/commandDelay", "4"),
                ("entrycmd/commandType", "sendMsg"),
                ("entrycmd/commandTarget", "all"),
                ("entrycmd/message", "late"),
                ("entrycmd/sub1", "True"),
                ("entrycmd/sub1/commandType", "sendMsg"),
                ("entrycmd/sub1/commandTarget", "all"),
                ("entrycmd/sub1/message", "now"),
            ]),
        );
        let sent = |host: &mut WorldHost| -> Vec<String> {
            std::mem::take(&mut host.pending_actions)
                .into_iter()
                .filter_map(|a| match a {
                    HostAction::SendToAll { msg, .. } => Some(msg),
                    _ => None,
                })
                .collect()
        };
        host.run_command_block(1, "entrycmd", 0);
        assert_eq!(sent(&mut host), ["now"]);
        host.advance(3.9);
        assert!(sent(&mut host).is_empty());
        host.advance(0.2);
        assert_eq!(sent(&mut host), ["late"]);
    }

    #[test]
    fn dying_resets_the_objects_of_unfinished_checkpoints() {
        let mut host = WorldHost::new("test");
        for (h, cp) in [
            (1, "CP1"),
            (2, "CP2"),
            (3, "alwaysReset"),
            (4, "neverReset"),
        ] {
            host.register_actor(h, format!("a{h}"), [0.0; 3]);
            host.load_ap_section(h, &kv(&[("cpName", cp)]));
        }
        host.register_actor(5, "Start", [0.0; 3]);
        host.load_ap_section(
            5,
            &kv(&[
                ("cmd/commandType", "checkpointFinish"),
                ("cmd/checkpointName", "CP1"),
                ("cmd/sub1", "True"),
                ("cmd/sub1/commandType", "checkpointStart"),
                ("cmd/sub1/checkpointName", "CP2"),
                ("cmd/sub1/ai/nRespawnLocation", "ai/nWorldLoc"),
                ("cmd/sub1/worldPosX", "1"),
                ("cmd/sub1/worldPosY", "2"),
                ("cmd/sub1/worldPosZ", "3"),
                ("cmd/sub1/ai/respawnHeading", "90"),
            ]),
        );
        host.remember_placed();
        host.run_command_block(5, "cmd", 0);
        assert!(host.pending_actions.contains(&HostAction::SetCheckpoint {
            pos: [1.0, 2.0, 3.0],
            yaw: Some(std::f32::consts::FRAC_PI_2),
        }));
        for a in host.actors.values_mut() {
            a.position[1] = 25.0;
        }
        assert_eq!(host.reset_to_checkpoint(), [2, 3]);
        let heights: Vec<f32> = host.actors.values().map(|a| a.position[1]).collect();
        assert_eq!(heights, [25.0, 0.0, 0.0, 25.0, 25.0]);
    }

    #[test]
    fn ap_commands_interactables_and_kill() {
        let mut host = WorldHost::new("test");
        let mut world = ScriptWorld::default();
        host.register_actor(1, "player", [0.0; 3]);
        host.set_avatar(1);
        host.register_actor(2, "Lever", [0.0; 3]);
        host.register_actor(3, "Pit", [0.0; 3]);
        host.register_actor(4, "Door", [0.0; 3]);
        host.load_ap_section(
            2,
            &kv(&[
                ("AddComponent_Interactable", "True"),
                ("interactInitialState", "False"),
                ("interactEnableMessage", "power_on"),
                ("interactcmd/commandType", "sendMsg"),
                ("interactcmd/commandTarget", "all"),
                ("interactcmd/message", "go"),
                ("interactcmd/sub1", "True"),
                ("interactcmd/sub1/commandType", "visibilityOff"),
                ("interactcmd/sub1/commandTarget", "otherActor"),
                ("interactcmd/sub1/instanceName", "Door"),
            ]),
        );
        host.load_ap_section(
            3,
            &kv(&[
                ("entrycmd/commandType", "kill"),
                ("entrycmd/commandTarget", "triggeringActor"),
                ("entrycmd/sub1", "False"),
            ]),
        );

        // Disabled until its enable message is seen.
        assert!(!host.interact(2));
        host.pending_actions.push(HostAction::SendToAll {
            sender: 1,
            msg: "power_on".into(),
            data: Value::Int(0),
        });
        host.apply_to_world(&mut world);
        assert!(host.interact(2));
        assert!(host.pending_actions.contains(&HostAction::SendToAll {
            sender: 2,
            msg: "go".into(),
            data: Value::Int(0),
        }));
        assert!(host.actors[&4].hidden);

        // ProcessCommand("entrycmd", who) on the pit kills whoever entered it.
        host.call_native(
            3,
            "ProcessCommand",
            &[Value::Str("entrycmd".into()), Value::Handle(1)],
            &signature("ProcessCommand", -2),
        )
        .unwrap();
        assert!(host
            .pending_actions
            .contains(&HostAction::ActorDied { actor: 1 }));
    }

    #[test]
    fn parm_set_and_property_bool_take_actor_key_value() {
        let mut host = WorldHost::new("test");
        host.register_actor(5, "Cambot1", [0.0; 3]);
        // camerabot2.sx Die: ParmSetInt(self, "propTargetable", 0)
        let args = [
            Value::Handle(5),
            Value::Str("propTargetable".into()),
            Value::Int(0),
        ];
        host.call_native(5, "ParmSetInt", &args, &signature("ParmSetInt", -3))
            .unwrap();
        let key = normalize_param_key("propTargetable");
        assert_eq!(host.actors[&5].params.get(&key), Some(&Value::Int(0)));
        let args = [
            Value::Handle(5),
            Value::Str("speed".into()),
            Value::Float(2.5),
        ];
        host.call_native(5, "ParmSetFloat", &args, &signature("ParmSetFloat", -3))
            .unwrap();
        let key = normalize_param_key("speed");
        assert_eq!(host.actors[&5].params.get(&key), Some(&Value::Float(2.5)));
        let args = [
            Value::Handle(5),
            Value::Str("IsDisassembling".into()),
            Value::Int(1),
        ];
        host.call_native(
            5,
            "SetPropertyBool",
            &args,
            &signature("SetPropertyBool", -3),
        )
        .unwrap();
        let r = host
            .call_native(
                5,
                "GetPropertyBool",
                &[Value::Handle(5), Value::Str("isdisassembling".into())],
                &signature("GetPropertyBool", -1),
            )
            .unwrap();
        assert_eq!(r, vec![Value::Int(1)]);
    }

    #[test]
    fn set_invulnerable_targets_its_actor_and_hit_react_reads_latest_impact() {
        let mut host = WorldHost::new("test");
        host.register_actor(1, "player", [0.0; 3]);
        host.register_actor(9, "level", [0.0; 3]);
        host.set_avatar(1);
        // a3_industries.sx: SetInvulnerable(Players_GetAvatar(), 1, 10, 0, 0) from the level script.
        let args = [1, 1, 10, 0, 0].map(Value::Int);
        let mut args = args.to_vec();
        args[0] = Value::Handle(1);
        host.call_native(
            9,
            "SetInvulnerable",
            &args,
            &signature("SetInvulnerable", -5),
        )
        .unwrap();
        assert_eq!(host.actors[&1].invulnerable_timer, 10.0);
        assert_eq!(host.actors[&9].invulnerable_timer, 0.0);

        host.record_munition_impact(MunitionImpact {
            four_cc: "cg".into(),
            point: [0.0; 3],
            from_dir: [1.0, 0.0, 0.0],
            damage: 25.0,
            hit_reaction: 0,
            sender: 1,
        });
        let r = host
            .call_native(
                9,
                "GetHitReactParameters",
                &[Value::Int(0)],
                &signature("GetHitReactParameters", 6),
            )
            .unwrap();
        assert_eq!(r.len(), 7);
        assert_eq!(r[3], Value::Float(1.0));
        assert_eq!(r[6], Value::Handle(1));
    }

    /// Calls `name` with float args through its real signature.
    fn call_f(host: &mut WorldHost, name: &str, args: &[f32]) -> Vec<f32> {
        let args: Vec<Value> = args.iter().map(|&x| Value::Float(x)).collect();
        let sig = signature(name, 0);
        assert_eq!(sig.arity, Some(args.len()), "{name} arity");
        let r = host.call_native(1, name, &args, &sig).unwrap();
        assert_eq!(r.len(), sig.ret, "{name} result count");
        r.iter().map(Value::as_f32).collect()
    }

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    #[test]
    fn math_natives_match_wilbur_exe() {
        // Expected values come from running the original handlers in an emulator (R2).
        let mut h = WorldHost::new("test");
        let cases: &[(&str, &[f32], &[f32])] = &[
            ("max", &[2.0, 5.0], &[5.0]),
            ("min", &[2.0, 5.0], &[2.0]),
            ("Clamp", &[7.0, 0.0, 5.0], &[5.0]),
            ("LinearMap", &[5.0, 0.0, 10.0, 100.0, 200.0], &[150.0]),
            (
                "LinearMapClamped",
                &[20.0, 0.0, 10.0, 200.0, 100.0],
                &[100.0],
            ),
            ("SmoothMap", &[2.5, 0.0, 10.0, 100.0, 200.0], &[115.625]),
            ("SmoothMap", &[20.0, 0.0, 10.0, 100.0, 200.0], &[200.0]),
            ("InterpolateCubic", &[10.0, 20.0, 0.25], &[11.5625]),
            ("MoveToZero", &[5.0, 2.0], &[3.0]),
            ("MoveToZero", &[-1.0, 2.0], &[0.0]),
            ("SameSign", &[-1.0, 2.0], &[0.0]),
            ("SameSign", &[0.0, 2.0], &[1.0]),
            (
                "Vector3CrossProduct",
                &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                &[0.0, 0.0, 1.0],
            ),
            (
                "Vector3Rotate",
                &[1.0, 0.0, 0.0, 0.0, 0.0, 0.5],
                &[0.877_582_55, 0.479_425_55, 0.0],
            ),
            (
                "Vector3RotateAxisAngle",
                &[1.0, 0.0, 0.0, 0.0, 0.0, 2.0, 90.0],
                &[-3.0, 2.0, 0.0],
            ),
            (
                "InterpolateCubicVec3",
                &[1.0, 2.0, 3.0, 10.0, 20.0, 30.0, 0.25],
                &[2.40625, 4.8125, 7.21875],
            ),
            (
                "InterpolateCubicDerivativeVec3",
                &[1.0, 2.0, 3.0, 10.0, 20.0, 30.0, 0.25],
                &[10.125, 20.25, 30.375],
            ),
            (
                "SpawnerGetHeadingFromLookAtPoint",
                &[5.0, 0.0, 5.0, 6.0, 3.0, 5.0],
                &[std::f32::consts::FRAC_PI_2],
            ),
        ];
        for (name, args, want) in cases {
            let got = call_f(&mut h, name, args);
            assert!(close(&got, want), "{name}{args:?} = {got:?}, want {want:?}");
        }
        let m = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0];
        let n = [10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0];
        let got = call_f(&mut h, "Matrix3x3Multiply", &[m, n].concat());
        assert!(close(&got[..3], &[300.0, 360.0, 420.0]), "{got:?}");
        let got = call_f(
            &mut h,
            "Matrix3x3MultiplyVector",
            &[&m[..], &[1.0, 10.0, 100.0]].concat(),
        );
        assert!(close(&got, &[741.0, 852.0, 963.0]), "{got:?}");
        let got = call_f(
            &mut h,
            "Matrix3x3Rotate",
            &[&m[..], &[0.0, 0.0, 0.5]].concat(),
        );
        assert!(
            close(&got[..3], &[-0.081_268_55, 2.234_590_5, 3.0]),
            "{got:?}"
        );
        let got = call_f(
            &mut h,
            "Matrix3x3SetRow1",
            &[&m[..], &[-1.0, -2.0, -3.0]].concat(),
        );
        assert!(
            close(&got, &[1.0, 2.0, 3.0, -1.0, -2.0, -3.0, 7.0, 8.0, 9.0]),
            "{got:?}"
        );
        assert!(close(
            &call_f(&mut h, "Matrix3x3GetFacingVector", &m),
            &[7.0, 8.0, 9.0]
        ));
    }

    #[test]
    fn cheap_math_natives_match_the_exe() {
        let mut h = WorldHost::new("test");
        let mut f = |name: &str, args: &[f32]| -> Vec<f32> {
            let args: Vec<Value> = args.iter().map(|&x| Value::Float(x)).collect();
            h.call_native(1, name, &args, &signature(name, 0))
                .unwrap()
                .iter()
                .map(Value::as_f32)
                .collect()
        };
        // Values from running the handlers in an emulator (a local study script (not published)).
        assert_eq!(f("sin", &[0.5]), vec![0.479_425_55]);
        assert_eq!(f("asin", &[0.5]), vec![std::f32::consts::FRAC_PI_6]);
        assert_eq!(f("acos", &[-1.25]), vec![std::f32::consts::PI]);
        assert_eq!(f("mod", &[7.5, 2.0]), vec![1.5]);
        assert_eq!(f("mod", &[-7.5, 2.0]), vec![-1.5]);
        assert_eq!(f("mod", &[7.0, -3.0]), vec![1.0]);
        assert_eq!(f("frac", &[-1.25]), vec![-0.25]);
        assert_eq!(f("pow", &[2.0, 10.0]), vec![1024.0]);
        assert_eq!(f("pow", &[9.0, 0.5]), vec![3.0]);
        assert!(f("sqrt", &[-4.0])[0].is_nan());
        // Read from the handlers: round = floor(x + 0.5); trunc picks floor or ceil by sign.
        assert_eq!(f("round", &[-2.5]), vec![-2.0]);
        assert_eq!(f("round", &[2.5]), vec![3.0]);
        assert_eq!(f("trunc", &[-2.7]), vec![-2.0]);
        assert_eq!(f("floor", &[-2.5]), vec![-3.0]);
        assert_eq!(f("ceil", &[-2.5]), vec![-2.0]);
        assert_eq!(f("sincos", &[0.0]), vec![0.0, 1.0]);
    }

    #[test]
    fn r3_natives_targets_hover_points_and_ground() {
        let mut h = WorldHost::new("test");
        h.actors.insert(1, ActorState::new("Ant", [0.0, 0.0, 0.0]));
        let call = |h: &mut WorldHost, name: &str, args: &[Value]| {
            h.call_native(1, name, args, &signature(name, 0)).unwrap()
        };
        let t = Value::Handle(7);
        assert_eq!(
            call(&mut h, "AicbtRemoveTarget", std::slice::from_ref(&t)),
            vec![Value::Int(0)]
        );
        let add = [t.clone(), Value::Int(0), Value::Float(1.0)];
        assert_eq!(call(&mut h, "AicbtAddTarget", &add), vec![Value::Int(0)]);
        call(&mut h, "AicbtAddTarget", &add);
        assert_eq!(h.actors[&1].cb_targets, vec![7]);
        assert_eq!(
            call(&mut h, "AicbtRemoveTarget", std::slice::from_ref(&t)),
            vec![Value::Int(1)]
        );

        // No hover points: "at the point".
        assert_eq!(
            call(&mut h, "SniperAntIsAtHoverPoint", &[]),
            vec![Value::Int(1)]
        );
        let f = Value::Float;
        let hover = |x: f32| {
            [
                Value::Int(0),
                f(x),
                f(5.0),
                f(0.0),
                f(0.0),
                f(0.0),
                f(1.0),
                f(1.5),
            ]
        };
        call(&mut h, "SniperAntHoverPoint", &hover(1.0));
        call(&mut h, "SniperAntHoverPoint", &hover(3.0));
        // Point 0 is 1 m away: 1 <= 1.5 (squared distance against the value as given).
        assert_eq!(
            call(&mut h, "SniperAntIsAtHoverPoint", &[]),
            vec![Value::Int(1)]
        );
        call(&mut h, "SniperAntMoveToId", &[Value::Int(1)]);
        assert_eq!(
            call(&mut h, "SniperAntIsAtHoverPoint", &[]),
            vec![Value::Int(0)]
        );

        let ground = [f(1.0), f(4.0), f(2.0), Value::Str("X".into())];
        assert_eq!(
            call(&mut h, "GetGroundHeightBelowPointExclude", &ground),
            vec![f(4.0)]
        );
        h.set_ground_checker(|p| Some(p[1] - 3.5));
        assert_eq!(
            call(&mut h, "GetGroundHeightBelowPointExclude", &ground),
            vec![f(0.5)]
        );
    }

    #[test]
    fn hashes_strings_and_actor_queries() {
        let mut h = WorldHost::new("test");
        h.actors
            .insert(5, ActorState::new("Bob_01", [1.0, 2.0, 3.0]));
        h.name_to_handle.insert("bob_01".into(), 5);
        let call = |h: &mut WorldHost, name: &str, args: &[Value]| {
            h.call_native(1, name, args, &signature(name, 0)).unwrap()
        };
        let key = |k: &str| Value::Str(k.into());
        let id = call(&mut h, "HashCreate", &[])[0].clone();
        assert_eq!(id, Value::Int(1));
        assert_eq!(
            call(&mut h, "HashFind", &[id.clone(), key("a")]),
            vec![Value::Int(0), Value::Float(0.0)]
        );
        call(
            &mut h,
            "HashAdd",
            &[id.clone(), key("a"), Value::Float(1.0)],
        );
        call(
            &mut h,
            "HashAdd",
            &[id.clone(), key("a"), Value::Float(4.0)],
        );
        assert_eq!(
            call(&mut h, "HashFind", &[id.clone(), key("a")]),
            vec![Value::Int(1), Value::Float(4.0)]
        );
        assert_eq!(
            call(&mut h, "HashRemove", &[id.clone(), key("a")]),
            vec![Value::Int(1)]
        );
        assert_eq!(
            call(&mut h, "HashRemove", &[id.clone(), key("a")]),
            vec![Value::Int(0)]
        );
        call(&mut h, "HashDestroy", std::slice::from_ref(&id));
        assert_eq!(
            call(&mut h, "HashAdd", &[id, key("a"), Value::Float(1.0)]),
            vec![Value::Int(0)]
        );

        assert_eq!(
            call(&mut h, "StrCmpI", &[key("ABC"), key("abc")]),
            vec![Value::Int(0)]
        );
        assert!(call(&mut h, "StrCmpI", &[key("ab"), key("AC")])[0].as_i32() < 0);
        assert!(call(&mut h, "StrCmpI", &[key("abc"), key("AB")])[0].as_i32() > 0);

        let bob = Value::Handle(5);
        assert_eq!(
            call(&mut h, "ActorIsValid", std::slice::from_ref(&bob)),
            vec![Value::Int(1)]
        );
        assert_eq!(
            call(&mut h, "ActorIsValid", &[Value::Handle(9)]),
            vec![Value::Int(0)]
        );
        assert_eq!(
            call(&mut h, "ActorGetInstanceName", std::slice::from_ref(&bob)),
            vec![Value::Str("Bob_01".into())]
        );
        assert_eq!(
            call(&mut h, "ActorGetPositionY", std::slice::from_ref(&bob)),
            vec![Value::Float(2.0)]
        );
        assert_eq!(
            call(&mut h, "FindActorByInstanceNameNoAssert", &[key("BOB_01")]),
            vec![Value::Handle(5)]
        );
        let v = [
            bob.clone(),
            Value::Float(0.0),
            Value::Float(0.0),
            Value::Float(4.0),
        ];
        call(&mut h, "ActorSetVelocity", &v);
        assert_eq!(
            call(&mut h, "ActorGetVelocity", std::slice::from_ref(&bob)),
            vec![Value::Float(0.0), Value::Float(0.0), Value::Float(4.0)]
        );
        assert_eq!(
            call(&mut h, "ActorGetScale", std::slice::from_ref(&bob)),
            vec![Value::Float(1.0); 3]
        );
        // The stored velocity doesn't move the actor (the exe's integrator is unknown).
        h.advance(1.0);
        assert_eq!(h.actors[&5].position, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn script_arrays_and_str_char() {
        let mut h = WorldHost::new("test");
        let call = |h: &mut WorldHost, name: &str, args: &[Value]| {
            h.call_native(1, name, args, &signature(name, 0)).unwrap()
        };
        let id = call(&mut h, "ArrayCreate", &[])[0].clone();
        assert_eq!(
            call(&mut h, "ArrayAdd", &[id.clone(), Value::Float(2.5)]),
            vec![Value::Int(1)]
        );
        assert_eq!(
            call(&mut h, "ArrayGet", &[id.clone(), Value::Int(0)]),
            vec![Value::Int(1), Value::Float(2.5)]
        );
        assert_eq!(
            call(&mut h, "ArrayGet", &[id.clone(), Value::Int(3)]),
            vec![Value::Int(0), Value::Float(0.0)]
        );
        assert_eq!(
            call(&mut h, "ArraySize", std::slice::from_ref(&id)),
            vec![Value::Int(1)]
        );
        assert_eq!(
            call(
                &mut h,
                "StrChar",
                &[Value::Str("abc".into()), Value::Int(1)]
            ),
            vec![Value::Int(98)]
        );
        assert_eq!(
            call(
                &mut h,
                "StrChar",
                &[Value::Str("abc".into()), Value::Int(9)]
            ),
            vec![Value::Int(0)]
        );
    }

    #[test]
    fn damage_radius_and_checkpoint_argument_order() {
        let mut host = WorldHost::new("test");
        host.register_actor(1, "player", [10.0, 0.0, 0.0]);
        host.set_avatar(1);
        // DamageRadius(source, x, y, z, radius, damage, "")
        let args = [
            Value::Handle(9),
            Value::Float(9.0),
            Value::Float(0.0),
            Value::Float(0.0),
            Value::Float(2.0),
            Value::Float(30.0),
            Value::Str(String::new()),
        ];
        host.call_native(9, "DamageRadius", &args, &signature("DamageRadius", -7))
            .unwrap();
        assert_eq!(host.actors[&1].health, 70.0);
        // SetupCheckpoint(0, position xyz, facing xyz)
        let args = [1.0, 2.0, 3.0, 0.0, 0.0, 1.0].map(Value::Float);
        let mut full = vec![Value::Int(0)];
        full.extend(args);
        host.call_native(
            9,
            "SetupCheckpoint",
            &full,
            &signature("SetupCheckpoint", -7),
        )
        .unwrap();
        assert!(host.pending_actions.contains(&HostAction::SetCheckpoint {
            pos: [1.0, 2.0, 3.0],
            yaw: Some(0.0),
        }));
    }

    #[test]
    fn world_host_math_globals_sprintf_and_actors() {
        let mut host = WorldHost::new("a1_robinson");
        host.advance(1.5);
        host.register_actor(7, "Cannon0", [10.0, 2.0, -3.0]);
        host.set_avatar(7);

        let t = host
            .call_native(1, "GameTime", &[], &signature("GameTime", 1))
            .unwrap();
        assert_eq!(t, vec![Value::Float(1.5)]);

        let s = host
            .call_native(
                1,
                "sprintf",
                &[
                    Value::Str("cannon%d_%s".into()),
                    Value::Int(3),
                    Value::Str("ok".into()),
                ],
                &signature("sprintf", 0x1000),
            )
            .unwrap();
        assert_eq!(s, vec![Value::Str("cannon3_ok".into())]);

        let pos = host
            .call_native(
                1,
                "FindActorByInstanceName",
                &[Value::Str("cannon0".into())],
                &signature("FindActorByInstanceName", 0),
            )
            .unwrap();
        assert_eq!(pos, vec![Value::Handle(7)]);

        let xyz = host
            .call_native(
                1,
                "ActorGetPosition",
                &[Value::Handle(7)],
                &signature("ActorGetPosition", 2),
            )
            .unwrap();
        assert_eq!(
            xyz,
            vec![Value::Float(10.0), Value::Float(2.0), Value::Float(-3.0)]
        );

        let sum = host
            .call_native(
                1,
                "Vector3Add",
                &[
                    Value::Float(1.0),
                    Value::Float(2.0),
                    Value::Float(3.0),
                    Value::Float(4.0),
                    Value::Float(5.0),
                    Value::Float(6.0),
                ],
                &signature("Vector3Add", -3),
            )
            .unwrap();
        assert_eq!(
            sum,
            vec![Value::Float(5.0), Value::Float(7.0), Value::Float(9.0)]
        );

        host.call_native(
            1,
            "SetPersistentGlobalData",
            &[Value::Str("pd:flag".into()), Value::Int(42)],
            &signature("SetPersistentGlobalData", -2),
        )
        .unwrap();
        let got = host
            .call_native(
                1,
                "GetPersistentGlobalData",
                &[Value::Str("pd:flag".into())],
                &signature("GetPersistentGlobalData", 0),
            )
            .unwrap();
        assert_eq!(got, vec![Value::Int(42)]);

        let (real, stub, unknown) = host.coverage();
        assert_eq!((real, stub, unknown), (7, 0, 0));
    }

    #[test]
    fn ap_params_and_hit_miss_counters() {
        let mut host = WorldHost::new("a1_robinson");
        host.register_actor(10, "WalkTrigger1", [0.0; 3]);
        host.load_ap_section(
            10,
            &[
                ("ai/once".into(), "True".into()),
                ("ai/entryMessageDelay".into(), "0.25".into()),
                ("ai/activeMessage".into(), "DoorOpen".into()),
            ],
        );

        let once = host
            .call_native(
                10,
                "ParmGetInt",
                &[Value::Str("ai/once".into())],
                &signature("ParmGetInt", 0),
            )
            .unwrap();
        assert_eq!(once, vec![Value::Int(1)]);

        let delay = host
            .call_native(
                10,
                "ParmGetFloat",
                &[Value::Str("ai/entryMessageDelay".into())],
                &signature("ParmGetFloat", 0),
            )
            .unwrap();
        assert_eq!(delay, vec![Value::Float(0.25)]);

        let msg = host
            .call_native(
                10,
                "ParmGetString",
                &[Value::Str("ai/activeMessage".into())],
                &signature("ParmGetString", 0),
            )
            .unwrap();
        assert_eq!(msg, vec![Value::Str("DoorOpen".into())]);

        let miss = host
            .call_native(
                10,
                "ParmGetInt",
                &[Value::Str("ai/missing".into())],
                &signature("ParmGetInt", 0),
            )
            .unwrap();
        assert_eq!(miss, vec![Value::Int(0)]);
        assert_eq!((host.parm_hits, host.parm_misses), (3, 1));
    }

    #[test]
    fn w7_natives_coverage_push() {
        let mut host = WorldHost::new("a2_oldtown2");
        host.advance(0.05);
        host.register_actor(1, "player", [0.0, 0.0, 0.0]);
        host.register_actor(2, "far", [10.0, 0.0, 0.0]);
        host.register_actor(3, "near", [1.0, 0.0, 0.0]);

        assert_eq!(
            host.call_native(1, "IsMultiPlayer", &[], &signature("IsMultiPlayer", 1))
                .unwrap(),
            vec![Value::Int(0)]
        );
        assert_eq!(
            host.call_native(1, "GetFrameSec", &[], &signature("GetFrameSec", 1))
                .unwrap(),
            vec![Value::Float(0.05)]
        );
        assert_eq!(
            host.call_native(
                1,
                "FindClosestActor",
                &[Value::Handle(1)],
                &signature("FindClosestActor", 0)
            )
            .unwrap(),
            vec![Value::Handle(3)]
        );
        assert_eq!(
            host.call_native(
                1,
                "GetFourCCIntFromString",
                &[Value::Str("SLNG".into())],
                &signature("GetFourCCIntFromString", 0)
            )
            .unwrap(),
            vec![Value::Int(i32::from_le_bytes(*b"SLNG"))]
        );
        assert_eq!(
            host.call_native(
                1,
                "IsStringNull",
                &[Value::Str(String::new())],
                &signature("IsStringNull", 0)
            )
            .unwrap(),
            vec![Value::Int(1)]
        );
    }

    fn native(h: &mut WorldHost, caller: u32, name: &str, args: &[Value]) -> Vec<Value> {
        let sig = signature(name, -(args.len() as i32));
        h.call_native(caller, name, args, &sig).unwrap()
    }

    #[test]
    fn a_weapon_is_selected_by_name_or_by_its_place() {
        let mut h = WorldHost::new("test");
        h.register_actor(1, "cannon", [0.0; 3]);
        for w in ["slow", "fast"] {
            let args = [Value::Handle(1), Value::Str(w.into())];
            native(&mut h, 1, "AiwAddWeapon", &args);
        }
        let selected = |h: &WorldHost| h.actors[&1].ai.selected_weapon.clone();
        native(&mut h, 1, "AiwSelectWeapon", &[Value::Int(1)]);
        assert_eq!(selected(&h).as_deref(), Some("fast"));
        native(&mut h, 1, "AiwSelectWeapon", &[Value::Int(7)]);
        assert_eq!(selected(&h).as_deref(), Some("fast"));
        native(&mut h, 1, "AiwSelectWeapon", &[Value::Str("slow".into())]);
        assert_eq!(selected(&h).as_deref(), Some("slow"));
    }

    #[test]
    fn closing_a_tutorial_reports_it_done() {
        assert_eq!(
            tutorial_done_message("DodgeLeft"),
            Some("LevelDodgeTutorialDone")
        );
        assert_eq!(tutorial_done_message("map"), None);
    }

    #[test]
    fn relative_moves_and_turns_use_the_actors_own_axes() {
        use std::f32::consts::{FRAC_PI_2, PI};
        let mut h = WorldHost::new("test");
        h.register_actor(1, "tube", [1.0, 2.0, 3.0]);
        h.actors.get_mut(&1).unwrap().base_yaw = FRAC_PI_2;
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3);
        let f = Value::Float;

        // Facing +X, "4 forward, 2 up" goes along +X.
        let args = [Value::Handle(1), f(0.0), f(2.0), f(4.0), f(2.0)];
        native(&mut h, 1, "MoveRel", &args);
        h.advance(1.0);
        assert!(near(h.actors[&1].position, [3.0, 3.0, 3.0]));
        h.advance(1.0);
        assert!(near(h.actors[&1].position, [5.0, 4.0, 3.0]));

        native(&mut h, 1, "RotateRelY", &[Value::Handle(1), f(PI), f(1.0)]);
        h.advance(0.5);
        assert!((h.actors[&1].rot[1] - FRAC_PI_2).abs() < 1e-3);
        h.advance(0.5);
        // `RotateToY` is a world yaw, reached the short way round (270 -> 0 degrees).
        native(&mut h, 1, "RotateToY", &[Value::Handle(1), f(0.0), f(0.0)]);
        assert!((h.actors[&1].rot[1] - 1.5 * PI).abs() < 1e-3);
        assert!(near(h.actors[&1].facing, [0.0, 0.0, 1.0]));
    }

    #[test]
    fn movement_commands_drive_vel_rot_moverel_and_slaveto() {
        let mut host = WorldHost::new("a1_subbasement2");
        host.register_actor(1, "mover", [0.0, 0.0, 0.0]);
        host.register_actor(2, "spinner", [5.0, 0.0, 0.0]);
        host.register_actor(3, "follower", [0.0, 0.0, 0.0]);

        let p1: Vec<(String, String)> = [
            ("initialCommandEnabled", "True"),
            ("initialcmd/commandType", "moveRel"),
            ("initialcmd/commandTarget", "self"),
            ("initialcmd/distanceX", "0"),
            ("initialcmd/distanceY", "4.0"),
            ("initialcmd/distanceZ", "0"),
            ("initialcmd/speedType", "moveDuration"),
            ("initialcmd/duration", "2.0"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        host.load_ap_section(1, &p1);

        let p2: Vec<(String, String)> = [
            ("initialCommandEnabled", "True"),
            ("initialcmd/commandType", "constRot"),
            ("initialcmd/commandTarget", "self"),
            ("initialcmd/rotateY", "1.5"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        host.load_ap_section(2, &p2);

        let p3: Vec<(String, String)> = [
            ("initialCommandEnabled", "True"),
            ("initialcmd/commandType", "slaveTo"),
            ("initialcmd/commandTarget", "self"),
            ("initialcmd/slaveToActor", "mover"),
            ("initialcmd/posY", "1.0"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        host.load_ap_section(3, &p3);

        host.run_initial_commands();
        host.advance(1.0);
        assert!((host.actors[&1].position[1] - 2.0).abs() < 1e-4);
        assert!((host.actors[&2].rot[1] - 1.5).abs() < 1e-4);
        assert!((host.actors[&3].position[1] - 3.0).abs() < 1e-4);

        host.advance(1.0);
        assert!((host.actors[&1].position[1] - 4.0).abs() < 1e-4);
        assert!((host.actors[&3].position[1] - 5.0).abs() < 1e-4);
    }

    #[test]
    fn state_commands_collision_vis_instance_and_active() {
        let mut host = WorldHost::new("a1_sciencefair");
        host.register_actor(1, "DoorFrame", [0.0, 0.0, 0.0]);
        host.register_actor(2, "RechargeShine_01", [1.0, 0.0, 0.0]);

        let p1: Vec<(String, String)> = [
            ("initialCommandEnabled", "True"),
            ("initialcmd/commandType", "collisionOff"),
            ("initialcmd/commandTarget", "self"),
            ("initialcmd/sub1", "True"),
            ("initialcmd/sub1/commandType", "actorDeactivate"),
            ("initialcmd/sub1/commandTarget", "self"),
            ("initialcmd/sub2", "True"),
            ("initialcmd/sub2/commandType", "visibilityInstance"),
            ("initialcmd/sub2/visInstanceName", "RechargeShine_01"),
            ("initialcmd/sub2/ai/visState", "0"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        host.load_ap_section(1, &p1);
        host.run_initial_commands();

        assert!(!host.actors[&1].collision_enabled);
        assert!(!host.actors[&1].active);
        assert!(host.actors[&2].hidden);
    }

    #[test]
    fn event_blocks_and_kill_runs_deathcmd() {
        let mut host = WorldHost::new("a1_subbasement2");
        host.register_actor(1, "player", [0.0, 0.0, 0.0]);
        host.set_avatar(1);
        host.register_actor(2, "crate_obj", [10.0, 0.0, 0.0]);
        host.register_actor(3, "door", [20.0, 0.0, 0.0]);

        let p2: Vec<(String, String)> = [
            ("event1/enabled", "True"),
            ("event1/eventType", "messageEvent"),
            ("event1/eventMessage", "destroy_crate"),
            ("event1/once", "True"),
            ("event1/commandType", "kill"),
            ("event1/commandTarget", "self"),
            ("deathcmd/commandType", "sendMsg"),
            ("deathcmd/commandTarget", "all"),
            ("deathcmd/message", "open_door"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        host.load_ap_section(2, &p2);

        let p3: Vec<(String, String)> = [
            ("event1/enabled", "True"),
            ("event1/eventType", "messageEvent"),
            ("event1/eventMessage", "open_door"),
            ("event1/commandType", "visibilityOff"),
            ("event1/commandTarget", "self"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        host.load_ap_section(3, &p3);

        host.component_message(None, "destroy_crate");
        assert!(host.actors[&2].dead);
        assert!(host.actors[&2].hidden);
        // deathcmd queued SendToAll("open_door"); apply_to_world delivers it to component_message.
        let mut world = ScriptWorld::default();
        let _actions = host.apply_to_world(&mut world);
        assert!(host.actors[&3].hidden);
    }

    #[test]
    fn spawn_pickups_command_emits_action() {
        let mut host = WorldHost::new("a1_subbasement2");
        host.register_actor(1, "crate_obj", [3.0, 1.0, 4.0]);
        let p: Vec<(String, String)> = [
            ("deathcmd/commandType", "spawnPickups"),
            ("deathcmd/spawned/model_name", "objects/pickup_battery.dbl"),
            ("deathcmd/spawned/pickupType", "energy"),
            ("deathcmd/ai/nNumPickups", "3"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        host.load_ap_section(1, &p);
        assert!(host.run_command_block(1, "deathcmd", 1));
        assert!(host.pending_actions.iter().any(|a| matches!(
            a,
            HostAction::SpawnPickups {
                actor: 1,
                count: 3,
                ..
            }
        )));
    }

    #[test]
    fn changemusic_and_teleporter_natives() {
        let mut host = WorldHost::new("a2_robinson");
        host.register_actor(1, "player", [0.0, 0.0, 0.0]);
        host.set_avatar(1);
        host.register_actor(2, "teleporter_franny", [12.0, 3.0, -4.0]);

        let p: Vec<(String, String)> = [
            ("entrycmd/commandType", "changeMusic"),
            ("entrycmd/strTrackName", "subbattle1"),
            ("entrycmd/nTrackLooped", "True"),
            ("entrycmd/fFadeOutPrev", "2.5"),
            ("entrycmd/fFadeInThis", "1.5"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        host.load_ap_section(2, &p);
        assert!(host.run_command_block(2, "entrycmd", 1));
        assert!(host.pending_actions.iter().any(|a| matches!(
            a,
            HostAction::ChangeMusic { track, looped: true, .. } if track == "subbattle1"
        )));

        let pt = host
            .call_native(
                2,
                "GetNamedPoint",
                &[Value::Str("teleporter_franny".into())],
                &signature("GetNamedPoint", 2),
            )
            .unwrap();
        assert_eq!(
            pt,
            vec![Value::Float(12.0), Value::Float(3.0), Value::Float(-4.0)]
        );
        host.call_native(
            2,
            "Teleporter_TeleportActor",
            &[
                Value::Handle(1),
                Value::Float(12.0),
                Value::Float(3.0),
                Value::Float(-4.0),
                Value::Float(1.0),
            ],
            &signature("Teleporter_TeleportActor", -5),
        )
        .unwrap();
        assert_eq!(host.actors[&1].position, [12.0, 3.0, -4.0]);
        assert!(host.pending_actions.iter().any(|a| matches!(
            a,
            HostAction::TeleportAvatar { pos, .. } if *pos == [12.0, 3.0, -4.0]
        )));
        let told: Vec<u32> = host
            .pending_actions
            .iter()
            .filter_map(|a| match a {
                HostAction::SendToActor { target, msg, .. } if msg == "TeleportComplete" => {
                    Some(*target)
                }
                _ => None,
            })
            .collect();
        assert_eq!(told, [1, 2]);
    }

    #[test]
    fn checkpoint_start_sets_the_respawn_point() {
        let mut host = WorldHost::new("a1_egypt");
        host.register_actor(1, "avatar", [1.0, 2.0, 3.0]);
        host.register_actor(2, "cp_world", [0.0, 0.0, 0.0]);
        host.register_actor(3, "cp_here", [0.0, 0.0, 0.0]);
        host.avatar_handle = 1;
        let sec = |kv: &[(&str, &str)]| -> Vec<(String, String)> {
            kv.iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };
        host.load_ap_section(
            2,
            &sec(&[
                ("entrycmd/commandType", "checkpointStart"),
                ("entrycmd/ai/nRespawnLocation", "ai/nWorldLoc"),
                ("entrycmd/worldPosX", "159.5"),
                ("entrycmd/worldPosY", "7.25"),
                ("entrycmd/worldPosZ", "-129.5"),
            ]),
        );
        host.load_ap_section(
            3,
            &sec(&[
                ("exitcmd/commandType", "checkpointStart"),
                ("exitcmd/ai/nRespawnLocation", "ai/nCurrentLoc"),
            ]),
        );
        assert!(host.run_command_block(2, "entrycmd", 1));
        assert!(host.run_command_block(3, "exitcmd", 1));
        let set: Vec<[f32; 3]> = host
            .pending_actions
            .iter()
            .filter_map(|a| match a {
                HostAction::SetCheckpoint { pos, .. } => Some(*pos),
                _ => None,
            })
            .collect();
        assert_eq!(set, vec![[159.5, 7.25, -129.5], [1.0, 2.0, 3.0]]);
    }

    #[test]
    fn place_actor_at_target_moves_the_triggering_player() {
        let mut host = WorldHost::new("a1_egypt");
        host.register_actor(1, "avatar", [0.0, 0.0, 0.0]);
        host.register_actor(2, "trigger", [0.0, 0.0, 0.0]);
        host.register_actor(3, "port", [5.0, 2.0, 9.0]);
        host.avatar_handle = 1;
        let p: Vec<(String, String)> = [
            ("entrycmd/commandType", "placeActorAtTarget"),
            ("entrycmd/nameOfInstance", "port"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        host.load_ap_section(2, &p);
        assert!(host.run_command_block(2, "entrycmd", 1));
        assert_eq!(host.actors[&1].position, [5.0, 2.0, 9.0]);
        assert!(host.pending_actions.iter().any(|a| matches!(
            a,
            HostAction::TeleportAvatar { pos, .. } if *pos == [5.0, 2.0, 9.0]
        )));
    }

    #[test]
    fn path_and_path_follower_natives_use_splines() {
        let mut host = WorldHost::new("test");
        host.register_actor(1, "bot", [0.0, 0.0, 0.0]);
        host.load_paths(vec![mtr_formats::campath::PathSpline {
            name: "patrol".into(),
            degree: 3,
            flags: 0,
            control_points: vec![
                [0.0, 0.0, 0.0],
                [3.0, 0.0, 0.0],
                [6.0, 0.0, 0.0],
                [10.0, 0.0, 0.0],
            ],
            knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        }]);

        let ph = host
            .call_native(
                1,
                "Path_GetPathByName",
                &[Value::Str("PATROL".into())],
                &signature("Path_GetPathByName", 0),
            )
            .unwrap();
        assert_eq!(ph, vec![Value::Handle(1)]);

        let len = host
            .call_native(
                1,
                "Path_Length",
                &[Value::Handle(1)],
                &signature("Path_Length", 0),
            )
            .unwrap()[0]
            .as_f32();
        assert!((len - 10.0).abs() < 0.05);

        let pt = host
            .call_native(
                1,
                "Path_PointFromDistance",
                &[Value::Handle(1), Value::Float(5.0)],
                &signature("Path_PointFromDistance", 1),
            )
            .unwrap();
        assert!((pt[0].as_f32() - 5.0).abs() < 0.1);

        let nd = host
            .call_native(
                1,
                "Path_NearestDistance",
                &[
                    Value::Handle(1),
                    Value::Float(4.0),
                    Value::Float(2.0),
                    Value::Float(0.0),
                ],
                &signature("Path_NearestDistance", -3),
            )
            .unwrap()[0]
            .as_f32();
        assert!((nd - 4.0).abs() < 0.25);

        host.call_native(
            1,
            "PathFollower_SetPath",
            &[Value::Handle(1), Value::Handle(1)],
            &signature("PathFollower_SetPath", -2),
        )
        .unwrap();
        host.call_native(
            1,
            "PathFollower_SetCurrentSpeed",
            &[Value::Handle(1), Value::Float(2.0)],
            &signature("PathFollower_SetCurrentSpeed", -2),
        )
        .unwrap();
        host.call_native(
            1,
            "PathFollower_Go",
            &[Value::Handle(1)],
            &signature("PathFollower_Go", -1),
        )
        .unwrap();
        host.advance(1.5);
        let d = host
            .call_native(
                1,
                "PathFollower_GetDistance",
                &[Value::Handle(1)],
                &signature("PathFollower_GetDistance", 0),
            )
            .unwrap()[0]
            .as_f32();
        assert!((d - 3.0).abs() < 0.05);
        assert!((host.actors[&1].position[0] - 3.0).abs() < 0.15);
    }

    #[test]
    fn path_follower_loops_on_a_closed_path() {
        let mut host = WorldHost::new("test");
        host.register_actor(1, "ant", [0.0, 0.0, 0.0]);
        // A periodic cubic around a 4 m square (flag 0x20): last 3 CVs repeat the first 3.
        let sq = [
            [0.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
            [4.0, 0.0, 4.0],
            [0.0, 0.0, 4.0],
        ];
        let spline = mtr_formats::campath::PathSpline {
            name: "loop".into(),
            degree: 3,
            flags: mtr_formats::campath::SPLINE_PERIODIC,
            control_points: (0..7).map(|i| sq[i % 4]).collect(),
            knots: (0..9).map(|i| (i as f32 - 2.0) * 0.25).collect(),
        };
        let len = spline.length();
        let start = spline.eval(0.0);
        host.load_paths(vec![spline]);
        let call = |host: &mut WorldHost, name: &str, args: &[Value], arity: i32| {
            host.call_native(1, name, args, &signature(name, arity))
                .unwrap()
        };
        call(
            &mut host,
            "PathFollower_SetPath",
            &[Value::Handle(1), Value::Handle(1)],
            -2,
        );
        call(
            &mut host,
            "PathFollower_SetCurrentSpeed",
            &[Value::Handle(1), Value::Float(len)],
            -2,
        );
        call(&mut host, "PathFollower_Go", &[Value::Handle(1)], -1);
        // One and a quarter laps: past the end of the curve, so it must wrap round.
        host.advance(1.25);
        let d = call(
            &mut host,
            "PathFollower_GetDistance",
            &[Value::Handle(1)],
            0,
        )[0]
        .as_f32();
        assert!((d - 0.25 * len).abs() < 0.05 * len, "d={d} len={len}");
        let pos = host.actors[&1].position;
        let gap = ((pos[0] - start[0]).powi(2) + (pos[2] - start[2]).powi(2)).sqrt();
        assert!(
            gap > 1.0,
            "should have moved on from the start, not stopped there: {pos:?}"
        );
    }

    #[test]
    fn scripted_camera_natives_emit_actions() {
        let mut host = WorldHost::new("test");
        host.register_actor(1, "boss", [10.0, 2.0, 3.0]);
        host.call_native(
            1,
            "SetGeneralCamPositionAndTarget",
            &[
                Value::Int(0),
                Value::Str("General".into()),
                Value::Float(1.0),
                Value::Float(2.0),
                Value::Float(3.0),
                Value::Float(4.0),
                Value::Float(5.0),
                Value::Float(6.0),
            ],
            &signature("SetGeneralCamPositionAndTarget", -8),
        )
        .unwrap();
        host.call_native(
            1,
            "CameraSetBossCamTarget",
            &[Value::Int(0), Value::Handle(1)],
            &signature("CameraSetBossCamTarget", -2),
        )
        .unwrap();
        host.call_native(
            1,
            "CameraSetBossCamSourceDistance",
            &[Value::Int(0), Value::Float(4.5)],
            &signature("CameraSetBossCamSourceDistance", -2),
        )
        .unwrap();
        host.call_native(
            1,
            "SetMainCameraByName",
            &[Value::Int(0), Value::Str("General".into())],
            &signature("SetMainCameraByName", -2),
        )
        .unwrap();
        assert!(host.pending_actions.iter().any(|a| matches!(
            a,
            HostAction::SetGeneralCam { eye, target } if *eye == [1.0, 2.0, 3.0] && *target == [4.0, 5.0, 6.0]
        )));
        assert!(host
            .pending_actions
            .iter()
            .any(|a| matches!(a, HostAction::SetBossCamTarget { target: 1 })));
        assert!(host.pending_actions.iter().any(|a| matches!(
            a,
            HostAction::SetBossCamDistance { distance } if (*distance - 4.5).abs() < 1e-6
        )));
        assert!(host.pending_actions.iter().any(|a| matches!(
            a,
            HostAction::SetMainCamera { name } if name == "General"
        )));
    }

    #[test]
    fn camera_queries_and_shake_work() {
        let mut host = WorldHost::new("test");
        host.set_camera_pose([1.0, 2.0, 3.0], [1.0, 2.0, 13.0]);
        let pos = host
            .call_native(
                1,
                "CameraGetPosition",
                &[],
                &signature("CameraGetPosition", 3),
            )
            .unwrap();
        assert_eq!(
            pos,
            vec![Value::Float(1.0), Value::Float(2.0), Value::Float(3.0)]
        );
        let fwd = host
            .call_native(
                1,
                "CameraGetFacingVector",
                &[],
                &signature("CameraGetFacingVector", 3),
            )
            .unwrap();
        assert_eq!(
            fwd,
            vec![Value::Float(0.0), Value::Float(0.0), Value::Float(1.0)]
        );

        host.call_native(
            1,
            "CameraShake",
            &[
                Value::Float(0.3),
                Value::Float(0.5),
                Value::Float(12.0),
                Value::Int(1),
                Value::Int(0),
                Value::Int(1),
            ],
            &signature("CameraShake", -6),
        )
        .unwrap();
        host.call_native(
            1,
            "CameraShakeSimple",
            &[Value::Float(0.2), Value::Float(0.4), Value::Float(20.0)],
            &signature("CameraShakeSimple", -3),
        )
        .unwrap();
        assert_eq!(
            host.pending_actions
                .iter()
                .filter(|a| matches!(a, HostAction::CameraShake { .. }))
                .count(),
            2
        );
    }

    #[test]
    fn ai_perception_radius_fov_and_los() {
        let mut host = WorldHost::new("a2_oldtown");
        host.register_actor(1, "wilbur", [0.0, 0.0, 10.0]);
        host.avatar_handle = 1;
        host.register_actor(2, "ant1", [0.0, 0.0, 0.0]);
        host.advance(1.0);

        // Configure radius=15, fov_idle=0.5 (~60 deg half-angle), fov_alert=-1.0.
        host.call_native(
            2,
            "AipSetVisualRadius",
            &[Value::Float(15.0), Value::Float(30.0)],
            &signature("AipSetVisualRadius", -2),
        )
        .unwrap();
        host.call_native(
            2,
            "AipSetFov",
            &[Value::Float(0.5), Value::Float(-1.0)],
            &signature("AipSetFov", -2),
        )
        .unwrap();

        // Wilbur.exe: AipInsight reads the flag the per-frame scan (every 0.1 s) keeps.
        let insight = |host: &mut WorldHost| {
            host.call_native(2, "AipInsight", &[], &signature("AipInsight", 1))
                .unwrap()[0]
                .as_i32()
        };
        let set_alert = |host: &mut WorldHost, v: i32| {
            host.call_native(
                2,
                "AipSetAlert",
                &[Value::Int(v)],
                &signature("AipSetAlert", -1),
            )
            .unwrap();
        };
        // Clear LOS, inside radius & FOV -> seen after the next scan; a sighting sets alert.
        host.advance(0.05);
        assert_eq!(insight(&mut host), 1);
        assert_eq!(host.actors[&2].ai.alert, 1);
        assert_eq!(
            host.call_native(2, "AipTargetHandle", &[], &signature("AipTargetHandle", 1))
                .unwrap()[0]
                .as_handle(),
            1
        );

        // Wall at z = 5.0 blocks LOS -> lost at the next scan.
        host.set_los_checker(|from, to| !(from[2] < 5.0 && to[2] > 5.0));
        host.advance(0.15);
        assert_eq!(insight(&mut host), 0);
        let recent = host
            .call_native(
                2,
                "AipGetRecentContact",
                &[Value::Float(20.0)],
                &signature("AipGetRecentContact", 0),
            )
            .unwrap();
        assert_eq!(recent[0].as_i32(), 1);
        let d2 = host
            .call_native(2, "AipDistanceSqrd", &[], &signature("AipDistanceSqrd", 1))
            .unwrap();
        assert_eq!(d2[0].as_f32(), 100.0, "distance to the last sighting");

        // Idle again, clear LOS, Wilbur behind the ant (z = -5.0) -> outside FOV 0.5 -> 0.
        set_alert(&mut host, 0);
        host.set_los_checker(|_, _| true);
        host.actors.get_mut(&1).unwrap().position = [0.0, 0.0, -5.0];
        host.advance(0.15);
        assert_eq!(insight(&mut host), 0);

        // Out of the idle radius (z = 25.0) -> 0.
        host.actors.get_mut(&1).unwrap().position = [0.0, 0.0, 25.0];
        host.advance(0.15);
        assert_eq!(insight(&mut host), 0);

        // Wilbur fires within the hearing radius (default 20) -> stimulus B at him.
        host.actors.get_mut(&1).unwrap().position = [0.0, 0.0, -12.0];
        host.perception_munition_fired(1);
        let p = host
            .call_native(
                2,
                "AipGetTargetPosition",
                &[],
                &signature("AipGetTargetPosition", 3),
            )
            .unwrap();
        assert_eq!(p[2].as_f32(), -12.0);

        // AipReset clears everything.
        host.call_native(2, "AipReset", &[], &signature("AipReset", 0))
            .unwrap();
        let stim = host
            .call_native(
                2,
                "AipGetAtLeastOneStimulis",
                &[],
                &signature("AipGetAtLeastOneStimulis", 1),
            )
            .unwrap();
        assert_eq!(stim[0].as_i32(), 0);
    }

    #[test]
    fn angle_delta_is_to_minus_from_wrapped() {
        // Prometheus.sx / robotscrewball.sx: end = start + AngleDelta(start, end).
        let mut host = WorldHost::new("test");
        host.register_actor(2, "Ant", [0.0; 3]);
        let sig = signature("AngleDelta", -1);
        let d = host
            .call_native(
                2,
                "AngleDelta",
                &[Value::Float(0.5), Value::Float(1.0)],
                &sig,
            )
            .unwrap();
        assert!((d[0].as_f32() - 0.5).abs() < 1e-5);
        let d = host
            .call_native(
                2,
                "AngleDelta",
                &[Value::Float(3.0), Value::Float(-3.0)],
                &sig,
            )
            .unwrap();
        let want = -6.0 + std::f32::consts::TAU;
        assert!((d[0].as_f32() - want).abs() < 1e-4);
    }

    #[test]
    fn started_actions_run_for_their_clip_length() {
        let mut host = WorldHost::new("test");
        host.register_actor(2, "Hoplight", [0.0; 3]);
        let start = [Value::Str("BlAr".into()), Value::Int(0)];
        host.call_native(2, "StartAction", &start, &signature("StartAction", -2))
            .unwrap();
        host.set_action_length(2, "BlAr", 0.8);
        let in_progress = |host: &mut WorldHost| {
            host.call_native(
                2,
                "ActionInProgress",
                &[Value::Str("blar".into())],
                &signature("ActionInProgress", 0),
            )
            .unwrap()[0]
                .as_i32()
        };
        let motion_ended = |host: &mut WorldHost| {
            host.call_native(
                2,
                "MotionEnded",
                &[Value::Int(0)],
                &signature("MotionEnded", 0),
            )
            .unwrap()[0]
                .as_i32()
        };
        host.advance(0.5);
        assert_eq!(in_progress(&mut host), 1);
        assert_eq!(motion_ended(&mut host), 0);
        host.advance(0.5);
        assert_eq!(in_progress(&mut host), 0);
        assert_eq!(motion_ended(&mut host), 1);
    }

    #[test]
    fn motion_ended_follows_the_start_motion_flags() {
        // Wilbur.exe 0x4d3010 / 0xf9a640: strictly past the end; bit 6 loops (never ends);
        // bit 13 holds and ends 1/30 s late; bit 2 ends like a plain clip.
        let mut host = WorldHost::new("test");
        host.register_actor(2, "Rat", [0.0; 3]);
        let mut ended_after = |flags: i32, length: f32, t: f32| {
            let args = [Value::Str("WALK".into()), Value::Int(0), Value::Int(flags)];
            host.call_native(2, "StartMotion", &args, &signature("StartMotion", -3))
                .unwrap();
            host.set_motion_length(2, flags as u32, length);
            host.advance(t);
            host.call_native(
                2,
                "MotionEnded",
                &[Value::Int(0)],
                &signature("MotionEnded", 0),
            )
            .unwrap()[0]
                .as_i32()
        };
        assert_eq!(ended_after(0, 1.0, 0.9), 0);
        assert_eq!(ended_after(0, 1.0, 1.05), 1);
        assert_eq!(ended_after(0x4, 1.0, 1.05), 1);
        assert_eq!(ended_after(0x40, 1.0, 50.0), 0);
        assert_eq!(ended_after(0x800, 1.0, 50.0), 0);
        assert_eq!(ended_after(0x2000, 1.0, 1.02), 0);
        assert_eq!(ended_after(0x2000, 1.0, 1.05), 1);
        assert_eq!(motion_end_time(2.0, 1.0, 0x40), None);
        assert_eq!(motion_channel(0x80_0040), 4);
        assert_eq!(motion_channel(0x100 | 0x1_0000), 0);
        // A loop on channel 4 doesn't hold up channel 0 (MotionEnded's argument is the layer).
        let mut host = WorldHost::new("test");
        host.register_actor(2, "Lazlo", [0.0; 3]);
        for flags in [0x4, 0x80_0040] {
            let args = [Value::Str("A".into()), Value::Int(0), Value::Int(flags)];
            host.call_native(2, "StartMotion", &args, &signature("StartMotion", -3))
                .unwrap();
        }
        // Lengths arrive after both starts, as from the viewer.
        host.set_motion_length(2, 0x4, 1.0);
        host.set_motion_length(2, 0x80_0040, 1.0);
        host.advance(1.5);
        let ended = |host: &mut WorldHost, layer: i32| {
            host.call_native(
                2,
                "MotionEnded",
                &[Value::Int(layer)],
                &signature("MotionEnded", 0),
            )
            .unwrap()[0]
                .as_i32()
        };
        assert_eq!(ended(&mut host, 0), 1);
        assert_eq!(ended(&mut host, 4), 0);
        assert_eq!(ended(&mut host, 7), 1);
        assert_eq!(motion_end_time(2.0, 1.0, 0x4), Some(3.0));
    }

    #[test]
    fn move_to_point_fourth_argument_is_a_speed() {
        // hoplight.sx: MoveToPoint(AipGetTargetPosition(), navSpeed), re-issued every frame.
        let mut host = WorldHost::new("test");
        host.register_actor(2, "Rat", [0.0; 3]);
        let args = [4.0, 0.0, 0.0, 2.0].map(Value::Float);
        host.call_native(2, "MoveToPoint", &args, &signature("MoveToPoint", -4))
            .unwrap();
        host.advance(1.0);
        assert!((host.actors[&2].position[0] - 2.0).abs() < 1e-3);
        // Wilbur.exe 0x5d1a70 faces the point at the max turn speed (default 1200 rad/s).
        assert!((host.actors[&2].facing[0] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn active_body_turns_toward_its_target() {
        // hoplight.sx "Pivot": AibSetDeactive(0), then the engine turns the actor toward its
        // perception target (Wilbur.exe 0x5493d0), once something was perceived.
        let mut host = WorldHost::new("test");
        host.register_actor(1, "player", [10.0, 0.0, 0.0]);
        host.set_avatar(1);
        host.register_actor(2, "Hoplight", [0.0; 3]);
        host.call_native(
            2,
            "AibSetDeactive",
            &[Value::Int(0)],
            &signature("AibSetDeactive", -1),
        )
        .unwrap();
        host.advance(0.1);
        assert_eq!(
            host.actors[&2].facing,
            [0.0, 0.0, 1.0],
            "nothing perceived yet"
        );
        let pos = host
            .call_native(
                2,
                "AipGetTargetPosition",
                &[],
                &signature("AipGetTargetPosition", 0),
            )
            .unwrap();
        assert_eq!(pos, vec![Value::Float(0.0); 3], "no stimulus: (0, 0, 0)");
        // Perception starts with the first Aip call; the next frame's scan sees Wilbur.
        let seen = host
            .call_native(2, "AipInsight", &[], &signature("AipInsight", 0))
            .unwrap();
        assert_eq!(seen, vec![Value::Int(0)], "no scan yet");
        let args = [Value::Handle(2), Value::Float(5.0)];
        host.call_native(
            2,
            "SetGroundMaxTurnSpeed",
            &args,
            &signature("SetGroundMaxTurnSpeed", -2),
        )
        .unwrap();
        host.advance(0.1);
        let f = host.actors[&2].facing;
        let yaw = f[0].atan2(f[2]);
        assert!(
            yaw > 0.0 && yaw < 0.51,
            "turned by at most 5 rad/s * 0.1 s, got {yaw}"
        );
        for _ in 0..10 {
            host.advance(0.1);
        }
        let f = host.actors[&2].facing;
        assert!((f[0] - 1.0).abs() < 1e-3 && f[2].abs() < 1e-3);
    }

    #[test]
    fn body_turn_commands_follow_ai_body_control() {
        // Wilbur.exe 0x549590 / 0x549130 / 0x5494b0: AibTurnAtSpeed spins at v rad/s until
        // AibStopTurning; AibTurnToPoint faces the point at the max turn speed.
        let yaw = |host: &WorldHost| {
            let f = host.actors[&2].facing;
            f[0].atan2(f[2])
        };
        let mut host = WorldHost::new("test");
        host.register_actor(2, "Sentry", [0.0; 3]);
        host.call_native(
            2,
            "AibTurnAtSpeed",
            &[Value::Float(1.0)],
            &signature("AibTurnAtSpeed", -1),
        )
        .unwrap();
        for _ in 0..5 {
            host.advance(0.1);
        }
        assert!((yaw(&host) - 0.5).abs() < 1e-4, "spun 1 rad/s for 0.5 s");
        host.call_native(2, "AibStopTurning", &[], &signature("AibStopTurning", 0))
            .unwrap();
        host.advance(0.5);
        assert!((yaw(&host) - 0.5).abs() < 1e-4, "stopped");
        let args = [Value::Handle(2), Value::Float(1.0)];
        host.call_native(
            2,
            "SetGroundMaxTurnSpeed",
            &args,
            &signature("SetGroundMaxTurnSpeed", -2),
        )
        .unwrap();
        let pt = [-10.0, 0.0, 0.0].map(Value::Float);
        host.call_native(2, "AibTurnToPoint", &pt, &signature("AibTurnToPoint", -3))
            .unwrap();
        host.advance(0.5);
        assert!(
            yaw(&host).abs() < 1e-4,
            "turned 0.5 rad at 1 rad/s, got {}",
            yaw(&host)
        );
        for _ in 0..20 {
            host.advance(0.1);
        }
        assert!((yaw(&host) + std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        assert_eq!(host.actors[&2].ai.body_turn, BodyTurn::None, "done");
    }

    #[test]
    fn move_to_point_follows_the_ground_controller() {
        // Wilbur.exe 0x5d1a70: speed clamped to the max forward speed (default 5), scaled by
        // 4·d² within 0.5 of the point; speed 0 doesn't move.
        let mv = |host: &mut WorldHost, x: f32, speed: f32| {
            let args = [x, 0.0, 0.0, speed].map(Value::Float);
            host.call_native(2, "MoveToPoint", &args, &signature("MoveToPoint", -4))
                .unwrap();
        };
        let mut host = WorldHost::new("test");
        host.register_actor(2, "Rat", [0.0; 3]);
        mv(&mut host, 100.0, 20.0);
        host.advance(1.0);
        assert!((host.actors[&2].position[0] - 5.0).abs() < 1e-3);
        host.call_native(
            2,
            "SetGroundMaxForwardSpeed",
            &[Value::Handle(2), Value::Float(1000.0)],
            &signature("SetGroundMaxForwardSpeed", -2),
        )
        .unwrap();
        mv(&mut host, 100.0, 20.0);
        host.advance(1.0);
        assert!((host.actors[&2].position[0] - 25.0).abs() < 1e-3);
        // 0.25 from the point at speed 2: 2 * 4 * 0.0625 = 0.5 per second.
        mv(&mut host, 25.25, 2.0);
        host.advance(0.1);
        assert!((host.actors[&2].position[0] - 25.05).abs() < 1e-3);
        mv(&mut host, 0.0, 0.0);
        host.advance(1.0);
        assert!((host.actors[&2].position[0] - 25.05).abs() < 1e-3);
    }
}
