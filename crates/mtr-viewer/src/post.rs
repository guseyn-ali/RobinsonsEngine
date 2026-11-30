//! Post-processing after the scene pass: exposure measurement with eye adaptation,
//! bright pass, a separable blur at quarter resolution, and a final composite that adds the
//! bloom and (optionally) tone-maps. Follows the DirectX HDR sample's formulas, which the
//! game's `tonemapping.var` keys are named after.

use crate::look::Tone;

/// Format the scene is rendered into before post-processing.
pub const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const LUM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

const SHADER: &str = r#"
struct Params {
    key: f32,
    threshold: f32,
    offset: f32,
    strength: f32,
    tone_amount: f32,
    size: f32,
    adapt: f32,
    exposed: f32,
    hdr_texel: vec2<f32>,
    small_texel: vec2<f32>,
};
@group(0) @binding(0) var a: texture_2d<f32>;
@group(0) @binding(1) var b: texture_2d<f32>;
@group(0) @binding(2) var c: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;
@group(0) @binding(4) var<uniform> p: Params;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// One triangle covering the screen.
@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> VsOut {
    let xy = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: VsOut;
    o.pos = vec4<f32>(xy * 2.0 - 1.0, 0.0, 1.0);
    o.uv = vec2<f32>(xy.x, 1.0 - xy.y);
    return o;
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2125, 0.7154, 0.0721));
}

// The game's art is low-range, so a dark view (hedges, shade) would otherwise be exposed
// several times over and everything mid-grey would bloom. Capping the boost keeps the
// bloom to what is actually bright on screen.
const MAX_EXPOSURE: f32 = 1.5;

fn exposure() -> f32 {
    let lum = textureLoad(b, vec2<i32>(0, 0), 0).r;
    return min(p.key / (lum + 0.001), MAX_EXPOSURE);
}

// a = scene, b = previous adapted luminance. Log-average over a 16×16 grid, then move the
// adapted value towards it.
@fragment
fn fs_lum(i: VsOut) -> @location(0) vec4<f32> {
    var sum = 0.0;
    for (var y = 0; y < 16; y++) {
        for (var x = 0; x < 16; x++) {
            let uv = (vec2<f32>(f32(x), f32(y)) + 0.5) / 16.0;
            sum += log(0.0001 + luminance(textureSampleLevel(a, samp, uv, 0.0).rgb));
        }
    }
    let now = exp(sum / 256.0);
    let before = textureLoad(b, vec2<i32>(0, 0), 0).r;
    return vec4<f32>(before + (now - before) * p.adapt, 0.0, 0.0, 1.0);
}

// a = scene, b = adapted luminance. Four taps around the quarter-res pixel.
@fragment
fn fs_bright(i: VsOut) -> @location(0) vec4<f32> {
    let d = p.hdr_texel;
    var col = 0.25 * (textureSample(a, samp, i.uv + vec2<f32>(-d.x, -d.y)).rgb
        + textureSample(a, samp, i.uv + vec2<f32>(d.x, -d.y)).rgb
        + textureSample(a, samp, i.uv + vec2<f32>(-d.x, d.y)).rgb
        + textureSample(a, samp, i.uv + vec2<f32>(d.x, d.y)).rgb);
    if (p.exposed > 0.5) {
        col *= exposure();
    }
    col = max(col - vec3<f32>(p.threshold), vec3<f32>(0.0));
    col /= (vec3<f32>(p.offset) + col);
    return vec4<f32>(col, 1.0);
}

fn blur(uv: vec2<f32>, dir: vec2<f32>) -> vec4<f32> {
    let w = array<f32, 5>(0.227027, 0.1945946, 0.1216216, 0.054054, 0.016216);
    let step = dir * p.small_texel * p.size;
    var col = textureSample(a, samp, uv).rgb * w[0];
    for (var k = 1; k < 5; k++) {
        let o = step * f32(k);
        col += (textureSample(a, samp, uv + o).rgb + textureSample(a, samp, uv - o).rgb) * w[k];
    }
    return vec4<f32>(col, 1.0);
}

@fragment
fn fs_blur_h(i: VsOut) -> @location(0) vec4<f32> {
    return blur(i.uv, vec2<f32>(1.0, 0.0));
}

@fragment
fn fs_blur_v(i: VsOut) -> @location(0) vec4<f32> {
    return blur(i.uv, vec2<f32>(0.0, 1.0));
}

