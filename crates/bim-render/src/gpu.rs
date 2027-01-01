//! Headless offscreen `wgpu` renderer over [`RenderScene`].
//!
//! Renders instanced family meshes (`mesh_positions`, `mesh_indices`, `instances`, `instance_mesh`,
//! `instance_entity`) into offscreen color, normal, ID, and `Depth24PlusStencil8` attachments with:
//! * Perspective projection with `up = +z`, image `+x` right of view direction, PNG row 0 at top.
//! * Exact per-instance 24-bit RGB ID buffer (`0` = background, `instance_index + 1` = instance).
//! * Optional 6-plane section box with single-plane stencil-parity capped cut faces in one flat
//!   unlit cap color (no lighting, no SSAO).
//! * Optional screen-space ambient occlusion (SSAO) sampling depth and view-space normals.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::mpsc;

use bim_doc::EntityId;
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::RenderScene;

/// Background color (light cool slate, clearly separated from shaded walls and cap color).
const BG_COLOR: [f32; 4] = [224.0 / 255.0, 232.0 / 255.0, 240.0 / 255.0, 0.0];
/// Flat unlit section-cut cap color (terracotta, clearly distinct from background and shading).
const CAP_COLOR: [f32; 4] = [224.0 / 255.0, 92.0 / 255.0, 58.0 / 255.0, 0.0];

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const NORMAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const ID_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Uint;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;

const DEFAULT_FOVY_DEG: f64 = 45.0;
const SSAO_RADIUS: f32 = 0.8;
const SSAO_BIAS: f32 = 0.02;
const SSAO_STRENGTH: f32 = 1.6;
const UNIFORM_ALIGN: u64 = 256;

/// Error returned by the offscreen GPU renderer or PNG encoder.
#[derive(Debug, Clone)]
pub struct RenderError(pub String);

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RenderError {}

/// Perspective camera parameters (right-handed world space, default up `+z`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub eye: [f64; 3],
    pub target: [f64; 3],
    pub up: [f64; 3],
    pub fovy_deg: f64,
}

impl Camera {
    /// Creates a perspective camera with `up = +z` and vertical FOV `45°`.
    pub fn new(eye: [f64; 3], target: [f64; 3]) -> Self {
        Self {
            eye,
            target,
            up: [0.0, 0.0, 1.0],
            fovy_deg: DEFAULT_FOVY_DEG,
        }
    }
}

/// Options controlling one offscreen render frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderOptions {
    pub width: u32,
    pub height: u32,
    pub camera: Camera,
    /// Axis-aligned section box `[x0, y0, z0, x1, y1, z1]`, if active.
    pub section_box: Option<[f64; 6]>,
    /// Enables screen-space ambient occlusion on shaded (non-cap, non-background) pixels.
    pub ssao: bool,
}

/// Readback result of one rendered frame, top row first (`row 0 = top`).
#[derive(Debug, Clone)]
pub struct RenderOutput {
    pub width: u32,
    pub height: u32,
    /// Packed `RGB8` color pixels (`width * height * 3` bytes).
    pub color_rgb: Vec<u8>,
    /// Packed `RGB8` ID pixels (`width * height * 3` bytes). Background is `[0, 0, 0]`.
    pub id_rgb: Vec<u8>,
    /// `EntityId` per instance (`id_val = index + 1`).
    pub entity_ids: Vec<EntityId>,
    /// Description of the `wgpu` adapter backend/device used.
    pub adapter_info: String,
}

impl RenderOutput {
    /// Looks up the entity at top-left pixel `(px, py)`, or `None` for background/out-of-bounds.
    pub fn id_at(&self, px: u32, py: u32) -> Option<EntityId> {
        if px >= self.width || py >= self.height {
            return None;
        }
        let off = ((py as usize) * (self.width as usize) + (px as usize)) * 3;
        let r = self.id_rgb[off] as u32;
        let g = self.id_rgb[off + 1] as u32;
        let b = self.id_rgb[off + 2] as u32;
        let val = r | (g << 8) | (b << 16);
        if val == 0 {
            None
        } else {
            self.entity_ids.get((val - 1) as usize).copied()
        }
    }
}

