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
use bim_spatial::Aabb;
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::bvh::InstanceBvh;
use crate::{BufferKind, DirtyRange, RenderScene};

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
    // Model and view rotations are orthonormal (det = +1), so normals remain unit length.
    let wn = (model * vec4<f32>(in.norm, 0.0)).xyz;
    let vn = (u.view * vec4<f32>(wn, 0.0)).xyz;
    var out: VsOut;
    out.clip_pos = u.view_proj * wp;
    out.world_pos = wp.xyz;
    out.world_n = wn;
    out.view_n = vn;
    out.id_val = in.id_val;
    return out;
}

struct StencilVsIn {
    @location(0) pos: vec3<f32>,
    @location(2) c0: vec4<f32>,
    @location(3) c1: vec4<f32>,
    @location(4) c2: vec4<f32>,
    @location(5) c3: vec4<f32>,
};

struct StencilVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
};

@vertex
fn vs_stencil(in: StencilVsIn) -> StencilVsOut {
    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);
    let wp = model * vec4<f32>(in.pos, 1.0);
    var out: StencilVsOut;
    out.clip_pos = u.view_proj * wp;
    out.world_pos = wp.xyz;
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

    let n = in.world_n;
    let key_dir = vec3<f32>(0.40905, 0.59085, 0.68175);
    let fill_dir = vec3<f32>(-0.68376, -0.56980, 0.45584);
    let ndl_key = max(dot(n, key_dir), 0.0);
    let ndl_fill = max(dot(n, fill_dir), 0.0);
    let hemi = 0.08 * (0.5 * n.z + 0.5);
    let light = clamp(0.38 + hemi + 0.50 * ndl_key + 0.25 * ndl_fill, 0.0, 1.0);
    let albedo = vec3<f32>(162.0 / 255.0, 154.0 / 255.0, 142.0 / 255.0);
    let rgb = albedo * light;

    let id = in.id_val;
    var out: FsOut;
    out.color = vec4<f32>(rgb, 1.0);
    out.normal = vec4<f32>(in.view_n * 0.5 + 0.5, 1.0);
    out.id = vec4<u32>(id & 255u, (id >> 8u) & 255u, (id >> 16u) & 255u, 255u);
    return out;
}

