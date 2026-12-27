//! Real-time viewer for Meet the Robinsons models, levels and animations.
//!
//! Levels open in play mode: Wilbur at the spawn point, W/A/S/D to walk (relative to the
//! camera; he always runs, as in the game), Space to jump or climb where there is something to
//! jump to or climb, mouse to orbit the camera (click to capture it),
//! scroll to zoom, R to respawn, F to switch to a free-flying camera and back.
//!
//! Free camera: move the mouse to look · W/A/S/D move · E/Q up/down · Shift faster · scroll
//! changes speed · R reset camera.
//!
//! Everywhere: [ ] previous/next clip (models) · P pause · M mute music · C collision view ·
//! Esc releases the mouse, again to quit. Levels play their own music track.

mod cast;
mod collide;
mod combat;
mod cutscene;
mod driven;
mod gamecam;
mod gpu;
mod input_script;
mod look;
mod music;
mod particles;
mod pickups;
mod play;
mod player;
mod post;
mod route;
mod scene;
mod scripts;
mod sfx;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::Parser;
use glam::{Mat4, Vec3};
use winit::application::ApplicationHandler;
use winit::event::{
    DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

use scene::Scene;

#[derive(Parser, Clone)]
#[command(
    name = "mtr-viewer",
    about = "View Meet the Robinsons models, levels and animations"
)]
struct Cli {
    /// A .DBL model or level
    file: PathBuf,
    /// An .mdb animation file to play on the model's skeleton
    #[arg(long)]
    anim: Option<PathBuf>,
    /// Start on the first clip whose name contains this text
    #[arg(long, default_value = "")]
    clip: String,
    /// Only show models whose name contains this text
    #[arg(long)]
    filter: Option<String>,
    /// Render one frame off-screen to this PNG and exit
    #[arg(long)]
    screenshot: Option<PathBuf>,
    /// With --screenshot: name the level geometry under pixel X,Y, nearest first
    #[arg(long, value_name = "X,Y")]
    pick: Option<String>,
    /// Image size for --screenshot, WIDTHxHEIGHT
    #[arg(long, default_value = "1280x720")]
    size: String,
    /// Key time to show (screenshots, or the paused start time)
    #[arg(long, default_value_t = 0.0)]
    time: f32,
    /// Camera yaw and pitch in degrees (180 faces a character's front)
    #[arg(long, default_value_t = 210.0)]
    yaw: f32,
    #[arg(long, default_value_t = 15.0)]
    pitch: f32,
    /// Camera distance as a multiple of the model's size (or metres, with --at)
    #[arg(long)]
    zoom: Option<f32>,
    /// Ignore the level's scene.var/tonemapping.var (no fog, bloom or sky colour)
    #[arg(long)]
    plain: bool,
    /// Leave out the level's characters
    #[arg(long)]
    no_cast: bool,
    /// Centre the camera on the scene node with this name (levels default to Start_Position)
    #[arg(long)]
    at: Option<String>,
    /// Music track from music.hog (e.g. FRANKIE), or "none". Levels default to their own track.
    #[arg(long)]
    music: Option<String>,
    /// Show the level's collision mesh instead of its visible geometry (C toggles)
    #[arg(long)]
    collision: bool,
    /// Colour the collision view by `SurfType.tbl` surface tag instead of axis bucket (T toggles)
    #[arg(long)]
    collision_tags: bool,
    /// Open levels with the free camera instead of playing as Wilbur (F toggles)
    #[arg(long)]
    fly: bool,
    /// Screenshots in play mode: hold W for this many seconds first
    #[arg(long, default_value_t = 0.0)]
    walk: f32,
    /// Screenshots in play mode: run while walking (no effect now: Wilbur always runs)
    #[arg(long)]
    run: bool,
    /// Headless input script (e.g. "W:0-1.5,Shift:0-1.5,Space@0.6,E@2.0")
    #[arg(long)]
    input: Option<String>,
    /// Write per-frame player state, motion, position and velocity to a plain-text file
    #[arg(long)]
    trace_player: Option<PathBuf>,
    /// Print AI actor state, position, perception, and HP over time (substring match)
    #[arg(long)]
    ai_trace: Option<String>,
    /// Let Wilbur grab ledges and climb on any wall, not only `climbable`-tagged ones
    #[arg(long)]
    grab_anywhere: bool,
    /// Run the level's .sx scripts in the cooperative VM
    #[arg(long)]
    scripts: bool,
    /// Fire the nearest warp trigger after stepping (for --screenshot tests)
    #[arg(long)]
    fire_warp: bool,
    /// With --fire-warp: enter the nearest warp even if the game would not allow it (Shift+L)
    #[arg(long)]
    force_warp: bool,
    /// Send this message to every object, as if a script had (testing). Screenshots send it
    /// after the warm-up, before --fire-warp; the window sends it 1 s after loading.
    #[arg(long)]
    send_msg: Option<String>,
    /// Screenshots: seconds of script time to run after --send-msg (e.g. to watch a driven
    /// animation it started)
    #[arg(long, default_value_t = 0.0)]
    msg_time: f32,
    /// Headless autopilot: level-space waypoints "x,z;x,z,wait;..." Wilbur walks through in order
    /// (runs with --run; other --input keys such as Space still apply; time from --walk).
    /// "@node" finds a way to a scene node, "=node" turns to it; "!E" taps a key there;
    /// "|" goes on in the level the route so far switches to
    #[arg(long)]
    goto: Option<String>,
    /// Before --fire-warp: use the nearest enabled interactable (the I key)
    #[arg(long)]
    interact: bool,
    /// Benchmark average frame time (ms) over N frames when --screenshot is set
    #[arg(long, default_value_t = 0)]
    bench_frames: usize,
    /// Camera mode: follow, fly, or path:NAME (for --screenshot or startup)
    #[arg(long)]
    cam: Option<String>,
    /// Play a .cut cutscene immediately on load (path or name under data/cutscene/)
    #[arg(long)]
    cut: Option<String>,
    /// Disable particle emitters and rendering (byte-identical to baseline)
    #[arg(long)]
    no_particles: bool,
    /// Teleporter destination override (Context_name, e.g. Context_DiningRoom)
    #[arg(long)]
    dest: Option<String>,
    /// Grant an inventory item on startup: `item` or `item=count` (repeatable)
    #[arg(long)]
    give: Vec<String>,
    /// Set a persistent global key=value on startup (repeatable)
    #[arg(long = "set-global")]
    set_global: Vec<String>,
    /// Mark a mission/task name completed for `GetMissionState` (repeatable; the mission
    /// natives are stubs, so nothing else reads it yet)
    #[arg(long = "mission-complete")]
    mission_complete: Vec<String>,
}

/// Default distance of the third-person camera from Wilbur (metres): `tethercam.var`.
const ORBIT_DISTANCE: f32 = 2.7;
/// Starting pitch of the third-person camera (radians, looking slightly down): `defaultPitch`
/// in `tethercam.var`.
const ORBIT_PITCH: f32 = 0.087;
/// Pitch range and manual turn rates (rad/s) of the third-person camera: `tethercam.var`.
const ORBIT_PITCH_RANGE: (f32, f32) = (-0.65, 1.2);
const ORBIT_TURN_RATE: f32 = 1.5;

/// Play-mode input: movement relative to where the camera looks, on the ground plane.
fn intent_from_keys(keys: &HashSet<KeyCode>, cam: &Camera) -> player::Intent {
    let held = |k| keys.contains(&k);
    let forward = Vec3::new(cam.yaw.sin(), 0.0, cam.yaw.cos());
    let right = cam.right();
    let mut dir = Vec3::ZERO;
    if held(KeyCode::KeyW) {
        dir += forward;
    }
    if held(KeyCode::KeyS) {
        dir -= forward;
    }
    if held(KeyCode::KeyD) {
        dir += right;
    }
    if held(KeyCode::KeyA) {
        dir -= right;
    }
    player::Intent {
        direction: dir.normalize_or_zero(),
        // The game has no run button: Wilbur always runs (owner, who knows the PC game).
        run: true,
        jump: held(KeyCode::Space),
        interact: held(KeyCode::KeyE),
        fire: held(KeyCode::KeyJ),
        cycle_gadget: held(KeyCode::KeyK),
        target_lock: held(KeyCode::Tab),
    }
}

/// First-person camera. The data is Y-up and reads correctly in a right-handed view: with
/// left-handed matrices, Wilbur's shirt logo comes out mirrored relative to its texture.
#[derive(Clone, Copy, Debug)]
struct Camera {
    pos: Vec3,
    /// Radians; 0 looks along +Z.
    yaw: f32,
    /// Radians; positive looks down.
    pitch: f32,
    /// Movement speed in world units per second.
    speed: f32,
    far: f32,
    /// Vertical field of view, degrees.
    fov: f32,
}

/// Radians of turn per pixel of mouse movement.
const MOUSE_SENSITIVITY: f32 = 0.0025;
const PITCH_LIMIT: f32 = 1.55;

impl Camera {
    /// Starting view: in levels, a few metres behind a named node (the player spawn by
    /// default); otherwise looking at the whole model. `--yaw/--pitch/--zoom` adjust it.
    fn frame(scene: &Scene, cli: &Cli) -> Self {
        let (lo, hi) = scene.bounds;
        let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
        let radius = ((hi - lo).length() / 2.0).max(0.01);
        let node = match cli.at.as_deref() {
            Some(wanted) => scene
                .node_positions
                .iter()
                .find(|(n, _, _)| n.eq_ignore_ascii_case(wanted)),
            None => scene::find_spawn(&scene.node_positions),
        }
        .map(|(_, p, _)| Vec3::from(*p));
        let (target, distance, speed) = match node {
            Some(p) => (p + Vec3::Y, cli.zoom.unwrap_or(4.0), 4.0),
            None => (
                (lo + hi) / 2.0,
                radius * cli.zoom.unwrap_or(1.6),
                radius * 0.8,
            ),
        };
        let mut cam = Camera {
            pos: Vec3::ZERO,
            yaw: cli.yaw.to_radians(),
            pitch: cli.pitch.to_radians(),
            speed,
            far: (distance + radius * 4.0).max(10.0),
            fov: 60.0,
        };
        cam.pos = target - cam.forward() * distance;
        cam
    }

    fn forward(&self) -> Vec3 {
        Vec3::new(
            self.pitch.cos() * self.yaw.sin(),
            -self.pitch.sin(),
            self.pitch.cos() * self.yaw.cos(),
        )
    }

    /// Screen-right on the ground plane.
    fn right(&self) -> Vec3 {
        Vec3::new(self.yaw.sin(), 0.0, self.yaw.cos())
            .cross(Vec3::Y)
            .normalize_or_zero()
    }

    /// Mouse moved by (dx, dy) pixels: right turns right, up looks up.
    fn look(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx * MOUSE_SENSITIVITY;
        self.pitch = (self.pitch + dy * MOUSE_SENSITIVITY).clamp(-PITCH_LIMIT, PITCH_LIMIT);
    }