/// Encodes packed top-down `RGB8` pixels into a PNG byte vector (pure Rust, no external tools).
pub fn encode_rgb_png(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, RenderError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(3))
        .ok_or_else(|| RenderError("image dimensions overflow".into()))?;
    if rgb.len() != expected {
        return Err(RenderError(format!(
            "RGB buffer length {} does not match {width}x{height}x3 ({expected})",
            rgb.len()
        )));
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder
            .write_header()
            .map_err(|e| RenderError(format!("PNG header error: {e}")))?;
        writer
            .write_image_data(rgb)
            .map_err(|e| RenderError(format!("PNG write error: {e}")))?;
    }
    Ok(out)
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct MeshVertex {
    pos: [f32; 3],
    normal: [f32; 3],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct InstanceData {
    col0: [f32; 4],
    col1: [f32; 4],
    col2: [f32; 4],
    col3: [f32; 4],
    id_val: u32,
    _pad: [u32; 3],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct FrameUniforms {
    view_proj: [[f32; 4]; 4],
    view: [[f32; 4]; 4],
    box_min: [f32; 4],
    box_max: [f32; 4],
    clip_plane: [f32; 4],
    cap_color: [f32; 4],
    bg_color: [f32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct SsaoUniforms {
    proj: [[f32; 4]; 4],
    inv_proj: [[f32; 4]; 4],
    params: [f32; 4],
}

const GEOM_SHADER: &str = r#"
struct FrameUniforms {
    view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    box_min: vec4<f32>,
    box_max: vec4<f32>,
    clip_plane: vec4<f32>,
    cap_color: vec4<f32>,
    bg_color: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: FrameUniforms;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) norm: vec3<f32>,
    @location(2) c0: vec4<f32>,
    @location(3) c1: vec4<f32>,
    @location(4) c2: vec4<f32>,
    @location(5) c3: vec4<f32>,
    @location(6) id_val: u32,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_n: vec3<f32>,
    @location(2) view_n: vec3<f32>,
    @location(3) @interpolate(flat) id_val: u32,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);
    let wp = model * vec4<f32>(in.pos, 1.0);
    let wn = normalize((model * vec4<f32>(in.norm, 0.0)).xyz);
    let vn = normalize((u.view * vec4<f32>(wn, 0.0)).xyz);
    var out: VsOut;
    out.clip_pos = u.view_proj * wp;
    out.world_pos = wp.xyz;
    out.world_n = wn;
    out.view_n = vn;
    out.id_val = in.id_val;
    return out;
}

struct FsOut {
    @location(0) color: vec4<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) id: vec4<u32>,
};

@fragment
fn fs_geom(in: VsOut) -> FsOut {
    if (u.box_min.w > 0.5) {
        let eps = 1e-5;
        if (in.world_pos.x < u.box_min.x - eps || in.world_pos.x > u.box_max.x + eps ||
            in.world_pos.y < u.box_min.y - eps || in.world_pos.y > u.box_max.y + eps ||
            in.world_pos.z < u.box_min.z - eps || in.world_pos.z > u.box_max.z + eps) {
            discard;
        }
    }

    let n = normalize(in.world_n);
    let key_dir = normalize(vec3<f32>(0.45, 0.65, 0.75));
    let fill_dir = normalize(vec3<f32>(-0.6, -0.5, 0.4));
    let ndl_key = max(dot(n, key_dir), 0.0);
    let ndl_fill = max(dot(n, fill_dir), 0.0);
    let hemi = 0.08 * (0.5 * n.z + 0.5);
    let light = clamp(0.38 + hemi + 0.50 * ndl_key + 0.25 * ndl_fill, 0.0, 1.0);
    let albedo = vec3<f32>(162.0 / 255.0, 154.0 / 255.0, 142.0 / 255.0);
    let rgb = albedo * light;

    let vn = normalize(in.view_n);
    let id = in.id_val;
    var out: FsOut;
    out.color = vec4<f32>(rgb, 1.0);
    out.normal = vec4<f32>(vn * 0.5 + 0.5, 1.0);
    out.id = vec4<u32>(id & 255u, (id >> 8u) & 255u, (id >> 16u) & 255u, 255u);
    return out;
}

@fragment
fn fs_stencil(in: VsOut) {
    let dist = dot(in.world_pos, u.clip_plane.xyz) - u.clip_plane.w;
    if (dist > 1e-5) {
        discard;
    }
}

struct CapVsOut {
    @builtin(position) clip_pos: vec4<f32>,
};

@vertex
fn vs_cap(@location(0) pos: vec3<f32>) -> CapVsOut {
    var out: CapVsOut;
    out.clip_pos = u.view_proj * vec4<f32>(pos, 1.0);
    return out;
}

@fragment
fn fs_cap() -> @location(0) vec4<f32> {
    return vec4<f32>(u.cap_color.rgb, 0.0);
}
"#;

const SSAO_SHADER: &str = r#"
struct SsaoUniforms {
    proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    params: vec4<f32>, // x = radius, y = bias, z = strength, w = enabled
};

@group(0) @binding(0)
var<uniform> u: SsaoUniforms;
@group(0) @binding(1)
var color_tex: texture_2d<f32>;
@group(0) @binding(2)
var normal_tex: texture_2d<f32>;
@group(0) @binding(3)
var depth_tex: texture_depth_2d;

@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vi & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn view_pos_from_depth(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, (1.0 - uv.y) * 2.0 - 1.0, depth, 1.0);
    let p = u.inv_proj * ndc;
    return p.xyz / p.w;
}

