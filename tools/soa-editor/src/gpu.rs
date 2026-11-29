//! The 3D views drawn on the graphics card, with the wgpu device eframe draws the window with. A
//! `Viewport` keeps a model's or a scene's triangles and textures on the card and draws them into a
//! texture of its own (4× multisampled, depth tested), which egui shows as an image. It draws what
//! `render.rs` draws on the CPU, with the same camera, lighting, highlight and alpha rules, and smoother
//! textures (bilinear, with mipmaps); picking stays on the CPU (`render::pick`).

use crate::gvr::Texture;
use crate::ninja::pose::Tri;
use crate::render::{Camera, HIGHLIGHT, Options};
use bytemuck::{Pod, Zeroable};
use eframe::egui;
use eframe::egui_wgpu::{self, wgpu};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use wgpu::util::DeviceExt;

const SAMPLES: u32 = 4;
const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

const SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    light: vec4<f32>,
    // x: lighting, y: highlight
    flags: vec4<f32>,
    highlight: vec4<f32>,
    // x: height in pixels
    viewport: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) nrm: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) mark: f32,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) mark: f32,
};

@vertex
fn vs_mesh(v: VsIn) -> VsOut {
    var o: VsOut;
    o.clip = u.view_proj * vec4<f32>(v.pos, 1.0);
    var lit = 1.0;
    if (u.flags.x > 0.5) {
        let l = length(v.nrm);
        var n = vec3<f32>(0.0, 1.0, 0.0);
        if (l > 1e-12) {
            n = v.nrm / l;
        }
        lit = 0.42 + 0.58 * abs(dot(n, u.light.xyz));
    }
    o.color = vec4<f32>(v.color.rgb * lit, v.color.a);
    o.uv = v.uv;
    o.mark = v.mark;
    return o;
}

fn shade(i: VsOut) -> vec4<f32> {
    var c = i.color * textureSample(tex, samp, i.uv);
    if (u.flags.y > 0.5) {
        // dim what is not marked, tint what is, by the mark's amount
        let m = clamp(i.mark, 0.0, 1.0);
        let d = c.rgb * (0.3 + 0.7 * m);
        c = vec4<f32>(d + (u.highlight.rgb - d) * 0.7 * m, c.a);
    }
    return c;
}

