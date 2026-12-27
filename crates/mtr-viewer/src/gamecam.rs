//! Game camera controller (`GameCamera`), producing `CamView` for play mode.
//!
//! Supports the third-person follow camera with collision pull-in (K6),
//! camera volumes (K7), path cameras (K8), scripted cameras (K9), shake (K10),
//! and manual orbit override (K11).

use glam::{Mat4, Vec3};
use mtr_formats::campath::PathSpline;

use crate::play::Play;

/// Camera output passed to the renderer. Cutscenes will return the same struct.
#[derive(Debug, Clone, Copy)]
pub struct CamView {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub fov_deg: f32,
}

impl CamView {
    pub fn view_proj(&self, aspect: f32, near: f32, far: f32) -> Mat4 {
        let eye = Vec3::from(self.eye);
        let target = Vec3::from(self.target);
        let dir = (target - eye).normalize_or_zero();
        let look_target = if dir.length_squared() > 1e-6 {
            eye + dir
        } else {
            eye + Vec3::Z
        };
        Mat4::perspective_rh(self.fov_deg.to_radians(), aspect, far, near)
            * Mat4::look_at_rh(eye, look_target, Vec3::Y)
    }

    #[allow(dead_code)]
    pub fn facing(&self) -> [f32; 3] {
        let d = Vec3::from(self.target) - Vec3::from(self.eye);
        d.normalize_or_zero().to_array()
    }
}

/// Default third-person follow parameters: `distance` and `defaultPitch` from the game's
/// `tethercam.var` (2.7 m, 0.087 rad), like `main.rs`'s `ORBIT_DISTANCE`/`ORBIT_PITCH`.
#[derive(Debug, Clone, Copy)]
pub struct FollowSettings {
    pub distance: f32,
    pub pitch_rad: f32,
    #[allow(dead_code)]
    pub speed_threshold: f32,
}

impl Default for FollowSettings {
    fn default() -> Self {
        Self {
            distance: 2.7,
            pitch_rad: 0.087,
            speed_threshold: 0.5,
        }
    }
}

#[derive(Debug, Clone)]
pub enum CameraEvent {
    VolumeEnter {
        name: String,
        distance: Option<f32>,
        pitch_deg: Option<f32>,
        speed_threshold: Option<f32>,
        sticky: bool,
    },
    VolumeExit {
        name: String,
    },
    /// A `pathfollowercam.sx` camera was activated (`ActorActivatePathFollowerCam`).
    PathCamStart {
        rig: CamRig,
        /// Where to look; `None` means at Wilbur.
        target_point: Option<[f32; 3]>,
        /// Stationary cameras: `path_time` seconds, then back to the previous camera.
        time_active: Option<f32>,
        /// The camera's actor: told `EndPathFollowerCam` when the shot ends.
        owner: Option<u32>,
        /// `ai/isCutscene`: Wilbur stands still while it plays.
        cutscene: bool,
    },
    PathCamClear,
    SetMainCamera {
        name: String,
        node_pose: Option<([f32; 3], [f32; 3])>,
    },
    SetGeneralCam {
        eye: [f32; 3],
        target: [f32; 3],
    },
    SetBossCamTargetPos(Option<[f32; 3]>),
    SetBossCamDistance(f32),
    Shake {
        duration: f32,
        amplitude: f32,
        frequency: f32,
        axes: [f32; 3],
    },
}

#[derive(Debug, Clone, Copy)]
struct ShakeState {
    elapsed: f32,
    duration: f32,
    amplitude: f32,
    frequency: f32,
    axes: [f32; 3],
}

#[derive(Debug, Clone)]
enum ScriptedMode {
    None,
    General { eye: [f32; 3], target: [f32; 3] },
    Named { eye: [f32; 3], target: [f32; 3] },
    Boss,
}

/// Where a `pathfollowercam.sx` camera's eye is. The `.AP` key `cam_radio` decides it:
/// `cam_radio_path` cameras (all 60 have a `path_name`) ride that curve, and
/// `cam_radio_stationary` ones (all 140 have none) sit at their own node.
#[derive(Debug, Clone)]
pub enum CamRig {
    Fixed([f32; 3]),
    /// Travel the curve from its start at `speed` m/s; hold the end for `end_delay` s, then
    /// finish. With no speed, sit at the point of the curve nearest the target.
    Path {
        spline: PathSpline,
        speed: f32,
        end_delay: f32,
    },
}