const SAMPLE_COUNT: u32 = 24u;
const GOLDEN_ANGLE: f32 = 2.39996323;

@fragment
fn fs_ssao(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let dims_u = textureDimensions(color_tex);
    let dims_i = vec2<i32>(dims_u);
    let dims_f = vec2<f32>(dims_u);
    let px = clamp(vec2<i32>(frag_coord.xy), vec2<i32>(0), dims_i - vec2<i32>(1));
    let base = textureLoad(color_tex, px, 0);

    // Alpha == 0 marks background and section-box caps (no lighting, no SSAO).
    if (u.params.w < 0.5 || base.a < 0.5) {
        return vec4<f32>(base.rgb, 1.0);
    }

    let depth = textureLoad(depth_tex, px, 0);
    if (depth >= 0.99999) {
        return vec4<f32>(base.rgb, 1.0);
    }

    let uv = (vec2<f32>(px) + 0.5) / dims_f;
    let pos_v = view_pos_from_depth(uv, depth);
    let n_raw = textureLoad(normal_tex, px, 0).xyz * 2.0 - 1.0;
    let n_v = normalize(n_raw);

    let ref_vec = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n_v.z) > 0.9);
    let t0 = normalize(cross(ref_vec, n_v));
    let b0 = cross(n_v, t0);

    let rot_hash = fract(sin(dot(vec2<f32>(px), vec2<f32>(12.9898, 78.233))) * 43758.5453);
    let angle = rot_hash * 6.2831853;
    let ca = cos(angle);
    let sa = sin(angle);
    let tangent = t0 * ca + b0 * sa;
    let bitangent = -t0 * sa + b0 * ca;

    let radius = u.params.x;
    let bias = u.params.y;
    let strength = u.params.z;

    var occlusion = 0.0;
    for (var i: u32 = 0u; i < SAMPLE_COUNT; i = i + 1u) {
        let fi = f32(i);
        let z_t = 0.08 + 0.92 * ((fi + 0.5) / f32(SAMPLE_COUNT));
        let r_xy = sqrt(max(1.0 - z_t * z_t, 0.0));
        let phi = fi * GOLDEN_ANGLE;
        let dir_t = vec3<f32>(cos(phi) * r_xy, sin(phi) * r_xy, z_t);

        let r_idx = f32((i * 7u + 3u) % SAMPLE_COUNT) / f32(SAMPLE_COUNT - 1u);
        let scale = 0.12 + 0.88 * (r_idx * r_idx);
        let sample_dir = tangent * dir_t.x + bitangent * dir_t.y + n_v * dir_t.z;
        let sample_pos = pos_v + sample_dir * (radius * scale);

        let s_clip = u.proj * vec4<f32>(sample_pos, 1.0);
        if (s_clip.w <= 1e-5) {
            continue;
        }
        let s_ndc = s_clip.xyz / s_clip.w;
        let s_uv = vec2<f32>(s_ndc.x * 0.5 + 0.5, 0.5 - s_ndc.y * 0.5);
        if (s_uv.x < 0.0 || s_uv.x >= 1.0 || s_uv.y < 0.0 || s_uv.y >= 1.0) {
            continue;
        }
        let s_px = clamp(vec2<i32>(s_uv * dims_f), vec2<i32>(0), dims_i - vec2<i32>(1));
        let s_depth = textureLoad(depth_tex, s_px, 0);
        if (s_depth >= 0.99999) {
            continue;
        }
        let occ_pos = view_pos_from_depth((vec2<f32>(s_px) + 0.5) / dims_f, s_depth);
        let dist = length(occ_pos - pos_v);
        if (occ_pos.z >= sample_pos.z + bias && dist <= radius * 1.25) {
            let weight = 1.0 - smoothstep(0.0, radius * 1.25, dist);
            occlusion = occlusion + (0.35 + 0.65 * weight);
        }
    }

    let ao = clamp(1.0 - (occlusion / f32(SAMPLE_COUNT)) * strength, 0.25, 1.0);
    return vec4<f32>(base.rgb * ao, 1.0);
}
"#;

/// Reusable headless `wgpu` renderer holding compiled device, queue, and pipelines.
pub struct GpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    geom_bgl: wgpu::BindGroupLayout,
    ssao_bgl: wgpu::BindGroupLayout,
    geom_pipeline: wgpu::RenderPipeline,
    stencil_pipeline: wgpu::RenderPipeline,
    cap_pipeline: wgpu::RenderPipeline,
    ssao_pipeline: wgpu::RenderPipeline,
    adapter_info: String,
}

