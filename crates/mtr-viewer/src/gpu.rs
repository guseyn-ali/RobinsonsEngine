//! wgpu rendering: one textured pipeline with 4× MSAA, mipmapped anisotropic textures,
//! alpha-to-coverage cut-outs and soft lighting for geometry that has normals. Draws
//! either to a window surface or to an off-screen texture (for screenshots).

use std::collections::HashMap;

use anyhow::{Context, Result};
use glam::Mat4;
use wgpu::util::DeviceExt;

use crate::look::Look;
use crate::particles::{ParticleBatch, ParticleInstance};
use crate::post::{Post, HDR_FORMAT};
use crate::scene::{Blend, GpuVertex, Scene};
use mtr_formats::light::{Light, LightKind};
use mtr_formats::visibility::Visibility;

const PARTICLE_SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    light: vec4<f32>,
    eye: vec4<f32>,
    fog: vec4<f32>,
    fog_color: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct InstIn {
    @location(0) pos: vec3<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec4<f32>,
};
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) fog: f32,
};

@vertex
fn vs_particle(@builtin(vertex_index) vid: u32, inst: InstIn) -> VsOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, -0.5), vec2<f32>(0.5, 0.5),
        vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, 0.5), vec2<f32>(-0.5, 0.5),
    );
    let uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 1.0), vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 0.0),
    );
    let c = corners[vid];
    let right = normalize(vec3<f32>(u.view_proj[0][0], u.view_proj[1][0], u.view_proj[2][0]));
    let up = normalize(vec3<f32>(u.view_proj[0][1], u.view_proj[1][1], u.view_proj[2][1]));
    let world_pos = inst.pos + right * (c.x * inst.size.x) + up * (c.y * inst.size.y);

    var o: VsOut;
    o.clip = u.view_proj * vec4<f32>(world_pos, 1.0);
    o.uv = uvs[vid];
    o.color = inst.color;
    let d = distance(world_pos, u.eye.xyz);
    o.fog = u.fog.z * clamp((d - u.fog.x) / max(u.fog.y - u.fog.x, 0.001), 0.0, 1.0);
    return o;
}

@fragment
fn fs_particle(i: VsOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv);
    let fogged = mix(t.rgb * i.color.rgb, u.fog_color.rgb * u.fog_color.a, i.fog);
    return vec4<f32>(fogged, t.a * i.color.a);
}
"#;

const SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    light: vec4<f32>,
    // xyz camera position.
    eye: vec4<f32>,
    // near, far, enabled (0/1).
    fog: vec4<f32>,
    fog_color: vec4<f32>,
    // Level lights; ambient.w is 0 for files without any.
    ambient: vec4<f32>,
    // rgb, direction towards the light.
    sun_color: array<vec4<f32>, 3>,
    sun_dir: array<vec4<f32>, 3>,
    // xyz position, quadratic falloff; rgb.
    lamp_pos: array<vec4<f32>, MAX_LAMPS>,
    lamp_color: array<vec4<f32>, MAX_LAMPS>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) normal: vec3<f32>,
    @location(4) lit: f32,
    @location(5) fog: f32,
};
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) lit: f32,
    // 0 = no fog, 1 = full fog.
    @location(4) fog: f32,
    @location(5) world: vec3<f32>,
};

// Light on geometry with real normals, as the game's vertex shader works it out
// (Wilbur.exe 0x6fcc08); geometry without normals (rooms, sky) has it baked into the
// vertex colour. A file with no lights gets a plain two-sided one.
fn shade(i: VsOut) -> vec3<f32> {
    let n = normalize(i.normal);
    var sum = u.ambient.rgb;
    for (var k = 0; k < 3; k++) {
        sum += u.sun_color[k].rgb * saturate(dot(n, u.sun_dir[k].xyz));
    }
    for (var k = 0; k < MAX_LAMPS; k++) {
        let to = u.lamp_pos[k].xyz - i.world;
        let d = max(length(to), 0.001);
        let fade = max(u.lamp_pos[k].w * d * d, 0.001);
        sum += u.lamp_color[k].rgb * saturate(dot(n, to / d) / fade);
    }
    let plain = vec3<f32>(0.55 + 0.45 * abs(dot(n, normalize(u.light.xyz))));
    let lit = select(plain, min(sum, vec3<f32>(1.0)), u.ambient.w > 0.0);
    return mix(vec3<f32>(1.0), lit, i.lit);
}