@fragment
fn fs_stencil(in: StencilVsOut) {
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

// Analytical inverse of our right-handed perspective matrix (only 5 nonzero entries).
fn view_pos_from_depth(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc_x = uv.x * 2.0 - 1.0;
    let ndc_y = 1.0 - uv.y * 2.0;
    let inv_w = 1.0 / (u.inv_proj[2][3] * depth + u.inv_proj[3][3]);
    return vec3<f32>(
        u.inv_proj[0][0] * ndc_x * inv_w,
        u.inv_proj[1][1] * ndc_y * inv_w,
        -inv_w,
    );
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
    let n_v = normalize(textureLoad(normal_tex, px, 0).xyz * 2.0 - 1.0);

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
    let max_dist = radius * 1.25;
    let p00 = u.proj[0][0];
    let p11 = u.proj[1][1];
    let pos_clip_x = p00 * pos_v.x;
    let pos_clip_y = p11 * pos_v.y;

    var occlusion = 0.0;
    for (var i: u32 = 0u; i < SAMPLE_COUNT; i = i + 1u) {
        let fi = f32(i);
        let z_t = 0.08 + 0.92 * ((fi + 0.5) / f32(SAMPLE_COUNT));
        let r_xy = sqrt(max(1.0 - z_t * z_t, 0.0));
        let phi = fi * GOLDEN_ANGLE;
        let dir_t = vec3<f32>(cos(phi) * r_xy, sin(phi) * r_xy, z_t);

        let r_idx = f32((i * 7u + 3u) % SAMPLE_COUNT) / f32(SAMPLE_COUNT - 1u);
        let dist_r = radius * (0.12 + 0.88 * (r_idx * r_idx));
        let sample_dir = tangent * dir_t.x + bitangent * dir_t.y + n_v * dir_t.z;
        let sample_pos = pos_v + sample_dir * dist_r;

        let s_w = -sample_pos.z;
        if (s_w <= 1e-5) {
            continue;
        }
        let inv_sw = 1.0 / s_w;
        let s_uv = vec2<f32>(
            (pos_clip_x + p00 * sample_dir.x * dist_r) * inv_sw * 0.5 + 0.5,
            0.5 - (pos_clip_y + p11 * sample_dir.y * dist_r) * inv_sw * 0.5,
        );
        if (s_uv.x < 0.0 || s_uv.x >= 1.0 || s_uv.y < 0.0 || s_uv.y >= 1.0) {
            continue;
        }
        let s_px = clamp(vec2<i32>(s_uv * dims_f), vec2<i32>(0), dims_i - vec2<i32>(1));
        let s_depth = textureLoad(depth_tex, s_px, 0);
        if (s_depth >= 0.99999) {
            continue;
        }
        let occ_pos = view_pos_from_depth((vec2<f32>(s_px) + 0.5) / dims_f, s_depth);
        if (occ_pos.z >= sample_pos.z + bias) {
            let dvec = occ_pos - pos_v;
            let dist2 = dot(dvec, dvec);
            if (dist2 <= max_dist * max_dist) {
                let weight = 1.0 - smoothstep(0.0, max_dist, sqrt(dist2));
                occlusion = occlusion + (0.35 + 0.65 * weight);
            }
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
                entry_point: Some("vs_stencil"),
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

    /// Uploads `scene` into persistent, spatially clustered GPU buffers with a cluster BVH for
    /// fast frustum, section-box, and cap-plane culling across repeated frames.
    pub fn upload_scene(&self, scene: &RenderScene) -> GpuScene {
        let mut gpu = GpuScene::empty();
        gpu.rebuild_from_scene(&self.device, scene);
        gpu
    }

    /// Applies incremental `dirty` ranges from `scene` to `gpu`, updating only modified GPU
    /// instance slots and refitting touched clusters. Mesh-family changes migrate only the moved
    /// instances instead of rebuilding the whole scene.
    pub fn update_scene(&self, gpu: &mut GpuScene, scene: &RenderScene, dirty: &[DirtyRange]) {
        if dirty.is_empty() {
            return;
        }
        let inst_count = scene.instance_mesh().len();
        if inst_count != gpu.inst_loc.len() {
            gpu.rebuild_from_scene(&self.device, scene);
            return;
        }
        let mut changed: Vec<usize> = Vec::new();
        for r in dirty {
            match r.kind {
                BufferKind::Instances => {
                    let s = r.start / 16;
                    let e = (r.end + 15) / 16;
                    changed.extend(s..e.min(inst_count));
                }
                BufferKind::InstanceMesh | BufferKind::InstanceEntity => {
                    changed.extend(r.start..r.end.min(inst_count));
                }
                _ => {}
            }
        }
        if changed.is_empty() {
            return;
        }
        changed.sort_unstable();
        changed.dedup();
        if changed.len() > inst_count / 16 + 64 {
            gpu.rebuild_from_scene(&self.device, scene);
            return;
        }

        let inst_meshes = scene.instance_mesh();
        let inst_entities = scene.instance_entity();
        let inst_mats = scene.instances();
        let inst_bounds = scene.instance_bounds();
        let inst_stride = std::mem::size_of::<InstanceData>() as u64;
        let zero_inst = InstanceData::zeroed();
        let mut touched_clusters: Vec<usize> = Vec::new();
        let mut added_cluster = false;
        let mut grown_meshes: Vec<usize> = Vec::new();

        for &inst in &changed {
            let (old_mesh, old_slot, old_ci) = gpu.inst_loc[inst];
            let new_mesh = inst_meshes[inst];
            gpu.entity_ids[inst] = scene.entity_id(inst_entities[inst]);
            let m = &inst_mats[inst * 16..inst * 16 + 16];
            let data = InstanceData {
                col0: [m[0], m[1], m[2], m[3]],
                col1: [m[4], m[5], m[6], m[7]],
                col2: [m[8], m[9], m[10], m[11]],
                col3: [m[12], m[13], m[14], m[15]],
                id_val: (inst as u32) + 1,
                _pad: [0; 3],
            };
            if new_mesh == old_mesh {
                let gm = &mut gpu.meshes[old_mesh as usize];
                gm.shadow[old_slot as usize] = data;
                if !grown_meshes.contains(&(old_mesh as usize)) {
                    let off = (old_slot as u64) * inst_stride;
                    self.queue.write_buffer(&gm.inst_buf, off, bytemuck::bytes_of(&data));
                }
                touched_clusters.push(old_ci as usize);
                continue;
            }

            // Retire old slot with a zeroed transform (degenerate at origin, id_val = 0).
            {
                let gm = &mut gpu.meshes[old_mesh as usize];
                gm.shadow[old_slot as usize] = zero_inst;
                if !grown_meshes.contains(&(old_mesh as usize)) {
                    let off = (old_slot as u64) * inst_stride;
                    self.queue.write_buffer(&gm.inst_buf, off, bytemuck::bytes_of(&zero_inst));
                }
                let members = &mut gpu.cluster_members[old_ci as usize];
                if let Some(pos) = members.iter().position(|&id| id == inst as u32) {
                    members.swap_remove(pos);
                }
                touched_clusters.push(old_ci as usize);
            }

            // Ensure target family mesh buffers exist.
            while gpu.meshes.len() <= new_mesh as usize {
                let mid = gpu.meshes.len() as u32;
                gpu.meshes.push(create_mesh_buffer(&self.device, scene, mid, CLUSTER_SIZE));
            }

            // Append instance to target family's instance buffer.
            let gm = &mut gpu.meshes[new_mesh as usize];
            let new_slot = gm.shadow.len() as u32;
            gm.shadow.push(data);
            if gm.shadow.len() > gm.inst_cap as usize {
                let new_cap = (gm.shadow.len() * 2).max(CLUSTER_SIZE);
                gm.inst_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("mesh-inst"),
                    size: (new_cap as u64) * inst_stride,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                gm.inst_cap = new_cap as u32;
                if !grown_meshes.contains(&(new_mesh as usize)) {
                    grown_meshes.push(new_mesh as usize);
                }
            } else if !grown_meshes.contains(&(new_mesh as usize)) {
                let off = (new_slot as u64) * inst_stride;
                self.queue.write_buffer(&gm.inst_buf, off, bytemuck::bytes_of(&data));
            }

            let target_ci = match gm.tail_cluster {
                Some(tci)
                    if gpu.clusters[tci as usize].end == new_slot
                        && gpu.cluster_members[tci as usize].len() < CLUSTER_SIZE =>
                {
                    gpu.clusters[tci as usize].end = new_slot + 1;
                    gpu.cluster_members[tci as usize].push(inst as u32);
                    touched_clusters.push(tci as usize);
                    tci
                }
                _ => {
                    let tci = gpu.clusters.len() as u32;
                    gpu.clusters.push(GpuCluster {
                        mesh_id: new_mesh,
                        start: new_slot,
                        end: new_slot + 1,
                    });
                    gpu.cluster_bounds.push(inst_bounds[inst]);
                    gpu.cluster_members.push(vec![inst as u32]);
                    gm.tail_cluster = Some(tci);
                    added_cluster = true;
                    tci
                }
            };
            gpu.inst_loc[inst] = (new_mesh, new_slot, target_ci);
        }

        // Flush any mesh buffers that grew during migration once.
        for mid in grown_meshes {
            let gm = &gpu.meshes[mid];
            self.queue.write_buffer(&gm.inst_buf, 0, bytemuck::cast_slice(&gm.shadow));
        }

        touched_clusters.sort_unstable();
        touched_clusters.dedup();
        for &ci in &touched_clusters {
            if ci >= gpu.cluster_members.len() {
                continue;
            }
            let mut b = Aabb::EMPTY;
            for &inst in &gpu.cluster_members[ci] {
                b = b.union(&inst_bounds[inst as usize]);
            }
            gpu.cluster_bounds[ci] = b;
        }
        if added_cluster {
            gpu.cluster_bvh.rebuild(&gpu.cluster_bounds);
        } else {
            gpu.cluster_bvh.sync(&gpu.cluster_bounds, &touched_clusters);
        }
    }

    /// Renders `gpu` using cached offscreen targets, frustum/section-box/cap-plane BVH culling,
    /// and zero per-frame buffer allocations. When `readback` is `false`, waits for GPU completion
    /// via `device.poll(Wait)` and returns `Ok(None)`.
    pub fn render_cached(
        &self,
        gpu: &mut GpuScene,
        scene: &RenderScene,
        opts: &RenderOptions,
        readback: bool,
    ) -> Result<Option<RenderOutput>, RenderError> {
        let w = opts.width;
        let h = opts.height;
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return Err(RenderError(format!("invalid render size {w}x{h}")));
        }

        let (view_m, proj_m, view_proj_m, inv_proj_m, vp_f64) =
            build_camera_matrices_f64(&opts.camera, w, h, scene)?;

        gpu.ensure_targets(&self.device, &self.geom_bgl, &self.ssao_bgl, w, h, readback);
        let t = gpu.targets.as_ref().expect("targets initialized");

        let (box_min, box_max) = match opts.section_box {
            Some(b) => (
                [b[0] as f32, b[1] as f32, b[2] as f32, 1.0],
                [b[3] as f32, b[4] as f32, b[5] as f32, 1.0],
            ),
            None => ([0.0; 4], [0.0; 4]),
        };

        // Update frame uniforms in-place.
        let geom_uniform = FrameUniforms {
            view_proj: view_proj_m,
            view: view_m,
            box_min,
            box_max,
            clip_plane: [0.0; 4],
            cap_color: CAP_COLOR,
            bg_color: BG_COLOR,
        };
        self.queue
            .write_buffer(&t.geom_buf, 0, bytemuck::bytes_of(&geom_uniform));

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
        self.queue
            .write_buffer(&t.ssao_buf, 0, bytemuck::bytes_of(&ssao_uniform));

        // Build geometry cull planes: 6 frustum planes + optional 6 section-box planes.
        let mut geom_planes = Vec::with_capacity(12);
        geom_planes.extend_from_slice(&frustum_planes_wgpu(&vp_f64));
        if let Some(b) = opts.section_box {
            let eps = 1e-2;
            geom_planes.push([1.0, 0.0, 0.0, -b[0] + eps]);
            geom_planes.push([-1.0, 0.0, 0.0, b[3] + eps]);
            geom_planes.push([0.0, 1.0, 0.0, -b[1] + eps]);
            geom_planes.push([0.0, -1.0, 0.0, b[4] + eps]);
            geom_planes.push([0.0, 0.0, 1.0, -b[2] + eps]);
            geom_planes.push([0.0, 0.0, -1.0, b[5] + eps]);
        }

        gpu.visible_ranges.clear();
        let mut vis_clusters = std::mem::take(&mut gpu.vis_scratch);
        vis_clusters.clear();
        gpu.cluster_bvh.cull_planes_visit(&geom_planes, |ci| {
            vis_clusters.push(ci);
        });
        coalesce_cluster_ranges(&gpu.clusters, &mut vis_clusters, &mut gpu.visible_ranges);

        // Prepare at most 3 front-facing section-box cap planes and cull straddling clusters.
        let mut active_caps = 0usize;
        if let Some(b) = opts.section_box {
            let eye = opts.camera.eye;
            let [x0, y0, z0, x1, y1, z1] = b;
            let faces: [([f64; 3], [f64; 3], [[f64; 3]; 4]); 6] = [
                ([-1.0, 0.0, 0.0], [x0, y0, z0], [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]]),
                ([1.0, 0.0, 0.0], [x1, y0, z0], [[x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1]]),
                ([0.0, -1.0, 0.0], [x0, y0, z0], [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]]),
                ([0.0, 1.0, 0.0], [x0, y1, z0], [[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]]),
                ([0.0, 0.0, -1.0], [x0, y0, z0], [[x0, y0, z0], [x0, y1, z0], [x1, y1, z0], [x1, y0, z0]]),
                ([0.0, 0.0, 1.0], [x0, y0, z1], [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]]),
            ];
            for (n, p0, verts_f64) in faces {
                let side = (eye[0] - p0[0]) * n[0] + (eye[1] - p0[1]) * n[1] + (eye[2] - p0[2]) * n[2];
                if side <= 0.0 || active_caps >= 3 {
                    continue;
                }
                let d = dot3(n, p0);
                let clip_plane = [n[0] as f32, n[1] as f32, n[2] as f32, d as f32];
                let cap_uniform = FrameUniforms {
                    view_proj: view_proj_m,
                    view: view_m,
                    box_min,
                    box_max,
                    clip_plane,
                    cap_color: CAP_COLOR,
                    bg_color: BG_COLOR,
                };
                self.queue
                    .write_buffer(&t.cap_bufs[active_caps], 0, bytemuck::bytes_of(&cap_uniform));
                let verts_f32: [[f32; 3]; 4] = [
                    [verts_f64[0][0] as f32, verts_f64[0][1] as f32, verts_f64[0][2] as f32],
                    [verts_f64[1][0] as f32, verts_f64[1][1] as f32, verts_f64[1][2] as f32],
                    [verts_f64[2][0] as f32, verts_f64[2][1] as f32, verts_f64[2][2] as f32],
                    [verts_f64[3][0] as f32, verts_f64[3][1] as f32, verts_f64[3][2] as f32],
                ];
                self.queue
                    .write_buffer(&t.cap_vbs[active_caps], 0, bytemuck::cast_slice(&verts_f32));

                let cap_planes = cap_pyramid_and_slab_planes(eye, n, d, &verts_f64);
                vis_clusters.clear();
                gpu.cluster_bvh.cull_planes_visit(&cap_planes, |ci| {
                    vis_clusters.push(ci);
                });
                gpu.cap_ranges[active_caps].clear();
                coalesce_cluster_ranges(&gpu.clusters, &mut vis_clusters, &mut gpu.cap_ranges[active_caps]);
                active_caps += 1;
            }
        }
        gpu.vis_scratch = vis_clusters;

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("cached-render-encoder"),
            });

        // 1. Geometry pass.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("geom-pass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &t.color_view,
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
                        view: &t.normal_view,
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
                        view: &t.id_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth_stencil_view,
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
            pass.set_bind_group(0, &t.geom_bg, &[]);
            draw_ranges(&mut pass, &gpu.meshes, &gpu.visible_ranges);
        }

        // 2. Section-box stencil-capped cut faces (only clusters straddling the cut plane).
        for ci in 0..active_caps {
            if gpu.cap_ranges[ci].is_empty() {
                continue;
            }
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("stencil-count-pass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &t.depth_stencil_view,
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
                pass.set_bind_group(0, &t.cap_bgs[ci], &[]);
                draw_ranges(&mut pass, &gpu.meshes, &gpu.cap_ranges[ci]);
            }
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("cap-fill-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &t.color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &t.depth_stencil_view,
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
                pass.set_bind_group(0, &t.cap_bgs[ci], &[]);
                pass.set_stencil_reference(0);
                pass.set_vertex_buffer(0, t.cap_vbs[ci].slice(..));
                pass.set_index_buffer(t.cap_ib.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..6, 0, 0..1);
            }
        }

        // 3. Fullscreen SSAO composite pass.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ssao-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.final_view,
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
            pass.set_bind_group(0, &t.ssao_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        if readback {
            let tex_size = wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            };
            let color_read = t.color_read.as_ref().expect("color readback allocated");
            let id_read = t.id_read.as_ref().expect("id readback allocated");
            let copy_layout = wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(t.padded_bpr),
                rows_per_image: Some(h),
            };
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &t.final_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: color_read,
                    layout: copy_layout,
                },
                tex_size,
            );
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &t.id_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: id_read,
                    layout: copy_layout,
                },
                tex_size,
            );
            self.queue.submit(Some(encoder.finish()));
            let color_rgb = readback_rgb(&self.device, color_read, w, h, t.padded_bpr)?;
            let id_rgb = readback_rgb(&self.device, id_read, w, h, t.padded_bpr)?;
            return Ok(Some(RenderOutput {
                width: w,
                height: h,
                color_rgb,
                id_rgb,
                entity_ids: gpu.entity_ids.clone(),
                adapter_info: self.adapter_info.clone(),
            }));
        }

        let sub = self.queue.submit(Some(encoder.finish()));
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: sub,
                timeout: None,
            })
            .map_err(|e| RenderError(format!("wgpu poll failed: {e}")))?;
        Ok(None)
    }
}

