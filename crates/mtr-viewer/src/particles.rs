//! Runtime particle system: loads `data_dx/particles/*.dbl`, simulates particles
//! on the CPU, and emits instanced billboard batches for `gpu::Renderer`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use bytemuck::{Pod, Zeroable};
use mtr_formats::ap::ApFile;
use mtr_formats::dbl::Dbl;
use mtr_formats::light::{parse_locators, LOCATOR_CHUNK};
use mtr_formats::particle::{parse_bundle, Curve4, EmitterRecord, ParticleBundle};
use mtr_formats::texture::TextureSet;
use mtr_formats::worlddb::WorldDatabase;

use crate::gpu::Renderer;
use crate::music;
use crate::scene::{Image, Scene};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct ParticleInstance {
    pub pos: [f32; 3],
    pub size: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Clone, Copy)]
pub struct ParticleBatch {
    pub bind_group: usize,
    pub additive: bool,
    pub first_instance: u32,
    pub instance_count: u32,
}

struct LoadedFile {
    bundle: ParticleBundle,
    tex_base: usize,
    tex_count: usize,
}

#[derive(Clone)]
struct ResolvedEmitter {
    emitter: EmitterRecord,
    tex_base: usize,
    tex_count: usize,
    spawn_count: u16,
    delay: f32,
}

struct ActiveEmitter {
    name: String,
    script_handle: Option<u32>,
    pos: [f32; 3],
    emitters: Vec<ResolvedEmitter>,
    emit_interval: f32,
    fade_dist: f32,
    cull_dist: f32,
    timer: f32,
    elapsed: f32,
    active: bool,
    one_shot: bool,
    sub_fired: Vec<bool>,
}

struct LiveParticle {
    pos: [f32; 3],
    vel: [f32; 3],
    gravity: f32,
    age: f32,
    lifetime: f32,
    base_size: (f32, f32),
    size_x_curve: Curve4,
    size_y_curve: Curve4,
    color_curve: Curve4,
    alpha_curve: Curve4,
    color1: [f32; 3],
    color2: [f32; 3],
    bind_group: usize,
    additive: bool,
    dist_alpha: f32,
}

pub struct ParticleSystem {
    files: Vec<LoadedFile>,
    /// Lowercase `0x64` system name -> `(file_idx, system_idx)`.
    systems_by_name: HashMap<String, (usize, usize)>,
    /// Lowercase `0x66` effect name -> `(file_idx, effect_idx)`.
    effects_by_name: HashMap<String, (usize, usize)>,
    active_emitters: Vec<ActiveEmitter>,
    particles: Vec<LiveParticle>,
    max_particles: usize,
    /// Script emitters bound to an existing `.AP` level emitter / newly created (for logs).
    pub script_bound: usize,
    pub script_created: usize,
    rng_state: u32,
}

impl ParticleSystem {
    pub fn new(max_particles: usize) -> Self {
        Self {
            files: Vec::new(),
            systems_by_name: HashMap::new(),
            effects_by_name: HashMap::new(),
            active_emitters: Vec::new(),
            particles: Vec::new(),
            max_particles: max_particles.max(1),
            script_bound: 0,
            script_created: 0,
            rng_state: 0x1234_5678,
        }
    }

    pub fn set_max_particles(&mut self, max_particles: usize) {
        self.max_particles = max_particles.max(1);
    }