impl GpuRenderer {
    /// Initializes a headless `wgpu` adapter (preferring hardware, falling back to CPU/Lavapipe).
    pub fn new() -> Result<Self, RenderError> {
        let (adapter, info_str) = request_headless_adapter()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("openbim-renderer"),
            ..Default::default()
        }))
        .map_err(|e| RenderError(format!("wgpu request_device failed ({info_str}): {e}")))?;

        let geom_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("geom-bgl"),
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

        let ssao_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssao-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let geom_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("geom-shader"),
            source: wgpu::ShaderSource::Wgsl(GEOM_SHADER.into()),
        });
        let ssao_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ssao-shader"),
            source: wgpu::ShaderSource::Wgsl(SSAO_SHADER.into()),
        });

        let geom_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("geom-layout"),
            bind_group_layouts: &[Some(&geom_bgl)],
            ..Default::default()
        });
        let ssao_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ssao-layout"),
            bind_group_layouts: &[Some(&ssao_bgl)],
            ..Default::default()
        });

        let mesh_vbl = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<MeshVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x3,
                },
            ],
        };
        let inst_vbl = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceData>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 5,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 64,
                    shader_location: 6,
                    format: wgpu::VertexFormat::Uint32,
                },
            ],
        };

        let geom_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("geom-pipeline"),
            layout: Some(&geom_layout),
            vertex: wgpu::VertexState {
                module: &geom_module,
                entry_point: Some("vs_main"),
                buffers: &[Some(mesh_vbl.clone()), Some(inst_vbl.clone())],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &geom_module,
                entry_point: Some("fs_geom"),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: COLOR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: NORMAL_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: ID_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        let stencil_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("stencil-pipeline"),
            layout: Some(&geom_layout),
            vertex: wgpu::VertexState {
                module: &geom_module,
                entry_point: Some("vs_main"),
                buffers: &[Some(mesh_vbl), Some(inst_vbl)],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState {
                    front: wgpu::StencilFaceState {
                        compare: wgpu::CompareFunction::Always,
                        fail_op: wgpu::StencilOperation::DecrementWrap,
                        depth_fail_op: wgpu::StencilOperation::DecrementWrap,
                        pass_op: wgpu::StencilOperation::DecrementWrap,
                    },
                    back: wgpu::StencilFaceState {
                        compare: wgpu::CompareFunction::Always,
                        fail_op: wgpu::StencilOperation::IncrementWrap,
                        depth_fail_op: wgpu::StencilOperation::IncrementWrap,
                        pass_op: wgpu::StencilOperation::IncrementWrap,
                    },
                    read_mask: 0xff,
                    write_mask: 0xff,
                },
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &geom_module,
                entry_point: Some("fs_stencil"),
                targets: &[],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        let cap_vbl = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<[f32; 3]>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x3,
            }],
        };
        let cap_face_state = wgpu::StencilFaceState {
            compare: wgpu::CompareFunction::NotEqual,
            fail_op: wgpu::StencilOperation::Keep,
            depth_fail_op: wgpu::StencilOperation::Keep,
            pass_op: wgpu::StencilOperation::Keep,
        };
        let cap_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cap-pipeline"),
            layout: Some(&geom_layout),
            vertex: wgpu::VertexState {
                module: &geom_module,
                entry_point: Some("vs_cap"),
                buffers: &[Some(cap_vbl)],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState {
                    front: cap_face_state,
                    back: cap_face_state,
                    read_mask: 0xff,
                    write_mask: 0x00,
                },
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &geom_module,
                entry_point: Some("fs_cap"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        let ssao_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ssao-pipeline"),
            layout: Some(&ssao_layout),
            vertex: wgpu::VertexState {
                module: &ssao_module,
                entry_point: Some("vs_full"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &ssao_module,
                entry_point: Some("fs_ssao"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        Ok(Self {
            device,
            queue,
            geom_bgl,
            ssao_bgl,
            geom_pipeline,
            stencil_pipeline,
            cap_pipeline,
            ssao_pipeline,
            adapter_info: info_str,
        })
    }

    /// Returns a human-readable description of the active `wgpu` backend/device.
    pub fn adapter_info(&self) -> &str {
        &self.adapter_info
    }

    /// Renders `scene` offscreen using `opts` and reads back top-down RGB color and ID images.
    pub fn render(&self, scene: &RenderScene, opts: &RenderOptions) -> Result<RenderOutput, RenderError> {
        let w = opts.width;
        let h = opts.height;
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return Err(RenderError(format!("invalid render size {w}x{h}")));
        }

        let (view_m, proj_m, view_proj_m, inv_proj_m) = build_camera_matrices(&opts.camera, w, h, scene)?;

        // Group instances by family mesh so each family mesh is drawn with one instanced draw call.
        let inst_mats = scene.instances();
        let inst_meshes = scene.instance_mesh();
        let inst_entities = scene.instance_entity();
        let inst_count = inst_meshes.len();

        let mut entity_ids = Vec::with_capacity(inst_count);
        let mut by_mesh: BTreeMap<u32, Vec<InstanceData>> = BTreeMap::new();
        for inst in 0..inst_count {
            let ent_idx = inst_entities[inst];
            entity_ids.push(scene.entity_id(ent_idx));
            let mesh_id = inst_meshes[inst];
            let m = &inst_mats[inst * 16..inst * 16 + 16];
            let data = InstanceData {
                col0: [m[0], m[1], m[2], m[3]],
                col1: [m[4], m[5], m[6], m[7]],
                col2: [m[8], m[9], m[10], m[11]],
                col3: [m[12], m[13], m[14], m[15]],
                id_val: (inst as u32) + 1,
                _pad: [0; 3],
            };
            by_mesh.entry(mesh_id).or_default().push(data);
        }

        struct GpuMeshBatch {
            vbuf: wgpu::Buffer,
            ibuf: wgpu::Buffer,
            inst_buf: wgpu::Buffer,
            index_count: u32,
            instance_count: u32,
        }

        let mut batches = Vec::with_capacity(by_mesh.len());
        for (mesh_id, instances) in by_mesh {
            let pos = scene.mesh_positions(mesh_id);
            let idx = scene.mesh_indices(mesh_id);
            if pos.is_empty() || idx.is_empty() || instances.is_empty() {
                continue;
            }
            let nv = pos.len() / 3;
            let mut accum_n = vec![[0.0f32; 3]; nv];
            for tri in idx.chunks_exact(3) {
                let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                let p0 = [pos[3 * i0], pos[3 * i0 + 1], pos[3 * i0 + 2]];
                let p1 = [pos[3 * i1], pos[3 * i1 + 1], pos[3 * i1 + 2]];
                let p2 = [pos[3 * i2], pos[3 * i2 + 1], pos[3 * i2 + 2]];
                let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
                let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
                let fnrm = cross3_f32(e1, e2);
                for &vi in &[i0, i1, i2] {
                    accum_n[vi][0] += fnrm[0];
                    accum_n[vi][1] += fnrm[1];
                    accum_n[vi][2] += fnrm[2];
                }
            }
            let mut verts = Vec::with_capacity(nv);
            for i in 0..nv {
                let n = normalize3_f32(accum_n[i]);
                verts.push(MeshVertex {
                    pos: [pos[3 * i], pos[3 * i + 1], pos[3 * i + 2]],
                    normal: n,
                });
            }
            let vbuf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh-vb"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let ibuf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh-ib"),
                contents: bytemuck::cast_slice(idx),
                usage: wgpu::BufferUsages::INDEX,
            });
            let inst_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh-inst"),
                contents: bytemuck::cast_slice(&instances),
                usage: wgpu::BufferUsages::VERTEX,
            });
            batches.push(GpuMeshBatch {
                vbuf,
                ibuf,
                inst_buf,
                index_count: idx.len() as u32,
                instance_count: instances.len() as u32,
            });
        }

        // Create offscreen textures.
        let tex_size = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let mk_tex = |label, format, usage| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: tex_size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let color_tex = mk_tex(
            "color-tex",
            COLOR_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let normal_tex = mk_tex(
            "normal-tex",
            NORMAL_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let id_tex = mk_tex(
            "id-tex",
            ID_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let depth_tex = mk_tex(
            "depth-stencil-tex",
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let final_tex = mk_tex(
            "final-tex",
            COLOR_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );

        let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let normal_view = normal_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let id_view = id_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_stencil_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_only_view = depth_tex.create_view(&wgpu::TextureViewDescriptor {
            aspect: wgpu::TextureAspect::DepthOnly,
            ..Default::default()
        });
        let final_view = final_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let (box_min, box_max) = match opts.section_box {
            Some(b) => (
                [b[0] as f32, b[1] as f32, b[2] as f32, 1.0],
                [b[3] as f32, b[4] as f32, b[5] as f32, 1.0],
            ),
            None => ([0.0; 4], [0.0; 4]),
        };

        let make_frame_bg = |label, clip_plane: [f32; 4]| {
            let uniform = FrameUniforms {
                view_proj: view_proj_m,
                view: view_m,
                box_min,
                box_max,
                clip_plane,
                cap_color: CAP_COLOR,
                bg_color: BG_COLOR,
            };
            let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::bytes_of(&uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.geom_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buf.as_entire_binding(),
                }],
            })
        };

        let geom_bg = make_frame_bg("geom-bg", [0.0; 4]);

        struct CapPassData {
            bg: wgpu::BindGroup,
            quad_vb: wgpu::Buffer,
            quad_ib: wgpu::Buffer,
        }

        let mut cap_passes = Vec::new();
        if let Some(b) = opts.section_box {
            let eye = opts.camera.eye;
            let [x0, y0, z0, x1, y1, z1] = b;
            let faces: [([f64; 3], [f64; 3], [[f32; 3]; 4]); 6] = [
                (
                    [-1.0, 0.0, 0.0],
                    [x0, y0, z0],
                    [
                        [x0 as f32, y0 as f32, z0 as f32],
                        [x0 as f32, y0 as f32, z1 as f32],
                        [x0 as f32, y1 as f32, z1 as f32],
                        [x0 as f32, y1 as f32, z0 as f32],
                    ],
                ),
                (
                    [1.0, 0.0, 0.0],
                    [x1, y0, z0],
                    [
                        [x1 as f32, y0 as f32, z0 as f32],
                        [x1 as f32, y1 as f32, z0 as f32],
                        [x1 as f32, y1 as f32, z1 as f32],
                        [x1 as f32, y0 as f32, z1 as f32],
                    ],
                ),
                (
                    [0.0, -1.0, 0.0],
                    [x0, y0, z0],
                    [
                        [x0 as f32, y0 as f32, z0 as f32],
                        [x1 as f32, y0 as f32, z0 as f32],
                        [x1 as f32, y0 as f32, z1 as f32],
                        [x0 as f32, y0 as f32, z1 as f32],
                    ],
                ),
                (
                    [0.0, 1.0, 0.0],
                    [x0, y1, z0],
                    [
                        [x0 as f32, y1 as f32, z0 as f32],
                        [x0 as f32, y1 as f32, z1 as f32],
                        [x1 as f32, y1 as f32, z1 as f32],
                        [x1 as f32, y1 as f32, z0 as f32],
                    ],
                ),
                (
                    [0.0, 0.0, -1.0],
                    [x0, y0, z0],
                    [
                        [x0 as f32, y0 as f32, z0 as f32],
                        [x0 as f32, y1 as f32, z0 as f32],
                        [x1 as f32, y1 as f32, z0 as f32],
                        [x1 as f32, y0 as f32, z0 as f32],
                    ],
                ),
                (
                    [0.0, 0.0, 1.0],
                    [x0, y0, z1],
                    [
                        [x0 as f32, y0 as f32, z1 as f32],
                        [x1 as f32, y0 as f32, z1 as f32],
                        [x1 as f32, y1 as f32, z1 as f32],
                        [x0 as f32, y1 as f32, z1 as f32],
                    ],
                ),
            ];
            let quad_indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
            for (fi, (n, p0, verts)) in faces.into_iter().enumerate() {
                let side = (eye[0] - p0[0]) * n[0] + (eye[1] - p0[1]) * n[1] + (eye[2] - p0[2]) * n[2];
                if side <= 0.0 {
                    continue;
                }
                let d = n[0] * p0[0] + n[1] * p0[1] + n[2] * p0[2];
                let clip_plane = [n[0] as f32, n[1] as f32, n[2] as f32, d as f32];
                let bg = make_frame_bg("cap-bg", clip_plane);
                let quad_vb = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(&format!("cap-vb-{fi}")),
                    contents: bytemuck::cast_slice(&verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let quad_ib = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(&format!("cap-ib-{fi}")),
                    contents: bytemuck::cast_slice(&quad_indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                cap_passes.push(CapPassData { bg, quad_vb, quad_ib });
            }
        }

        let ssao_uniform = SsaoUniforms {
            proj: proj_m,
            inv_proj: inv_proj_m,
            params: [
                SSAO_RADIUS,
                SSAO_BIAS,
                SSAO_STRENGTH,
                if opts.ssao { 1.0 } else { 0.0 },
            ],
        };
        let ssao_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ssao-uniform"),
            contents: bytemuck::bytes_of(&ssao_uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let ssao_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssao-bg"),
            layout: &self.ssao_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ssao_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&depth_only_view),
                },
            ],
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-encoder"),
            });

        // 1. Geometry pass (color + view-space normal + ID + depth).
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("geom-pass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: BG_COLOR[0] as f64,
                                g: BG_COLOR[1] as f64,
                                b: BG_COLOR[2] as f64,
                                a: 0.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &normal_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.5,
                                g: 0.5,
                                b: 1.0,
                                a: 0.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &id_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_stencil_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Store,
                    }),
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.geom_pipeline);
            pass.set_bind_group(0, &geom_bg, &[]);
            for b in &batches {
                pass.set_vertex_buffer(0, b.vbuf.slice(..));
                pass.set_vertex_buffer(1, b.inst_buf.slice(..));
                pass.set_index_buffer(b.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..b.index_count, 0, 0..b.instance_count);
            }
        }

        // 2. Section-box stencil-capped cut faces (at most 3 front-facing planes of the box).
        for cap in &cap_passes {
            // 2a. Stencil parity count over geometry strictly behind this single plane.
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("stencil-count-pass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_stencil_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0),
                            store: wgpu::StoreOp::Store,
                        }),
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.stencil_pipeline);
                pass.set_bind_group(0, &cap.bg, &[]);
                for b in &batches {
                    pass.set_vertex_buffer(0, b.vbuf.slice(..));
                    pass.set_vertex_buffer(1, b.inst_buf.slice(..));
                    pass.set_index_buffer(b.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..b.index_count, 0, 0..b.instance_count);
                }
            }
            // 2b. Fill flat unlit cap color + depth where stencil != 0.
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("cap-fill-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_stencil_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.cap_pipeline);
                pass.set_bind_group(0, &cap.bg, &[]);
                pass.set_stencil_reference(0);
                pass.set_vertex_buffer(0, cap.quad_vb.slice(..));
                pass.set_index_buffer(cap.quad_ib.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..6, 0, 0..1);
            }
        }

        // 3. Fullscreen SSAO composite pass (writes opaque RGB into `final_tex`).
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ssao-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &final_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.ssao_pipeline);
            pass.set_bind_group(0, &ssao_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // 4. Copy color and ID textures to readback buffers.
        let unpadded_bpr = w * 4;
        let padded_bpr = (unpadded_bpr + (UNIFORM_ALIGN as u32) - 1) & !((UNIFORM_ALIGN as u32) - 1);
        let buf_size = (padded_bpr as u64) * (h as u64);

        let color_read = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("color-readback"),
            size: buf_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let id_read = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("id-readback"),
            size: buf_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let copy_layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(padded_bpr),
            rows_per_image: Some(h),
        };
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &final_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &color_read,
                layout: copy_layout,
            },
            tex_size,
        );
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &id_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &id_read,
                layout: copy_layout,
            },
            tex_size,
        );

        self.queue.submit(Some(encoder.finish()));

        let color_rgb = readback_rgb(&self.device, &color_read, w, h, padded_bpr)?;
        let id_rgb = readback_rgb(&self.device, &id_read, w, h, padded_bpr)?;

        Ok(RenderOutput {
            width: w,
            height: h,
            color_rgb,
            id_rgb,
            entity_ids,
            adapter_info: self.adapter_info.clone(),
        })
    }
}