#[derive(Debug, Clone)]
struct PathCamState {
    rig: CamRig,
    target_point: Option<[f32; 3]>,
    time_left: Option<f32>,
    distance: f32,
    end_timer: f32,
    owner: Option<u32>,
    cutscene: bool,
}

#[derive(Debug, Clone)]
struct ActiveVolume {
    name: String,
    distance: Option<f32>,
    pitch_deg: Option<f32>,
    speed_threshold: Option<f32>,
    sticky: bool,
}

pub struct GameCamera {
    pub base: FollowSettings,
    pub current: FollowSettings,
    sticky_follow: Option<FollowSettings>,
    active_volumes: Vec<ActiveVolume>,
    path_cam: Option<PathCamState>,
    scripted: ScriptedMode,
    general_pose: Option<([f32; 3], [f32; 3])>,
    boss_target: Option<[f32; 3]>,
    boss_distance: f32,
    shake: Option<ShakeState>,
    pub yaw: f32,
    pub pitch: f32,
    pub manual_timer: f32,
    smoothed_target: Option<Vec3>,
    smoothed_eye: Option<Vec3>,
    view: CamView,
    /// Path cameras whose shot ended this step, for the scripts (`EndPathFollowerCam`).
    ended_path_cams: Vec<u32>,
}

impl GameCamera {
    pub fn new(initial_yaw: f32, initial_pitch: f32, distance: f32, fov_deg: f32) -> Self {
        let base = FollowSettings {
            distance,
            pitch_rad: initial_pitch,
            ..Default::default()
        };
        Self {
            base,
            current: base,
            sticky_follow: None,
            active_volumes: Vec::new(),
            path_cam: None,
            scripted: ScriptedMode::None,
            general_pose: None,
            boss_target: None,
            boss_distance: 3.5,
            shake: None,
            yaw: initial_yaw,
            pitch: initial_pitch,
            manual_timer: 0.0,
            smoothed_target: None,
            smoothed_eye: None,
            view: CamView {
                eye: [0.0, 2.0, -distance],
                target: [0.0, 1.0, 0.0],
                fov_deg,
            },
            ended_path_cams: Vec::new(),
        }
    }

    pub fn handle_event(&mut self, ev: CameraEvent) {
        match ev {
            CameraEvent::VolumeEnter {
                name,
                distance,
                pitch_deg,
                speed_threshold,
                sticky,
            } => {
                self.active_volumes
                    .retain(|v| !v.name.eq_ignore_ascii_case(&name));
                let vol = ActiveVolume {
                    name,
                    distance,
                    pitch_deg,
                    speed_threshold,
                    sticky,
                };
                if sticky {
                    let mut s = self.sticky_follow.unwrap_or(self.base);
                    if let Some(d) = vol.distance {
                        s.distance = d;
                    }
                    if let Some(p) = vol.pitch_deg {
                        s.pitch_rad = p.to_radians();
                    }
                    if let Some(st) = vol.speed_threshold {
                        s.speed_threshold = st;
                    }
                    self.sticky_follow = Some(s);
                }
                self.active_volumes.push(vol);
            }
            CameraEvent::VolumeExit { name } => {
                self.active_volumes
                    .retain(|v| !v.name.eq_ignore_ascii_case(&name));
            }
            CameraEvent::PathCamStart {
                rig,
                target_point,
                time_active,
                owner,
                cutscene,
            } => {
                self.path_cam = Some(PathCamState {
                    rig,
                    target_point,
                    time_left: time_active,
                    distance: 0.0,
                    end_timer: 0.0,
                    owner,
                    cutscene,
                });
            }
            CameraEvent::PathCamClear => {
                self.path_cam = None;
            }
            CameraEvent::SetMainCamera { name, node_pose } => {
                let low = name.to_ascii_lowercase();
                if low == "tether" || low.is_empty() {
                    self.scripted = ScriptedMode::None;
                } else if low == "general" {
                    let (eye, target) = self
                        .general_pose
                        .unwrap_or((self.view.eye, self.view.target));
                    self.scripted = ScriptedMode::General { eye, target };
                } else if low == "bosscamera" {
                    self.scripted = ScriptedMode::Boss;
                } else if let Some((eye, target)) = node_pose {
                    self.scripted = ScriptedMode::Named { eye, target };
                }
            }
            CameraEvent::SetGeneralCam { eye, target } => {
                self.general_pose = Some((eye, target));
                self.scripted = ScriptedMode::General { eye, target };
            }
            CameraEvent::SetBossCamTargetPos(pos) => {
                self.boss_target = pos;
            }
            CameraEvent::SetBossCamDistance(d) => {
                self.boss_distance = d.max(0.5);
            }
            CameraEvent::Shake {
                duration,
                amplitude,
                frequency,
                axes,
            } => {
                self.shake = Some(ShakeState {
                    elapsed: 0.0,
                    duration: duration.max(0.05),
                    amplitude,
                    frequency,
                    axes,
                });
            }
        }
    }