    /// Moves for `dt` seconds along the held keys: W/S forward/back where you look,
    /// A/D strafe, E/Q straight up/down, Shift ×4.
    fn fly(&mut self, keys: &HashSet<KeyCode>, dt: f32) {
        let held = |k| keys.contains(&k);
        let mut dir = Vec3::ZERO;
        if held(KeyCode::KeyW) {
            dir += self.forward();
        }
        if held(KeyCode::KeyS) {
            dir -= self.forward();
        }
        if held(KeyCode::KeyD) {
            dir += self.right();
        }
        if held(KeyCode::KeyA) {
            dir -= self.right();
        }
        if held(KeyCode::KeyE) {
            dir += Vec3::Y;
        }
        if held(KeyCode::KeyQ) {
            dir -= Vec3::Y;
        }
        let boost = if held(KeyCode::ShiftLeft) || held(KeyCode::ShiftRight) {
            4.0
        } else {
            1.0
        };
        self.pos += dir.normalize_or_zero() * self.speed * boost * dt;
    }

    fn view_proj(&self, aspect: f32) -> Mat4 {
        let near = (self.speed * 0.01).clamp(0.003, 0.1);
        // Reversed depth (near maps to 1, far to 0): floating-point depth then keeps its
        // precision far away, so surfaces a few centimetres apart in big levels (stairs over
        // terrain) don't fight. The renderer clears depth to 0 and keeps the greater value.
        Mat4::perspective_rh(self.fov.to_radians(), aspect, self.far, near)
            * Mat4::look_at_rh(self.pos, self.pos + self.forward(), Vec3::Y)
    }
}

fn parse_size(s: &str) -> Result<(u32, u32)> {
    let (w, h) = s.split_once('x').context("size must look like 1280x720")?;
    Ok((w.parse()?, h.parse()?))
}

fn find_clip(scene: &Scene, wanted: &str) -> Option<usize> {
    let names = scene.clip_names();
    if names.is_empty() {
        return None;
    }
    let w = wanted.to_lowercase();
    Some(
        names
            .iter()
            .position(|n| n.to_lowercase().contains(&w))
            .unwrap_or(0),
    )
}

/// Key time units per second: 10 per frame at 30 frames per second.
const TICKS_PER_SECOND: f32 = 300.0;

fn campath_debug_lines(dbl_path: &Path) -> Vec<([f32; 3], [f32; 3], [f32; 4])> {
    let Ok(bytes) = std::fs::read(dbl_path) else {
        return Vec::new();
    };
    let Ok(dbl) = mtr_formats::dbl::Dbl::parse(&bytes) else {
        return Vec::new();
    };
    let mut segs = Vec::new();
    let color = [1.0, 0.1, 0.9, 1.0];
    // The 0x203 polylines, drawn as the cubic Bézier curves they describe, in cyan.
    let poly_color = [0.1, 0.9, 1.0, 1.0];
    for ch in &dbl.chunks {
        if ch.kind == 0x0203 {
            if let Ok(polys) = mtr_formats::campath::parse_polylines_chunk(ch.trimmed()) {
                for p in polys {
                    if p.points.len() < 4 || (p.points.len() - 1) % 3 != 0 {
                        for w in p.points.windows(2) {
                            segs.push((w[0], w[1], poly_color));
                        }
                        continue;
                    }
                    for b in p.points.windows(4).step_by(3) {
                        let at = |t: f32| {
                            let u = 1.0 - t;
                            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                            [0, 1, 2].map(|c| (0..4).map(|i| w[i] * b[i][c]).sum::<f32>())
                        };
                        let mut prev = b[0];
                        for i in 1..=8 {
                            let cur = at(i as f32 / 8.0);
                            segs.push((prev, cur, poly_color));
                            prev = cur;
                        }
                    }
                }
            }
        }
        if ch.kind == 0x0210 {
            if let Ok(splines) = mtr_formats::campath::parse_splines_chunk(ch.trimmed()) {
                for sp in splines {
                    let steps = (sp.span_knots().len() * 16).max(32);
                    let mut prev = sp.eval(0.0);
                    for i in 1..=steps {
                        let cur = sp.eval(i as f32 / steps as f32);
                        segs.push((prev, cur, color));
                        prev = cur;
                    }
                }
            }
        }
    }
    segs
}

fn navmesh_debug_lines(file: &Path) -> Vec<([f32; 3], [f32; 3], [f32; 4])> {
    let Ok(bytes) = std::fs::read(file) else {
        return Vec::new();
    };
    let Ok(dbl) = mtr_formats::dbl::Dbl::parse(&bytes) else {
        return Vec::new();
    };
    let color = [0.2, 1.0, 0.35, 1.0];
    let mut segs = Vec::new();
    for ch in &dbl.chunks {
        if ch.kind == mtr_formats::navmesh::CHUNK_NAVMESH {
            if let Ok(nm) = mtr_formats::navmesh::NavMeshChunk::parse(ch.data) {
                let lift = |p: [f32; 3]| [p[0], p[1] + 0.04, p[2]];
                for tri in &nm.tris {
                    let a = lift(nm.verts[tri.verts[0] as usize]);
                    let b = lift(nm.verts[tri.verts[1] as usize]);
                    let c = lift(nm.verts[tri.verts[2] as usize]);
                    segs.push((a, b, color));
                    segs.push((b, c, color));
                    segs.push((c, a, color));
                }
            }
        }
    }
    segs
}

fn drain_sfx(sc: &mut scripts::ScriptRuntime, sfx: &mut sfx::SfxEngine, listener: [f32; 3]) {
    for ev in sc.pending_sfx.drain(..) {
        match ev {
            scripts::PendingSfx::Play { name, pos } => {
                sfx.play(&name, pos, listener, 1.0);
            }
            scripts::PendingSfx::Speak { actor, line, pos } => {
                sfx.play_speak(&actor, &line, pos, listener);
            }
            scripts::PendingSfx::Stop(name) => sfx.stop(&name),
            scripts::PendingSfx::StopAll => sfx.stop_all(),
            scripts::PendingSfx::SetVolume(name, vol) => sfx.set_volume(&name, vol),
        }
    }
}

fn drain_particles(sc: &mut scripts::ScriptRuntime, psys: &mut particles::ParticleSystem) {
    for ev in sc.pending_particles.drain(..) {
        match ev {
            scripts::PendingParticle::SpawnEffect { name, pos } => {
                psys.spawn_effect(&name, pos);
            }
            scripts::PendingParticle::CreateEmitter {
                handle,
                name,
                pos,
                lod_override,
                actor_name,
            } => {
                psys.create_script_emitter(handle, &name, pos, lod_override, actor_name.as_deref());
            }
            scripts::PendingParticle::SetActive { handle, active } => {
                psys.set_script_active(handle, active);
            }
            scripts::PendingParticle::SetPosition { handle, pos } => {
                psys.set_script_pos(handle, pos);
            }
            scripts::PendingParticle::Kill { handle } => {
                psys.kill_script(handle);
            }
        }
    }
}