/// Convenience entry point creating a [`GpuRenderer`] and rendering one frame of `scene`.
pub fn render_scene(scene: &RenderScene, opts: &RenderOptions) -> Result<RenderOutput, RenderError> {
    let renderer = GpuRenderer::new()?;
    renderer.render(scene, opts)
}

fn request_headless_adapter() -> Result<(wgpu::Adapter, String), RenderError> {
    let mut errors = Vec::new();
    for (label, backends) in [
        ("PRIMARY", wgpu::Backends::PRIMARY),
        ("GL", wgpu::Backends::GL),
    ] {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = backends;
        let instance = wgpu::Instance::new(desc);
        for fallback in [false, true] {
            let opts = wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: fallback,
                compatible_surface: None,
                ..Default::default()
            };
            match pollster::block_on(instance.request_adapter(&opts)) {
                Ok(adapter) => {
                    let info = adapter.get_info();
                    let s = format!("{:?} ({:?}): {}", info.backend, info.device_type, info.name);
                    return Ok((adapter, s));
                }
                Err(e) => errors.push(format!("{label} fallback={fallback}: {e}")),
            }
        }
    }
    Err(RenderError(format!(
        "no headless wgpu adapter available: {}",
        errors.join("; ")
    )))
}

fn readback_rgb(
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
    width: u32,
    height: u32,
    padded_bpr: u32,
) -> Result<Vec<u8>, RenderError> {
    let slice = buffer.slice(..);
    let (tx, rx) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .map_err(|e| RenderError(format!("wgpu poll failed: {e}")))?;
    rx.recv()
        .map_err(|_| RenderError("buffer map callback dropped".into()))?
        .map_err(|e| RenderError(format!("buffer map failed: {e}")))?;

    let view = slice
        .get_mapped_range()
        .map_err(|e| RenderError(format!("get_mapped_range failed: {e}")))?;
    let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
    for y in 0..height as usize {
        let row = &view[y * (padded_bpr as usize)..y * (padded_bpr as usize) + (width as usize) * 4];
        for px in row.chunks_exact(4) {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
        }
    }
    drop(view);
    buffer.unmap();
    Ok(rgb)
}