const CLUSTER_SIZE: usize = 128;

struct GpuMeshBuffer {
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    inst_buf: wgpu::Buffer,
    inst_cap: u32,
    index_count: u32,
    shadow: Vec<InstanceData>,
    tail_cluster: Option<u32>,
}

fn create_mesh_buffer(
    device: &wgpu::Device,
    scene: &RenderScene,
    mesh_id: u32,
    init_cap: usize,
) -> GpuMeshBuffer {
    let pos = scene.mesh_positions(mesh_id);
    let idx = scene.mesh_indices(mesh_id);
    let inst_stride = std::mem::size_of::<InstanceData>() as u64;
    let cap = init_cap.max(1);
    if pos.is_empty() || idx.is_empty() {
        let dummy_vert = [MeshVertex::zeroed()];
        let dummy_idx = [0u32; 3];
        let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("empty-mesh-vb"),
            contents: bytemuck::cast_slice(&dummy_vert),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("empty-mesh-ib"),
            contents: bytemuck::cast_slice(&dummy_idx),
            usage: wgpu::BufferUsages::INDEX,
        });
        let inst_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("empty-mesh-inst"),
            size: (cap as u64) * inst_stride,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        return GpuMeshBuffer {
            vbuf,
            ibuf,
            inst_buf,
            inst_cap: cap as u32,
            index_count: 0,
            shadow: Vec::new(),
            tail_cluster: None,
        };
    }

    let nv = pos.len() / 3;
    let mut accum_n = vec![[0.0f32; 3]; nv];
    for tri in idx.chunks_exact(3) {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        let p0 = [pos[3 * i0], pos[3 * i0 + 1], pos[3 * i0 + 2]];
        let p1 = [pos[3 * i1], pos[3 * i1 + 1], pos[3 * i1 + 2]];
        let p2 = [pos[3 * i2], pos[3 * i2 + 1], pos[3 * i2 + 2]];
        let fnrm = cross3_f32(
            [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]],
            [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]],
        );
        for &vi in &[i0, i1, i2] {
            accum_n[vi][0] += fnrm[0];
            accum_n[vi][1] += fnrm[1];
            accum_n[vi][2] += fnrm[2];
        }
    }
    let mut verts = Vec::with_capacity(nv);
    for i in 0..nv {
        verts.push(MeshVertex {
            pos: [pos[3 * i], pos[3 * i + 1], pos[3 * i + 2]],
            normal: normalize3_f32(accum_n[i]),
        });
    }
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mesh-vb"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mesh-ib"),
        contents: bytemuck::cast_slice(idx),
        usage: wgpu::BufferUsages::INDEX,
    });
    let inst_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("mesh-inst"),
        size: (cap as u64) * inst_stride,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    GpuMeshBuffer {
        vbuf,
        ibuf,
        inst_buf,
        inst_cap: cap as u32,
        index_count: idx.len() as u32,
        shadow: Vec::new(),
        tail_cluster: None,
    }
}