fn apply_cli_game_state(cli: &Cli, sc: &mut scripts::ScriptRuntime) {
    sc.host.teleporter_dest_override = cli.dest.clone();
    sc.host.cutscene_player = true;
    for item in &cli.give {
        let (name, count) = match item.split_once('=') {
            Some((n, c)) => (n.trim(), c.trim().parse().unwrap_or(1)),
            None => (item.trim(), 1),
        };
        sc.host.game_state.add_inventory(name, count);
    }
    for kv in &cli.set_global {
        if let Some((k, v)) = kv.split_once('=') {
            let val = if let Ok(i) = v.trim().parse::<i32>() {
                mtr_vm::Value::Int(i)
            } else if let Ok(f) = v.trim().parse::<f32>() {
                mtr_vm::Value::Float(f)
            } else {
                mtr_vm::Value::Str(v.trim().to_string())
            };
            sc.host
                .game_state
                .persistent_global
                .insert(k.trim().to_string(), val);
        }
    }
    for task in &cli.mission_complete {
        sc.host.game_state.complete_task(task);
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let dbl =
        std::fs::read(&cli.file).with_context(|| format!("reading {}", cli.file.display()))?;
    let mdb = cli
        .anim
        .as_ref()
        .map(std::fs::read)
        .transpose()
        .context("reading the .mdb")?;
    let mut scene = Scene::load(&dbl, mdb.as_deref(), cli.filter.as_deref())?;
    play::apply_actor_collision(&cli.file, &mut scene);
    let clip = find_clip(&scene, &cli.clip);
    let verts: usize = scene.batches.iter().map(|b| b.vertices.len()).sum();
    println!(
        "{}: {} draw batches, {} triangles, {} textures{}",
        cli.file.display(),
        scene.batches.len(),
        verts / 3,
        scene.images.len(),
        match (clip, &scene.skeleton) {
            (Some(c), Some(s)) => format!(", {} bones, clip {:?}", s.len(), scene.clip_names()[c]),
            _ => String::new(),
        }
    );

    // Levels with a spawn point and collision open as Wilbur, unless --fly.
    let mut play = if cli.fly {
        None
    } else {
        match play::Play::load(&cli.file, &scene) {
            Ok(mut p) => {
                if let Some(p) = p.as_mut() {
                    p.player.grab_any = cli.grab_anywhere;
                }
                p
            }
            Err(e) => {
                eprintln!("play mode unavailable: {e:#}");
                None
            }
        }
    };
    // --at in play mode: start at that node instead of the level's spawn point.
    if let (Some(p), Some(at)) = (play.as_mut(), cli.at.as_deref()) {
        match scene
            .node_positions
            .iter()
            .find(|n| n.0.eq_ignore_ascii_case(at))
        {
            Some(n) => {
                p.player = player::Player::new(glam::Vec3::from(n.1), n.2);
                p.player.settle(&p.world);
            }
            None => eprintln!("no node named {at}"),
        }
    }
    if let Some(p) = play.as_mut() {
        for spec in &cli.give {
            let item = spec.split_once('=').map(|(k, _)| k).unwrap_or(spec).trim();
            match item.to_ascii_lowercase().as_str() {
                "chargeglove1" | "weapon:chargeglove1" => p.player.give_gadget(player::GadgetKind::ChargeGlove),
                "havoc2" | "havoc1" | "weapon:havoc2" => p.player.give_gadget(player::GadgetKind::HavocGlove),
                "disassembler1" | "weapon:disassembler1" => p.player.give_gadget(player::GadgetKind::Disassembler),
                "scannersweep" | "weapon:scannersweep" => p.player.give_gadget(player::GadgetKind::Scanner),
                _ => {}
            }
        }
        println!(
            "playing as {} at {:.2?} ({}); {} collision triangles",
            p.model_name,
            p.player.pos.to_array(),
            p.spawn_name,
            p.world.tris.len()
        );
    }

    let mut cast = if cli.no_cast {
        Vec::new()
    } else {
        load_level_cast(&cli.file, &scene)
    };
    let pickups = load_level_pickups(&cli.file, &scene);
    let mut scripts = if cli.scripts {
        scripts::ScriptRuntime::load_level(&cli.file, &scene, &cast)
    } else {
        None
    };
    if let Some(s) = scripts.as_mut() {
        apply_cli_game_state(&cli, s);
    }

    if let Some(out) = &cli.screenshot {
        if let Some(s) = scripts.as_mut() {
            let frames = (cli.time.max(1.0) * 30.0).round() as usize;
            let ppos = play.as_ref().map(|p| p.player.pos.to_array());
            for f in 0..=frames {
                // `--at` can start Wilbur inside a trigger (the game never does). Keep him out of
                // the trigger test for 0.5 s so scripts finish `Initialize` (TeleporterHubStation
                // waits 0.5 s) before `ActorEntered` arrives.
                let pos_arg = if f < 15 { None } else { ppos };
                s.step(if f == 0 { 0.0 } else { 1.0 / 30.0 }, pos_arg, &mut cast);
            }
            if let Some(m) = &cli.send_msg {
                println!("debug: sending {m:?} to all");
                s.send_debug_message(m);
                let frames = ((cli.msg_time * 30.0).round() as usize).max(5);
                for _ in 0..frames {
                    s.step(1.0 / 30.0, ppos, &mut cast);
                }
            }
            if cli.interact {
                s.interact_nearest(ppos.unwrap_or([0.0; 3]));
                // 2.5 s: long enough for a swinging door (`duration=2`) to finish.
                for _ in 0..75 {
                    s.step(1.0 / 30.0, ppos, &mut cast);
                }
            }
            if cli.fire_warp {
                let pos = ppos.unwrap_or([0.0; 3]);
                if s.fire_nearest_warp(pos, cli.force_warp) {
                    // 2 s: enough for most delayed .AP commands.
                    for _ in 0..60 {
                        s.step(1.0 / 30.0, ppos, &mut cast);
                    }
                }
                println!("scripts: .AP commands run: {:?}", s.host.command_counts);
            }
        }
        if let Some((target_level, warp_point)) =
            scripts.as_mut().and_then(|s| s.pending_warp.take())
        {
            if let Some(next_dbl) =
                scripts::ScriptRuntime::resolve_level_dbl(&cli.file, &target_level)
            {
                println!(
                    "level transition -> {} ({})",
                    target_level,
                    next_dbl.display()
                );
                let mut next_cli = cli.clone();
                next_cli.file = next_dbl;
                next_cli.at = warp_point;
                return screenshot_next_level(&next_cli, scripts.as_ref(), out);
            }
        }
        return screenshot(&scene, &cli, clip, out, play, &mut cast, &pickups, scripts);
    }

    let music = start_music(&cli);
    let music_name = music.as_ref().map(|m| m.track.clone()).or_else(|| {
        music::game_root(&cli.file).and_then(|r| {
            music::choose_track(&r, &cli.file, cli.music.as_deref())
                .ok()
                .flatten()
        })
    });
    let mut sfx = sfx::SfxEngine::load(
        music::game_root(&cli.file).as_deref(),
        music::level_name(&cli.file).as_deref(),
        false,
    );
    let init_listener = play
        .as_ref()
        .map(|p| p.player.pos.to_array())
        .unwrap_or([0.0; 3]);
    sfx.load_emitters_from_dbl(&cli.file, init_listener);
    let event_loop = EventLoop::new()?;
    let fly = play.is_none()
        || cli.fly
        || cli
            .cam
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case("fly"));
    let init_yaw = play.as_ref().map(|p| p.player.facing).unwrap_or(0.0);
    let mut gamecam = gamecam::GameCamera::new(
        init_yaw,
        ORBIT_PITCH,
        cli.zoom.unwrap_or(ORBIT_DISTANCE),
        65.0,
    );
    if let Some(cam_arg) = cli.cam.as_deref() {
        if let Some(pname) = cam_arg.strip_prefix("path:") {
            if let Ok(bytes) = std::fs::read(&cli.file) {
                if let Ok(dbl) = mtr_formats::dbl::Dbl::parse(&bytes) {
                    let splines: Vec<_> = dbl
                        .chunks
                        .iter()
                        .filter(|c| c.kind == 0x0210)
                        .filter_map(|c| mtr_formats::campath::parse_splines_chunk(c.trimmed()).ok())
                        .flatten()
                        .collect();
                    gamecam.set_path_cam_by_name(&splines, pname);
                }
            }
        }
    }
    let cutscene = if let Some(spec) = cli.cut.as_deref() {
        let path = cutscene::resolve_cut_path(&cli.file, spec)
            .with_context(|| format!("cutscene {spec:?} not found"))?;
        let mut p = cutscene::CutscenePlayer::load(&path)?;
        let root = music::game_root(&cli.file);
        p.attach_cast(root.as_deref(), &mut cast, play.as_ref());
        println!(
            "cutscene: {} ({:.2} s, {} actors)",
            p.name,
            p.duration,
            p.actors.len()
        );
        Some(p)
    } else {
        None
    };
    let debug_msg = cli.send_msg.clone().map(|m| (m, 1.0));
    let mut app = App {
        cli,
        scene,
        clip,
        state: None,
        music,
        music_name,
        sfx,
        particles: particles::ParticleSystem::new(1000),
        play,
        fly,
        gamecam,
        cast,
        cast_time: 0.0,
        pickups,
        collected: Default::default(),
        debug_msg,
        scripts,
        cutscene,
        combat: combat::CombatSystem::default(),
    };
    event_loop.run_app(&mut app)?;
    Ok(())
}

/// Loads a level's scene, player, cast, pickups, and optional scripts (preserving globals).
#[allow(clippy::type_complexity)]
fn load_level_bundle(
    cli: &Cli,
    prev_scripts: Option<&scripts::ScriptRuntime>,
) -> Result<(
    Scene,
    Option<play::Play>,
    Vec<cast::CastMember>,
    Vec<pickups::Pickup>,
    Option<scripts::ScriptRuntime>,
)> {
    let bytes =
        std::fs::read(&cli.file).with_context(|| format!("reading {}", cli.file.display()))?;
    let mut scene = Scene::load(&bytes, None, None)?;
    play::apply_actor_collision(&cli.file, &mut scene);
    let mut play = if cli.fly {
        None
    } else {
        play::Play::load(&cli.file, &scene)
            .ok()
            .flatten()
            .map(|mut p| {
                p.player.grab_any = cli.grab_anywhere;
                p
            })
    };
    if let (Some(p), Some(at)) = (play.as_mut(), cli.at.as_deref()) {
        if let Some(n) = scene
            .node_positions
            .iter()
            .find(|n| n.0.eq_ignore_ascii_case(at))
        {
            p.player = player::Player::new(glam::Vec3::from(n.1), n.2);
            p.player.settle(&p.world);
        }
    }
    let cast = if cli.no_cast {
        Vec::new()
    } else {
        load_level_cast(&cli.file, &scene)
    };
    let pickups = load_level_pickups(&cli.file, &scene);
    let mut scripts = if cli.scripts {
        scripts::ScriptRuntime::load_level(&cli.file, &scene, &cast)
    } else {
        None
    };
    if let Some(s) = scripts.as_mut() {
        apply_cli_game_state(cli, s);
    }
    if let (Some(prev), Some(next)) = (prev_scripts, scripts.as_mut()) {
        next.transfer_persistent_state(prev);
    }
    Ok((scene, play, cast, pickups, scripts))
}

/// The level's characters, placed at their nodes. Problems are reported, not fatal.
fn load_level_cast(file: &Path, scene: &Scene) -> Vec<cast::CastMember> {
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let Some(root) = music::game_root(&file) else {
        return Vec::new();
    };
    // The level's own `.AP` (next to the `.DBL`) names the models of the people the
    // hand-made table lacks.
    let ap = file
        .parent()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_stem() == file.file_stem()
                && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ap"))
        })
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| mtr_formats::ap::ApFile::parse(&String::from_utf8_lossy(&b)).ok())
        .map(|ap| cast::ap_characters(&ap))
        .unwrap_or_default();
    let (cast, notes) = cast::load_cast(&root, &scene.node_positions, &ap);
    for m in &cast {
        println!(
            "cast: {} as {} (animations: {})",
            m.node, m.model, m.anim_file
        );
    }
    for n in notes {
        eprintln!("cast: {n}");
    }
    cast
}

/// Uploads the cast, sharing textures between members that use the same model.
fn upload_cast(r: &mut gpu::Renderer, cast: &[cast::CastMember]) {
    r.clear_cast();
    let mut bases: Vec<(*const Scene, usize)> = Vec::new();
    for m in cast {
        let key = std::rc::Rc::as_ptr(&m.scene);
        let known = bases.iter().find(|b| b.0 == key).map(|b| b.1);
        let base = r.add_cast_member(&m.scene, known);
        if known.is_none() {
            bases.push((key, base));
        }
    }
}

/// Where the scene node or script actor called `name` is now, for `--goto @name`.
fn node_or_actor_pos(
    name: &str,
    scene: &Scene,
    scripts: Option<&scripts::ScriptRuntime>,
) -> Option<Vec3> {
    let host = scripts.map(|s| &s.host);
    let handle = host.and_then(|h| h.name_to_handle.get(&name.to_ascii_lowercase()));
    if let Some(a) = handle.and_then(|h| host?.actors.get(h)) {
        return Some(Vec3::from(a.position));
    }
    let node = scene
        .node_positions
        .iter()
        .find(|n| n.0.eq_ignore_ascii_case(name))?;
    Some(Vec3::from(node.1))
}

/// Uploads the cast, then the pickups, as one list of animated models.
fn upload_movers(r: &mut gpu::Renderer, cast: &[cast::CastMember], pickups: &[pickups::Pickup]) {
    upload_cast(r, cast);
    let mut bases: Vec<(*const Scene, usize)> = Vec::new();
    for p in pickups {
        let key = std::rc::Rc::as_ptr(&p.scene);
        let known = bases.iter().find(|b| b.0 == key).map(|b| b.1);
        let base = r.add_cast_member(&p.scene, known);
        if known.is_none() {
            bases.push((key, base));
        }
    }
}

/// Starts a script-triggered cutscene if its `.cut` file exists on disk.
fn start_script_cutscene(
    level_file: &Path,
    spec: &str,
    cast: &mut Vec<cast::CastMember>,
    scripts: Option<&mut scripts::ScriptRuntime>,
    r: &mut gpu::Renderer,
    pickups: &[pickups::Pickup],
    wilbur: Option<&play::Play>,
) -> Option<cutscene::CutscenePlayer> {
    let Some(path) = cutscene::resolve_cut_path(level_file, spec) else {
        eprintln!("cutscene: {spec:?} not found on disk; skipping");
        if let Some(sc) = scripts {
            sc.host.cutscene_playing = false;
        }
        return None;
    };
    match cutscene::CutscenePlayer::load(&path) {
        Ok(mut p) => {
            let root = music::game_root(level_file);
            if p.attach_cast(root.as_deref(), cast, wilbur) {
                upload_movers(r, cast, pickups);
            }
            if let Some(sc) = scripts {
                sc.host.cutscene_playing = true;
                sc.send_cutscene_actor_message(&p, "ActorStartCutScene");
            }
            println!(
                "cutscene: started {} ({:.2} s, {} actors)",
                p.name,
                p.duration,
                p.actors.len()
            );
            Some(p)
        }
        Err(e) => {
            eprintln!("cutscene: failed to load {spec:?}: {e}");
            if let Some(sc) = scripts {
                sc.host.cutscene_playing = false;
            }
            None
        }
    }
}