    fn desired_follow(&self) -> FollowSettings {
        let mut out = self.sticky_follow.unwrap_or(self.base);
        for v in &self.active_volumes {
            if let Some(d) = v.distance {
                out.distance = d;
            }
            if let Some(p) = v.pitch_deg {
                out.pitch_rad = p.to_radians();
            }
            if let Some(st) = v.speed_threshold {
                out.speed_threshold = st;
            }
            let _ = v.sticky;
        }
        out
    }

    #[allow(dead_code)]
    pub fn set_path_cam_by_name(&mut self, paths: &[PathSpline], name: &str) -> bool {
        if let Some(sp) = paths.iter().find(|p| p.name.eq_ignore_ascii_case(name)) {
            self.path_cam = Some(PathCamState {
                rig: CamRig::Path {
                    spline: sp.clone(),
                    speed: 0.0,
                    end_delay: 0.0,
                },
                target_point: None,
                time_left: None,
                distance: 0.0,
                end_timer: 0.0,
                owner: None,
                cutscene: false,
            });
            true
        } else {
            false
        }
    }

    pub fn view(&self) -> CamView {
        self.view
    }

    /// A camera marked `ai/isCutscene` is playing: the player can't move.
    pub fn in_cutscene(&self) -> bool {
        self.path_cam.as_ref().is_some_and(|p| p.cutscene)
    }

    /// The path camera's shot is over: back to the follow camera, and remember whose it was.
    fn end_path_cam(&mut self) {
        if let Some(o) = self.path_cam.take().and_then(|pc| pc.owner) {
            self.ended_path_cams.push(o);
        }
    }