@fragment
fn fs_opaque(i: VsOut) -> @location(0) vec4<f32> {
    let c = shade(i);
    if (c.a < 0.3) {
        discard;
    }
    return vec4<f32>(clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

@fragment
fn fs_blended(i: VsOut) -> @location(0) vec4<f32> {
    let c = shade(i);
    return vec4<f32>(c.rgb, clamp(c.a, 0.0, 1.0));
}

@vertex
fn vs_background(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(i & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs_background(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let g = 0.11 + 0.06 * (1.0 - p.y / u.viewport.x);
    return vec4<f32>(g, g + 0.01, g + 0.03, 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    nrm: [f32; 3],
    uv: [f32; 2],
    color: [u8; 4],
    mark: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    light: [f32; 4],
    flags: [f32; 4],
    highlight: [f32; 4],
    viewport: [f32; 4],
}

/// The texture a run of triangles samples (its index in the model's list) and its wrap modes; `None`
/// for untextured triangles, which sample a white texel.
type Key = (Option<u16>, u8);

/// The pipelines and shared objects, made once for the window's device.
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// egui's renderer, which shows the pictures (none in the tests).
    renderer: Option<Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>>,
    background: wgpu::RenderPipeline,
    opaque: wgpu::RenderPipeline,
    blended: wgpu::RenderPipeline,
    uniform_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    /// By wrap mode: S (repeat, clamp, mirror) × 3 + T.
    samplers: Vec<wgpu::Sampler>,
    white: wgpu::TextureView,
}

impl Gpu {
    pub fn new(state: &egui_wgpu::RenderState) -> Arc<Gpu> {
        Gpu::build(state.device.clone(), state.queue.clone(), Some(state.renderer.clone()))
    }

    /// A device of its own, without a window: for the tests. None when the computer has no adapter.
    #[cfg(test)]
    pub fn headless() -> Option<Arc<Gpu>> {
        let backends = if cfg!(windows) { wgpu::Backends::DX12 } else { wgpu::Backends::PRIMARY };
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::from_env().unwrap_or(backends),
            flags: wgpu::InstanceFlags::from_build_config().with_env(),
            backend_options: wgpu::BackendOptions::from_env_or_default(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
        });
        let options = wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() };
        let adapter = pollster::block_on(instance.request_adapter(&options)).ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
        Some(Gpu::build(device, queue, None))
    }

    fn build(device: wgpu::Device, queue: wgpu::Queue, renderer: Option<Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>>) -> Arc<Gpu> {
        let device_ref = &device;
        let device = device_ref;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("soa-viewport"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("soa-uniforms"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("soa-texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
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
        let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("soa-mesh"),
            bind_group_layouts: &[Some(&uniform_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let background_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("soa-background"),
            bind_group_layouts: &[Some(&uniform_layout)],
            immediate_size: 0,
        });
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Unorm8x4, 4 => Float32],
        };
        let pipeline = |label: &str, layout: &wgpu::PipelineLayout, vs: &str, fs: &str, mesh: bool, depth: (bool, wgpu::CompareFunction), blend: Option<wgpu::BlendState>| {
            let buffers = [Some(vertex_layout.clone())];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    buffers: if mesh { &buffers } else { &[] },
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(depth.0),
                    depth_compare: Some(depth.1),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: SAMPLES, mask: !0, alpha_to_coverage_enabled: false },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    targets: &[Some(wgpu::ColorTargetState { format: COLOR, blend, write_mask: wgpu::ColorWrites::ALL })],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        // reversed depth (near 1, far 0): the nearer surface has the greater depth
        let background = pipeline("soa-background", &background_layout, "vs_background", "fs_background", false, (false, wgpu::CompareFunction::Always), None);
        let opaque = pipeline("soa-opaque", &mesh_layout, "vs_mesh", "fs_opaque", true, (true, wgpu::CompareFunction::Greater), None);
        let over = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
        };
        let blended = pipeline("soa-blended", &mesh_layout, "vs_mesh", "fs_blended", true, (false, wgpu::CompareFunction::Greater), Some(over));
        let modes = [wgpu::AddressMode::Repeat, wgpu::AddressMode::ClampToEdge, wgpu::AddressMode::MirrorRepeat];
        let samplers = (0..9)
            .map(|k| {
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("soa-sampler"),
                    address_mode_u: modes[k / 3],
                    address_mode_v: modes[k % 3],
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    mipmap_filter: wgpu::MipmapFilterMode::Linear,
                    ..Default::default()
                })
            })
            .collect();
        let white = upload_texture(device, &queue, &Texture { width: 1, height: 1, rgba: vec![255; 4] });
        Arc::new(Gpu { device: device.clone(), queue, renderer, background, opaque, blended, uniform_layout, texture_layout, samplers, white })
    }
}

/// A texture with its mipmaps, each level a box filter of the one before.
fn upload_texture(device: &wgpu::Device, queue: &wgpu::Queue, t: &Texture) -> wgpu::TextureView {
    let (w, h) = (t.width.max(1) as u32, t.height.max(1) as u32);
    let levels = 32 - w.max(h).leading_zeros();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("soa-model-texture"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOR,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let (mut lw, mut lh) = (w as usize, h as usize);
    let mut level = t.rgba.clone();
    level.resize(lw * lh * 4, 255);
    for mip in 0..levels {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: mip, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &level,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * lw as u32), rows_per_image: Some(lh as u32) },
            wgpu::Extent3d { width: lw as u32, height: lh as u32, depth_or_array_layers: 1 },
        );
        let (nw, nh) = ((lw / 2).max(1), (lh / 2).max(1));
        let mut next = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                for k in 0..4 {
                    let mut sum = 0u32;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (sx, sy) = ((2 * x + dx).min(lw - 1), (2 * y + dy).min(lh - 1));
                        sum += level[(sy * lw + sx) * 4 + k] as u32;
                    }
                    next[(y * nw + x) * 4 + k] = ((sum + 2) / 4) as u8;
                }
            }
        }
        (level, lw, lh) = (next, nw, nh);
    }
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