/// Stops/skips the active cutscene and restores cast & gameplay state.
fn stop_active_cutscene(
    cs_opt: &mut Option<cutscene::CutscenePlayer>,
    cast: &mut Vec<cast::CastMember>,
    mut scripts: Option<&mut scripts::ScriptRuntime>,
    r: &mut gpu::Renderer,
    pickups: &[pickups::Pickup],
) {
    let mut end = None;
    if let Some(mut cs) = cs_opt.take() {
        if cs.detach_cast(cast) {
            upload_movers(r, cast, pickups);
        }
        println!("cutscene: finished {}", cs.name);
        end = cs.main_character_end();
        if let Some(sc) = scripts.as_deref_mut() {
            sc.send_cutscene_actor_message(&cs, "ActorEndCutScene");
        }
    }
    if let Some(sc) = scripts {
        sc.host.cutscene_playing = false;
        sc.cutscene_player_end = end;
    }
}

/// Puts Wilbur where the cutscene that just ended left him.
fn place_after_cutscene(p: &mut play::Play, scripts: Option<&mut scripts::ScriptRuntime>) {
    let Some((pos, yaw)) = scripts.and_then(|s| s.cutscene_player_end.take()) else {
        return;
    };
    p.player.pos = Vec3::from(pos);
    p.player.facing = yaw;
    p.player.vel_y = 0.0;
    p.player.settle(&p.world);
    println!(
        "cutscene: Wilbur placed at [{:.2}, {:.2}, {:.2}]",
        p.player.pos.x, p.player.pos.y, p.player.pos.z
    );
}

/// Advances the active cutscene by `dt`, dispatching sounds/messages and finishing at end.
struct CutHost<'a> {
    scripts: Option<&'a mut scripts::ScriptRuntime>,
    sfx: Option<&'a mut sfx::SfxEngine>,
    particles: Option<&'a mut particles::ParticleSystem>,
}

fn step_active_cutscene(
    cs_opt: &mut Option<cutscene::CutscenePlayer>,
    dt: f32,
    cast: &mut Vec<cast::CastMember>,
    mut host: CutHost<'_>,
    r: &mut gpu::Renderer,
    pickups: &[pickups::Pickup],
) {
    let mut finished = false;
    if let Some(cs) = cs_opt.as_mut() {
        let step = cs.step(dt);
        for ev in &step.events {
            cs.apply_event(ev);
            match ev {
                cutscene::CutEventKind::Sound(wav) => {
                    // No sound engine: the cutscene is being skipped.
                    let Some(sfx) = host.sfx.as_deref_mut() else {
                        continue;
                    };
                    let ok = sfx.play_cutscene_sound(wav);
                    println!(
                        "cutscene {}: sound {wav:?} ({})",
                        cs.name,
                        if ok { "playing" } else { "not found" }
                    );
                }
                cutscene::CutEventKind::Message { msg, target } => {
                    println!("cutscene {}: message {msg:?} -> {target:?}", cs.name);
                    if let Some(sc) = host.scripts.as_deref_mut() {
                        sc.send_cutscene_message(msg, target);
                    }
                }
                cutscene::CutEventKind::TextCue { id } => {
                    println!("cutscene {}: text cue {id:?} at {:.2}s", cs.name, cs.time);
                }
                cutscene::CutEventKind::EmitterShow { name, pos } => {
                    if let Some(ps) = host.particles.as_deref_mut() {
                        // Show an existing emitter of that name; only the first show creates it.
                        if !ps.set_emitter_active(name, true) {
                            ps.add_emitter(name, name, *pos, None, true);
                        }
                    }
                }
                cutscene::CutEventKind::EmitterHide { name } => {
                    if let Some(ps) = host.particles.as_deref_mut() {
                        ps.set_emitter_active(name, false);
                    }
                }
                _ => {}
            }
        }
        finished = step.finished;
    }
    if finished {
        stop_active_cutscene(cs_opt, cast, host.scripts, r, pickups);
    }
}

/// Enter: runs the rest of the cutscene at once. Its script messages still have to arrive
/// (`lz_001`'s `tubetrigger` raises the storage tube 24.6 s in); only its sounds are dropped.
fn skip_active_cutscene(
    cs_opt: &mut Option<cutscene::CutscenePlayer>,
    cast: &mut Vec<cast::CastMember>,
    mut host: CutHost<'_>,
    r: &mut gpu::Renderer,
    pickups: &[pickups::Pickup],
) {
    host.sfx = None;
    step_active_cutscene(cs_opt, f32::MAX, cast, host, r, pickups);
}

/// Keeps Wilbur out of solid AI bodies (enemies), without pushing him into a wall.
fn block_player_by_bodies(p: &mut play::Play, scripts: Option<&scripts::ScriptRuntime>) {
    let Some(sc) = scripts else {
        return;
    };
    let pushed = sc.push_out_of_bodies(p.player.pos);
    if pushed != p.player.pos {
        let walled = p
            .world
            .push_out(pushed + Vec3::Y * 0.5, player::RADIUS);
        p.player.pos = Vec3::new(walled.x, p.player.pos.y, walled.z);
    }
}

/// Vertices for [`upload_movers`]' list at `seconds`.
fn posed_movers(
    cast: &[cast::CastMember],
    pickups: &[pickups::Pickup],
    seconds: f32,
    cutscene: Option<&cutscene::CutscenePlayer>,
) -> Vec<Vec<scene::GpuVertex>> {
    cast.iter()
        .enumerate()
        .flat_map(|(i, m)| {
            cutscene
                .and_then(|cs| cs.pose_cast_member(i, &m.scene))
                .unwrap_or_else(|| m.posed(seconds))
        })
        .chain(pickups.iter().flat_map(|p| p.posed(seconds)))
        .collect()
}

/// The level's pickups, at their nodes.
fn load_level_pickups(file: &Path, scene: &Scene) -> Vec<pickups::Pickup> {
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let Some(root) = music::game_root(&file) else {
        return Vec::new();
    };
    let (list, notes) = pickups::load_pickups(&root, &scene.placeholders);
    if !list.is_empty() {
        let mut kinds: std::collections::BTreeMap<&str, usize> = Default::default();
        for p in &list {
            *kinds.entry(&p.kind).or_default() += 1;
        }
        println!("pickups: {kinds:?}");
    }
    for n in notes {
        eprintln!("pickups: {n}");
    }
    list
}

/// The background, fog and bloom settings next to the level file (`--plain` for none).
fn level_look(cli: &Cli) -> look::Look {
    if cli.plain {
        return look::Look::default();
    }
    let look = cli
        .file
        .parent()
        .map_or_else(look::Look::default, look::Look::load);
    println!(
        "look: fog {}, bloom {}, fov {}",
        look.fog
            .map_or("off".into(), |f| format!("{:.0}-{:.0} m", f.near, f.far)),
        if look.tone.is_some() { "on" } else { "off" },
        look.fov
    );
    look
}

/// Starts the level's music (or the `--music` track). Problems are reported, not fatal:
/// the viewer still works without sound.
fn start_music(cli: &Cli) -> Option<music::Music> {
    let file = std::fs::canonicalize(&cli.file).unwrap_or_else(|_| cli.file.clone());
    let root = music::game_root(&file)?;
    let result = (|| -> Result<Option<music::Music>> {
        let Some(track) = music::choose_track(&root, &file, cli.music.as_deref())? else {
            return Ok(None);
        };
        let ogg = music::read_track(&root, &track)?;
        Ok(Some(music::Music::play(track, ogg)?))
    })();
    match result {
        Ok(Some(m)) => {
            println!(
                "music: {} ({} Hz, {} ch), M to mute",
                m.track, m.sample_rate, m.channels
            );
            Some(m)
        }
        Ok(None) => None,
        Err(e) => {
            eprintln!("music unavailable: {e:#}");
            None
        }
    }
}

/// Loads the level a warp leads to, carrying the scripts' state over, and goes on there.
fn screenshot_next_level(
    cli: &Cli,
    scripts: Option<&scripts::ScriptRuntime>,
    out: &PathBuf,
) -> Result<()> {
    let (scene, play, mut cast, pickups, mut scripts) = load_level_bundle(cli, scripts)?;
    if let Some(s) = scripts.as_mut() {
        let ppos = play.as_ref().map(|p| p.player.pos.to_array());
        for f in 0..=30 {
            s.step(if f == 0 { 0.0 } else { 1.0 / 30.0 }, ppos, &mut cast);
        }
    }
    screenshot(&scene, cli, None, out, play, &mut cast, &pickups, scripts)
}