    /// Load a particle `.dbl` file and upload its `0x82` textures to the GPU.
    pub fn load_dbl(&mut self, path: &Path, renderer: &mut Renderer) -> bool {
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        let Ok(dbl) = Dbl::parse(&bytes) else {
            return false;
        };
        let Ok(bundle) = parse_bundle(&dbl) else {
            return false;
        };

        let mut images = Vec::new();
        for c in &dbl.chunks {
            if c.kind == 0x0082 {
                if let Ok(set) = TextureSet::parse(c.data) {
                    for tex in &set.textures {
                        if let Ok(rgba) = set.decode_rgba(tex) {
                            images.push(Image {
                                width: tex.width,
                                height: tex.height,
                                rgba,
                            });
                        } else {
                            images.push(Image {
                                width: 1,
                                height: 1,
                                rgba: vec![255, 255, 255, 0],
                            });
                        }
                    }
                }
            }
        }
        let tex_count = images.len();
        let tex_base = if images.is_empty() {
            0
        } else {
            renderer.upload_images(&images)
        };

        let file_idx = self.files.len();
        for (i, sys) in bundle.systems.iter().enumerate() {
            if !sys.name.is_empty() {
                self.systems_by_name
                    .entry(sys.name.to_ascii_lowercase())
                    .or_insert((file_idx, i));
            }
        }
        for (i, fx) in bundle.effects.iter().enumerate() {
            if !fx.name.is_empty() {
                self.effects_by_name
                    .entry(fx.name.to_ascii_lowercase())
                    .or_insert((file_idx, i));
            }
        }

        self.files.push(LoadedFile {
            bundle,
            tex_base,
            tex_count,
        });
        true
    }

    /// Load `<game>/data_dx/particles/universal.dbl`, `<level>.dbl`, and any `particlesN`
    /// files listed in `WorldDatabase.txt`.
    pub fn load_for_level(
        &mut self,
        game_root: &Path,
        level: &str,
        extra_files: &[String],
        renderer: &mut Renderer,
    ) {
        let pdir = game_root.join("data_dx/particles");
        self.load_dbl(&pdir.join(format!("{level}.dbl")), renderer);
        for extra in extra_files {
            let fname = format!("{}.dbl", extra.trim().to_ascii_lowercase());
            self.load_dbl(&pdir.join(fname), renderer);
        }
        self.load_dbl(&pdir.join("universal.dbl"), renderer);
    }