/// The wrap modes of a triangle's texture (`Tri::tex_attr`), as the sampler index wants them.
fn wrap(attr: u16) -> u8 {
    let s = if attr & 0x2000 != 0 { 1 } else if attr & 0x8000 != 0 { 2 } else { 0 };
    let t = if attr & 0x1000 != 0 { 1 } else if attr & 0x4000 != 0 { 2 } else { 0 };
    s * 3 + t
}

struct Target {
    size: [u32; 2],
    /// The picture itself (the tests read it back).
    #[cfg_attr(not(test), allow(dead_code))]
    texture: wgpu::Texture,
    resolved: wgpu::TextureView,
    msaa: wgpu::TextureView,
    depth: wgpu::TextureView,
    /// How egui shows it.
    id: Option<egui::TextureId>,
}

/// A buffer of vertices on the card, grown when it is too small, and the runs of one texture each.
#[derive(Default)]
struct Mesh {
    buffer: Option<wgpu::Buffer>,
    runs: Vec<(Key, Range<u32>)>,
}

impl Mesh {
    fn write(&mut self, gpu: &Gpu, label: &str, verts: &[Vertex], runs: Vec<(Key, Range<u32>)>) {
        let bytes: &[u8] = bytemuck::cast_slice(verts);
        self.runs = runs;
        if bytes.is_empty() {
            return;
        }
        let fits = self.buffer.as_ref().is_some_and(|b| b.size() >= bytes.len() as u64);
        if fits {
            gpu.queue.write_buffer(self.buffer.as_ref().unwrap(), 0, bytes);
        } else {
            self.buffer = Some(gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytes,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            }));
        }
    }
}

/// Runs of consecutive triangles with the same key.
fn runs(keys: impl Iterator<Item = Key>) -> Vec<(Key, Range<u32>)> {
    let mut out: Vec<(Key, Range<u32>)> = Vec::new();
    for (i, k) in keys.enumerate() {
        let i = i as u32 * 3;
        match out.last_mut() {
            Some((last, r)) if *last == k => r.end = i + 3,
            _ => out.push((k, i..i + 3)),
        }
    }
    out
}

/// One 3D view: its triangles and textures on the card, and the picture it draws them into.
pub struct Viewport {
    gpu: Arc<Gpu>,
    target: Option<Target>,
    uniforms: wgpu::Buffer,
    uniform_group: wgpu::BindGroup,
    /// The textures as the triangles index them, and their copies on the card.
    textures: Vec<Option<Arc<Texture>>>,
    views: Vec<Option<wgpu::TextureView>>,
    groups: HashMap<Key, wgpu::BindGroup>,
    opaque: Mesh,
    /// Triangles drawn blended, sorted far to near for each picture.
    blended_tris: Vec<(Key, [Vertex; 3])>,
    blended: Mesh,
}