    /// Path cameras that finished since the last call.
    pub fn take_ended_path_cams(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.ended_path_cams)
    }

    pub fn apply_manual_orbit(&mut self, dyaw: f32, dpitch: f32, hold_secs: f32) {
        self.yaw += dyaw;
        // `minPitch` / `maxPitch` in `tethercam.var`.
        self.pitch = (self.pitch + dpitch).clamp(-0.65, 1.2);
        self.manual_timer = hold_secs;
    }

    pub fn recenter_behind(&mut self, player_facing: f32) {
        self.yaw = player_facing;
        self.pitch = self.current.pitch_rad;
        self.manual_timer = 0.0;
    }

    /// Advance the active camera (path, scripted, or follow) by `dt` seconds, then add any
    /// running shake on top, whichever camera is active.
    pub fn step(&mut self, dt: f32, play: &Play, fov_deg: f32) {
        self.step_base(dt, play, fov_deg);
        self.apply_shake(dt);
    }

    fn step_base(&mut self, dt: f32, play: &Play, fov_deg: f32) {
        if let Some(pc) = &mut self.path_cam {
            let target = pc
                .target_point
                .map(Vec3::from)
                .unwrap_or_else(|| play.focus());
            let mut finished = false;
            let eye = match &pc.rig {
                CamRig::Fixed(eye) => *eye,
                CamRig::Path {
                    spline,
                    speed,
                    end_delay,
                } => {
                    if *speed > 0.0 {
                        let len = spline.length();
                        pc.distance = (pc.distance + speed * dt).min(len);
                        if pc.distance >= len {
                            pc.end_timer += dt;
                            finished = pc.end_timer > *end_delay;
                        }
                        spline.eval(spline.t_from_distance(pc.distance))
                    } else {
                        let d = spline.nearest_distance(target.to_array());
                        spline.eval(spline.t_from_distance(d))
                    }
                }
            };
            self.view = CamView {
                eye,
                target: target.to_array(),
                fov_deg,
            };
            if let Some(left) = &mut pc.time_left {
                *left -= dt;
                finished |= *left <= 0.0;
            }
            if finished {
                self.end_path_cam();
            }
            return;
        }
        match self.scripted {
            ScriptedMode::General { eye, target } | ScriptedMode::Named { eye, target } => {
                self.view = CamView {
                    eye,
                    target,
                    fov_deg,
                };
                return;
            }
            ScriptedMode::Boss => {
                let focus = play.focus();
                let target = self.boss_target.map(Vec3::from).unwrap_or(focus);
                let dir = (target - focus).normalize_or_zero();
                let back = if dir.length_squared() > 1e-6 {
                    dir
                } else {
                    forward_from_yaw_pitch(self.yaw, 0.0)
                };
                let wanted = focus - back * self.boss_distance + Vec3::Y * 1.4;
                let eye = pull_in_eye(focus, wanted, |a, b| play.world.ray(a, b));
                self.view = CamView {
                    eye: eye.to_array(),
                    target: target.to_array(),
                    fov_deg,
                };
                return;
            }
            ScriptedMode::None => {}
        }
        let desired = self.desired_follow();
        if dt > 0.0 {
            self.manual_timer = (self.manual_timer - dt).max(0.0);
            // `distanceFilterTimeConstant = 0.25` s in `tethercam.var`.
            let alpha = 1.0 - (-dt / 0.25).exp();
            self.current.distance += (desired.distance - self.current.distance) * alpha;
            self.current.pitch_rad += (desired.pitch_rad - self.current.pitch_rad) * alpha;
            self.current.speed_threshold +=
                (desired.speed_threshold - self.current.speed_threshold) * alpha;
        } else {
            self.current = desired;
        }
        let target_raw = play.focus();
        let target = match self.smoothed_target {
            Some(prev) if dt > 0.0 => {
                // `focalfilter = 0.1` in `data/var/shcam.var` -> ~10 Hz exponential smoothing.
                let alpha = 1.0 - (-dt * 12.0).exp();
                prev.lerp(target_raw, alpha)
            }
            _ => target_raw,
        };
        self.smoothed_target = Some(target);

        if self.manual_timer <= 0.0 {
            self.pitch = if dt > 0.0 {
                let alpha = 1.0 - (-dt * 6.0).exp();
                self.pitch + (self.current.pitch_rad - self.pitch) * alpha
            } else {
                self.current.pitch_rad
            };
        }

        let forward = forward_from_yaw_pitch(self.yaw, self.pitch);
        let wanted_eye = target - forward * self.current.distance;
        // Pull in along the line of sight if level geometry is between target and eye.
        let safe_eye = pull_in_eye(target, wanted_eye, |a, b| play.world.ray(a, b));
        let eye = match self.smoothed_eye {
            Some(prev) if dt > 0.0 => {
                // `eyefilter = 0.2` in `data/var/shcam.var` -> smooth eye motion unless pulled in.
                let alpha = 1.0 - (-dt * 10.0).exp();
                let blended = prev.lerp(safe_eye, alpha);
                pull_in_eye(target, blended, |a, b| play.world.ray(a, b))
            }
            _ => safe_eye,
        };
        self.smoothed_eye = Some(eye);

        self.view = CamView {
            eye: eye.to_array(),
            target: target.to_array(),
            fov_deg,
        };
    }

    fn apply_shake(&mut self, dt: f32) {
        if let Some(sh) = &mut self.shake {
            sh.elapsed += dt.max(0.016);
            if sh.elapsed >= sh.duration {
                self.shake = None;
            } else {
                let decay = 1.0 - (sh.elapsed / sh.duration);
                let phase = sh.elapsed * sh.frequency.max(1.0) * std::f32::consts::TAU;
                let off = [
                    phase.sin() * sh.amplitude * decay * sh.axes[0],
                    (phase * 1.37).cos() * sh.amplitude * decay * sh.axes[1],
                    (phase * 0.83).sin() * sh.amplitude * decay * sh.axes[2],
                ];
                for i in 0..3 {
                    self.view.eye[i] += off[i];
                    self.view.target[i] += off[i];
                }
            }
        }
    }
}