    /// Load particle banks and spawn `.AP` level emitters at their `0x60`/`0x201` positions.
    pub fn load_level(&mut self, dbl_path: &Path, scene: &Scene, renderer: &mut Renderer) {
        self.files.clear();
        self.systems_by_name.clear();
        self.effects_by_name.clear();
        self.active_emitters.clear();
        self.particles.clear();
        self.script_bound = 0;
        self.script_created = 0;

        let Some(root) = music::game_root(dbl_path) else {
            return;
        };
        let Some(level) = music::level_name(dbl_path) else {
            return;
        };

        let mut extra_files = Vec::new();
        let mut max_p = 1000usize;
        let wdb_path = root.join("data/WorldDatabase.txt");
        if let Ok(text) = fs::read_to_string(&wdb_path) {
            let db = WorldDatabase::parse(&text);
            if let Some(m) = db
                .get(&level, "maxparticles")
                .and_then(|v| v.trim().parse().ok())
            {
                max_p = m;
            }
            for idx in 1..=8 {
                if let Some(val) = db.get(&level, &format!("particles{idx}")) {
                    extra_files.push(val.trim().to_string());
                }
            }
        }
        self.set_max_particles(max_p);
        self.load_for_level(&root, &level, &extra_files, renderer);

        let ap_path = dbl_path.with_extension("AP");
        let Ok(ap_text) = fs::read_to_string(&ap_path) else {
            return;
        };
        let Ok(ap) = ApFile::parse(&ap_text) else {
            return;
        };

        let mut positions: HashMap<String, [f32; 3]> = HashMap::new();
        for (name, pos, _) in &scene.node_positions {
            positions.entry(name.to_ascii_lowercase()).or_insert(*pos);
        }
        if let Ok(bytes) = fs::read(dbl_path) {
            if let Ok(dbl) = Dbl::parse(&bytes) {
                for c in &dbl.chunks {
                    if c.kind == LOCATOR_CHUNK {
                        if let Ok(locs) = parse_locators(c.data) {
                            for l in locs {
                                positions
                                    .entry(l.name.to_ascii_lowercase())
                                    .or_insert(l.position);
                            }
                        }
                    }
                }
            }
        }

        let mut spawned = 0usize;
        for sec in &ap.sections {
            let Some(em_name) = sec.get("emitter_name") else {
                continue;
            };
            let em_trim = em_name.trim();
            if em_trim.is_empty() || em_trim.eq_ignore_ascii_case("none") {
                continue;
            }
            let Some(&pos) = positions.get(&sec.name.to_ascii_lowercase()) else {
                continue;
            };
            let lod_override = sec
                .get("LOD2RadiusOverride")
                .and_then(|v| v.trim().parse::<f32>().ok());
            // `emittercontroller.sx` deactivates the emitter at start when
            // `ai/initialState = Off` (169 / 395 `.AP` emitter sections); no section has an
            // `active` key.
            let active = !sec
                .get("ai/initialState")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("off"));
            if self.add_emitter(&sec.name, em_trim, pos, lod_override, active) {
                spawned += 1;
            }
        }
        if spawned > 0 {
            println!(
                "particles: {spawned} level emitters loaded (max {max_p}, {} textures)",
                self.files.iter().map(|f| f.tex_count).sum::<usize>()
            );
        }
    }

    fn resolve_effect_emitters(&self, name: &str) -> Option<(Vec<ResolvedEmitter>, f32, f32, f32)> {
        let key = name.trim().to_ascii_lowercase();
        if let Some(&(fi, si)) = self.systems_by_name.get(&key) {
            let file = &self.files[fi];
            let sys = &file.bundle.systems[si];
            let fx = file.bundle.effects.get(sys.effect_index as usize)?;
            let mut out = Vec::with_capacity(fx.entries.len());
            for sub in &fx.entries {
                if let Some(em) = file.bundle.emitters.get(sub.emitter_index as usize) {
                    out.push(ResolvedEmitter {
                        emitter: em.clone(),
                        tex_base: file.tex_base,
                        tex_count: file.tex_count,
                        spawn_count: sub.spawn_count.max(1),
                        delay: sub.delay,
                    });
                }
            }
            let interval = if sys.emit_interval > 0.005 {
                sys.emit_interval
            } else {
                0.1
            };
            return Some((out, interval, sys.fade_dist, sys.cull_dist));
        }

        if let Some(&(fi, ei)) = self.effects_by_name.get(&key) {
            let file = &self.files[fi];
            let fx = &file.bundle.effects[ei];
            let mut out = Vec::with_capacity(fx.entries.len());
            for sub in &fx.entries {
                if let Some(em) = file.bundle.emitters.get(sub.emitter_index as usize) {
                    out.push(ResolvedEmitter {
                        emitter: em.clone(),
                        tex_base: file.tex_base,
                        tex_count: file.tex_count,
                        spawn_count: sub.spawn_count.max(1),
                        delay: sub.delay,
                    });
                }
            }
            return Some((out, 0.1, 10000.0, 10000.0));
        }
        None
    }

    /// Add a persistent level/actor emitter (e.g. from `.AP` `emittercontroller` or `.cut`).
    pub fn add_emitter(
        &mut self,
        instance_name: &str,
        effect_name: &str,
        pos: [f32; 3],
        cull_override: Option<f32>,
        active: bool,
    ) -> bool {
        let Some((emitters, emit_interval, fade_dist, mut cull_dist)) =
            self.resolve_effect_emitters(effect_name)
        else {
            return false;
        };
        if let Some(c) = cull_override {
            if c > 0.0 {
                cull_dist = c;
            }
        }
        let n = emitters.len();
        self.active_emitters.push(ActiveEmitter {
            name: instance_name.to_string(),
            script_handle: None,
            pos,
            emitters,
            emit_interval,
            fade_dist,
            cull_dist,
            timer: emit_interval,
            elapsed: 0.0,
            active,
            one_shot: false,
            sub_fired: vec![false; n],
        });
        true
    }

    /// Spawn a one-shot effect burst at `pos` (e.g. `ParticleEffectCreate`).
    pub fn spawn_effect(&mut self, effect_name: &str, pos: [f32; 3]) -> bool {
        let Some((emitters, emit_interval, fade_dist, cull_dist)) =
            self.resolve_effect_emitters(effect_name)
        else {
            return false;
        };
        let n = emitters.len();
        self.active_emitters.push(ActiveEmitter {
            name: effect_name.to_string(),
            script_handle: None,
            pos,
            emitters,
            emit_interval,
            fade_dist,
            cull_dist,
            timer: emit_interval,
            elapsed: 0.0,
            active: true,
            one_shot: true,
            sub_fired: vec![false; n],
        });
        true
    }

    /// Create a script-owned emitter bound to `handle` (starts inactive until `Activate`).
    ///
    /// When `actor_name` names a `.AP` level emitter already loaded by `load_level`
    /// (`emittercontroller.sx` calls `ParticleEmitterCreateFromActor(emitter_name, self)`),
    /// the handle is bound to that emitter instead of adding a second copy; its current
    /// on/off state is kept and the script's `Activate`/`Deactivate` calls drive it from then on.
    pub fn create_script_emitter(
        &mut self,
        handle: u32,
        effect_name: &str,
        pos: [f32; 3],
        lod_override: Option<f32>,
        actor_name: Option<&str>,
    ) -> bool {
        if let Some(actor) = actor_name {
            if let Some(em) = self.active_emitters.iter_mut().find(|em| {
                em.script_handle.is_none() && !em.one_shot && em.name.eq_ignore_ascii_case(actor)
            }) {
                em.script_handle = Some(handle);
                self.script_bound += 1;
                return true;
            }
        }
        let Some((emitters, emit_interval, fade_dist, mut cull_dist)) =
            self.resolve_effect_emitters(effect_name)
        else {
            return false;
        };
        if let Some(c) = lod_override {
            if c > 0.0 {
                cull_dist = c;
            }
        }
        let n = emitters.len();
        self.script_created += 1;
        self.active_emitters.push(ActiveEmitter {
            name: effect_name.to_string(),
            script_handle: Some(handle),
            pos,
            emitters,
            emit_interval,
            fade_dist,
            cull_dist,
            timer: emit_interval,
            elapsed: 0.0,
            active: false,
            one_shot: false,
            sub_fired: vec![false; n],
        });
        true
    }

    pub fn set_script_active(&mut self, handle: u32, active: bool) {
        for em in &mut self.active_emitters {
            if em.script_handle == Some(handle) {
                em.active = active;
            }
        }
    }

    pub fn set_script_pos(&mut self, handle: u32, pos: [f32; 3]) {
        for em in &mut self.active_emitters {
            if em.script_handle == Some(handle) {
                em.pos = pos;
            }
        }
    }

    pub fn kill_script(&mut self, handle: u32) {
        self.active_emitters
            .retain(|em| em.script_handle != Some(handle));
    }

    /// Toggle persistent emitters by instance name (case-insensitive). Returns whether any matched.
    pub fn set_emitter_active(&mut self, instance_name: &str, active: bool) -> bool {
        let mut found = false;
        for em in &mut self.active_emitters {
            if !em.one_shot && em.name.eq_ignore_ascii_case(instance_name) {
                em.active = active;
                found = true;
            }
        }
        found
    }

    #[cfg(test)]
    pub fn live_particle_count(&self) -> usize {
        self.particles.len()
    }

    fn next_rand(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        (x as f32) / (u32::MAX as f32)
    }

    /// Spawn a burst from `re` at `origin`, scaling alpha by `dist_alpha`.
    fn spawn_from_resolved(&mut self, re: &ResolvedEmitter, origin: [f32; 3], dist_alpha: f32) {
        let (t0, t1) = re.emitter.tex_range();
        if t0 == 0xFFFD || re.tex_count == 0 || (t0 as usize) >= re.tex_count {
            return;
        }
        let t_end = (t1 as usize).min(re.tex_count - 1);
        let t_start = t0 as usize;

        let base_life = re.emitter.lifetime_secs();
        let life_var = re.emitter.lifetime_var_pct() as f32 / 100.0;
        let speed = re.emitter.initial_speed();
        let (sp1, sp2) = re.emitter.spread_radians();
        let spread = sp1.abs().max(sp2.abs());
        let radius = re.emitter.spawn_radius().abs().min(5.0);
        let gravity = re.emitter.gravity();
        let base_size = re.emitter.size_meters();
        let size_x_curve = re.emitter.size_x_curve();
        let size_y_curve = re.emitter.size_y_curve();
        let color_curve = re.emitter.color_curve();
        let alpha_curve = re.emitter.alpha_curve();
        let (color1, color2) = re.emitter.colors_rgb();
        let additive = re.emitter.is_additive();

        for _ in 0..re.spawn_count {
            if self.particles.len() >= self.max_particles {
                break;
            }
            let r1 = self.next_rand();
            let r2 = self.next_rand();
            let r3 = self.next_rand();
            let r4 = self.next_rand();

            let tex_offset = if t_end > t_start {
                t_start + ((r1 * (t_end - t_start + 1) as f32) as usize).min(t_end - t_start)
            } else {
                t_start
            };

            let theta = r2 * std::f32::consts::TAU;
            let phi = if spread > 0.001 {
                (r3 - 0.5) * spread.min(std::f32::consts::PI)
            } else {
                0.0
            };
            let dir = [phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin()];
            let vel = [dir[0] * speed, dir[1] * speed, dir[2] * speed];
            let pos = [
                origin[0] + theta.cos() * radius * r4,
                origin[1],
                origin[2] + theta.sin() * radius * r4,
            ];
            let life = (base_life * (1.0 + (r4 - 0.5) * life_var)).max(0.03);

            self.particles.push(LiveParticle {
                pos,
                vel,
                gravity,
                age: 0.0,
                lifetime: life,
                base_size,
                size_x_curve,
                size_y_curve,
                color_curve,
                alpha_curve,
                color1,
                color2,
                bind_group: re.tex_base + tex_offset,
                additive,
                dist_alpha,
            });
        }
    }

    /// Advance simulation by `dt` seconds and build GPU batches + instances.
    pub fn step(&mut self, dt: f32, eye: [f32; 3]) -> (Vec<ParticleBatch>, Vec<ParticleInstance>) {
        let dt = dt.clamp(0.0, 0.1);

        // 1. Update existing particles.
        let mut i = 0;
        while i < self.particles.len() {
            let p = &mut self.particles[i];
            p.age += dt;
            if p.age >= p.lifetime {
                self.particles.swap_remove(i);
            } else {
                p.vel[1] += p.gravity * dt;
                p.pos[0] += p.vel[0] * dt;
                p.pos[1] += p.vel[1] * dt;
                p.pos[2] += p.vel[2] * dt;
                i += 1;
            }
        }

        // 2. Spawn from active emitters.
        // Collect spawn requests to avoid borrow conflicts with `self.next_rand()`.
        let mut spawns: Vec<(ResolvedEmitter, [f32; 3], f32)> = Vec::new();
        for em in &mut self.active_emitters {
            if !em.active {
                continue;
            }
            let dx = em.pos[0] - eye[0];
            let dy = em.pos[1] - eye[1];
            let dz = em.pos[2] - eye[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if dist > em.cull_dist {
                continue;
            }
            let dist_alpha = if dist > em.fade_dist && em.cull_dist > em.fade_dist {
                1.0 - (dist - em.fade_dist) / (em.cull_dist - em.fade_dist)
            } else {
                1.0
            };

            em.elapsed += dt;
            if em.one_shot {
                for (si, sub) in em.emitters.iter().enumerate() {
                    if !em.sub_fired[si] && em.elapsed >= sub.delay {
                        em.sub_fired[si] = true;
                        spawns.push((sub.clone(), em.pos, dist_alpha));
                    }
                }
                if em.sub_fired.iter().all(|&b| b) {
                    em.active = false;
                }
            } else {
                em.timer += dt;
                while em.timer >= em.emit_interval {
                    em.timer -= em.emit_interval;
                    for sub in &em.emitters {
                        spawns.push((sub.clone(), em.pos, dist_alpha));
                    }
                }
            }
        }
        self.active_emitters.retain(|e| !e.one_shot || e.active);

        for (re, origin, dist_alpha) in spawns {
            if self.particles.len() >= self.max_particles {
                break;
            }
            self.spawn_from_resolved(&re, origin, dist_alpha);
        }

        // 3. Group live particles by (additive, bind_group).
        if self.particles.is_empty() {
            return (Vec::new(), Vec::new());
        }

        let mut order: Vec<usize> = (0..self.particles.len()).collect();
        order.sort_by_key(|&idx| {
            let p = &self.particles[idx];
            (p.additive, p.bind_group)
        });

        let mut batches = Vec::new();
        let mut instances = Vec::with_capacity(self.particles.len());
        let mut cur_key: Option<(bool, usize)> = None;
        let mut batch_start = 0u32;

        for idx in order {
            let p = &self.particles[idx];
            let key = (p.additive, p.bind_group);
            if cur_key != Some(key) {
                if let Some((add, bg)) = cur_key {
                    batches.push(ParticleBatch {
                        bind_group: bg,
                        additive: add,
                        first_instance: batch_start,
                        instance_count: instances.len() as u32 - batch_start,
                    });
                }
                cur_key = Some(key);
                batch_start = instances.len() as u32;
            }
            let t = (p.age / p.lifetime).clamp(0.0, 1.0);
            let sx = p.base_size.0 * p.size_x_curve.eval(t).max(0.0);
            let sy = p.base_size.1 * p.size_y_curve.eval(t).max(0.0);
            let cmix = p.color_curve.eval(t).clamp(0.0, 1.0);
            let [r, g, b] = mix_color(p.color1, p.color2, cmix);
            let a = p.alpha_curve.eval(t).clamp(0.0, 1.0) * p.dist_alpha;
            instances.push(ParticleInstance {
                pos: p.pos,
                size: [sx, sy],
                color: [r.powf(2.2), g.powf(2.2), b.powf(2.2), a],
            });
        }
        if let Some((add, bg)) = cur_key {
            batches.push(ParticleBatch {
                bind_group: bg,
                additive: add,
                first_instance: batch_start,
                instance_count: instances.len() as u32 - batch_start,
            });
        }

        (batches, instances)
    }
}