impl Viewport {
    pub fn new(gpu: Arc<Gpu>) -> Viewport {
        let device = &gpu.device;
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("soa-uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("soa-uniforms"),
            layout: &gpu.uniform_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() }],
        });
        Viewport {
            gpu,
            target: None,
            uniforms,
            uniform_group,
            textures: Vec::new(),
            views: Vec::new(),
            groups: HashMap::new(),
            opaque: Mesh::default(),
            blended_tris: Vec::new(),
            blended: Mesh::default(),
        }
    }

    /// Put these triangles on the card (textures are uploaded once, while the list stays the same).
    pub fn set_mesh(&mut self, tris: &[Tri], textures: &[Option<Arc<Texture>>]) {
        let same = textures.len() == self.textures.len()
            && textures.iter().zip(&self.textures).all(|(a, b)| match (a, b) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            });
        if !same {
            self.textures = textures.to_vec();
            self.views = textures.iter().map(|t| t.as_deref().map(|t| upload_texture(&self.gpu.device, &self.gpu.queue, t))).collect();
            self.groups.clear();
        }
        let key = |t: &Tri| -> Key {
            match t.tex {
                Some(i) if textures.get(i as usize).is_some_and(|o| o.is_some()) => (Some(i), wrap(t.tex_attr)),
                _ => (None, 0),
            }
        };
        let verts = |t: &Tri| -> [Vertex; 3] {
            t.v.map(|v| Vertex { pos: v.pos, nrm: v.nrm, uv: v.uv, color: v.color.unwrap_or(t.diffuse), mark: v.mark })
        };
        // in the model's order, as the CPU draws them: where two faces lie in one plane (a chest's front
        // and the box around it) the first drawn stays in front, on the card as on the CPU
        let opaque: Vec<(Key, [Vertex; 3])> = tris.iter().filter(|t| !t.alpha).map(|t| (key(t), verts(t))).collect();
        let list: Vec<Vertex> = opaque.iter().flat_map(|(_, v)| *v).collect();
        self.opaque.write(&self.gpu, "soa-opaque", &list, runs(opaque.iter().map(|(k, _)| *k)));
        self.blended_tris = tris.iter().filter(|t| t.alpha).map(|t| (key(t), verts(t))).collect();
        if self.blended_tris.is_empty() {
            self.blended.runs.clear();
        }
        let mut keys: Vec<Key> = opaque.iter().chain(&self.blended_tris).map(|(k, _)| *k).collect();
        keys.push((None, 0));
        keys.dedup();
        for k in keys {
            self.group(k);
        }
    }

    fn group(&mut self, k: Key) {
        if self.groups.contains_key(&k) {
            return;
        }
        let view = k.0.and_then(|i| self.views.get(i as usize)?.as_ref()).unwrap_or(&self.gpu.white);
        let group = self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("soa-texture"),
            layout: &self.gpu.texture_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.gpu.samplers[k.1 as usize]) },
            ],
        });
        self.groups.insert(k, group);
    }

    /// The picture's textures, made again when its size changes; egui shows the resolved one.
    fn ensure_target(&mut self, size: [u32; 2]) {
        if self.target.as_ref().is_none_or(|t| t.size != size) {
            let device = &self.gpu.device;
            let make = |label: &str, format: wgpu::TextureFormat, samples: u32, usage: wgpu::TextureUsages| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
            };
            let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
            let attach = wgpu::TextureUsages::RENDER_ATTACHMENT;
            let texture = make("soa-picture", COLOR, 1, attach | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC);
            let resolved = view(&texture);
            let msaa = view(&make("soa-picture-msaa", COLOR, SAMPLES, attach));
            let depth = view(&make("soa-picture-depth", DEPTH, SAMPLES, attach));
            let old = self.target.take().and_then(|t| t.id);
            let id = self.gpu.renderer.as_ref().map(|r| {
                let mut renderer = r.write();
                match old {
                    Some(id) => {
                        renderer.update_egui_texture_from_wgpu_texture(device, &resolved, wgpu::FilterMode::Linear, id);
                        id
                    }
                    None => renderer.register_native_texture(device, &resolved, wgpu::FilterMode::Linear),
                }
            });
            self.target = Some(Target { size, texture, resolved, msaa, depth, id });
        }
    }

    /// Draw the triangles seen from `cam` into a picture of `size` pixels; the id egui shows it by.
    pub fn draw(&mut self, cam: &Camera, size: [u32; 2], opts: Options) -> egui::TextureId {
        self.render(cam, size, opts);
        self.target.as_ref().and_then(|t| t.id).unwrap_or_default()
    }

    fn render(&mut self, cam: &Camera, size: [u32; 2], opts: Options) {
        let size = [size[0].clamp(8, 8192), size[1].clamp(8, 8192)];
        let uniforms = Uniforms {
            view_proj: cam.view_proj(size[0] as f32, size[1] as f32),
            light: { let l = crate::render::light(); [l[0], l[1], l[2], 0.0] },
            flags: [opts.lighting as u32 as f32, opts.highlight as u32 as f32, 0.0, 0.0],
            highlight: [HIGHLIGHT[0], HIGHLIGHT[1], HIGHLIGHT[2], 1.0],
            viewport: [size[1] as f32, 0.0, 0.0, 0.0],
        };
        self.gpu.queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
        if !self.blended_tris.is_empty() {
            // far to near, as the CPU renderer orders them
            let eye = cam.eye();
            let f = cam.forward();
            let depth = |v: &[Vertex; 3]| v.iter().map(|v| (0..3).map(|k| (v.pos[k] - eye[k]) * f[k]).sum::<f32>()).sum::<f32>();
            let mut order: Vec<(f32, usize)> = self.blended_tris.iter().enumerate().map(|(i, (_, v))| (depth(v), i)).collect();
            order.sort_by(|a, b| b.0.total_cmp(&a.0));
            let list: Vec<Vertex> = order.iter().flat_map(|&(_, i)| self.blended_tris[i].1).collect();
            let keys: Vec<Key> = order.iter().map(|&(_, i)| self.blended_tris[i].0).collect();
            let gpu = self.gpu.clone();
            self.blended.write(&gpu, "soa-blended", &list, runs(keys.into_iter()));
        }
        let gpu = self.gpu.clone();
        self.ensure_target(size);
        let target = self.target.as_ref().unwrap();
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("soa-viewport") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("soa-viewport"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.msaa,
                    depth_slice: None,
                    resolve_target: Some(&target.resolved),
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Discard },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &target.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.uniform_group, &[]);
            pass.set_pipeline(&gpu.background);
            pass.draw(0..3, 0..1);
            let white = &self.groups[&(None, 0)];
            for (pipeline, mesh) in [(&gpu.opaque, &self.opaque), (&gpu.blended, &self.blended)] {
                let Some(buffer) = &mesh.buffer else { continue };
                if mesh.runs.is_empty() {
                    continue;
                }
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                for (k, r) in &mesh.runs {
                    let group = if opts.textures { self.groups.get(k).unwrap_or(white) } else { white };
                    pass.set_bind_group(1, group, &[]);
                    pass.draw(r.clone(), 0..1);
                }
            }
        }
        gpu.queue.submit([encoder.finish()]);
    }

    /// Draw, and read the picture back (RGBA, row major): for the tests.
    #[cfg(test)]
    pub fn picture(&mut self, cam: &Camera, size: [u32; 2], opts: Options) -> Vec<u8> {
        self.render(cam, size, opts);
        let t = self.target.as_ref().unwrap();
        let [w, h] = t.size;
        let row = (4 * w).div_ceil(256) * 256;
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("soa-read-back"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &t.texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.gpu.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        self.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();
        let data = buffer.slice(..).get_mapped_range().unwrap();
        (0..h as usize).flat_map(|y| data[y * row as usize..y * row as usize + 4 * w as usize].to_vec()).collect()
    }
}

impl Drop for Viewport {
    fn drop(&mut self) {
        if let (Some(t), Some(r)) = (self.target.take(), &self.gpu.renderer)
            && let Some(id) = t.id
        {
            r.write().free_texture(&id);
        }
    }
}