#[allow(clippy::too_many_arguments)]
fn screenshot(
    scene: &Scene,
    cli: &Cli,
    clip: Option<usize>,
    out: &PathBuf,
    mut play: Option<play::Play>,
    cast: &mut Vec<cast::CastMember>,
    pickups: &[pickups::Pickup],
    mut scripts: Option<scripts::ScriptRuntime>,
) -> Result<()> {
    let mut pickups: Vec<pickups::Pickup> = pickups.to_vec();
    let (w, h) = parse_size(&cli.size)?;
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let (_adapter, device, queue) = pollster::block_on(gpu::device_for(&instance, None))?;
    let mut r = gpu::Renderer::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb, scene);
    r.look = level_look(cli);
    r.show_collision = cli.collision;
    r.show_collision_tags = cli.collision_tags;
    r.update_vertices(&scene.posed_vertices(clip, cli.time));
    upload_movers(&mut r, cast, &pickups);
    if let Some(s) = scripts.as_mut() {
        if let Some(root) = music::game_root(&cli.file) {
            let mut changed = s.take_new_cast(&root, scene, cast);
            changed |= s.take_spawned_pickups(&root, &mut pickups);
            if changed {
                upload_movers(&mut r, cast, &pickups);
            }
        }
    }
    let mut cam = Camera::frame(scene, cli);
    let mut gc = play.as_ref().map(|p| {
        let mut g = gamecam::GameCamera::new(
            p.player.facing,
            ORBIT_PITCH,
            cli.zoom.unwrap_or(ORBIT_DISTANCE),
            r.look.fov,
        );
        if let Some(cam_arg) = cli.cam.as_deref() {
            if let Some(pname) = cam_arg.strip_prefix("path:") {
                if let Ok(bytes) = std::fs::read(&cli.file) {
                    if let Ok(dbl) = mtr_formats::dbl::Dbl::parse(&bytes) {
                        let splines: Vec<_> = dbl
                            .chunks
                            .iter()
                            .filter(|c| c.kind == 0x0210)
                            .filter_map(|c| {
                                mtr_formats::campath::parse_splines_chunk(c.trimmed()).ok()
                            })
                            .flatten()
                            .collect();
                        g.set_path_cam_by_name(&splines, pname);
                    }
                }
            }
        }
        g
    });
    let mut sfx = sfx::SfxEngine::load(
        music::game_root(&cli.file).as_deref(),
        music::level_name(&cli.file).as_deref(),
        true,
    );
    let mut cut_player = if let Some(spec) = cli.cut.as_deref() {
        let path = cutscene::resolve_cut_path(&cli.file, spec)
            .with_context(|| format!("cutscene {spec:?} not found"))?;
        let mut p = cutscene::CutscenePlayer::load(&path)?;
        let root = music::game_root(&cli.file);
        if p.attach_cast(root.as_deref(), cast, play.as_ref()) {
            upload_movers(&mut r, cast, &pickups);
        }
        let evs = p.seek(cli.time);
        for ev in &evs {
            p.apply_event(ev);
        }
        Some(p)
    } else if let Some(spec) = scripts.as_mut().and_then(|s| s.pending_cutscene.take()) {
        start_script_cutscene(
            &cli.file,
            &spec,
            cast,
            scripts.as_mut(),
            &mut r,
            &pickups,
            play.as_ref(),
        )
    } else {
        None
    };
    if let Some(p) = play.as_mut() {
        // Simulate holding W (and Shift) at 60 Hz, camera behind Wilbur.
        if cli.yaw == 0.0 {
            cam.yaw = p.player.facing;
        }
        cam.pitch = if cli.pitch != 0.0 {
            cli.pitch.to_radians()
        } else {
            ORBIT_PITCH
        };
        if let Some(g) = gc.as_mut() {
            g.yaw = cam.yaw;
            g.pitch = cam.pitch;
            g.step(0.0, p, r.look.fov);
            // Camera events the scripts sent before the shot (warm-up, --send-msg); without
            // this a shot taken with no --walk would ignore them.
            if let Some(s) = scripts.as_mut() {
                for ev in s.pending_cam.drain(..) {
                    g.handle_event(ev);
                }
                g.step(0.0, p, r.look.fov);
            }
        }
        let start = p.player.pos;
        let input_seq = cli
            .input
            .as_deref()
            .map(input_script::InputScript::parse)
            .transpose()
            .map_err(|e| anyhow::anyhow!("bad --input: {e}"))?;
        let (goto_here, goto_next) = match cli.goto.as_deref().map(|g| g.split_once('|')) {
            Some(Some((here, next))) => (Some(here), Some(next)),
            _ => (cli.goto.as_deref(), None),
        };
        let mut goto_node: Option<String> = None;
        let mut goto = goto_here
            .map(input_script::Waypoints::parse)
            .transpose()
            .map_err(|e| anyhow::anyhow!("bad --goto: {e}"))?;
        let mut trace = cli
            .trace_player
            .as_ref()
            .map(|_| input_script::PlayerTrace::new());
        let default_keys: HashSet<KeyCode> = if cli.run {
            [KeyCode::KeyW, KeyCode::ShiftLeft].into()
        } else {
            [KeyCode::KeyW].into()
        };
        let duration = input_seq
            .as_ref()
            .map_or(cli.walk, |s| s.duration().max(cli.walk));
        let dt = 1.0 / 60.0;
        let steps = (duration * 60.0).round() as usize;
        let mut got = 0;
        let mut combat = combat::CombatSystem::default();
        let auto_route = goto_here.is_some_and(|g| g.contains(['@', '!']));
        // Where and when the route last got anywhere.
        let mut progress = (start, 0.0);
        for step_idx in 0..steps {
            let t = step_idx as f32 * dt;
            let mut keys = input_seq
                .as_ref()
                .map(|s| s.keys_at(t, dt))
                .unwrap_or_else(|| default_keys.clone());
            if let Some(next) = goto_next {
                let warp = scripts.as_mut().and_then(|s| s.pending_warp.take());
                if let Some((level, warp_point)) = warp {
                    let file = scripts::ScriptRuntime::resolve_level_dbl(&cli.file, &level)
                        .with_context(|| format!("no level {level}"))?;
                    println!("level transition -> {level} at {t:.2}s");
                    let mut next_cli = cli.clone();
                    next_cli.file = file;
                    next_cli.at = warp_point;
                    next_cli.goto = Some(next.to_owned());
                    // Already in the state that carries over.
                    next_cli.give.clear();
                    next_cli.set_global.clear();
                    return screenshot_next_level(&next_cli, scripts.as_ref(), out);
                }
            }
            let free = cut_player.is_none()
                && !gc.as_ref().is_some_and(|g| g.in_cutscene())
                && !scripts.as_ref().is_some_and(|s| s.arriving());
            if !free {
                progress.1 = t;
            }
            if let Some(w) = goto.as_mut().filter(|_| free) {
                let at = p.player.pos;
                // Runs with `@node` / `!K` steps end soon after the route does, or once it stalls.
                if auto_route {
                    if w.finished() || at.distance(progress.0) > 0.5 {
                        progress.0 = at;
                    }
                    if !w.finished() && progress.0 == at {
                        progress.1 = t;
                    }
                    let limit = if w.finished() { 3.0 } else { 6.0 };
                    if t - progress.1 > limit {
                        println!(
                            "goto: {} at {t:.2}s",
                            if w.finished() { "finished" } else { "STALLED" }
                        );
                        break;
                    }
                }
                match w.take_action() {
                    Some(input_script::RouteAction::Tap(k)) => {
                        // Turn to the last `@node`, as a player would before using it.
                        if let Some(to) = goto_node
                            .as_deref()
                            .and_then(|n| node_or_actor_pos(n, scene, scripts.as_ref()))
                        {
                            p.player.facing = (to.x - at.x).atan2(to.z - at.z);
                        }
                        let f = p.player.forward();
                        println!(
                            "goto: tap {k:?} at {t:.2}s [{:.2}, {:.2}, {:.2}] facing [{:.2}, {:.2}]",
                            at.x, at.y, at.z, f.x, f.z
                        );
                        keys.insert(k);
                        w.insert(&[[at.x, at.z, 0.5]]);
                    }
                    // The next tap turns Wilbur to it.
                    Some(input_script::RouteAction::Face(name)) => goto_node = Some(name),
                    Some(input_script::RouteAction::GoTo(name)) => {
                        let to = node_or_actor_pos(&name, scene, scripts.as_ref())
                            .with_context(|| format!("--goto: no node named {name}"))?;
                        let (mut path, mut found) = route::find(&p.world, at, to);
                        if !found {
                            // Closed doors open on the way: plan as if they weren't there.
                            (path, found) = route::find(&play::world_without_doors(scene), at, to);
                        }
                        println!(
                            "goto: {} to {name} from [{:.2}, {:.2}, {:.2}] at {t:.2}s, ends {:.2?}",
                            if found { "route" } else { "NO ROUTE" },
                            at.x,
                            at.y,
                            at.z,
                            path.last()
                        );
                        let points: Vec<_> = path.iter().map(|q| [q[0], q[1], 0.0]).collect();
                        w.insert(&points);
                        goto_node = Some(name);
                    }
                    None => {}
                }
            }
            if keys.contains(&KeyCode::KeyE) {
                if let Some(s) = scripts.as_mut() {
                    s.interact_nearest(p.player.pos.to_array());
                }
            }
            if let Some(s) = scripts.as_mut() {
                s.sync_player_gadgets(&mut p.player);
            }
            let cam_cutscene = gc.as_ref().is_some_and(|g| g.in_cutscene());
            let mut intent = if cut_player.is_some() || cam_cutscene {
                player::Intent::default()
            } else {
                intent_from_keys(&keys, &cam)
            };
            if let Some(w) = goto.as_mut() {
                let (dir, reached) = w.steer(p.player.pos.to_array(), t);
                for i in reached {
                    let at = p.player.pos;
                    println!(
                        "goto: waypoint {}/{} reached at {t:.2}s [{:.2}, {:.2}, {:.2}]",
                        i + 1,
                        w.len(),
                        at.x,
                        at.y,
                        at.z
                    );
                }
                if cut_player.is_none() && !cam_cutscene {
                    intent.direction = dir.map(Vec3::from).unwrap_or(Vec3::ZERO);
                    intent.run |= cli.run;
                    intent.jump |= w.stuck(p.player.pos.to_array(), t);
                }
            }
            p.step(dt, intent);
            block_player_by_bodies(p, scripts.as_ref());
            let targets = scripts
                .as_ref()
                .map(|s| s.collect_hit_targets(scene))
                .unwrap_or_default();
            if let Some(fire) = p.player.take_fired() {
                let owner = scripts.as_ref().map_or(0, |s| s.host.avatar_handle);
                let upgraded = scripts
                    .as_ref()
                    .is_some_and(|s| s.host.game_state.cball_upgraded);
                combat.fire_aimed(fire, owner, upgraded, &targets, &p.world, p.player.target_locked);
                if let Some(s) = scripts.as_mut() {
                    s.host.perception_munition_fired(owner);
                }
            }
            if let Some(s) = scripts.as_mut() {
                s.drain_ai_attacks(&mut combat);
            }
            let hits = combat.step(dt, &p.world, &targets);
            pickups::show_shots(&mut pickups, combat.shots());
            if !hits.is_empty() {
                if let Some(s) = scripts.as_mut() {
                    s.apply_combat_hits(&hits);
                }
            }
            for (ni, base, cur) in p.moved_nodes.drain(..) {
                r.set_node_transform(ni, scene, base, cur, [0.0; 3]);
            }
            if let Some(tr) = trace.as_mut() {
                tr.record(
                    t,
                    p.player.state_name(),
                    p.clip_name(),
                    p.player.pos.to_array(),
                    p.player.vel_y,
                    p.player.speed,
                    p.player.on_ground,
                );
            }
            pickups::attract(&mut pickups, p.player.pos, 1.0 / 60.0);
            let collected = pickups::collect(&mut pickups, p.player.pos);
            for got in &collected {
                println!("collected pickup: {got}");
                if let Some(sc) = scripts.as_mut() {
                    sc.on_pickup_collected(got);
                }
            }
            got += collected.len();
            if cut_player.is_some() {
                // `--input Enter@t` skips, as in the window.
                let step_dt = if keys.contains(&KeyCode::Enter) {
                    f32::MAX
                } else {
                    1.0 / 60.0
                };
                step_active_cutscene(
                    &mut cut_player,
                    step_dt,
                    cast,
                    CutHost {
                        scripts: scripts.as_mut(),
                        sfx: Some(&mut sfx),
                        particles: None,
                    },
                    &mut r,
                    &pickups,
                );
                place_after_cutscene(p, scripts.as_mut());
            }
            if let Some(s) = scripts.as_mut() {
                s.step(1.0 / 60.0, Some(p.player.pos.to_array()), cast);
                if let Some(root) = music::game_root(&cli.file) {
                    let mut changed = s.take_new_cast(&root, scene, cast);
                    changed |= s.take_spawned_pickups(&root, &mut pickups);
                    if changed {
                        upload_movers(&mut r, cast, &pickups);
                    }
                }
                if cut_player.is_none() {
                    if let Some(spec) = s.pending_cutscene.take() {
                        cut_player = start_script_cutscene(
                            &cli.file,
                            &spec,
                            cast,
                            Some(s),
                            &mut r,
                            &pickups,
                            Some(p),
                        );
                    }
                }
                for ev in s.pending_cam.drain(..) {
                    if let Some(g) = gc.as_mut() {
                        g.handle_event(ev);
                    }
                }
                if let Some(respawn) = s.pending_respawn.take() {
                    p.player.pos = glam::Vec3::from(respawn);
                    if let Some(yaw) = s.pending_respawn_yaw.take() {
                        p.player.facing = yaw;
                    }
                    p.player.vel_y = 0.0;
                    p.player.settle(&p.world);
                }
                // As the windowed loop does every frame: moved doors, plates and hidden
                // props change collision, and the player rides what moved under him.
                s.sync_scene(&mut r, scene, Some(&mut *p));
                if let Some(filter) = &cli.ai_trace {
                    if step_idx % 15 == 0 {
                        let fl = filter.to_ascii_lowercase();
                        for (&h, a) in &s.host.actors {
                            if a.name.to_ascii_lowercase().contains(&fl) {
                                println!(
                                    "ai-trace t={:.2}s {} (#{}): state={:?} pos=[{:.2},{:.2},{:.2}] hp={:.0}/{:.0} dead={} insight={} alert={} fwd={:.2} rounds={}",
                                    t,
                                    a.name,
                                    h,
                                    a.ai.spy_text,
                                    a.position[0],
                                    a.position[1],
                                    a.position[2],
                                    a.health,
                                    a.max_health,
                                    a.dead,
                                    a.ai.in_sight,
                                    a.ai.alert,
                                    a.ai.move_forward_speed,
                                    a.ai.fire_rounds,
                                );
                            }
                        }
                    }
                }
            }
            if let Some(g) = gc.as_mut() {
                g.step(1.0 / 60.0, p, r.look.fov);
                if let Some(s) = scripts.as_mut() {
                    let v = g.view();
                    s.host.set_camera_pose(v.eye, v.target);
                    for h in g.take_ended_path_cams() {
                        s.end_path_cam(h);
                    }
                }
            }
            // Nothing is drawn until the end, so the moving pieces' buffer writes would pile
            // up in wgpu's staging memory (~30 MB per simulated second; long runs ran the
            // owner's laptop out of memory). Flush them once a second.
            if step_idx % 60 == 59 {
                r.queue.submit([]);
                let _ = r.device.poll(wgpu::PollType::Wait);
            }
        }
        if let (Some(tr), Some(path)) = (trace, &cli.trace_player) {
            tr.write(path)?;
            println!("wrote player trace {}", path.display());
        }
        if !pickups.is_empty() {
            let all = pickups.iter().filter(|p| !p.is_shot()).count();
            println!("collected {got} of {all} pickups");
        }
        // Let the animation settle into the current motion for a moment.
        let end_keys = if steps > 0 && cut_player.is_none() {
            input_seq
                .as_ref()
                .map(|s| s.keys_at(duration, dt))
                .unwrap_or(default_keys)
        } else {
            HashSet::new()
        };
        p.step(1.0 / 60.0, intent_from_keys(&end_keys, &cam));
        block_player_by_bodies(p, scripts.as_ref());
        println!(
            "after {:.1}s: Wilbur moved {:.2} m to {:.2?}, motion {:?}, on ground {}",
            duration,
            p.player.pos.distance(start),
            p.player.pos.to_array(),
            p.motion(),
            p.player.on_ground
        );
        r.set_actor(p.actor());
        r.update_actor_vertices(&p.posed_actor());
        cam.pos = p.camera_position(cam.forward(), cli.zoom.unwrap_or(ORBIT_DISTANCE));
    }
    if let Some(s) = scripts.as_mut() {
        let mut active_music = music::game_root(&cli.file).and_then(|r| {
            music::choose_track(&r, &cli.file, cli.music.as_deref())
                .ok()
                .flatten()
        });
        if let Some((track, looped, fade_out, fade_in)) = s.pending_music.take() {
            if let Some(root) = music::game_root(&cli.file) {
                let mut none_sink = None;
                music::switch_track(
                    &mut none_sink,
                    &root,
                    &mut active_music,
                    &track,
                    looped,
                    fade_out,
                    fade_in,
                );
            }
        }
        if let Some(root) = music::game_root(&cli.file) {
            let mut changed = s.take_new_cast(&root, scene, cast);
            changed |= s.take_spawned_pickups(&root, &mut pickups);
            if changed {
                upload_movers(&mut r, cast, &pickups);
            }
        }
        s.sync_scene(&mut r, scene, play.as_mut());
        sfx.load_emitters_from_dbl(&cli.file, cam.pos.to_array());
        if cli.collision {
            r.add_debug_volumes(&sfx.emitter_debug_boxes());
            r.add_debug_lines(&campath_debug_lines(&cli.file));
        r.add_debug_lines(&navmesh_debug_lines(&cli.file));
            r.add_debug_lines(&navmesh_debug_lines(&cli.file));
        }
        drain_sfx(s, &mut sfx, cam.pos.to_array());
        println!("{}", s.summary());
        println!("{}", s.host.game_state.summary_line());
        if sfx.resolved_calls + sfx.unresolved_calls + sfx.empty_calls > 0 {
            println!(
                "sfx: {} resolved, {} unresolved, {} empty skipped ({} in banks)",
                sfx.resolved_calls,
                sfx.unresolved_calls,
                sfx.empty_calls,
                sfx.loaded_sound_count()
            );
        }
    } else if cli.collision {
        sfx.load_emitters_from_dbl(&cli.file, cam.pos.to_array());
        r.add_debug_volumes(&sfx.emitter_debug_boxes());
        r.add_debug_lines(&campath_debug_lines(&cli.file));
        r.add_debug_lines(&navmesh_debug_lines(&cli.file));
    }
    // A cutscene's MainCharacter track brings its own Wilbur, so hide the player model.
    r.actor_hidden = play.is_some() && cut_player.is_some();
    let mover_time = if cli.scripts {
        cli.walk.max(cli.time)
    } else {
        cli.walk
    };
    r.update_cast_vertices(&posed_movers(
        cast,
        &pickups,
        mover_time,
        cut_player.as_ref(),
    ));
    cam.fov = r.look.fov;
    let cut_view = cut_player.as_ref().and_then(|p| p.view());
    let cam_fly = cli
        .cam
        .as_deref()
        .is_some_and(|c| c.eq_ignore_ascii_case("fly"));
    let cam_path = cli.cam.as_deref().is_some_and(|c| c.starts_with("path:"));
    let use_gamecam = !cam_fly && play.is_some() && (cli.scripts || cam_path);
    let (eye, view_proj) = if let Some(v) = cut_view {
        let near = (cam.speed * 0.01).clamp(0.003, 0.1);
        println!(
            "cutscene cam: eye {:.2?} target {:.2?} fov {:.1}",
            v.eye, v.target, v.fov_deg
        );
        (v.eye, v.view_proj(w as f32 / h as f32, near, cam.far))
    } else if use_gamecam {
        let v = gc.as_ref().unwrap().view();
        let gap = Vec3::from(v.eye).distance(Vec3::from(v.target));
        println!(
            "gamecam: eye {:.2?} target {:.2?} ({gap:.2} m apart)",
            v.eye, v.target
        );
        let near = (cam.speed * 0.01).clamp(0.003, 0.1);
        (v.eye, v.view_proj(w as f32 / h as f32, near, cam.far))
    } else {
        (cam.pos.to_array(), cam.view_proj(w as f32 / h as f32))
    };
    r.eye = eye;
    if !cli.no_particles {
        let mut psys = particles::ParticleSystem::new(1000);
        psys.load_level(&cli.file, scene, &mut r);
        if let Some(s) = scripts.as_mut() {
            drain_particles(s, &mut psys);
            if psys.script_bound + psys.script_created > 0 {
                println!(
                    "particles: script emitters bound to level emitters {}, created {}",
                    psys.script_bound, psys.script_created
                );
            }
        }
        let sim_t = if cli.time > 0.0 {
            cli.time
        } else if cli.walk > 0.0 {
            cli.walk
        } else {
            1.0
        };
        let p_steps = ((sim_t * 60.0).round() as usize).max(1);
        for step_i in 0..p_steps {
            let (pb, pi) = psys.step(1.0 / 60.0, eye);
            if step_i + 1 == p_steps {
                r.set_particles(&pb, &pi);
            }
        }
    }
    if cli.bench_frames > 0 {
        let avg_ms = r.bench_draw(w, h, view_proj, cli.bench_frames);
        println!("bench ({} frames): {avg_ms:.3} ms/frame", cli.bench_frames);
    }
    if let Some(pick) = &cli.pick {
        let (x, y) = pick
            .split_once(',')
            .and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?)))
            .context("--pick wants X,Y")?;
        let ndc = [x / w as f32 * 2.0 - 1.0, 1.0 - y / h as f32 * 2.0];
        for hit in scene.under(view_proj, ndc).iter().take(6) {
            println!("pick: {hit}");
        }
    }
    let rgba = r.screenshot(w, h, view_proj)?;
    let file = std::fs::File::create(out).with_context(|| format!("creating {}", out.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&rgba)?;
    println!("wrote {}", out.display());
    Ok(())
}