fn build_camera_matrices(
    cam: &Camera,
    width: u32,
    height: u32,
    scene: &RenderScene,
) -> Result<([[f32; 4]; 4], [[f32; 4]; 4], [[f32; 4]; 4], [[f32; 4]; 4]), RenderError> {
    let fwd_raw = sub3(cam.target, cam.eye);
    let dist = norm3(fwd_raw);
    if !dist.is_finite() || dist < 1e-9 {
        return Err(RenderError("camera eye and target must be distinct".into()));
    }
    let forward = scale3(fwd_raw, 1.0 / dist);
    let up_in = normalize3(cam.up).ok_or_else(|| RenderError("camera up vector is zero".into()))?;
    let right_raw = cross3(forward, up_in);
    let right = normalize3(right_raw)
        .ok_or_else(|| RenderError("camera view direction is parallel to up vector".into()))?;
    let cam_up = cross3(right, forward);

    // Right-handed view matrix: x = right, y = cam_up, z = -forward.
    let z_axis = scale3(forward, -1.0);
    let tx = -dot3(right, cam.eye);
    let ty = -dot3(cam_up, cam.eye);
    let tz = -dot3(z_axis, cam.eye);
    let view = [
        [right[0], cam_up[0], z_axis[0], 0.0],
        [right[1], cam_up[1], z_axis[1], 0.0],
        [right[2], cam_up[2], z_axis[2], 0.0],
        [tx, ty, tz, 1.0],
    ];

    // Estimate generous far clip from scene vertex extents + target distance.
    let mut max_d = dist;
    let pos = scene.positions();
    for v in pos.chunks_exact(3) {
        let dx = v[0] as f64 - cam.eye[0];
        let dy = v[1] as f64 - cam.eye[1];
        let dz = v[2] as f64 - cam.eye[2];
        let d = (dx * dx + dy * dy + dz * dz).sqrt();
        if d > max_d {
            max_d = d;
        }
    }
    let near = (dist * 0.01).clamp(0.05, 0.5);
    let far = (max_d * 2.5 + 100.0).max(near + 10.0);

    let aspect = (width as f64) / (height as f64);
    let fovy_rad = cam.fovy_deg.to_radians();
    let f = 1.0 / (0.5 * fovy_rad).tan();
    let nf = 1.0 / (near - far);
    let proj = [
        [f / aspect, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, far * nf, -1.0],
        [0.0, 0.0, far * near * nf, 0.0],
    ];
    let inv_proj = [
        [aspect / f, 0.0, 0.0, 0.0],
        [0.0, 1.0 / f, 0.0, 0.0],
        [0.0, 0.0, 0.0, (near - far) / (far * near)],
        [0.0, 0.0, -1.0, 1.0 / near],
    ];

    let view_proj = mul_mat4(proj, view);
    Ok((to_f32_mat4(view), to_f32_mat4(proj), to_f32_mat4(view_proj), to_f32_mat4(inv_proj)))
}