struct GpuCluster {
    mesh_id: u32,
    start: u32,
    end: u32,
}

struct FrameTargets {
    width: u32,
    height: u32,
    padded_bpr: u32,
    color_view: wgpu::TextureView,
    normal_view: wgpu::TextureView,
    id_view: wgpu::TextureView,
    depth_stencil_view: wgpu::TextureView,
    final_tex: wgpu::Texture,
    id_tex: wgpu::Texture,
    final_view: wgpu::TextureView,
    geom_buf: wgpu::Buffer,
    geom_bg: wgpu::BindGroup,
    cap_bufs: [wgpu::Buffer; 3],
    cap_bgs: [wgpu::BindGroup; 3],
    cap_vbs: [wgpu::Buffer; 3],
    cap_ib: wgpu::Buffer,
    ssao_buf: wgpu::Buffer,
    ssao_bg: wgpu::BindGroup,
    color_read: Option<wgpu::Buffer>,
    id_read: Option<wgpu::Buffer>,
}

/// Persistent GPU representation of a [`RenderScene`] with spatially clustered instance buffers
/// and reusable offscreen render targets.
pub struct GpuScene {
    meshes: Vec<GpuMeshBuffer>,
    clusters: Vec<GpuCluster>,
    cluster_bounds: Vec<Aabb>,
    cluster_members: Vec<Vec<u32>>,
    cluster_bvh: InstanceBvh,
    /// Per global instance: `(mesh_id, slot_in_mesh_inst_buf, cluster_idx)`.
    inst_loc: Vec<(u32, u32, u32)>,
    entity_ids: Vec<EntityId>,
    targets: Option<FrameTargets>,
    vis_scratch: Vec<u32>,
    visible_ranges: Vec<(u32, u32, u32)>,
    cap_ranges: [Vec<(u32, u32, u32)>; 3],
}