struct WindowState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: gpu::Renderer,
    camera: Camera,
    home: Camera,
    /// Mouse captured for looking around (click to capture, Esc to release).
    captured: bool,
    keys: HashSet<KeyCode>,
    playing: bool,
    time: f32,
    last_frame: Instant,
    /// Third-person camera distance in play mode.
    orbit: f32,
}

struct App {
    cli: Cli,
    scene: Scene,
    clip: Option<usize>,
    state: Option<WindowState>,
    music: Option<music::Music>,
    music_name: Option<String>,
    sfx: sfx::SfxEngine,
    particles: particles::ParticleSystem,
    /// Play mode (levels): Wilbur and the collision world.
    play: Option<play::Play>,
    /// Free camera instead of following Wilbur.
    fly: bool,
    gamecam: gamecam::GameCamera,
    /// The level's characters and their animation clock (seconds).
    cast: Vec<cast::CastMember>,
    cast_time: f32,
    pickups: Vec<pickups::Pickup>,
    /// Pickups collected so far, by kind.
    collected: std::collections::BTreeMap<String, u32>,
    scripts: Option<scripts::ScriptRuntime>,
    cutscene: Option<cutscene::CutscenePlayer>,
    combat: combat::CombatSystem,
    /// `--send-msg` in the window: the message and the seconds left before it is sent (the
    /// scripts get a moment to run their Init first, like the screenshot path's warm-up).
    debug_msg: Option<(String, f32)>,
}

impl App {
    /// Active camera view for play mode and cutscenes.
    fn active_view(
        cutscene: Option<&cutscene::CutscenePlayer>,
        scripts_active: bool,
        fly: bool,
        play_active: bool,
        gamecam: &gamecam::GameCamera,
        cam: &Camera,
    ) -> gamecam::CamView {
        if !fly {
            if let Some(v) = cutscene.and_then(|cs| cs.view()) {
                return v;
            }
        }
        if scripts_active && !fly && play_active {
            return gamecam.view();
        }
        gamecam::CamView {
            eye: cam.pos.to_array(),
            target: (cam.pos + cam.forward()).to_array(),
            fov_deg: cam.fov,
        }
    }