@vertex
fn vs_main(v: VsIn) -> VsOut {
    var o: VsOut;
    o.clip = u.view_proj * vec4<f32>(v.pos, 1.0);
    o.uv = v.uv;
    o.color = v.color;
    o.normal = v.normal;
    o.lit = v.lit;
    o.world = v.pos;
    let d = distance(v.pos, u.eye.xyz);
    o.fog = v.fog * u.fog.z * clamp((d - u.fog.x) / max(u.fog.y - u.fog.x, 0.001), 0.0, 1.0);
    return o;
}

@fragment
fn fs_main(i: VsOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv);
    // Alpha drives alpha-to-coverage: soft cut-out edges under MSAA.
    return vec4<f32>(mix(t.rgb * i.color.rgb * shade(i), u.fog_color.rgb, i.fog), t.a);
}

// Blended draws (decals, glass): vertex alpha counts too.
@fragment
fn fs_blend(i: VsOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv);
    // Fog fades additive glass towards nothing, other blends towards the fog colour.
    let fogged = mix(t.rgb * i.color.rgb * shade(i), u.fog_color.rgb * u.fog_color.a, i.fog);
    return vec4<f32>(fogged, t.a * i.color.a);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    light: [f32; 4],
    eye: [f32; 4],
    fog: [f32; 4],
    fog_color: [f32; 4],
    lights: LightUniforms,
}

/// Point lights the shader takes; the busiest level (a2_oldtown) has 17.
const MAX_LAMPS: usize = 20;

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct LightUniforms {
    ambient: [f32; 4],
    sun_color: [[f32; 4]; 3],
    sun_dir: [[f32; 4]; 3],
    lamp_pos: [[f32; 4]; MAX_LAMPS],
    lamp_color: [[f32; 4]; MAX_LAMPS],
}

impl LightUniforms {
    fn new(lights: &[Light]) -> Self {
        let xyz = |v: [f32; 3]| [v[0], v[1], v[2], 0.0];
        let of = |kind: LightKind| lights.iter().filter(move |l| l.kind == kind);
        // The record's intensity (+0x70) is 1 in every level.
        let rgb = |l: &Light| xyz([0, 1, 2].map(|i| l.color[i] * l.params[4]));
        let mut u = Self::default();
        if lights.is_empty() {
            return u;
        }
        for l in of(LightKind::Ambient) {
            for (sum, c) in u.ambient.iter_mut().zip(&l.color[..3]) {
                *sum += c;
            }
        }
        u.ambient[3] = 1.0;
        for (k, l) in of(LightKind::Directional).take(3).enumerate() {
            u.sun_color[k] = rgb(l);
            u.sun_dir[k] = xyz(l.direction);
        }
        for (k, l) in of(LightKind::Point).take(MAX_LAMPS).enumerate() {
            let [x, y, z] = l.position;
            // D3DLIGHT9 attenuation as Wilbur.exe 0x565a83 sets it, from the field +0x68.
            u.lamp_pos[k] = [x, y, z, 0.33 * l.params[2]];
            u.lamp_color[k] = rgb(l);
        }
        u
    }
}

struct GpuBatch {
    buffer: wgpu::Buffer,
    count: u32,
    bind_group: usize,
    blend: Blend,
    cull: bool,
    node: Option<usize>,
}

pub struct Renderer {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub format: wgpu::TextureFormat,
    /// One pipeline per [`Blend`] mode and culling, indexed `[blend as usize][cull]`.
    pipelines: [[wgpu::RenderPipeline; 2]; 3],
    uniforms: wgpu::Buffer,
    lights: LightUniforms,
    uniform_bg: wgpu::BindGroup,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Texture bind groups for every uploaded image (level and actor).
    texture_bgs: Vec<wgpu::BindGroup>,
    /// A white 1×1 texture for untextured draws.
    white_bg: usize,
    batches: Vec<GpuBatch>,
    /// Per-`0x60`-node visibility (`true` = hidden).
    pub hidden_nodes: Vec<bool>,
    visibility: Option<Visibility>,
    /// Nodes something has moved: drawn wherever they are, since their region was for the old place.
    moved_nodes: Vec<bool>,
    /// Nodes a script is fading, and how opaque they are (absent: as drawn).
    faded_nodes: HashMap<usize, f32>,
    /// Batch indices in `batches` belonging to each `0x60` node.
    node_batches: Vec<Vec<usize>>,
    collision: Vec<GpuBatch>,
    /// Per-node prop collision triangles drawn in collision view (`C`), filtered by hidden/collisionOff.
    prop_collision: Vec<GpuBatch>,
    /// Trigger volume AABB boxes drawn in collision view (`C`), colour-coded by script type.
    trigger_batches: Vec<GpuBatch>,
    debug_batches: Vec<GpuBatch>,
    line_pipeline: wgpu::RenderPipeline,
    line_batches: Vec<GpuBatch>,
    particle_pipelines: [wgpu::RenderPipeline; 2],
    particle_batches: Vec<ParticleBatch>,
    particle_instances: Option<wgpu::Buffer>,
    /// The player model, drawn in both normal and collision views.
    actor: Vec<GpuBatch>,
    /// Skip drawing the player model (cutscenes bring their own Wilbur).
    pub actor_hidden: bool,
    /// Level characters, every member's batches one after another.
    cast: Vec<GpuBatch>,
    /// Draw the collision mesh instead of the visible geometry.
    pub show_collision: bool,
    /// Colour the collision mesh by `SurfType.tbl` surface tag (bits 16..23) instead of axis bucket.
    pub show_collision_tags: bool,
    collision_tags: Vec<GpuBatch>,
    depth: Option<(wgpu::TextureView, u32, u32)>,
    /// Multisampled colour target, resolved into the HDR texture each frame.
    msaa: Option<(wgpu::TextureView, u32, u32)>,
    post: Post,
    /// Background, fog and bloom settings of the level.
    pub look: Look,
    /// Seconds since the last frame, for eye adaptation; `None` adapts at once.
    pub frame_dt: Option<f32>,
    /// Camera position, for fog distance.
    pub eye: [f32; 3],
}

pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// MSAA sample count for the colour and depth targets.
pub const SAMPLES: u32 = 4;

/// Requests an adapter and device; `surface` makes sure the adapter can present to it.
pub async fn device_for(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: surface,
            force_fallback_adapter: false,
        })
        .await
        .context("no GPU adapter")?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("mtr"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        })
        .await
        .context("requesting GPU device")?;
    Ok((adapter, device, queue))
}

impl Renderer {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        scene: &Scene,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mtr shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!("const MAX_LAMPS = {MAX_LAMPS};\n{SHADER}").into(),
            ),
        });
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uniforms"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mtr"),
            bind_group_layouts: &[&uniform_layout, &texture_layout],
            push_constant_ranges: &[],
        });
        let make = |blend: Blend, cull: bool, topology: wgpu::PrimitiveTopology| {
            let (state, entry) = match blend {
                Blend::Opaque => (None, "fs_main"),
                Blend::Alpha => (Some(wgpu::BlendState::ALPHA_BLENDING), "fs_blend"),
                Blend::Additive => (
                    Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            // One of Wilbur.exe's blend modes (0x5653c3). Light shafts fade
                            // out through their vertex alpha.
                            src_factor: wgpu::BlendFactor::SrcAlpha,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::OVER,
                    }),
                    "fs_blend",
                ),
            };
            let opaque = blend == Blend::Opaque;
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("mtr"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<GpuVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x3, 1 => Float32x2, 2 => Float32x4, 3 => Float32x3, 4 => Float32,
                        5 => Float32
                        ],
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: state,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    // Counter-clockwise is the front for this camera (the right-handed view
                    // mirrors D3D's clockwise convention).
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: cull.then_some(wgpu::Face::Back),
                    ..Default::default()
                },
                // Blended draws test depth but don't write it, so they never hide what
                // is drawn after them.
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: opaque,
                    // Or-equal, like Direct3D's default LESSEQUAL: levels draw the same
                    // triangles several times with different materials (base, then blended
                    // layers), and each later pass must paint over the earlier one; a strict
                    // test makes the equal depths flicker. Greater because depth is reversed
                    // (see the camera's projection).
                    depth_compare: wgpu::CompareFunction::GreaterEqual,
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: SAMPLES,
                    mask: !0,
                    alpha_to_coverage_enabled: opaque,
                },
                multiview: None,
                cache: None,
            })
        };
        let pipelines = [Blend::Opaque, Blend::Alpha, Blend::Additive].map(|b| {
            [
                make(b, false, wgpu::PrimitiveTopology::TriangleList),
                make(b, true, wgpu::PrimitiveTopology::TriangleList),
            ]
        });
        let line_pipeline = make(Blend::Alpha, false, wgpu::PrimitiveTopology::LineList);

        let p_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("particle"),
            source: wgpu::ShaderSource::Wgsl(PARTICLE_SHADER.into()),
        });
        let make_particle = |additive: bool| {
            let blend_state = if additive {
                wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent::OVER,
                }
            } else {
                wgpu::BlendState::ALPHA_BLENDING
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("particle"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &p_shader,
                    entry_point: Some("vs_particle"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<ParticleInstance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x3, 1 => Float32x2, 2 => Float32x4
                        ],
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &p_shader,
                    entry_point: Some("fs_particle"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(blend_state),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: false,
                    depth_compare: wgpu::CompareFunction::GreaterEqual,
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: SAMPLES,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview: None,
                cache: None,
            })
        };
        let particle_pipelines = [make_particle(false), make_particle(true)];

        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("uniforms"),
            layout: &uniform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            }],
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });
        let post = Post::new(&device, format);
        let mut r = Renderer {
            device,
            queue,
            format,
            pipelines,
            uniforms,
            lights: LightUniforms::new(&scene.lights),
            uniform_bg,
            texture_layout,
            sampler,
            texture_bgs: Vec::new(),
            white_bg: 0,
            batches: Vec::new(),
            hidden_nodes: scene.starts_hidden.clone(),
            visibility: scene.visibility.clone(),
            moved_nodes: vec![false; scene.node_positions.len()],
            faded_nodes: HashMap::new(),
            node_batches: vec![Vec::new(); scene.node_positions.len()],
            collision: Vec::new(),
            prop_collision: Vec::new(),
            trigger_batches: Vec::new(),
            debug_batches: Vec::new(),
            line_pipeline,
            line_batches: Vec::new(),
            particle_pipelines,
            particle_batches: Vec::new(),
            particle_instances: None,
            actor: Vec::new(),
            actor_hidden: false,
            cast: Vec::new(),
            show_collision: false,
            show_collision_tags: false,
            collision_tags: Vec::new(),
            depth: None,
            msaa: None,
            post,
            look: Look::default(),
            frame_dt: None,
            eye: [0.0; 3],
        };
        let white = crate::scene::Image {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        };
        r.white_bg = r.upload_images(std::slice::from_ref(&white));
        let base = r.upload_images(&scene.images);
        r.batches = r.upload_batches(&scene.batches, base);
        for (bi, b) in r.batches.iter().enumerate() {
            if let Some(ni) = b.node {
                if let Some(slot) = r.node_batches.get_mut(ni) {
                    slot.push(bi);
                }
            }
        }
        r.collision = r.upload_batches(&scene.collision, base);
        r.collision_tags = r.upload_batches(&scene.collision_tags, base);
        let disabled = vec![false; scene.node_positions.len()];
        r.set_prop_collision(&scene.prop_node_tris, &disabled, &[]);
        r
    }

    pub fn set_prop_collision(
        &mut self,
        node_tris: &[(usize, Vec<[[f32; 3]; 3]>)],
        disabled: &[bool],
        moved: &[(usize, crate::collide::NodeXform)],
    ) {
        let mut verts = Vec::new();
        for (ni, raw_tris) in node_tris {
            if disabled.get(*ni).copied().unwrap_or(false) {
                continue;
            }
            let xform = moved.iter().find(|m| m.0 == *ni);
            for t in raw_tris {
                let mut pts = t.map(glam::Vec3::from);
                if let Some(&(_, (base, cur, rot))) = xform {
                    let rotated = rot[0].abs() > 1e-5 || rot[1].abs() > 1e-5 || rot[2].abs() > 1e-5;
                    let mat = if rotated {
                        glam::Mat3::from_euler(glam::EulerRot::YXZ, rot[1], rot[0], rot[2])
                    } else {
                        glam::Mat3::IDENTITY
                    };
                    let base_v = glam::Vec3::from(base);
                    let delta = glam::Vec3::from(cur) - base_v;
                    for p in &mut pts {
                        if rotated {
                            *p = base_v + mat * (*p - base_v);
                        }
                        *p += delta;
                    }
                }
                let n = (pts[1] - pts[0]).cross(pts[2] - pts[0]);
                if n.length_squared() < 1e-12 {
                    continue;
                }
                let n = n.normalize().to_array();
                let color = [0.25, 0.55, 0.95, 1.0];
                for p in pts {
                    verts.push(crate::scene::GpuVertex {
                        position: p.to_array(),
                        uv: [0.0, 0.0],
                        color,
                        normal: n,
                        lit: 1.0,
                        fog: 1.0,
                    });
                }
            }
        }
        if verts.is_empty() {
            self.prop_collision.clear();
            return;
        }
        let batch = crate::scene::Batch {
            vertices: verts,
            bones: None,
            image: None,
            blend: Blend::Opaque,
            cull: false,
            node: None,
        };
        self.prop_collision = self.upload_batches(&[batch], 0);
    }

    /// Uploads textures (with mipmaps) and returns the bind-group index of the first one.
    pub fn upload_images(&mut self, images: &[crate::scene::Image]) -> usize {
        let base = self.texture_bgs.len();
        for img in images {
            let mips = mip_chain(img.width, img.height, &img.rgba);
            let tex = self.device.create_texture_with_data(
                &self.queue,
                &wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width: img.width,
                        height: img.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: mips.len() as u32,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &mips.concat(),
            );
            let view = tex.create_view(&Default::default());
            self.texture_bgs
                .push(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &self.texture_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                }));
        }
        base
    }

    /// Uploads batches whose image indices are relative to bind group `image_base`.
    fn upload_batches(&self, list: &[crate::scene::Batch], image_base: usize) -> Vec<GpuBatch> {
        list.iter()
            .map(|b| GpuBatch {
                buffer: self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: None,
                        contents: bytemuck::cast_slice(&b.vertices),
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    }),
                count: b.vertices.len() as u32,
                bind_group: b.image.map_or(self.white_bg, |i| image_base + i),
                blend: b.blend,
                cull: b.cull,
                node: b.node,
            })
            .collect()
    }

    fn build_volume_batch(boxes: &[([f32; 3], [f32; 3], [f32; 4])]) -> Option<crate::scene::Batch> {
        let mut verts = Vec::with_capacity(boxes.len() * 36);
        for &(lo, hi, color) in boxes {
            let corners = [
                [lo[0], lo[1], lo[2]],
                [hi[0], lo[1], lo[2]],
                [hi[0], hi[1], lo[2]],
                [lo[0], hi[1], lo[2]],
                [lo[0], lo[1], hi[2]],
                [hi[0], lo[1], hi[2]],
                [hi[0], hi[1], hi[2]],
                [lo[0], hi[1], hi[2]],
            ];
            let faces: [([usize; 4], [f32; 3]); 6] = [
                ([0, 1, 2, 3], [0.0, 0.0, -1.0]),
                ([5, 4, 7, 6], [0.0, 0.0, 1.0]),
                ([4, 0, 3, 7], [-1.0, 0.0, 0.0]),
                ([1, 5, 6, 2], [1.0, 0.0, 0.0]),
                ([3, 2, 6, 7], [0.0, 1.0, 0.0]),
                ([4, 5, 1, 0], [0.0, -1.0, 0.0]),
            ];
            for (idx, normal) in faces {
                for i in [idx[0], idx[1], idx[2], idx[0], idx[2], idx[3]] {
                    verts.push(crate::scene::GpuVertex {
                        position: corners[i],
                        uv: [0.0, 0.0],
                        color,
                        normal,
                        lit: 1.0,
                        fog: 1.0,
                    });
                }
            }
        }
        if verts.is_empty() {
            None
        } else {
            Some(crate::scene::Batch {
                vertices: verts,
                bones: None,
                image: None,
                blend: Blend::Alpha,
                cull: false,
                node: None,
            })
        }
    }

    pub fn set_trigger_volumes(&mut self, boxes: &[([f32; 3], [f32; 3], [f32; 4])]) {
        match Self::build_volume_batch(boxes) {
            Some(batch) => self.trigger_batches = self.upload_batches(&[batch], 0),
            None => self.trigger_batches.clear(),
        }
    }

    pub fn add_debug_volumes(&mut self, boxes: &[([f32; 3], [f32; 3], [f32; 4])]) {
        if let Some(batch) = Self::build_volume_batch(boxes) {
            let mut extra = self.upload_batches(&[batch], 0);
            self.debug_batches.append(&mut extra);
        }
    }

    pub fn add_debug_lines(&mut self, segments: &[([f32; 3], [f32; 3], [f32; 4])]) {
        if segments.is_empty() {
            return;
        }
        let mut verts = Vec::with_capacity(segments.len() * 2);
        for &(a, b, color) in segments {
            for position in [a, b] {
                verts.push(crate::scene::GpuVertex {
                    position,
                    uv: [0.0, 0.0],
                    color,
                    normal: [0.0, 1.0, 0.0],
                    lit: 1.0,
                    fog: 1.0,
                });
            }
        }
        let batch = crate::scene::Batch {
            vertices: verts,
            bones: None,
            image: None,
            blend: Blend::Alpha,
            cull: false,
            node: None,
        };
        let mut extra = self.upload_batches(&[batch], 0);
        self.line_batches.append(&mut extra);
    }

    pub fn set_particles(&mut self, batches: &[ParticleBatch], instances: &[ParticleInstance]) {
        self.particle_batches = batches.to_vec();
        self.particle_instances = if instances.is_empty() {
            None
        } else {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("particles"),
                        contents: bytemuck::cast_slice(instances),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        };
    }

    /// Whether node `ni` belongs to one of the visibility regions drawn this frame.
    fn in_sight(&self, ni: usize, regions: Option<&[bool]>) -> bool {
        let (Some(v), Some(seen)) = (&self.visibility, regions) else {
            return true;
        };
        self.moved_nodes.get(ni).copied().unwrap_or(false)
            || match v.node_region.get(ni) {
                Some(Some(r)) => seen[*r as usize],
                _ => true,
            }
    }

    pub fn set_node_hidden(&mut self, node_idx: usize, hidden: bool) {
        if let Some(slot) = self.hidden_nodes.get_mut(node_idx) {
            *slot = hidden;
        }
    }

    /// Fades a node (1 = as drawn). Takes effect with the next [`Self::set_node_transform`],
    /// which writes the vertices.
    pub fn set_node_alpha(&mut self, node_idx: usize, alpha: f32) {
        if alpha < 1.0 {
            self.faded_nodes.insert(node_idx, alpha.max(0.0));
        } else {
            self.faded_nodes.remove(&node_idx);
        }
    }

    /// How a batch is drawn now: a solid one is blended while it fades.
    fn blend_now(&self, b: &GpuBatch) -> Blend {
        let fading = b.node.is_some_and(|ni| self.faded_nodes.contains_key(&ni));
        if fading && b.blend == Blend::Opaque {
            Blend::Alpha
        } else {
            b.blend
        }
    }

    pub fn set_node_transform(
        &mut self,
        node_idx: usize,
        scene: &Scene,
        base_pos: [f32; 3],
        pos: [f32; 3],
        rot: [f32; 3],
    ) {
        let Some(batch_indices) = self.node_batches.get(node_idx) else {
            return;
        };
        let rotated = rot[0].abs() > 1e-5 || rot[1].abs() > 1e-5 || rot[2].abs() > 1e-5;
        let mat = if rotated {
            glam::Mat3::from_euler(glam::EulerRot::YXZ, rot[1], rot[0], rot[2])
        } else {
            glam::Mat3::IDENTITY
        };
        let dx = pos[0] - base_pos[0];
        let dy = pos[1] - base_pos[1];
        let dz = pos[2] - base_pos[2];
        if rotated || dx.abs().max(dy.abs()).max(dz.abs()) > 1e-4 {
            if let Some(m) = self.moved_nodes.get_mut(node_idx) {
                *m = true;
            }
        }
        let fade = self.faded_nodes.get(&node_idx).copied();
        for &bi in batch_indices {
            let Some(src) = scene.batches.get(bi) else {
                continue;
            };
            let Some(dst) = self.batches.get(bi) else {
                continue;
            };
            let transformed: Vec<GpuVertex> = src
                .vertices
                .iter()
                .map(|v| {
                    let mut p = v.position;
                    let mut n = v.normal;
                    if rotated {
                        let local = glam::Vec3::new(
                            p[0] - base_pos[0],
                            p[1] - base_pos[1],
                            p[2] - base_pos[2],
                        );
                        let rp = mat * local;
                        p = [base_pos[0] + rp.x, base_pos[1] + rp.y, base_pos[2] + rp.z];
                        let rn = mat * glam::Vec3::from(n);
                        n = rn.to_array();
                    }
                    let mut color = v.color;
                    if let Some(f) = fade {
                        // Solid draws ignore vertex alpha, so it need not mean anything there.
                        let own = if src.blend == Blend::Opaque {
                            1.0
                        } else {
                            color[3]
                        };
                        color[3] = own * f;
                    }
                    GpuVertex {
                        position: [p[0] + dx, p[1] + dy, p[2] + dz],
                        normal: n,
                        color,
                        ..*v
                    }
                })
                .collect();
            self.queue
                .write_buffer(&dst.buffer, 0, bytemuck::cast_slice(&transformed));
        }
    }

    /// Adds a second model (the player) drawn on top of the level every frame. Its vertices
    /// are replaced each frame with [`Renderer::update_actor_vertices`].
    pub fn set_actor(&mut self, actor: &Scene) {
        let base = self.upload_images(&actor.images);
        self.actor = self.upload_batches(&actor.batches, base);
    }

    /// Clears all uploaded cast/pickup batches before re-uploading.
    pub fn clear_cast(&mut self) {
        self.cast.clear();
    }

    /// Adds one level character. Its textures are uploaded unless `image_base` says where
    /// an earlier member using the same model put them; returns that base for reuse.
    pub fn add_cast_member(&mut self, model: &Scene, image_base: Option<usize>) -> usize {
        let base = image_base.unwrap_or_else(|| self.upload_images(&model.images));
        let batches = self.upload_batches(&model.batches, base);
        self.cast.extend(batches);
        base
    }

    /// Replaces every cast member's vertices, in the order they were added.
    pub fn update_cast_vertices(&self, posed: &[Vec<GpuVertex>]) {
        Self::write(&self.queue, &self.cast, posed);
    }

    /// Replaces vertex data (e.g. after skinning). `posed[i]` must match batch `i`'s length.
    pub fn update_vertices(&self, posed: &[Vec<GpuVertex>]) {
        Self::write(&self.queue, &self.batches, posed);
    }

    /// Replaces the actor's vertices (already posed and placed in level space).
    pub fn update_actor_vertices(&self, posed: &[Vec<GpuVertex>]) {
        Self::write(&self.queue, &self.actor, posed);
    }

    fn write(queue: &wgpu::Queue, batches: &[GpuBatch], posed: &[Vec<GpuVertex>]) {
        for (b, v) in batches.iter().zip(posed) {
            queue.write_buffer(&b.buffer, 0, bytemuck::cast_slice(v));
        }
    }

    /// A multisampled render target of `format`, cached in `slot` and rebuilt on resize.
    fn target(
        device: &wgpu::Device,
        slot: &mut Option<(wgpu::TextureView, u32, u32)>,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> wgpu::TextureView {
        if !matches!(slot, Some((_, w, h)) if *w == width && *h == height) {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: SAMPLES,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            *slot = Some((tex.create_view(&Default::default()), width, height));
        }
        slot.as_ref().unwrap().0.clone()
    }

    /// Draws the scene into `target` (of size `width`×`height`).
    pub fn draw(&mut self, target: &wgpu::TextureView, width: u32, height: u32, view_proj: Mat4) {
        // Seen from the camera: guessed, the exe's own choice of point is not read.
        let regions = self.visibility.as_ref().map(|v| v.seen_from(self.eye));
        let u = Uniforms {
            view_proj: view_proj.to_cols_array_2d(),
            light: [0.4, 0.8, -0.5, 0.0],
            eye: [self.eye[0], self.eye[1], self.eye[2], 0.0],
            fog: match &self.look.fog {
                Some(f) => [f.near, f.far, 1.0, 0.0],
                None => [0.0, 1.0, 0.0, 0.0],
            },
            fog_color: match &self.look.fog {
                Some(f) => [f.color[0], f.color[1], f.color[2], 1.0],
                None => [0.0; 4],
            },
            lights: self.lights,
        };
        self.queue
            .write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&u));
        let depth = Self::target(&self.device, &mut self.depth, DEPTH_FORMAT, width, height);
        let msaa = Self::target(&self.device, &mut self.msaa, HDR_FORMAT, width, height);
        let hdr = self.post.hdr(&self.device, width, height);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &msaa,
                    resolve_target: Some(&hdr),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: self.look.clear[0] as f64,
                            g: self.look.clear[1] as f64,
                            b: self.look.clear[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &self.uniform_bg, &[]);
            let list = if self.show_collision {
                if self.show_collision_tags {
                    &self.collision_tags
                } else {
                    &self.collision
                }
            } else {
                &self.batches
            };
            let extra_prop: &[GpuBatch] = if self.show_collision {
                &self.prop_collision
            } else {
                &[]
            };
            let extra: &[GpuBatch] = if self.show_collision {
                &self.trigger_batches
            } else {
                &[]
            };
            let extra_dbg: &[GpuBatch] = if self.show_collision {
                &self.debug_batches
            } else {
                &[]
            };
            // Solid geometry first, then decals, then glass on top of both.
            for blend in [Blend::Opaque, Blend::Alpha, Blend::Additive] {
                for b in list
                    .iter()
                    .chain(extra_prop)
                    .chain(extra)
                    .chain(extra_dbg)
                    .chain(if self.actor_hidden {
                        &[][..]
                    } else {
                        &self.actor[..]
                    })
                    .chain(&self.cast)
                    .filter(|b| {
                        self.blend_now(b) == blend
                            && (self.show_collision
                                || b.node.is_none_or(|ni| {
                                    !self.hidden_nodes.get(ni).copied().unwrap_or(false)
                                        && self.in_sight(ni, regions.as_deref())
                                }))
                    })
                {
                    pass.set_pipeline(&self.pipelines[blend as usize][b.cull as usize]);
                    pass.set_bind_group(1, &self.texture_bgs[b.bind_group], &[]);
                    pass.set_vertex_buffer(0, b.buffer.slice(..));
                    pass.draw(0..b.count, 0..1);
                }
            }
            if !self.show_collision && !self.particle_batches.is_empty() {
                if let Some(ref inst_buf) = self.particle_instances {
                    for pb in &self.particle_batches {
                        if let Some(bg) = self.texture_bgs.get(pb.bind_group) {
                            pass.set_pipeline(&self.particle_pipelines[pb.additive as usize]);
                            pass.set_bind_group(1, bg, &[]);
                            pass.set_vertex_buffer(0, inst_buf.slice(..));
                            pass.draw(
                                0..6,
                                pb.first_instance..pb.first_instance + pb.instance_count,
                            );
                        }
                    }
                }
            }
            if self.show_collision && !self.line_batches.is_empty() {
                pass.set_pipeline(&self.line_pipeline);
                for b in &self.line_batches {
                    pass.set_bind_group(1, &self.texture_bgs[b.bind_group], &[]);
                    pass.set_vertex_buffer(0, b.buffer.slice(..));
                    pass.draw(0..b.count, 0..1);
                }
            }
        }
        let tone = self.look.tone;
        self.post
            .run(&self.queue, &mut enc, target, tone.as_ref(), self.frame_dt);
        self.queue.submit([enc.finish()]);
    }

    /// Renders off-screen and returns tightly packed RGBA8 pixels.
    pub fn screenshot(&mut self, width: u32, height: u32, view_proj: Mat4) -> Result<Vec<u8>> {
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("screenshot"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        self.draw(
            &tex.create_view(&Default::default()),
            width,
            height,
            view_proj,
        );

        // Rows must be padded to 256 bytes for the copy.
        let row = width * 4;
        let padded = row.div_ceil(256) * 256;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (padded * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::Wait)?;
        let data = slice.get_mapped_range();
        let mut out = Vec::with_capacity((row * height) as usize);
        for y in 0..height {
            out.extend_from_slice(&data[(y * padded) as usize..(y * padded + row) as usize]);
        }
        Ok(out)
    }

    pub fn bench_draw(&mut self, width: u32, height: u32, view_proj: Mat4, frames: usize) -> f64 {
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bench"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        let start = std::time::Instant::now();
        for _ in 0..frames {
            self.draw(&view, width, height, view_proj);
            let _ = self.device.poll(wgpu::PollType::Wait);
        }
        start.elapsed().as_secs_f64() * 1000.0 / frames.max(1) as f64
    }
}