impl GpuScene {
    fn empty() -> Self {
        Self {
            meshes: Vec::new(),
            clusters: Vec::new(),
            cluster_bounds: Vec::new(),
            cluster_members: Vec::new(),
            cluster_bvh: InstanceBvh::default(),
            inst_loc: Vec::new(),
            entity_ids: Vec::new(),
            targets: None,
            vis_scratch: Vec::new(),
            visible_ranges: Vec::new(),
            cap_ranges: [Vec::new(), Vec::new(), Vec::new()],
        }
    }

    fn rebuild_from_scene(&mut self, device: &wgpu::Device, scene: &RenderScene) {
        self.meshes.clear();
        self.clusters.clear();
        self.cluster_bounds.clear();
        self.cluster_members.clear();

        let inst_mats = scene.instances();
        let inst_meshes = scene.instance_mesh();
        let inst_entities = scene.instance_entity();
        let inst_bounds = scene.instance_bounds();
        let inst_count = inst_meshes.len();
        let fam_count = scene.family_count();
        let scene_bounds = scene.bounds().unwrap_or(Aabb {
            min: [0.0; 3],
            max: [1.0; 3],
        });

        self.entity_ids.clear();
        self.entity_ids.reserve(inst_count);
        self.inst_loc.clear();
        self.inst_loc.resize(inst_count, (0, 0, 0));

        let mut per_mesh: Vec<Vec<(u64, u32)>> = vec![Vec::new(); fam_count];
        for inst in 0..inst_count {
            self.entity_ids.push(scene.entity_id(inst_entities[inst]));
            let b = inst_bounds[inst];
            let mcode = if b.is_empty() {
                0
            } else {
                morton_3d(b.center(), &scene_bounds)
            };
            per_mesh[inst_meshes[inst] as usize].push((mcode, inst as u32));
        }

        let dummy_inst = [InstanceData::zeroed()];
        let dummy_vert = [MeshVertex::zeroed()];
        let dummy_idx = [0u32; 3];

        for (mesh_id, mut list) in per_mesh.into_iter().enumerate() {
            let pos = scene.mesh_positions(mesh_id as u32);
            let idx = scene.mesh_indices(mesh_id as u32);
            if pos.is_empty() || idx.is_empty() || list.is_empty() {
                let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("empty-mesh-vb"),
                    contents: bytemuck::cast_slice(&dummy_vert),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("empty-mesh-ib"),
                    contents: bytemuck::cast_slice(&dummy_idx),
                    usage: wgpu::BufferUsages::INDEX,
                });
                let inst_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("empty-mesh-inst"),
                    contents: bytemuck::cast_slice(&dummy_inst),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                });
                self.meshes.push(GpuMeshBuffer {
                    vbuf,
                    ibuf,
                    inst_buf,
                    inst_cap: 1,
                    index_count: 0,
                    shadow: Vec::new(),
                    tail_cluster: None,
                });
                continue;
            }

            list.sort_unstable_by_key(|&(m, i)| (m, i));
            let nv = pos.len() / 3;
            let mut accum_n = vec![[0.0f32; 3]; nv];
            for tri in idx.chunks_exact(3) {
                let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                let p0 = [pos[3 * i0], pos[3 * i0 + 1], pos[3 * i0 + 2]];
                let p1 = [pos[3 * i1], pos[3 * i1 + 1], pos[3 * i1 + 2]];
                let p2 = [pos[3 * i2], pos[3 * i2 + 1], pos[3 * i2 + 2]];
                let fnrm = cross3_f32(
                    [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]],
                    [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]],
                );
                for &vi in &[i0, i1, i2] {
                    accum_n[vi][0] += fnrm[0];
                    accum_n[vi][1] += fnrm[1];
                    accum_n[vi][2] += fnrm[2];
                }
            }
            let mut verts = Vec::with_capacity(nv);
            for i in 0..nv {
                verts.push(MeshVertex {
                    pos: [pos[3 * i], pos[3 * i + 1], pos[3 * i + 2]],
                    normal: normalize3_f32(accum_n[i]),
                });
            }

            let mut inst_data = Vec::with_capacity(list.len());
            let mut last_ci = None;
            for chunk in list.chunks(CLUSTER_SIZE) {
                let ci = self.clusters.len() as u32;
                let start = inst_data.len() as u32;
                let mut cb = Aabb::EMPTY;
                let mut members = Vec::with_capacity(chunk.len());
                for &(_, inst_u32) in chunk {
                    let inst = inst_u32 as usize;
                    let slot = inst_data.len() as u32;
                    let m = &inst_mats[inst * 16..inst * 16 + 16];
                    inst_data.push(InstanceData {
                        col0: [m[0], m[1], m[2], m[3]],
                        col1: [m[4], m[5], m[6], m[7]],
                        col2: [m[8], m[9], m[10], m[11]],
                        col3: [m[12], m[13], m[14], m[15]],
                        id_val: inst_u32 + 1,
                        _pad: [0; 3],
                    });
                    cb = cb.union(&inst_bounds[inst]);
                    self.inst_loc[inst] = (mesh_id as u32, slot, ci);
                    members.push(inst_u32);
                }
                let end = inst_data.len() as u32;
                self.clusters.push(GpuCluster {
                    mesh_id: mesh_id as u32,
                    start,
                    end,
                });
                self.cluster_bounds.push(cb);
                self.cluster_members.push(members);
                last_ci = Some(ci);
            }

            let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh-vb"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh-ib"),
                contents: bytemuck::cast_slice(idx),
                usage: wgpu::BufferUsages::INDEX,
            });
            let inst_cap = inst_data.len() as u32;
            let inst_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh-inst"),
                contents: bytemuck::cast_slice(&inst_data),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            });
            self.meshes.push(GpuMeshBuffer {
                vbuf,
                ibuf,
                inst_buf,
                inst_cap,
                index_count: idx.len() as u32,
                shadow: inst_data,
                tail_cluster: last_ci,
            });
        }

        self.cluster_bvh.rebuild(&self.cluster_bounds);
    }

    fn ensure_targets(
        &mut self,
        device: &wgpu::Device,
        geom_bgl: &wgpu::BindGroupLayout,
        ssao_bgl: &wgpu::BindGroupLayout,
        w: u32,
        h: u32,
        need_readback: bool,
    ) {
        let recreate = self
            .targets
            .as_ref()
            .map_or(true, |t| t.width != w || t.height != h);
        if recreate {
            let tex_size = wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            };
            let mk_tex = |label, format, usage| {
                device.create_texture(&wgpu::TextureDescriptor {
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

            let mk_frame_ub = |label| {
                let buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: std::mem::size_of::<FrameUniforms>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: geom_bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buf.as_entire_binding(),
                    }],
                });
                (buf, bg)
            };
            let (geom_buf, geom_bg) = mk_frame_ub("cached-geom-ub");
            let (cb0, cbg0) = mk_frame_ub("cached-cap-ub-0");
            let (cb1, cbg1) = mk_frame_ub("cached-cap-ub-1");
            let (cb2, cbg2) = mk_frame_ub("cached-cap-ub-2");
            let mk_cap_vb = |label| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: (4 * std::mem::size_of::<[f32; 3]>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            };
            let quad_indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
            let cap_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("cached-cap-ib"),
                contents: bytemuck::cast_slice(&quad_indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            let ssao_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cached-ssao-ub"),
                size: std::mem::size_of::<SsaoUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let ssao_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cached-ssao-bg"),
                layout: ssao_bgl,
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
            let unpadded_bpr = w * 4;
            let padded_bpr =
                (unpadded_bpr + (UNIFORM_ALIGN as u32) - 1) & !((UNIFORM_ALIGN as u32) - 1);

            self.targets = Some(FrameTargets {
                width: w,
                height: h,
                padded_bpr,
                color_view,
                normal_view,
                id_view,
                depth_stencil_view,
                final_tex,
                id_tex,
                final_view,
                geom_buf,
                geom_bg,
                cap_bufs: [cb0, cb1, cb2],
                cap_bgs: [cbg0, cbg1, cbg2],
                cap_vbs: [
                    mk_cap_vb("cached-cap-vb-0"),
                    mk_cap_vb("cached-cap-vb-1"),
                    mk_cap_vb("cached-cap-vb-2"),
                ],
                cap_ib,
                ssao_buf,
                ssao_bg,
                color_read: None,
                id_read: None,
            });
        }
        if need_readback {
            let t = self.targets.as_mut().unwrap();
            if t.color_read.is_none() {
                let buf_size = (t.padded_bpr as u64) * (h as u64);
                t.color_read = Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("cached-color-readback"),
                    size: buf_size,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }));
                t.id_read = Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("cached-id-readback"),
                    size: buf_size,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }));
            }
        }
    }
}