    fn title(&self) -> String {
        let name = self
            .cli
            .file
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let name = match &self.music {
            Some(m) if m.is_muted() => format!("{name} — music muted (M)"),
            Some(m) => format!("{name} — ♪ {} (M mutes)", m.track),
            None => name,
        };
        let name = match &self.scripts {
            Some(sc) => format!(
                "{name} — HP {:.0}/{:.0}",
                sc.player_health, sc.player_max_health
            ),
            None => name,
        };
        if self.play.is_some() && !self.fly {
            let got: Vec<String> = self
                .collected
                .iter()
                .map(|(k, n)| {
                    let total = self.pickups.iter().filter(|p| &p.kind == k).count();
                    format!("{k} {n}/{total}")
                })
                .collect();
            let got = if got.is_empty() {
                String::new()
            } else {
                format!(" — {}", got.join(", "))
            };
            return format!(
                "{name}{got} — WASD run, Space jump/climb, click + mouse to look, F free camera"
            );
        }
        match self.clip {
            Some(c) => format!(
                "{name} — {} ({}/{})  click to look, WASD move, [ ] clips, P pause",
                self.scene.clip_names()[c],
                c + 1,
                self.scene.clip_names().len()
            ),
            None => format!("{name} — click to look around, WASD/QE move, Shift fast, Esc release"),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(self.title())
            .with_inner_size(winit::dpi::LogicalSize::new(1280.0, 760.0));
        let window = Arc::new(event_loop.create_window(attrs).expect("creating window"));
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance
            .create_surface(window.clone())
            .expect("creating surface");
        let (adapter, device, queue) =
            pollster::block_on(gpu::device_for(&instance, Some(&surface))).expect("GPU device");
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .expect("surface config");
        // Prefer an sRGB format so colours match the screenshots.
        let caps = surface.get_capabilities(&adapter);
        if let Some(f) = caps.formats.iter().find(|f| f.is_srgb()) {
            config.format = *f;
        }
        surface.configure(&device, &config);
        let mut renderer = gpu::Renderer::new(device, queue, config.format, &self.scene);
        renderer.look = level_look(&self.cli);
        renderer.show_collision = self.cli.collision;
        renderer.show_collision_tags = self.cli.collision_tags;
        renderer.add_debug_volumes(&self.sfx.emitter_debug_boxes());
        renderer.add_debug_lines(&campath_debug_lines(&self.cli.file));
        renderer.add_debug_lines(&navmesh_debug_lines(&self.cli.file));
        if !self.cli.no_particles {
            self.particles
                .load_level(&self.cli.file, &self.scene, &mut renderer);
        }
        upload_movers(&mut renderer, &self.cast, &self.pickups);
        renderer.update_cast_vertices(&posed_movers(
            &self.cast,
            &self.pickups,
            0.0,
            self.cutscene.as_ref(),
        ));
        let mut camera = Camera::frame(&self.scene, &self.cli);
        if let Some(p) = &self.play {
            renderer.set_actor(p.actor());
            renderer.update_actor_vertices(&p.posed_actor());
            camera.yaw = p.player.facing;
            camera.pitch = ORBIT_PITCH;
        }
        self.state = Some(WindowState {
            window,
            surface,
            config,
            renderer,
            camera,
            home: camera,
            captured: false,
            keys: HashSet::new(),
            playing: true,
            time: self.cli.time,
            last_frame: Instant::now(),
            orbit: self.cli.zoom.unwrap_or(ORBIT_DISTANCE),
        });
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let title = self.title();
        let Some(s) = self.state.as_mut() else { return };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                s.config.width = size.width.max(1);
                s.config.height = size.height.max(1);
                s.surface.configure(&s.renderer.device, &s.config);
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } if !s.captured => {
                // Lock the cursor in place (fall back to confining it) and hide it.
                let grabbed = s
                    .window
                    .set_cursor_grab(CursorGrabMode::Locked)
                    .or_else(|_| s.window.set_cursor_grab(CursorGrabMode::Confined));
                if grabbed.is_ok() {
                    s.window.set_cursor_visible(false);
                    s.captured = true;
                }
            }
            WindowEvent::Focused(false) => {
                release(s);
                s.keys.clear();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let d = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                if self.play.is_some() && !self.fly {
                    s.orbit = (s.orbit * 0.9f32.powf(d)).clamp(1.0, 12.0);
                } else {
                    s.camera.speed = (s.camera.speed * 1.15f32.powf(d)).clamp(0.01, 1000.0);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else {
                    return;
                };
                if event.state == ElementState::Released {
                    s.keys.remove(&code);
                    return;
                }
                s.keys.insert(code);
                if event.repeat {
                    return;
                }
                match code {
                    KeyCode::Escape if s.captured => release(s),
                    KeyCode::Escape => event_loop.exit(),
                    KeyCode::KeyR => match self.play.as_mut() {
                        Some(p) if !self.fly => p.player.respawn(),
                        _ => s.camera = s.home,
                    },
                    KeyCode::KeyB => {
                        if let Some(p) = &self.play {
                            s.camera.yaw = p.player.facing;
                            s.camera.pitch = ORBIT_PITCH;
                            self.gamecam.recenter_behind(p.player.facing);
                        }
                    }
                    KeyCode::KeyF if self.play.is_some() => self.fly = !self.fly,
                    KeyCode::Enter if self.cutscene.is_some() => {
                        skip_active_cutscene(
                            &mut self.cutscene,
                            &mut self.cast,
                            CutHost {
                                scripts: self.scripts.as_mut(),
                                sfx: None,
                                particles: if self.cli.no_particles {
                                    None
                                } else {
                                    Some(&mut self.particles)
                                },
                            },
                            &mut s.renderer,
                            &self.pickups,
                        );
                    }
                    KeyCode::KeyP => s.playing = !s.playing,
                    KeyCode::KeyC => s.renderer.show_collision = !s.renderer.show_collision,
                    KeyCode::KeyT => {
                        s.renderer.show_collision_tags = !s.renderer.show_collision_tags;
                    }
                    KeyCode::KeyL => {
                        if let Some(sc) = self.scripts.as_mut() {
                            let pos = self
                                .play
                                .as_ref()
                                .map(|p| p.player.pos.to_array())
                                .unwrap_or_else(|| s.camera.pos.to_array());
                            let force = s.keys.contains(&KeyCode::ShiftLeft)
                                || s.keys.contains(&KeyCode::ShiftRight);
                            sc.fire_nearest_warp(pos, force);
                        }
                    }
                    KeyCode::KeyI => {
                        if let (Some(sc), Some(p)) = (self.scripts.as_mut(), self.play.as_ref()) {
                            sc.interact_nearest(p.player.pos.to_array());
                        }
                    }
                    KeyCode::KeyG => {
                        if let Some(sc) = self.scripts.as_ref() {
                            let pos = self
                                .play
                                .as_ref()
                                .map(|p| p.player.pos.to_array())
                                .unwrap_or_else(|| s.camera.pos.to_array());
                            sc.dump_debug_state(pos);
                        }
                    }
                    KeyCode::F7 => {
                        if let Some(sc) = self.scripts.as_ref() {
                            println!("{}", sc.host.game_state.dump());
                        }
                    }
                    // The window title follows on the next redraw.
                    KeyCode::KeyM => {
                        if let Some(m) = &self.music {
                            m.toggle_mute();
                        }
                        let listener = self
                            .state
                            .as_ref()
                            .map(|st| st.camera.pos.to_array())
                            .unwrap_or([0.0; 3]);
                        self.sfx.set_muted(!self.sfx.muted, listener);
                    }
                    KeyCode::BracketRight | KeyCode::BracketLeft => {
                        let n = self.scene.clip_names().len();
                        if let Some(c) = self.clip.filter(|_| n > 0) {
                            let next = if code == KeyCode::BracketRight {
                                (c + 1) % n
                            } else {
                                (c + n - 1) % n
                            };
                            // The window title follows on the next redraw.
                            self.clip = Some(next);
                            s.time = 0.0;
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                // Cap the step so a stall (e.g. dragging the window) doesn't jump the camera.
                let dt = now.duration_since(s.last_frame).as_secs_f32().min(0.1);
                s.last_frame = now;
                if let Some(sc) = &mut self.scripts {
                    let ppos = if !self.fly {
                        self.play.as_ref().map(|p| p.player.pos.to_array())
                    } else {
                        Some(s.camera.pos.to_array())
                    };
                    sc.step(dt, ppos, &mut self.cast);
                    if let Some((msg, left)) = &mut self.debug_msg {
                        *left -= dt;
                        if *left <= 0.0 {
                            println!("debug: sending {msg:?} to all");
                            sc.send_debug_message(msg);
                            self.debug_msg = None;
                        }
                    }
                    for ev in sc.pending_cam.drain(..) {
                        self.gamecam.handle_event(ev);
                    }
                    if let Some((track, looped, fade_out, fade_in)) = sc.pending_music.take() {
                        if let Some(root) = music::game_root(&self.cli.file) {
                            music::switch_track(
                                &mut self.music,
                                &root,
                                &mut self.music_name,
                                &track,
                                looped,
                                fade_out,
                                fade_in,
                            );
                        }
                    }
                    if let Some(root) = music::game_root(&self.cli.file) {
                        let mut changed = sc.take_new_cast(&root, &self.scene, &mut self.cast);
                        changed |= sc.take_spawned_pickups(&root, &mut self.pickups);
                        if changed {
                            upload_movers(&mut s.renderer, &self.cast, &self.pickups);
                        }
                    }
                    sc.sync_scene(&mut s.renderer, &self.scene, self.play.as_mut());
                    let listener = if !self.fly {
                        self.play
                            .as_ref()
                            .map(|p| p.player.pos.to_array())
                            .unwrap_or_else(|| s.camera.pos.to_array())
                    } else {
                        s.camera.pos.to_array()
                    };
                    drain_sfx(sc, &mut self.sfx, listener);
                    if !self.cli.no_particles {
                        drain_particles(sc, &mut self.particles);
                    }
                    self.sfx.update_listener(listener);
                    if let Some((target_level, warp_point)) = sc.pending_warp.take() {
                        if let Some(next_dbl) =
                            scripts::ScriptRuntime::resolve_level_dbl(&self.cli.file, &target_level)
                        {
                            println!(
                                "level transition -> {} ({})",
                                target_level,
                                next_dbl.display()
                            );
                            self.cli.file = next_dbl;
                            self.cli.at = warp_point;
                            if let Ok((ns, np, nc, npk, nsc)) =
                                load_level_bundle(&self.cli, self.scripts.as_ref())
                            {
                                let mut renderer = gpu::Renderer::new(
                                    s.renderer.device.clone(),
                                    s.renderer.queue.clone(),
                                    s.renderer.format,
                                    &ns,
                                );
                                renderer.look = level_look(&self.cli);
                                renderer.show_collision = s.renderer.show_collision;
                                renderer.show_collision_tags = s.renderer.show_collision_tags;
                                upload_movers(&mut renderer, &nc, &npk);
                                if let Some(p) = &np {
                                    renderer.set_actor(p.actor());
                                    renderer.update_actor_vertices(&p.posed_actor());
                                }
                                s.renderer = renderer;
                                self.scene = ns;
                                self.play = np;
                                self.cast = nc;
                                self.pickups = npk;
                                self.scripts = nsc;
                                self.music = start_music(&self.cli);
                                self.music_name = self.music.as_ref().map(|m| m.track.clone());
                                self.sfx = sfx::SfxEngine::load(
                                    music::game_root(&self.cli.file).as_deref(),
                                    music::level_name(&self.cli.file).as_deref(),
                                    false,
                                );
                                let lpos = self
                                    .play
                                    .as_ref()
                                    .map(|p| p.player.pos.to_array())
                                    .unwrap_or([0.0; 3]);
                                self.sfx.load_emitters_from_dbl(&self.cli.file, lpos);
                                s.renderer
                                    .add_debug_volumes(&self.sfx.emitter_debug_boxes());
                                s.renderer
                                    .add_debug_lines(&campath_debug_lines(&self.cli.file));
                                s.renderer
                                    .add_debug_lines(&navmesh_debug_lines(&self.cli.file));
                                if !self.cli.no_particles {
                                    self.particles.load_level(
                                        &self.cli.file,
                                        &self.scene,
                                        &mut s.renderer,
                                    );
                                }
                                self.collected.clear();
                                self.combat = combat::CombatSystem::default();
                            }
                        }
                    }
                }
                if self.cutscene.is_none() {
                    if let Some(spec) = self
                        .scripts
                        .as_mut()
                        .and_then(|sc| sc.pending_cutscene.take())
                    {
                        self.cutscene = start_script_cutscene(
                            &self.cli.file,
                            &spec,
                            &mut self.cast,
                            self.scripts.as_mut(),
                            &mut s.renderer,
                            &self.pickups,
                            self.play.as_ref(),
                        );
                    }
                }
                step_active_cutscene(
                    &mut self.cutscene,
                    dt,
                    &mut self.cast,
                    CutHost {
                        scripts: self.scripts.as_mut(),
                        sfx: Some(&mut self.sfx),
                        particles: if self.cli.no_particles {
                            None
                        } else {
                            Some(&mut self.particles)
                        },
                    },
                    &mut s.renderer,
                    &self.pickups,
                );
                if let Some(p) = self.play.as_mut() {
                    place_after_cutscene(p, self.scripts.as_mut());
                }
                if !self.cast.is_empty() || !self.pickups.is_empty() {
                    self.cast_time += dt;
                    s.renderer.update_cast_vertices(&posed_movers(
                        &self.cast,
                        &self.pickups,
                        self.cast_time,
                        self.cutscene.as_ref(),
                    ));
                }
                match self.play.as_mut() {
                    Some(p) if !self.fly => {
                        if let Some(sc) = self.scripts.as_mut() {
                            sc.sync_player_gadgets(&mut p.player);
                        }
                        let intent = if self.cutscene.is_some() || self.gamecam.in_cutscene() {
                            player::Intent::default()
                        } else {
                            intent_from_keys(&s.keys, &s.camera)
                        };
                        p.step(dt, intent);
                        block_player_by_bodies(p, self.scripts.as_ref());
                        let targets = self
                            .scripts
                            .as_ref()
                            .map(|sc| sc.collect_hit_targets(&self.scene))
                            .unwrap_or_default();
                        if let Some(fire) = p.player.take_fired() {
                            let owner = self
                                .scripts
                                .as_ref()
                                .map_or(0, |sc| sc.host.avatar_handle);
                            let upgraded = self
                                .scripts
                                .as_ref()
                                .is_some_and(|sc| sc.host.game_state.cball_upgraded);
                            self.combat.fire_aimed(
                                fire,
                                owner,
                                upgraded,
                                &targets,
                                &p.world,
                                p.player.target_locked,
                            );
                            if let Some(sc) = self.scripts.as_mut() {
                                sc.host.perception_munition_fired(owner);
                            }
                        }
                        if let Some(sc) = self.scripts.as_mut() {
                            sc.drain_ai_attacks(&mut self.combat);
                        }
                        let hits = self.combat.step(dt, &p.world, &targets);
                        pickups::show_shots(&mut self.pickups, self.combat.shots());
                        if !hits.is_empty() {
                            if let Some(sc) = self.scripts.as_mut() {
                                sc.apply_combat_hits(&hits);
                            }
                        }
                        for (ni, base, cur) in p.moved_nodes.drain(..) {
                            s.renderer
                                .set_node_transform(ni, &self.scene, base, cur, [0.0; 3]);
                        }
                        pickups::attract(&mut self.pickups, p.player.pos, dt);
                        for got in pickups::collect(&mut self.pickups, p.player.pos) {
                            println!("collected pickup: {got}");
                            if let Some(sc) = self.scripts.as_mut() {
                                sc.on_pickup_collected(&got);
                            }
                            let kind = got.kind;
                            let n = self.collected.entry(kind.clone()).or_default();
                            *n += got.amount as u32;
                            let left = self
                                .pickups
                                .iter()
                                .filter(|q| q.kind == kind && !q.taken)
                                .count();
                            println!("picked up {kind}: {n} ({left} left)");
                        }
                        // A cutscene's MainCharacter track brings its own Wilbur.
                        s.renderer.actor_hidden = self.cutscene.is_some();
                        if !s.renderer.actor_hidden {
                            s.renderer.update_actor_vertices(&p.posed_actor());
                        }
                        // Arrow keys orbit the game camera with a 2.5 s manual hold timer.
                        let mut dyaw = 0.0f32;
                        let mut dpitch = 0.0f32;
                        if s.keys.contains(&KeyCode::ArrowLeft) {
                            dyaw -= ORBIT_TURN_RATE * dt;
                        }
                        if s.keys.contains(&KeyCode::ArrowRight) {
                            dyaw += ORBIT_TURN_RATE * dt;
                        }
                        if s.keys.contains(&KeyCode::ArrowUp) {
                            dpitch += ORBIT_TURN_RATE * dt;
                        }
                        if s.keys.contains(&KeyCode::ArrowDown) {
                            dpitch -= ORBIT_TURN_RATE * dt;
                        }
                        if dyaw != 0.0 || dpitch != 0.0 {
                            s.camera.yaw += dyaw;
                            s.camera.pitch = (s.camera.pitch + dpitch).clamp(ORBIT_PITCH_RANGE.0, ORBIT_PITCH_RANGE.1);
                            self.gamecam.apply_manual_orbit(dyaw, dpitch, 2.5);
                        } else {
                            self.gamecam.yaw = s.camera.yaw;
                            self.gamecam.pitch = s.camera.pitch;
                        }
                        s.camera.pitch = s.camera.pitch.clamp(ORBIT_PITCH_RANGE.0, ORBIT_PITCH_RANGE.1);
                        s.camera.pos = p.camera_position(s.camera.forward(), s.orbit);
                        self.gamecam.step(dt, p, s.renderer.look.fov);
                        if let Some(sc) = &mut self.scripts {
                            let v = self.gamecam.view();
                            sc.host.set_camera_pose(v.eye, v.target);
                            for h in self.gamecam.take_ended_path_cams() {
                                sc.end_path_cam(h);
                            }
                        }
                    }
                    _ => s.camera.fly(&s.keys, dt),
                }
                if let Some(c) = self.clip {
                    if s.playing {
                        s.time += dt * TICKS_PER_SECOND;
                    }
                    let end = self.scene.clip_end(c).max(1.0);
                    if s.time > end {
                        s.time %= end;
                    }
                    s.renderer
                        .update_vertices(&self.scene.posed_vertices(Some(c), s.time));
                }
                let aspect = s.config.width as f32 / s.config.height as f32;
                s.camera.fov = s.renderer.look.fov;
                let near = (s.camera.speed * 0.01).clamp(0.003, 0.1);
                let far = s.camera.far;
                let view_cam = Self::active_view(
                    self.cutscene.as_ref(),
                    self.scripts.is_some(),
                    self.fly,
                    self.play.is_some(),
                    &self.gamecam,
                    &s.camera,
                );
                if !self.cli.no_particles {
                    let (pb, pi) = self.particles.step(dt, view_cam.eye);
                    s.renderer.set_particles(&pb, &pi);
                }
                match s.surface.get_current_texture() {
                    Ok(frame) => {
                        let view = frame.texture.create_view(&Default::default());
                        s.renderer.eye = view_cam.eye;
                        s.renderer.frame_dt = Some(dt);
                        s.renderer.draw(
                            &view,
                            s.config.width,
                            s.config.height,
                            view_cam.view_proj(aspect, near, far),
                        );
                        frame.present();
                    }
                    Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                        s.surface.configure(&s.renderer.device, &s.config);
                    }
                    Err(e) => eprintln!("surface error: {e}"),
                }
                if s.window.title() != title {
                    s.window.set_title(&title);
                }
            }
            _ => {}
        }
    }

    /// Raw mouse motion: used for looking while the cursor is captured (it does not stop at
    /// the screen edge the way cursor positions do).
    fn device_event(&mut self, _event_loop: &ActiveEventLoop, _id: DeviceId, event: DeviceEvent) {
        if let (Some(s), DeviceEvent::MouseMotion { delta: (dx, dy) }) =
            (self.state.as_mut(), event)
        {
            if s.captured {
                s.camera.look(dx as f32, dy as f32);
            }
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(s) = &self.state {
            s.window.request_redraw();
        }
    }
}

/// Gives the mouse back to the system.
fn release(s: &mut WindowState) {
    if s.captured {
        let _ = s.window.set_cursor_grab(CursorGrabMode::None);
        s.window.set_cursor_visible(true);
        s.captured = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam() -> Camera {
        Camera {
            pos: Vec3::ZERO,
            yaw: 0.3,
            pitch: 0.2,
            speed: 2.0,
            far: 100.0,
            fov: 60.0,
        }
    }

    /// Screen-right as the view matrix sees it (camera-space +X mapped back to world).
    fn screen_right(c: &Camera) -> Vec3 {
        let view = Mat4::look_at_rh(c.pos, c.pos + c.forward(), Vec3::Y);
        view.inverse().transform_vector3(Vec3::X).normalize()
    }

    #[test]
    fn right_vector_matches_the_screen() {
        let c = cam();
        assert!(c.right().dot(screen_right(&c)) > 0.99);
    }

    #[test]
    fn mouse_right_looks_right_and_mouse_up_looks_up() {
        let before = cam();
        let mut c = before;
        c.look(40.0, 0.0);
        assert!(
            c.forward().dot(screen_right(&before)) > 0.0,
            "turned toward screen-right"
        );
        let mut c = before;
        c.look(0.0, -40.0); // mouse moved up
        assert!(c.forward().y > before.forward().y, "looked up");
        let mut c = before;
        c.look(0.0, -1.0e6);
        assert!((c.pitch + PITCH_LIMIT).abs() < 1e-6, "pitch is clamped");
    }

    #[test]
    fn w_moves_where_you_look_and_d_strafes_right() {
        let mut c = cam();
        let keys: HashSet<KeyCode> = [KeyCode::KeyW].into();
        c.fly(&keys, 0.5);
        assert!((c.pos - cam().forward() * 1.0).length() < 1e-5);
        let mut c = cam();
        let keys: HashSet<KeyCode> = [KeyCode::KeyD].into();
        c.fly(&keys, 1.0);
        assert!(c.pos.dot(screen_right(&cam())) > 1.9);
        assert!(c.pos.y.abs() < 1e-6, "strafing stays level");
    }
}