/// Box-filtered mip chain (level 0 first), each level tightly packed RGBA8. Colour is
/// averaged weighted by alpha, so transparent texels don't bleed dark fringes into
/// cut-out edges at lower levels.
fn mip_chain(width: u32, height: u32, rgba: &[u8]) -> Vec<Vec<u8>> {
    let mut levels = vec![rgba.to_vec()];
    let (mut w, mut h) = (width as usize, height as usize);
    while w > 1 || h > 1 {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let src = levels.last().unwrap();
        let mut dst = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                let (mut c, mut a) = ([0f32; 3], 0f32);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = ((x * 2 + dx).min(w - 1), (y * 2 + dy).min(h - 1));
                    let p = &src[(sy * w + sx) * 4..][..4];
                    for k in 0..3 {
                        c[k] += p[k] as f32 * p[3] as f32;
                    }
                    a += p[3] as f32;
                }
                let o = (y * nw + x) * 4;
                for k in 0..3 {
                    dst[o + k] = if a > 0.0 { (c[k] / a).round() as u8 } else { 0 };
                }
                dst[o + 3] = (a / 4.0).round() as u8;
            }
        }
        levels.push(dst);
        (w, h) = (nw, nh);
    }
    levels
}

#[cfg(test)]
mod tests {
    use super::mip_chain;

    #[test]
    fn mip_chain_halves_down_to_one_pixel() {
        let img = [255u8, 0, 0, 255].repeat(8 * 4);
        let mips = mip_chain(8, 4, &img);
        let sizes: Vec<usize> = mips.iter().map(|m| m.len() / 4).collect();
        assert_eq!(sizes, vec![32, 8, 2, 1]);
        assert_eq!(mips.last().unwrap(), &vec![255, 0, 0, 255]);
    }

    #[test]
    fn transparent_texels_do_not_darken_colour() {
        // One opaque white texel, three fully transparent black ones.
        let img = [
            [255u8, 255, 255, 255],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
        ]
        .concat();
        let mips = mip_chain(2, 2, &img);
        assert_eq!(&mips[1][..3], &[255, 255, 255]);
        assert_eq!(mips[1][3], 64);
    }
}