fn draw_ranges<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    meshes: &'a [GpuMeshBuffer],
    ranges: &[(u32, u32, u32)],
) {
    let mut bound_mesh: Option<u32> = None;
    for &(mesh_id, start, end) in ranges {
        let m = &meshes[mesh_id as usize];
        if m.index_count == 0 || start >= end {
            continue;
        }
        if bound_mesh != Some(mesh_id) {
            pass.set_vertex_buffer(0, m.vbuf.slice(..));
            pass.set_vertex_buffer(1, m.inst_buf.slice(..));
            pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            bound_mesh = Some(mesh_id);
        }
        pass.draw_indexed(0..m.index_count, 0, start..end);
    }
}

fn coalesce_cluster_ranges(
    clusters: &[GpuCluster],
    vis: &mut [u32],
    out: &mut Vec<(u32, u32, u32)>,
) {
    vis.sort_unstable();
    for &ci in vis.iter() {
        let c = &clusters[ci as usize];
        if let Some(last) = out.last_mut() {
            if last.0 == c.mesh_id && last.2 == c.start {
                last.2 = c.end;
                continue;
            }
        }
        out.push((c.mesh_id, c.start, c.end));
    }
}

#[inline]
fn spread_bits_10(mut v: u32) -> u64 {
    v &= 0x3ff;
    let mut x = v as u64;
    x = (x | (x << 32)) & 0x001f_0000_0000_ffff;
    x = (x | (x << 16)) & 0x001f_0000_ff00_00ff;
    x = (x | (x << 8)) & 0x100f_00f0_0f00_f00f;
    x = (x | (x << 4)) & 0x10c3_0c30_c30c_30c3;
    x = (x | (x << 2)) & 0x1249_2492_4924_9249;
    x
}