/// Particle colour for a colour-curve value `w`: `1.0` gives `color1`, `0.0` gives `color2`.
///
/// Evidence (all 39 particle files): of the 661 additive emitters whose colour curve is the
/// default (`1.0` at birth and death), 579 have a black `color2` and none a black `color1`;
/// additive black is invisible, so the curve's `1.0` must select `color1`. Of 431
/// fire/flame/lava/ember emitters, 389 have a warm `color1` (R ≥ G ≥ B, R > 150).
fn mix_color(color1: [f32; 3], color2: [f32; 3], w: f32) -> [f32; 3] {
    [
        color2[0] + (color1[0] - color2[0]) * w,
        color2[1] + (color1[1] - color2[1]) * w,
        color2[2] + (color1[2] - color2[2]) * w,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_emitter(
        gravity: f32,
        speed: f32,
        life_frames: u8,
        additive: bool,
    ) -> EmitterRecord {
        let mut body = [0u8; 508];
        body[0x0B] = if additive { 1 } else { 0 };
        body[0x0C..0x0E].copy_from_slice(&0u16.to_le_bytes());
        body[0x0E..0x10].copy_from_slice(&0u16.to_le_bytes());
        body[0x92] = life_frames;
        body[0x98..0x9A].copy_from_slice(&655u16.to_le_bytes()); // ~1.0 m
        body[0x9A..0x9C].copy_from_slice(&655u16.to_le_bytes());
        body[0xB8..0xBC].copy_from_slice(&speed.to_le_bytes());
        body[0xD0..0xD4].copy_from_slice(&gravity.to_le_bytes());
        // Default curves (1.0, 0.25, 0.5, 0.75, 0.5, 1.0)
        for b in 0..6 {
            let base = 0x0F8 + b * 36;
            let vals = [1.0f32, 0.25, 0.5, 0.75, 0.5, 1.0];
            for (k, v) in vals.iter().enumerate() {
                body[base + 4 + k * 4..base + 8 + k * 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        // White color1 & color2
        for c in 0..6 {
            body[0x1D4 + c * 4..0x1D8 + c * 4].copy_from_slice(&255.0f32.to_le_bytes());
        }
        EmitterRecord {
            name: "test".into(),
            body,
            extra: Vec::new(),
        }
    }

    #[test]
    fn respects_maxparticles_and_expires_by_lifetime() {
        let mut sys = ParticleSystem::new(5);
        let re = ResolvedEmitter {
            emitter: synthetic_emitter(-9.8, 0.0, 15, false), // 0.5s lifetime
            tex_base: 0,
            tex_count: 1,
            spawn_count: 4,
            delay: 0.0,
        };
        sys.active_emitters.push(ActiveEmitter {
            name: "e".into(),
            script_handle: None,
            pos: [0.0, 0.0, 0.0],
            emitters: vec![re],
            emit_interval: 0.1,
            fade_dist: 100.0,
            cull_dist: 100.0,
            timer: 0.1,
            elapsed: 0.0,
            active: true,
            one_shot: false,
            sub_fired: vec![false],
        });

        let (batches, instances) = sys.step(0.05, [0.0, 0.0, 0.0]);
        assert_eq!(instances.len(), 4);
        assert_eq!(batches.len(), 1);

        // Next spawn would push to 8, must cap at max_particles = 5
        let (_, instances) = sys.step(0.1, [0.0, 0.0, 0.0]);
        assert_eq!(instances.len(), 5);

        // Turn off emitter and advance past 0.5s lifetime
        sys.set_emitter_active("e", false);
        for _ in 0..10 {
            sys.step(0.1, [0.0, 0.0, 0.0]);
        }
        assert_eq!(sys.live_particle_count(), 0);
    }

    #[test]
    fn gravity_pulls_particles_downward() {
        let mut sys = ParticleSystem::new(10);
        let re = ResolvedEmitter {
            emitter: synthetic_emitter(-10.0, 0.0, 30, true),
            tex_base: 0,
            tex_count: 1,
            spawn_count: 1,
            delay: 0.0,
        };
        sys.active_emitters.push(ActiveEmitter {
            name: "g".into(),
            script_handle: None,
            pos: [0.0, 5.0, 0.0],
            emitters: vec![re],
            emit_interval: 10.0,
            fade_dist: 100.0,
            cull_dist: 100.0,
            timer: 10.0,
            elapsed: 0.0,
            active: true,
            one_shot: false,
            sub_fired: vec![false],
        });

        let (_, inst0) = sys.step(0.016, [0.0, 0.0, 0.0]);
        let y0 = inst0[0].pos[1];
        let (_, inst1) = sys.step(0.1, [0.0, 0.0, 0.0]);
        assert!(inst1[0].pos[1] < y0);
    }

    #[test]
    fn script_create_from_actor_binds_existing_level_emitter() {
        let mut sys = ParticleSystem::new(10);
        sys.active_emitters.push(ActiveEmitter {
            name: "FX_Fire1".into(),
            script_handle: None,
            pos: [1.0, 2.0, 3.0],
            emitters: Vec::new(),
            emit_interval: 0.1,
            fade_dist: 100.0,
            cull_dist: 100.0,
            timer: 0.1,
            elapsed: 0.0,
            active: false, // `ai/initialState = Off`
            one_shot: false,
            sub_fired: Vec::new(),
        });
        // `emittercontroller.sx`: ParticleEmitterCreateFromActor(emitter_name, self).
        assert!(sys.create_script_emitter(7, "Fire_Pot", [0.0; 3], None, Some("fx_fire1")));
        assert_eq!(sys.active_emitters.len(), 1, "no second copy");
        assert_eq!(sys.active_emitters[0].script_handle, Some(7));
        assert!(!sys.active_emitters[0].active, "keeps its initial state");
        sys.set_script_active(7, true);
        assert!(sys.active_emitters[0].active);
        assert_eq!((sys.script_bound, sys.script_created), (1, 0));
    }

    #[test]
    fn colour_curve_one_selects_color1() {
        let white = [1.0, 1.0, 1.0];
        let black = [0.0, 0.0, 0.0];
        // Default curve value 1.0 on a white→black additive spark must be white, not black.
        assert_eq!(mix_color(white, black, 1.0), white);
        assert_eq!(mix_color(white, black, 0.0), black);
        assert_eq!(mix_color(white, black, 0.5), [0.5, 0.5, 0.5]);
    }
}