#[inline]
fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn norm3(a: [f64; 3]) -> f64 {
    dot3(a, a).sqrt()
}

#[inline]
fn scale3(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
fn normalize3(a: [f64; 3]) -> Option<[f64; 3]> {
    let n = norm3(a);
    if n > 1e-12 && n.is_finite() {
        Some(scale3(a, 1.0 / n))
    } else {
        None
    }
}

#[inline]
fn cross3_f32(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn normalize3_f32(a: [f32; 3]) -> [f32; 3] {
    let len = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if len > 1e-12 {
        [a[0] / len, a[1] / len, a[2] / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn mul_mat4(a: [[f64; 4]; 4], b: [[f64; 4]; 4]) -> [[f64; 4]; 4] {
    let mut out = [[0.0; 4]; 4];
    for c in 0..4 {
        for r in 0..4 {
            out[c][r] = a[0][r] * b[c][0]
                + a[1][r] * b[c][1]
                + a[2][r] * b[c][2]
                + a[3][r] * b[c][3];
        }
    }
    out
}

fn to_f32_mat4(m: [[f64; 4]; 4]) -> [[f32; 4]; 4] {
    [
        [m[0][0] as f32, m[0][1] as f32, m[0][2] as f32, m[0][3] as f32],
        [m[1][0] as f32, m[1][1] as f32, m[1][2] as f32, m[1][3] as f32],
        [m[2][0] as f32, m[2][1] as f32, m[2][2] as f32, m[2][3] as f32],
        [m[3][0] as f32, m[3][1] as f32, m[3][2] as f32, m[3][3] as f32],
    ]
}