fn morton_3d(p: [f64; 3], bounds: &Aabb) -> u64 {
    let q = |axis: usize| {
        let ext = (bounds.max[axis] - bounds.min[axis]).max(1e-9);
        let t = ((p[axis] - bounds.min[axis]) / ext).clamp(0.0, 1.0);
        (t * 1023.0) as u32
    };
    spread_bits_10(q(0)) | (spread_bits_10(q(1)) << 1) | (spread_bits_10(q(2)) << 2)
}

fn frustum_planes_wgpu(vp: &[[f64; 4]; 4]) -> [[f64; 4]; 6] {
    let row = |r: usize| [vp[0][r], vp[1][r], vp[2][r], vp[3][r]];
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    let add = |a: [f64; 4], b: [f64; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
    let sub = |a: [f64; 4], b: [f64; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
    [add(r3, r0), sub(r3, r0), add(r3, r1), sub(r3, r1), r2, sub(r3, r2)]
}

fn cap_pyramid_and_slab_planes(
    eye: [f64; 3],
    n: [f64; 3],
    d: f64,
    verts: &[[f64; 3]; 4],
) -> [[f64; 4]; 6] {
    let center = [
        0.25 * (verts[0][0] + verts[1][0] + verts[2][0] + verts[3][0]),
        0.25 * (verts[0][1] + verts[1][1] + verts[2][1] + verts[3][1]),
        0.25 * (verts[0][2] + verts[1][2] + verts[2][2] + verts[3][2]),
    ];
    let side_plane = |a: [f64; 3], b: [f64; 3]| -> [f64; 4] {
        let mut pn = cross3(sub3(a, eye), sub3(b, eye));
        let mut pd = -dot3(pn, eye);
        if dot3(pn, center) + pd < 0.0 {
            pn = [-pn[0], -pn[1], -pn[2]];
            pd = -pd;
        }
        [pn[0], pn[1], pn[2], pd]
    };
    let slab_eps = 1e-2;
    [
        side_plane(verts[0], verts[1]),
        side_plane(verts[1], verts[2]),
        side_plane(verts[2], verts[3]),
        side_plane(verts[3], verts[0]),
        [n[0], n[1], n[2], -d + slab_eps],
        [-n[0], -n[1], -n[2], d + slab_eps],
    ]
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
    let (v, p, vp, ip, _) = build_camera_matrices_f64(cam, width, height, scene)?;
    Ok((v, p, vp, ip))
}

fn build_camera_matrices_f64(
    cam: &Camera,
    width: u32,
    height: u32,
    scene: &RenderScene,
) -> Result<([[f32; 4]; 4], [[f32; 4]; 4], [[f32; 4]; 4], [[f32; 4]; 4], [[f64; 4]; 4]), RenderError> {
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

    // Estimate generous far clip in O(1) from the BVH root AABB corners + target distance.
    let mut max_d = dist;
    if let Some(b) = scene.bounds() {
        for &x in &[b.min[0], b.max[0]] {
            for &y in &[b.min[1], b.max[1]] {
                for &z in &[b.min[2], b.max[2]] {
                    let dx = x - cam.eye[0];
                    let dy = y - cam.eye[1];
                    let dz = z - cam.eye[2];
                    let d = (dx * dx + dy * dy + dz * dz).sqrt();
                    if d > max_d {
                        max_d = d;
                    }
                }
            }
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
    Ok((
        to_f32_mat4(view),
        to_f32_mat4(proj),
        to_f32_mat4(view_proj),
        to_f32_mat4(inv_proj),
        view_proj,
    ))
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

#[cfg(test)]
mod tests {
    use super::*;
    use bim_geom::{Point2, Polygon, Solid};

    fn box_solid(x0: f64, y0: f64, z0: f64, w: f64, d: f64, h: f64) -> Solid {
        let poly = Polygon::new(vec![
            Point2::new(x0, y0),
            Point2::new(x0 + w, y0),
            Point2::new(x0 + w, y0 + d),
            Point2::new(x0, y0 + d),
        ]);
        Solid::extrude(&poly, z0, h)
    }

    #[test]
    fn render_cached_matches_render_with_section_box_and_update() {
        let mut scene = RenderScene::new();
        let id0 = EntityId::derive("box0");
        let id1 = EntityId::derive("box1");
        scene.set_entity(id0, &box_solid(0.0, 0.0, 0.0, 2.0, 2.0, 2.0));
        scene.set_entity(id1, &box_solid(4.0, 0.0, 0.0, 2.0, 2.0, 2.0));
        scene.flush();

        let renderer = GpuRenderer::new().expect("headless wgpu adapter");
        let mut gpu = renderer.upload_scene(&scene);
        let opts = RenderOptions {
            width: 128,
            height: 96,
            camera: Camera::new([8.0, -7.0, 6.0], [2.5, 1.0, 1.0]),
            section_box: Some([-1.0, -1.0, -1.0, 5.0, 3.0, 1.5]),
            ssao: true,
        };
        let ref_out = renderer.render(&scene, &opts).unwrap();
        let cached_out = renderer.render_cached(&mut gpu, &scene, &opts, true).unwrap().unwrap();
        assert_eq!(ref_out.id_rgb, cached_out.id_rgb, "ID buffer mismatch");
        assert_eq!(ref_out.color_rgb, cached_out.color_rgb, "color buffer mismatch");

        // Move box0 up via incremental update_scene and verify equality with fresh render.
        scene.set_entity(id0, &box_solid(0.0, 0.0, 0.5, 2.0, 2.0, 2.0));
        let dirty = scene.flush();
        renderer.update_scene(&mut gpu, &scene, &dirty);
        let ref_out2 = renderer.render(&scene, &opts).unwrap();
        let cached_out2 = renderer.render_cached(&mut gpu, &scene, &opts, true).unwrap().unwrap();
        assert_eq!(ref_out2.id_rgb, cached_out2.id_rgb, "ID buffer mismatch after update");
        assert_eq!(ref_out2.color_rgb, cached_out2.color_rgb, "color buffer mismatch after update");
    }
}
