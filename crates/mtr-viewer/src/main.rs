//! Real-time viewer for Meet the Robinsons models, levels and animations.
//!
//! Controls (first person): click the window to capture the mouse, then move the mouse to
//! look around · W/A/S/D move · E/Q up/down · Shift faster · scroll changes speed ·
//! [ ] previous/next clip · P pause · M mute music · R reset camera · Esc releases the
//! mouse, again to quit. Levels play their own music track.

mod gpu;
mod music;
mod scene;

use std::collections::HashSet;
use std::path::PathBuf;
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

#[derive(Parser)]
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
    /// Centre the camera on the scene node with this name (levels default to Start_Position)
    #[arg(long)]
    at: Option<String>,
    /// Music track from music.hog (e.g. FRANKIE), or "none". Levels default to their own track.
    #[arg(long)]
    music: Option<String>,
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
        let wanted = cli.at.as_deref().unwrap_or("Start_Position");
        let node = scene
            .node_positions
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(wanted))
            .map(|(_, p)| Vec3::from(*p));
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
        Mat4::perspective_rh(60f32.to_radians(), aspect, near, self.far)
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
    let scene = Scene::load(&dbl, mdb.as_deref(), cli.filter.as_deref())?;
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

    if let Some(out) = &cli.screenshot {
        return screenshot(&scene, &cli, clip, out);
    }

    let music = start_music(&cli);
    let event_loop = EventLoop::new()?;
    let mut app = App {
        cli,
        scene,
        clip,
        state: None,
        music,
    };
    event_loop.run_app(&mut app)?;
    Ok(())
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

fn screenshot(scene: &Scene, cli: &Cli, clip: Option<usize>, out: &PathBuf) -> Result<()> {
    let (w, h) = parse_size(&cli.size)?;
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let (_adapter, device, queue) = pollster::block_on(gpu::device_for(&instance, None))?;
    let mut r = gpu::Renderer::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb, scene);
    r.update_vertices(&scene.posed_vertices(clip, cli.time));
    let cam = Camera::frame(scene, cli);
    let rgba = r.screenshot(w, h, cam.view_proj(w as f32 / h as f32))?;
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
}

struct App {
    cli: Cli,
    scene: Scene,
    clip: Option<usize>,
    state: Option<WindowState>,
    music: Option<music::Music>,
}

impl App {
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
        let renderer = gpu::Renderer::new(device, queue, config.format, &self.scene);
        let camera = Camera::frame(&self.scene, &self.cli);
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
                s.camera.speed = (s.camera.speed * 1.15f32.powf(d)).clamp(0.01, 1000.0);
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
                    KeyCode::KeyR => s.camera = s.home,
                    KeyCode::KeyP => s.playing = !s.playing,
                    // The window title follows on the next redraw.
                    KeyCode::KeyM => {
                        if let Some(m) = &self.music {
                            m.toggle_mute();
                        }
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
                s.camera.fly(&s.keys, dt);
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
                match s.surface.get_current_texture() {
                    Ok(frame) => {
                        let view = frame.texture.create_view(&Default::default());
                        let aspect = s.config.width as f32 / s.config.height as f32;
                        s.renderer.draw(
                            &view,
                            s.config.width,
                            s.config.height,
                            s.camera.view_proj(aspect),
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