// a = scene, b = adapted luminance, c = bloom.
@fragment
fn fs_composite(i: VsOut) -> @location(0) vec4<f32> {
    var col = textureSample(a, samp, i.uv).rgb;
    let t = col * exposure();
    col = mix(col, t / (vec3<f32>(1.0) + t), p.tone_amount);
    col += textureSample(c, samp, i.uv).rgb * p.strength;
    return vec4<f32>(col, 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    key: f32,
    threshold: f32,
    offset: f32,
    strength: f32,
    tone_amount: f32,
    size: f32,
    adapt: f32,
    exposed: f32,
    hdr_texel: [f32; 2],
    small_texel: [f32; 2],
}

/// Size-dependent render targets and the bind groups that read them.
struct Targets {
    width: u32,
    height: u32,
    hdr: wgpu::TextureView,
    small: [wgpu::TextureView; 2],
    lum: [wgpu::TextureView; 2],
    /// lum, bright, blur h, blur v, composite; the lum and composite groups come in two
    /// versions for the ping-pong luminance (index = which lum texture holds the new value).
    lum_bg: [wgpu::BindGroup; 2],
    bright_bg: [wgpu::BindGroup; 2],
    blur_h_bg: wgpu::BindGroup,
    blur_v_bg: wgpu::BindGroup,
    composite_bg: [wgpu::BindGroup; 2],
}

pub struct Post {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    lum: wgpu::RenderPipeline,
    bright: wgpu::RenderPipeline,
    blur_h: wgpu::RenderPipeline,
    blur_v: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    targets: Option<Targets>,
    /// Which luminance texture holds the latest value.
    current: usize,
    /// No luminance measured yet: take the first measurement as is.
    fresh: bool,
}

fn texture(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("post"),
            size: wgpu::Extent3d {
                width: w.max(1),
                height: h.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl Post {
    pub fn new(device: &wgpu::Device, output: wgpu::TextureFormat) -> Post {
        let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post"),
            entries: &[
                tex_entry(0),
                tex_entry(1),
                tex_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = |entry: &str, format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_full"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("post params"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Post {
            lum: pipeline("fs_lum", LUM_FORMAT),
            bright: pipeline("fs_bright", HDR_FORMAT),
            blur_h: pipeline("fs_blur_h", HDR_FORMAT),
            blur_v: pipeline("fs_blur_v", HDR_FORMAT),
            composite: pipeline("fs_composite", output),
            layout,
            sampler,
            params,
            targets: None,
            current: 0,
            fresh: true,
        }
    }

    fn bind(
        &self,
        device: &wgpu::Device,
        a: &wgpu::TextureView,
        b: &wgpu::TextureView,
        c: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(a),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(b),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(c),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.params.as_entire_binding(),
                },
            ],
        })
    }

    /// The texture the scene pass resolves into, (re)made for this size.
    pub fn hdr(&mut self, device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
        if !matches!(&self.targets, Some(t) if t.width == width && t.height == height) {
            let hdr = texture(device, width, height, HDR_FORMAT);
            let (sw, sh) = ((width / 4).max(1), (height / 4).max(1));
            let small = [
                texture(device, sw, sh, HDR_FORMAT),
                texture(device, sw, sh, HDR_FORMAT),
            ];
            let lum = [
                texture(device, 1, 1, LUM_FORMAT),
                texture(device, 1, 1, LUM_FORMAT),
            ];
            // To write lum[n], read the previous value from lum[1 - n].
            let lum_bg = [0, 1].map(|n| self.bind(device, &hdr, &lum[1 - n], &hdr));
            let bright_bg = [0, 1].map(|n| self.bind(device, &hdr, &lum[n], &hdr));
            let blur_h_bg = self.bind(device, &small[0], &small[0], &small[0]);
            let blur_v_bg = self.bind(device, &small[1], &small[1], &small[1]);
            let composite_bg = [0, 1].map(|n| self.bind(device, &hdr, &lum[n], &small[0]));
            self.targets = Some(Targets {
                width,
                height,
                hdr,
                small,
                lum,
                lum_bg,
                bright_bg,
                blur_h_bg,
                blur_v_bg,
                composite_bg,
            });
            self.fresh = true;
        }
        self.targets.as_ref().unwrap().hdr.clone()
    }

    /// Runs the post chain from the scene texture into `output`. `dt` is the time since the
    /// last frame (seconds), for eye adaptation; `None` adapts fully at once (screenshots).
    pub fn run(
        &mut self,
        queue: &wgpu::Queue,
        enc: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        tone: Option<&Tone>,
        dt: Option<f32>,
    ) {
        let t = self.targets.as_ref().expect("hdr() before run()");
        let next = 1 - self.current;
        let adapt = match (dt, tone) {
            _ if self.fresh => 1.0,
            (None, _) => 1.0,
            (Some(dt), Some(tone)) => 1.0 - (-dt * tone.adaptation_speed).exp(),
            (Some(_), None) => 1.0,
        };
        let params = match tone {
            Some(tone) => Params {
                key: tone.key,
                threshold: tone.threshold,
                offset: tone.offset,
                strength: tone.bloom_strength,
                tone_amount: tone.tone_amount,
                size: tone.bloom_size,
                adapt,
                exposed: if tone.exposed { 1.0 } else { 0.0 },
                ..Default::default()
            },
            // No settings: just copy the scene through.
            None => Params {
                key: 0.5,
                threshold: 10.0,
                offset: 1.0,
                adapt,
                ..Default::default()
            },
        };
        let params = Params {
            hdr_texel: [1.0 / t.width as f32, 1.0 / t.height as f32],
            small_texel: [
                1.0 / (t.width / 4).max(1) as f32,
                1.0 / (t.height / 4).max(1) as f32,
            ],
            ..params
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));

        let mut pass = |label: &str,
                        target: &wgpu::TextureView,
                        pipeline: &wgpu::RenderPipeline,
                        bg: &wgpu::BindGroup| {
            let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            p.set_pipeline(pipeline);
            p.set_bind_group(0, bg, &[]);
            p.draw(0..3, 0..1);
        };
        pass("lum", &t.lum[next], &self.lum, &t.lum_bg[next]);
        pass("bright", &t.small[0], &self.bright, &t.bright_bg[next]);
        pass("blur h", &t.small[1], &self.blur_h, &t.blur_h_bg);
        pass("blur v", &t.small[0], &self.blur_v, &t.blur_v_bg);
        pass("composite", output, &self.composite, &t.composite_bg[next]);
        self.current = next;
        self.fresh = false;
    }
}
