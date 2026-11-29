//! Real-time viewer for Meet the Robinsons models, levels and animations.
//!
//! Controls: left-drag orbit · scroll zoom · W/A/S/D/Q/E move · [ ] previous/next clip ·
//! space pause · R reset camera · Esc quit.

mod gpu;
mod scene;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::Parser;
use glam::{Mat4, Vec3};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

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
    /// Camera distance as a multiple of the model's size
    #[arg(long, default_value_t = 1.6)]
    zoom: f32,
}

/// Orbit camera around a target. The data is Y-up and reads correctly in a right-handed
/// view: with left-handed matrices, Wilbur's shirt logo comes out mirrored relative to
/// its texture.
#[derive(Clone, Copy)]
struct Camera {
    target: Vec3,
    yaw: f32,
    pitch: f32,
    distance: f32,
    radius: f32,
}

impl Camera {
    fn frame(scene: &Scene, cli: &Cli) -> Self {
        let (lo, hi) = scene.bounds;
        let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
        let radius = ((hi - lo).length() / 2.0).max(0.01);
        Camera {
            target: (lo + hi) / 2.0,
            yaw: cli.yaw.to_radians(),
            pitch: cli.pitch.to_radians(),
            distance: radius * cli.zoom,
            radius,
        }
    }

    fn forward(&self) -> Vec3 {
        Vec3::new(
            self.pitch.cos() * self.yaw.sin(),
            -self.pitch.sin(),
            self.pitch.cos() * self.yaw.cos(),
        )
    }

    fn view_proj(&self, aspect: f32) -> Mat4 {
        let eye = self.target - self.forward() * self.distance;
        let near = (self.distance * 0.01).max(0.001);
        let far = self.distance + self.radius * 4.0;
        Mat4::perspective_rh(50f32.to_radians(), aspect, near, far)
            * Mat4::look_at_rh(eye, self.target, Vec3::Y)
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

    let event_loop = EventLoop::new()?;
    let mut app = App {
        cli,
        scene,
        clip,
        state: None,
    };
    event_loop.run_app(&mut app)?;
    Ok(())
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
    dragging: bool,
    last_cursor: Option<(f64, f64)>,
    playing: bool,
    time: f32,
    last_frame: Instant,
}

struct App {
    cli: Cli,
    scene: Scene,
    clip: Option<usize>,
    state: Option<WindowState>,
}

impl App {
    fn title(&self) -> String {
        let name = self
            .cli
            .file
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        match self.clip {
            Some(c) => format!(
                "{name} — {} ({}/{})  [ ] clips, space pause",
                self.scene.clip_names()[c],
                c + 1,
                self.scene.clip_names().len()
            ),
            None => format!("{name} — drag to orbit, scroll to zoom, WASD/QE to move"),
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
            dragging: false,
            last_cursor: None,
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
                state,
                button: MouseButton::Left,
                ..
            } => {
                s.dragging = state == ElementState::Pressed;
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let (true, Some((x, y))) = (s.dragging, s.last_cursor) {
                    s.camera.yaw += ((position.x - x) * 0.008) as f32;
                    s.camera.pitch =
                        (s.camera.pitch + ((position.y - y) * 0.008) as f32).clamp(-1.5, 1.5);
                }
                s.last_cursor = Some((position.x, position.y));
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let d = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                s.camera.distance =
                    (s.camera.distance * 0.9f32.powf(d)).max(s.camera.radius * 0.02);
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let step = s.camera.distance * 0.08;
                let fwd = s.camera.forward();
                let right = Vec3::Y.cross(fwd).normalize_or_zero();
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) => event_loop.exit(),
                    PhysicalKey::Code(KeyCode::KeyW) => s.camera.target += fwd * step,
                    PhysicalKey::Code(KeyCode::KeyS) => s.camera.target -= fwd * step,
                    PhysicalKey::Code(KeyCode::KeyD) => s.camera.target += right * step,
                    PhysicalKey::Code(KeyCode::KeyA) => s.camera.target -= right * step,
                    PhysicalKey::Code(KeyCode::KeyE) => s.camera.target.y += step,
                    PhysicalKey::Code(KeyCode::KeyQ) => s.camera.target.y -= step,
                    PhysicalKey::Code(KeyCode::KeyR) => s.camera = s.home,
                    PhysicalKey::Code(KeyCode::Space) => s.playing = !s.playing,
                    PhysicalKey::Code(KeyCode::BracketRight | KeyCode::BracketLeft) => {
                        let n = self.scene.clip_names().len();
                        if let Some(c) = self.clip.filter(|_| n > 0) {
                            let next =
                                if event.physical_key == PhysicalKey::Code(KeyCode::BracketRight) {
                                    (c + 1) % n
                                } else {
                                    (c + n - 1) % n
                                };
                            // The window title follows on the next redraw.
                            self.clip = Some(next);
                            s.time = 0.0;
                            return;
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt = now.duration_since(s.last_frame).as_secs_f32();
                s.last_frame = now;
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

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(s) = &self.state {
            s.window.request_redraw();
        }
    }
}