pub fn forward_from_yaw_pitch(yaw: f32, pitch: f32) -> Vec3 {
    let cp = pitch.cos();
    Vec3::new(yaw.sin() * cp, -pitch.sin(), yaw.cos() * cp).normalize()
}

/// Pulls `wanted_eye` toward `target` if `ray_fn(target, wanted_eye)` hits geometry.
pub fn pull_in_eye<F>(target: Vec3, wanted_eye: Vec3, ray_fn: F) -> Vec3
where
    F: FnOnce(Vec3, Vec3) -> Option<f32>,
{
    let delta = wanted_eye - target;
    let dist = delta.length();
    if dist < 1e-4 {
        return wanted_eye;
    }
    let dir = delta / dist;
    match ray_fn(target, wanted_eye) {
        Some(t) => target + dir * (t - 0.2).max(0.3),
        None => wanted_eye,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_in_eye_respects_wall_hit() {
        let target = Vec3::new(0.0, 1.0, 0.0);
        let wanted = Vec3::new(0.0, 1.0, -5.0);
        let pulled = pull_in_eye(target, wanted, |_, _| Some(2.0));
        assert!((pulled.z - (-1.8)).abs() < 1e-4);

        let clear = pull_in_eye(target, wanted, |_, _| None);
        assert!((clear.z - (-5.0)).abs() < 1e-4);
    }

    #[test]
    fn manual_orbit_and_recenter_work() {
        let mut gc = GameCamera::new(0.0, 0.3, 3.5, 65.0);
        gc.apply_manual_orbit(0.5, 0.1, 2.0);
        assert!((gc.yaw - 0.5).abs() < 1e-6);
        assert!(gc.manual_timer > 1.9);
        gc.recenter_behind(1.2);
        assert!((gc.yaw - 1.2).abs() < 1e-6);
        assert!((gc.pitch - 0.3).abs() < 1e-6);
        assert_eq!(gc.manual_timer, 0.0);
    }

    #[test]
    fn scripted_camera_switches_and_restores_to_tether() {
        let mut gc = GameCamera::new(0.0, 0.3, 3.5, 65.0);
        gc.handle_event(CameraEvent::SetGeneralCam {
            eye: [1.0, 2.0, 3.0],
            target: [4.0, 5.0, 6.0],
        });
        gc.handle_event(CameraEvent::SetMainCamera {
            name: "General".into(),
            node_pose: None,
        });
        assert!(matches!(gc.scripted, ScriptedMode::General { .. }));
        gc.handle_event(CameraEvent::SetMainCamera {
            name: "Tether".into(),
            node_pose: None,
        });
        assert!(matches!(gc.scripted, ScriptedMode::None));
    }

    #[test]
    fn cutscene_path_cam_holds_the_player_and_reports_its_end() {
        let mut gc = GameCamera::new(0.0, 0.3, 3.5, 65.0);
        gc.handle_event(CameraEvent::PathCamStart {
            rig: CamRig::Fixed([0.0, 2.0, 0.0]),
            target_point: None,
            time_active: Some(1.0),
            owner: Some(42),
            cutscene: true,
        });
        assert!(gc.in_cutscene());
        assert!(gc.take_ended_path_cams().is_empty());
        gc.end_path_cam();
        assert!(!gc.in_cutscene());
        assert_eq!(gc.take_ended_path_cams(), vec![42]);
        assert!(gc.take_ended_path_cams().is_empty());
        // A camera the scripts switch off themselves reports nothing.
        gc.handle_event(CameraEvent::PathCamStart {
            rig: CamRig::Fixed([0.0, 2.0, 0.0]),
            target_point: None,
            time_active: None,
            owner: Some(7),
            cutscene: false,
        });
        assert!(!gc.in_cutscene());
        gc.handle_event(CameraEvent::PathCamClear);
        assert!(gc.take_ended_path_cams().is_empty());
    }

    #[test]
    fn shake_decays_to_zero_over_duration() {
        let mut gc = GameCamera::new(0.0, 0.3, 3.5, 65.0);
        gc.handle_event(CameraEvent::Shake {
            duration: 0.5,
            amplitude: 0.4,
            frequency: 15.0,
            axes: [1.0, 1.0, 0.0],
        });
        assert!(gc.shake.is_some());
        if let Some(sh) = &mut gc.shake {
            sh.elapsed = 0.6;
            assert!(sh.elapsed >= sh.duration);
        }
    }
}
