//! Headless offscreen `wgpu` two-tier PBR renderer over [`RenderScene`].
//!
//! * `RenderQuality::Interactive`: single-pass Cook-Torrance PBR + hemisphere lighting, 1× MSAA,
//!   no shadow pass.
//! * `RenderQuality::Presentation`: 2048² PCF soft shadow map, 4× MSAA (gracefully falling back to
//!   1× if the adapter lacks 4× support for the required formats), SSAO, sorted alpha-blended
//!   transmissive glass pass, subtle crease edge accent, sky gradient/horizon (when no `Site`
//!   terrain overrides it), and per-material stencil-parity section-box cap tints.
//! * Supports perspective (`--fov`) and orthographic (`--ortho`) cameras, solar azimuth/elevation
//!   (`--sun`), styles (`realistic`, `clay`, `technical`), and exact 24-bit per-instance RGB ID
//!   readback (`0` = background, `instance_index + 1` = instance).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::mpsc;

use bim_doc::EntityId;
use bim_spatial::Aabb;
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::bvh::InstanceBvh;
use crate::{BufferKind, DirtyRange, MaterialUniform, RenderScene, WallLayerCap};

/// Background color (light cool slate, used when `Site` terrain overrides the sky gradient).
const BG_COLOR: [f32; 4] = [224.0 / 255.0, 232.0 / 255.0, 240.0 / 255.0, 0.0];
/// Neutral placeholder cap color (every active cap draw sets its material-faithful tint).
const CAP_FALLBACK_SRGB: [f32; 3] = [0.40, 0.40, 0.40];

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const NORMAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const ID_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Uint;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SHADOW_SIZE: u32 = 2048;

const DEFAULT_FOVY_DEG: f64 = 45.0;
const DEFAULT_SUN: [f64; 2] = [35.0, 45.0];
const SSAO_RADIUS: f32 = 0.8;
const SSAO_BIAS: f32 = 0.02;
const SSAO_STRENGTH: f32 = 1.6;
const UNIFORM_ALIGN: u64 = 256;
const CLUSTER_SIZE: usize = 128;

/// Error returned by the offscreen GPU renderer or PNG encoder.
#[derive(Debug, Clone)]
pub struct RenderError(pub String);

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RenderError {}

/// Render tier selecting the `wgpu` render graph passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenderQuality {
    /// Single-pass Cook-Torrance PBR + hemisphere lighting, 1× MSAA, no shadow pass.
    Interactive,
    /// Full presentation pass: 2048² PCF shadow map, 4× MSAA, SSAO, sorted glass & crease edges.
    #[default]
    Presentation,
}

/// Visual shading style applied during rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenderStyle {
    /// Physically-based material colors, roughness, metallic response, and glass transmission.
    #[default]
    Realistic,
    /// Uniform matte low-saturation architectural clay.
    Clay,
    /// High-contrast drafting style with crisp dark ink edges.
    Technical,
}

/// Camera parameters (right-handed world space, default up `+z`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub eye: [f64; 3],
    pub target: [f64; 3],
    pub up: [f64; 3],
    pub fovy_deg: f64,
    /// When `Some(height_m)`, uses an orthographic projection spanning `height_m` vertically.
    pub ortho_height: Option<f64>,
}

impl Camera {
    /// Creates a perspective camera with `up = +z` and vertical FOV `45°`.
    pub fn new(eye: [f64; 3], target: [f64; 3]) -> Self {
        Self {
            eye,
            target,
            up: [0.0, 0.0, 1.0],
            fovy_deg: DEFAULT_FOVY_DEG,
            ortho_height: None,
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
    /// Solar direction `[azimuth_deg, elevation_deg]` (azimuth clockwise from `+y` north).
    pub sun: [f64; 2],
    /// Visual shading style.
    pub style: RenderStyle,
    /// Render graph quality tier.
    pub quality: RenderQuality,
    /// True when the scene provides its own `Site` terrain geometry overriding the sky gradient.
    pub has_site_terrain: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            width: 800,
            height: 600,
            camera: Camera::new([10.0, -10.0, 8.0], [0.0, 0.0, 1.5]),
            section_box: None,
            ssao: true,
            sun: DEFAULT_SUN,
            style: RenderStyle::Realistic,
            quality: RenderQuality::Presentation,
            has_site_terrain: false,
        }
    }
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
    mat_id: u32,
}

const MAX_POINT_LIGHTS: usize = 8;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct InstanceData {
    col0: [f32; 4],
    col1: [f32; 4],
    col2: [f32; 4],
    col3: [f32; 4],
    id_val: u32,
    /// Bit 0 = belongs to a `Site` terrain entity (enables radial horizon fade).
    inst_flags: u32,
    _pad: [u32; 2],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct GpuMaterial {
    base_color: [f32; 4],
    /// x = roughness, y = metallic, z = transmission, w = hatch
    pbr: [f32; 4],
    /// x = texture_id, y = texture_scale, z = 0.0, w = 0.0
    tex: [f32; 4],
}

impl From<MaterialUniform> for GpuMaterial {
    fn from(m: MaterialUniform) -> Self {
        Self {
            base_color: m.base_color,
            pbr: [m.roughness, m.metallic, m.transmission, m.hatch],
            tex: [m.texture_id, m.texture_scale, 0.0, 0.0],
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct FrameUniforms {
    view_proj: [[f32; 4]; 4],
    view: [[f32; 4]; 4],
    shadow_view_proj: [[f32; 4]; 4],
    cam_pos: [f32; 4],
    sun_dir: [f32; 4], // xyz = unit vector toward sun, w = shadow_enabled (0/1)
    box_min: [f32; 4], // w = box_enabled (0/1)
    box_max: [f32; 4],
    clip_plane: [f32; 4],
    cap_color: [f32; 4],
    bg_color: [f32; 4],
    /// x = style (0 realistic, 1 clay, 2 technical), y = quality (0 interactive, 1 presentation),
    /// z = inv_shadow_size, w = has_site_terrain (0/1)
    mode: [f32; 4],
    /// xy = site center XY, z = fade inner radius, w = fade outer radius (0 = disabled)
    terrain_fade: [f32; 4],
    /// x = active luminaire point light count (0..=MAX_POINT_LIGHTS), yzw = reserved
    light_info: [f32; 4],
    /// World-space luminaire fill lights: xyz = position, w = intensity
    point_lights: [[f32; 4]; MAX_POINT_LIGHTS],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct CompositeUniforms {
    proj: [[f32; 4]; 4],
    inv_proj: [[f32; 4]; 4],
    cam_fwd: [f32; 4],   // w = tan(fovy/2) for perspective, 0 for ortho
    cam_right: [f32; 4], // w = aspect
    cam_up: [f32; 4],
    bg_color: [f32; 4],
    /// x = radius, y = bias, z = strength, w = ssao_enabled
    ssao_params: [f32; 4],
    /// x = is_ortho, y = style (0/1/2), z = quality (0/1), w = has_site_terrain
    flags: [f32; 4],
}

const GEOM_SHADER: &str = r#"
struct FrameUniforms {
    view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    shadow_view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,
    sun_dir: vec4<f32>,
    box_min: vec4<f32>,
    box_max: vec4<f32>,
    clip_plane: vec4<f32>,
    cap_color: vec4<f32>,
    bg_color: vec4<f32>,
    mode: vec4<f32>,
    terrain_fade: vec4<f32>,
    light_info: vec4<f32>,
    point_lights: array<vec4<f32>, 8>,
};

struct GpuMaterial {
    base_color: vec4<f32>,
    pbr: vec4<f32>, // x = roughness, y = metallic, z = transmission, w = hatch
    tex: vec4<f32>, // x = texture_id, y = texture_scale, z = 0, w = 0
};

@group(0) @binding(0)
var<uniform> u: FrameUniforms;
@group(0) @binding(1)
var<storage, read> materials: array<GpuMaterial>;
@group(0) @binding(2)
var shadow_tex: texture_depth_2d;
@group(0) @binding(3)
var shadow_sampler: sampler_comparison;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) norm: vec3<f32>,
    @location(2) mat_id: u32,
    @location(3) c0: vec4<f32>,
    @location(4) c1: vec4<f32>,
    @location(5) c2: vec4<f32>,
    @location(6) c3: vec4<f32>,
    @location(7) id_val: u32,
    @location(8) inst_flags: u32,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_n: vec3<f32>,
    @location(2) view_n: vec3<f32>,
    @location(3) @interpolate(flat) id_val: u32,
    @location(4) @interpolate(flat) mat_id: u32,
    @location(5) @interpolate(flat) inst_flags: u32,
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
    out.mat_id = in.mat_id;
    out.inst_flags = in.inst_flags;
    return out;
}

struct ShadowVsIn {
    @location(0) pos: vec3<f32>,
    @location(3) c0: vec4<f32>,
    @location(4) c1: vec4<f32>,
    @location(5) c2: vec4<f32>,
    @location(6) c3: vec4<f32>,
};

struct ShadowVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
};

@vertex
fn vs_shadow(in: ShadowVsIn) -> ShadowVsOut {
    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);
    let wp = model * vec4<f32>(in.pos, 1.0);
    var out: ShadowVsOut;
    out.clip_pos = u.shadow_view_proj * wp;
    out.world_pos = wp.xyz;
    return out;
}

@fragment
fn fs_shadow(in: ShadowVsOut) {
    if (u.box_min.w > 0.5) {
        let eps = 1e-5;
        if (in.world_pos.x < u.box_min.x - eps || in.world_pos.x > u.box_max.x + eps ||
            in.world_pos.y < u.box_min.y - eps || in.world_pos.y > u.box_max.y + eps ||
            in.world_pos.z < u.box_min.z - eps || in.world_pos.z > u.box_max.z + eps) {
            discard;
        }
    }
}

@vertex
fn vs_stencil(in: ShadowVsIn) -> ShadowVsOut {
    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);
    let wp = model * vec4<f32>(in.pos, 1.0);
    var out: ShadowVsOut;
    out.clip_pos = u.view_proj * wp;
    out.world_pos = wp.xyz;
    return out;
}

@fragment
fn fs_stencil(in: ShadowVsOut) {
    let dist = dot(in.world_pos, u.clip_plane.xyz) - u.clip_plane.w;
    if (dist > 1e-5) {
        discard;
    }
}

const PI: f32 = 3.14159265359;

fn clip_section_box(wp: vec3<f32>) {
    if (u.box_min.w > 0.5) {
        let eps = 1e-5;
        if (wp.x < u.box_min.x - eps || wp.x > u.box_max.x + eps ||
            wp.y < u.box_min.y - eps || wp.y > u.box_max.y + eps ||
            wp.z < u.box_min.z - eps || wp.z > u.box_max.z + eps) {
            discard;
        }
    }
}

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn hash22(p: vec2<f32>) -> vec2<f32> {
    var p3 = fract(vec3<f32>(p.xyx) * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.xx + p3.yz) * p3.zy);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let s = f * f * (3.0 - 2.0 * f);
    let a = hash12(i);
    let b = hash12(i + vec2<f32>(1.0, 0.0));
    let c = hash12(i + vec2<f32>(0.0, 1.0));
    let d = hash12(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}

fn fbm3(p_in: vec2<f32>) -> f32 {
    var p = p_in;
    var v = 0.0;
    var a = 0.5;
    for (var i: i32 = 0; i < 3; i = i + 1) {
        v = v + a * value_noise(p);
        p = p * 2.03 + vec2<f32>(17.1, 31.7);
        a = a * 0.5;
    }
    return v;
}

struct ProcSample {
    albedo: vec3<f32>,
    roughness: f32,
    height: f32,
};

fn eval_procedural_2d(
    uv: vec2<f32>,
    tex_id: u32,
    base_col: vec3<f32>,
    base_rough: f32,
) -> ProcSample {
    if (tex_id == 1u) {
        // 1: Running-bond brick (4 x 11 courses per 0.85m tile ≈ 215x65mm + 10mm mortar).
        let grid = vec2<f32>(4.0, 11.0);
        let row_f = floor(uv.y * grid.y);
        let stagger = select(0.0, 0.5, fract(row_f * 0.5) > 0.25);
        let bp = vec2<f32>(uv.x * grid.x + stagger, uv.y * grid.y);
        let bid = floor(bp);
        let cell = fract(bp);
        let rnd = hash22(bid);
        let jitter = (value_noise(uv * 36.0) - 0.5) * 0.012;
        let edge_u = min(cell.x, 1.0 - cell.x) + jitter * 0.45;
        let edge_v = min(cell.y, 1.0 - cell.y) + jitter;
        let mortar_u = 1.0 - smoothstep(0.022, 0.036, edge_u);
        let mortar_v = 1.0 - smoothstep(0.065, 0.092, edge_v);
        let mortar = clamp(max(mortar_u, mortar_v), 0.0, 1.0);
        let grain = fbm3(uv * 22.0 + rnd * 5.7);
        let val = 0.78 + 0.38 * rnd.x;
        let warm = (rnd.y - 0.5) * 0.18;
        let brick_mul = val * vec3<f32>(1.0 + warm, 1.0 - warm * 0.35, 1.0 - warm * 0.65) * (0.88 + 0.24 * grain);
        let brick_col = base_col * brick_mul;
        let mortar_col = vec3<f32>(0.42, 0.40, 0.36) * (0.86 + 0.28 * fbm3(uv * 16.0));
        return ProcSample(
            mix(brick_col, mortar_col, mortar),
            mix(clamp(base_rough - 0.04 + (rnd.x - 0.5) * 0.10, 0.45, 0.96), 0.96, mortar),
            (1.0 - mortar) * (0.82 + 0.18 * grain),
        );
    }
    if (tex_id == 2u) {
        // 2: Overlapping coursed roof slates with riven cleavage striations & edge lap bump.
        let grid = vec2<f32>(3.0, 5.0);
        let row_f = floor(uv.y * grid.y);
        let stagger = select(0.0, 0.5, fract(row_f * 0.5) > 0.25);
        let sp = vec2<f32>(uv.x * grid.x + stagger, uv.y * grid.y);
        let sid = floor(sp);
        let cell = fract(sp);
        let rnd = hash22(sid);
        let seam_u = 1.0 - smoothstep(0.012, 0.026, min(cell.x, 1.0 - cell.x));
        let seam_v = 1.0 - smoothstep(0.020, 0.055, cell.y);
        let seam = clamp(max(seam_u, seam_v), 0.0, 1.0);
        let cleave = fbm3(vec2<f32>(uv.x * 9.0, uv.y * 38.0) + rnd * 11.3);
        let val = 0.72 + 0.52 * rnd.x;
        let tint = vec3<f32>(0.96 + rnd.y * 0.08, 0.97 + rnd.y * 0.04, 1.00 + rnd.y * 0.10);
        let col = base_col * val * tint * (0.84 + 0.30 * cleave) * (1.0 - seam * 0.50);
        let h = (0.28 + 0.62 * (1.0 - cell.y) + 0.10 * cleave) * (1.0 - seam * 0.85);
        return ProcSample(
            col,
            clamp(base_rough + (rnd.x - 0.5) * 0.24 + (cleave - 0.5) * 0.12 + seam * 0.22, 0.30, 0.96),
            h,
        );
    }
    if (tex_id == 3u) {
        // 3: Timber planks with elongated directional grain fibers and warm tonal variation.
        let planks = 6.0;
        let py = uv.y * planks;
        let row_f = floor(py);
        let cell_y = fract(py);
        let butt_shift = hash12(vec2<f32>(row_f, 3.7)) * 3.0;
        let px = uv.x * 0.5 + butt_shift;
        let col_f = floor(px);
        let cell_x = fract(px);
        let rnd = hash22(vec2<f32>(col_f, row_f));
        let seam_y = 1.0 - smoothstep(0.018, 0.042, min(cell_y, 1.0 - cell_y));
        let seam_x = 1.0 - smoothstep(0.004, 0.010, min(cell_x, 1.0 - cell_x));
        let seam = clamp(max(seam_y, seam_x), 0.0, 1.0);
        let g = fbm3(vec2<f32>(uv.x * 3.2, uv.y * 44.0) + rnd * 19.3);
        let rings = 0.5 + 0.5 * sin(py * 6.2 + g * 5.2 + rnd.y * 6.28318);
        let fiber = value_noise(vec2<f32>(uv.x * 6.0, uv.y * 120.0) + rnd * 7.1);
        let grain = 0.55 * rings + 0.45 * fiber;
        let delta = grain - 0.5;
        let tone = 0.78 + 0.32 * rnd.x;
        let warm_shift = vec3<f32>(1.0 + delta * 0.24, 1.0 + delta * 0.07, 1.0 - delta * 0.18);
        return ProcSample(
            base_col * tone * warm_shift * (1.0 - seam * 0.52),
            clamp(base_rough + delta * 0.20 + (rnd.y - 0.5) * 0.10 + seam * 0.24, 0.25, 0.96),
            (0.76 + 0.24 * grain) * (1.0 - seam * 0.90),
        );
    }
    if (tex_id == 4u) {
        // 4: Cast concrete with mottled multi-octave formwork noise, joints & aggregate speckle.
        let macro_n = fbm3(uv * 2.1);
        let speckle = value_noise(uv * 36.0) * 0.62 + value_noise(uv * 88.0) * 0.38;
        let form_u = 1.0 - smoothstep(0.004, 0.011, min(fract(uv.x), 1.0 - fract(uv.x)));
        let form_v = 1.0 - smoothstep(0.005, 0.014, min(fract(uv.y * 2.0), 1.0 - fract(uv.y * 2.0)));
        let joint = clamp(max(form_u, form_v), 0.0, 1.0);
        let shade = (0.80 + 0.34 * macro_n) * (0.90 + 0.20 * speckle) * (1.0 - joint * 0.16);
        return ProcSample(
            base_col * shade,
            clamp(base_rough + (macro_n - 0.5) * 0.16 + (speckle - 0.5) * 0.12, 0.55, 0.98),
            0.55 * macro_n + 0.35 * speckle + 0.10 - joint * 0.30,
        );
    }
    if (tex_id == 5u) {
        // 5: Fine subtle stucco/plaster trowel micro-grain.
        let trowel = fbm3(uv * 3.0);
        let micro = value_noise(uv * 44.0);
        let shade = 0.93 + 0.08 * trowel + 0.05 * micro;
        return ProcSample(
            base_col * shade,
            clamp(base_rough + (micro - 0.5) * 0.08, 0.72, 0.98),
            0.45 * trowel + 0.55 * micro,
        );
    }
    if (tex_id == 6u) {
        // 6: Organic turf grass dapple and fine blade variation.
        let turf_patch = fbm3(uv * 2.4);
        let clump = fbm3(uv * 11.0 + vec2<f32>(5.2, 1.3));
        let blade = value_noise(uv * 56.0);
        let bot = vec3<f32>(0.76 + turf_patch * 0.46, 0.84 + clump * 0.38, 0.66 + turf_patch * 0.24);
        let micro = 0.80 + 0.38 * blade;
        return ProcSample(
            base_col * bot * micro,
            clamp(0.86 + (1.0 - clump) * 0.12, 0.80, 0.99),
            0.35 * clump + 0.65 * blade,
        );
    }
    // 7: Regular ceramic/terracotta tile grid with crisp grout lines.
    let grid = vec2<f32>(2.0, 2.0);
    let tp = uv * grid;
    let tid = floor(tp);
    let cell = fract(tp);
    let rnd = hash22(tid);
    let edge = min(min(cell.x, 1.0 - cell.x), min(cell.y, 1.0 - cell.y));
    let grout = 1.0 - smoothstep(0.022, 0.036, edge);
    let pillow = smoothstep(0.022, 0.09, edge);
    let glz = value_noise(uv * 14.0 + rnd * 9.1);
    let tile_col = base_col * (0.86 + 0.28 * rnd.x) * (0.93 + 0.14 * glz)
        * vec3<f32>(1.0 + (rnd.y - 0.5) * 0.07, 1.0, 1.0 - (rnd.y - 0.5) * 0.07);
    let grout_col = vec3<f32>(0.44, 0.43, 0.41) * (0.90 + 0.20 * value_noise(uv * 32.0));
    return ProcSample(
        mix(tile_col, grout_col, grout),
        mix(clamp(base_rough - 0.14 + (rnd.x - 0.5) * 0.08, 0.18, 0.90), 0.94, grout),
        (0.75 + 0.25 * pillow) * (1.0 - grout),
    );
}

struct TriplanarSample {
    albedo: vec3<f32>,
    roughness: f32,
    normal: vec3<f32>,
};

fn sample_triplanar(
    world_pos: vec3<f32>,
    n: vec3<f32>,
    tex_id: u32,
    tex_scale: f32,
    base_col: vec3<f32>,
    base_rough: f32,
    cam_dist: f32,
) -> TriplanarSample {
    let scale = max(tex_scale, 0.05);
    let an = max(abs(n), vec3<f32>(1e-5));
    let p4 = (an * an) * (an * an); // pow(abs(n), 4.0)
    let w = p4 / max(p4.x + p4.y + p4.z, 1e-5);
    let eps = 0.008;
    let bump_gain = select(
        select(
            select(
                select(
                    select(
                        select(1.10, 0.95, tex_id == 6u),
                        0.32,
                        tex_id == 5u,
                    ),
                    0.75,
                    tex_id == 4u,
                ),
                0.85,
                tex_id == 3u,
            ),
            1.15,
            tex_id == 2u,
        ),
        1.45,
        tex_id == 1u,
    );
    let detail_fade = 1.0 - smoothstep(18.0, 58.0, cam_dist);

    var acc_col = vec3<f32>(0.0);
    var acc_rough = 0.0;
    var acc_pert = vec3<f32>(0.0);

    if (w.x > 0.01) {
        let uv = vec2<f32>(world_pos.y, world_pos.z) / scale;
        let s0 = eval_procedural_2d(uv, tex_id, base_col, base_rough);
        let sx = eval_procedural_2d(uv + vec2<f32>(eps, 0.0), tex_id, base_col, base_rough).height - s0.height;
        let sy = eval_procedural_2d(uv + vec2<f32>(0.0, eps), tex_id, base_col, base_rough).height - s0.height;
        acc_col = acc_col + s0.albedo * w.x;
        acc_rough = acc_rough + s0.roughness * w.x;
        acc_pert = acc_pert + vec3<f32>(0.0, -sx, -sy) * w.x;
    }
    if (w.y > 0.01) {
        let uv = vec2<f32>(world_pos.x, world_pos.z) / scale;
        let s0 = eval_procedural_2d(uv, tex_id, base_col, base_rough);
        let sx = eval_procedural_2d(uv + vec2<f32>(eps, 0.0), tex_id, base_col, base_rough).height - s0.height;
        let sy = eval_procedural_2d(uv + vec2<f32>(0.0, eps), tex_id, base_col, base_rough).height - s0.height;
        acc_col = acc_col + s0.albedo * w.y;
        acc_rough = acc_rough + s0.roughness * w.y;
        acc_pert = acc_pert + vec3<f32>(-sx, 0.0, -sy) * w.y;
    }
    if (w.z > 0.01) {
        let uv = vec2<f32>(world_pos.x, world_pos.y) / scale;
        let s0 = eval_procedural_2d(uv, tex_id, base_col, base_rough);
        let sx = eval_procedural_2d(uv + vec2<f32>(eps, 0.0), tex_id, base_col, base_rough).height - s0.height;
        let sy = eval_procedural_2d(uv + vec2<f32>(0.0, eps), tex_id, base_col, base_rough).height - s0.height;
        acc_col = acc_col + s0.albedo * w.z;
        acc_rough = acc_rough + s0.roughness * w.z;
        acc_pert = acc_pert + vec3<f32>(-sx, -sy, 0.0) * w.z;
    }

    let n_pert = normalize(n + acc_pert * (bump_gain * detail_fade));
    return TriplanarSample(clamp(acc_col, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(acc_rough, 0.05, 1.0), n_pert);
}

fn distribution_ggx(ndh: f32, roughness: f32) -> f32 {
    let a = max(roughness * roughness, 0.002);
    let a2 = a * a;
    let denom = ndh * ndh * (a2 - 1.0) + 1.0;
    return a2 / max(PI * denom * denom, 1e-6);
}

fn geometry_schlick_ggx(ndv: f32, roughness: f32) -> f32 {
    let r = roughness + 1.0;
    let k = (r * r) * 0.125;
    return ndv / max(ndv * (1.0 - k) + k, 1e-5);
}

fn geometry_smith(ndv: f32, ndl: f32, roughness: f32) -> f32 {
    return geometry_schlick_ggx(ndv, roughness) * geometry_schlick_ggx(ndl, roughness);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    let t = clamp(1.0 - cos_theta, 0.0, 1.0);
    let t2 = t * t;
    return f0 + (vec3<f32>(1.0) - f0) * (t2 * t2 * t);
}

fn sample_sky_linear(dir: vec3<f32>) -> vec3<f32> {
    let horizon = vec3<f32>(0.72, 0.78, 0.86);
    let zenith = vec3<f32>(0.24, 0.44, 0.76);
    let ground = vec3<f32>(0.28, 0.27, 0.25);
    if (dir.z >= 0.0) {
        return mix(horizon, zenith, pow(clamp(dir.z, 0.0, 1.0), 0.65));
    }
    return mix(horizon * 0.75, ground, clamp(-dir.z * 2.5, 0.0, 1.0));
}

fn sky_color_srgb_dir(dir: vec3<f32>, has_site: f32) -> vec3<f32> {
    let horizon = vec3<f32>(0.86, 0.90, 0.95);
    let zenith = vec3<f32>(0.50, 0.68, 0.88);
    let ground = vec3<f32>(0.68, 0.71, 0.75);
    if (dir.z >= 0.0) {
        return mix(horizon, zenith, pow(clamp(dir.z, 0.0, 1.0), 0.7));
    }
    if (has_site > 0.5) {
        return horizon * 0.98;
    }
    return mix(horizon * 0.96, ground, clamp(-dir.z * 2.2, 0.0, 1.0));
}

fn sample_shadow_pcf(world_pos: vec3<f32>, n: vec3<f32>, ndl: f32) -> f32 {
    if (u.sun_dir.w < 0.5) {
        return 1.0;
    }
    let offset = max(0.025, 0.05 * (1.0 - ndl));
    let lpos = u.shadow_view_proj * vec4<f32>(world_pos + n * offset, 1.0);
    if (abs(lpos.w) < 1e-6) {
        return 1.0;
    }
    let lndc = lpos.xyz / lpos.w;
    let suv = vec2<f32>(lndc.x * 0.5 + 0.5, 0.5 - lndc.y * 0.5);
    if (suv.x < 0.0 || suv.x > 1.0 || suv.y < 0.0 || suv.y > 1.0 || lndc.z < 0.0 || lndc.z > 1.0) {
        return 1.0;
    }
    let texel = u.mode.z;
    var vis = 0.0;
    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            let uv = suv + vec2<f32>(f32(dx), f32(dy)) * texel;
            vis = vis + textureSampleCompareLevel(shadow_tex, shadow_sampler, uv, lndc.z - 0.0012);
        }
    }
    return vis / 9.0;
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = x * 12.92;
    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, x <= vec3<f32>(0.0031308));
}

fn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {
    let x = max(x_in, vec3<f32>(0.0));
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn get_material(mat_id: u32) -> GpuMaterial {
    let count = arrayLength(&materials);
    let idx = min(mat_id, count - 1u);
    return materials[idx];
}

fn eval_pbr_rgb(world_pos: vec3<f32>, n_in: vec3<f32>, mat_id: u32, inst_flags: u32) -> vec3<f32> {
    let mat = get_material(mat_id);
    let style = u.mode.x;
    let is_presentation = u.mode.y > 0.5;
    let n_geom = normalize(n_in);
    let cam_vec = u.cam_pos.xyz - world_pos;
    let cam_dist = length(cam_vec);
    let v = cam_vec / max(cam_dist, 1e-5);

    var albedo = mat.base_color.rgb;
    var roughness = clamp(mat.pbr.x, 0.05, 1.0);
    var metallic = clamp(mat.pbr.y, 0.0, 1.0);
    var n = n_geom;
    // Procedural textures strictly disabled in Clay and Technical render styles.
    let raw_tex_id = select(0u, u32(max(mat.tex.x + 0.5, 0.0)), style < 0.5);

    if (style > 0.5 && style < 1.5) {
        // Clay: uniform warm neutral matte architectural clay.
        albedo = vec3<f32>(0.68, 0.65, 0.61);
        roughness = 0.90;
        metallic = 0.0;
    } else if (style >= 1.5) {
        // Technical: clean bright drafting fill (ink edges applied in composite pass).
        albedo = vec3<f32>(0.88, 0.90, 0.93);
        roughness = 0.95;
        metallic = 0.0;
    } else if (raw_tex_id >= 1u && raw_tex_id <= 7u) {
        let s = sample_triplanar(world_pos, n_geom, raw_tex_id, mat.tex.y, albedo, roughness, cam_dist);
        albedo = s.albedo;
        roughness = s.roughness;
        n = s.normal;
    }

    let ndv = max(dot(n, v), 0.001);
    let sun_dir = normalize(u.sun_dir.xyz);
    let fill_dir = normalize(vec3<f32>(-sun_dir.x, -sun_dir.y, max(0.35, sun_dir.z * 0.85)));
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);

    // Key sun light (Cook-Torrance BRDF + PCF shadows in presentation tier).
    let ndl_sun = max(dot(n, sun_dir), 0.0);
    let ndl_geom = max(dot(n_geom, sun_dir), 0.0);
    let h_sun = normalize(sun_dir + v);
    let d_sun = distribution_ggx(max(dot(n, h_sun), 0.0), roughness);
    let g_sun = geometry_smith(ndv, ndl_sun, roughness);
    let f_sun = fresnel_schlick(max(dot(h_sun, v), 0.0), f0);
    let spec_sun = (d_sun * g_sun * f_sun) / max(4.0 * ndv * max(ndl_sun, 0.001), 1e-4);
    let kd_sun = (vec3<f32>(1.0) - f_sun) * (1.0 - metallic);
    let sun_radiance = vec3<f32>(1.28, 1.22, 1.12);
    let shadow = select(1.0, sample_shadow_pcf(world_pos, n_geom, ndl_geom), ndl_geom > 0.0);
    let lo_sun = (kd_sun * albedo + spec_sun * 0.35) * sun_radiance * ndl_sun * shadow;

    // Soft cool sky-bounce fill opposite the sun so shadowed facades retain clear form and hue.
    let ndl_fill = max(dot(n, fill_dir), 0.0);
    let h_fill = normalize(fill_dir + v);
    let d_fill = distribution_ggx(max(dot(n, h_fill), 0.0), roughness);
    let g_fill = geometry_smith(ndv, ndl_fill, roughness);
    let f_fill = fresnel_schlick(max(dot(h_fill, v), 0.0), f0);
    let spec_fill = (d_fill * g_fill * f_fill) / max(4.0 * ndv * max(ndl_fill, 0.001), 1e-4);
    let kd_fill = (vec3<f32>(1.0) - f_fill) * (1.0 - metallic);
    let fill_radiance = vec3<f32>(0.30, 0.34, 0.42);
    let lo_fill = (kd_fill * albedo + spec_fill * 0.22) * fill_radiance * ndl_fill;

    // Subtle warm interior fill lights extracted from luminaire fixtures (presentation + realistic).
    var lo_lights = vec3<f32>(0.0);
    let lcount = u32(max(u.light_info.x, 0.0));
    if (is_presentation && style < 0.5 && lcount > 0u) {
        for (var li: u32 = 0u; li < lcount; li = li + 1u) {
            let lp = u.point_lights[li];
            let to_l = lp.xyz - world_pos;
            let dist2 = dot(to_l, to_l);
            let range = 8.0;
            if (dist2 < range * range) {
                let dist = sqrt(max(dist2, 1e-4));
                let ldir = to_l / dist;
                let ndl_l = max(dot(n, ldir), 0.0);
                if (ndl_l > 0.0) {
                    let dr = dist / range;
                    let dr2 = dr * dr;
                    let win = clamp(1.0 - dr2 * dr2, 0.0, 1.0);
                    let atten = (win * win) / (0.65 + 0.35 * dist2);
                    let h_l = normalize(ldir + v);
                    let d_l = distribution_ggx(max(dot(n, h_l), 0.0), roughness);
                    let g_l = geometry_smith(ndv, ndl_l, roughness);
                    let f_l = fresnel_schlick(max(dot(h_l, v), 0.0), f0);
                    let spec_l = (d_l * g_l * f_l) / max(4.0 * ndv * max(ndl_l, 0.001), 1e-4);
                    let kd_l = (vec3<f32>(1.0) - f_l) * (1.0 - metallic);
                    let lum_rad = vec3<f32>(1.0, 0.84, 0.64) * (1.15 * lp.w * atten);
                    lo_lights = lo_lights + (kd_l * albedo + spec_l * 0.20) * lum_rad * ndl_l;
                }
            }
        }
    }

    // Balanced sky-to-ground indirect hemisphere bounce + environment reflection for metals.
    let hemi_t = clamp(0.5 * n.z + 0.5, 0.0, 1.0);
    let hemi_light = mix(vec3<f32>(0.26, 0.24, 0.20), vec3<f32>(0.44, 0.49, 0.58), hemi_t);
    let f_env = fresnel_schlick(ndv, f0);
    let kd_env = (vec3<f32>(1.0) - f_env) * (1.0 - metallic);
    let refl_dir = reflect(-v, n);
    let env_col = sample_sky_linear(refl_dir);
    let refl_weight = 1.0 - roughness * 0.65;
    let ambient = kd_env * albedo * hemi_light + f_env * mix(env_col, albedo * 0.95, metallic * 0.55) * refl_weight * 0.65;

    var color = ambient + lo_sun + lo_fill + lo_lights;
    var srgb = linear_to_srgb(aces_filmic(color));
    if (style >= 1.5) {
        // Flatter high-key lighting for technical drafting style.
        let flat_l = clamp(0.76 + 0.14 * ndl_sun + 0.08 * hemi_t, 0.72, 1.0);
        srgb = linear_to_srgb(aces_filmic(vec3<f32>(0.88, 0.90, 0.93) * flat_l));
    }

    // Smooth radial terrain horizon fade blending distant Site edges into the sky horizon.
    if ((inst_flags & 1u) != 0u && u.terrain_fade.w > u.terrain_fade.z && n_geom.z > 0.35 && u.box_min.w < 0.5 && style < 1.5) {
        let r = length(world_pos.xy - u.terrain_fade.xy);
        let fade = smoothstep(u.terrain_fade.z, u.terrain_fade.w, r);
        if (fade > 0.0) {
            let view_dir = -v;
            let sky_srgb = sky_color_srgb_dir(view_dir, u.mode.w);
            srgb = mix(srgb, sky_srgb, fade);
        }
    }
    return srgb;
}

struct MrtOut {
    @location(0) color: vec4<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) id: vec4<u32>,
};

@fragment
fn fs_geom_mrt(in: VsOut) -> MrtOut {
    clip_section_box(in.world_pos);
    let rgb = eval_pbr_rgb(in.world_pos, in.world_n, in.mat_id, in.inst_flags);
    let id = in.id_val;
    var out: MrtOut;
    out.color = vec4<f32>(rgb, 1.0);
    out.normal = vec4<f32>(normalize(in.view_n) * 0.5 + 0.5, 1.0);
    out.id = vec4<u32>(id & 255u, (id >> 8u) & 255u, (id >> 16u) & 255u, 255u);
    return out;
}

@fragment
fn fs_color_only(in: VsOut) -> @location(0) vec4<f32> {
    clip_section_box(in.world_pos);
    let rgb = eval_pbr_rgb(in.world_pos, in.world_n, in.mat_id, in.inst_flags);
    return vec4<f32>(rgb, 1.0);
}

struct GbufOut {
    @location(0) normal: vec4<f32>,
    @location(1) id: vec4<u32>,
};

@fragment
fn fs_gbuffer(in: VsOut) -> GbufOut {
    clip_section_box(in.world_pos);
    let id = in.id_val;
    var out: GbufOut;
    out.normal = vec4<f32>(normalize(in.view_n) * 0.5 + 0.5, 1.0);
    out.id = vec4<u32>(id & 255u, (id >> 8u) & 255u, (id >> 16u) & 255u, 255u);
    return out;
}

@fragment
fn fs_glass(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    clip_section_box(in.world_pos);
    let mat = get_material(in.mat_id);
    let n = select(-normalize(in.world_n), normalize(in.world_n), front);
    let v = normalize(u.cam_pos.xyz - in.world_pos);
    let ndv = max(dot(n, v), 0.001);
    let sun_dir = normalize(u.sun_dir.xyz);
    let h = normalize(sun_dir + v);
    let roughness = clamp(mat.pbr.x, 0.04, 0.6);
    let transmission = clamp(mat.pbr.z, 0.0, 1.0);
    let f = 0.04 + 0.96 * pow(1.0 - ndv, 5.0);
    let refl_sky = sample_sky_linear(reflect(-v, n));
    let spec = distribution_ggx(max(dot(n, h), 0.0), roughness) * 0.25;
    let tint = mat.base_color.rgb;
    var col = mix(tint * 0.85, refl_sky, 0.35 + f * 0.55) + vec3<f32>(1.0, 0.98, 0.94) * spec;
    var alpha = clamp((1.0 - transmission * 0.82) * mat.base_color.a + f * 0.18, 0.10, 0.92);
    if (u.mode.x > 0.5 && u.mode.x < 1.5) {
        col = vec3<f32>(0.72, 0.74, 0.76);
        alpha = 0.30;
    } else if (u.mode.x >= 1.5) {
        col = vec3<f32>(0.68, 0.82, 0.92);
        alpha = 0.24;
    }
    return vec4<f32>(linear_to_srgb(aces_filmic(col)), alpha);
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

struct Cap1xOut {
    @location(0) color: vec4<f32>,
    @location(1) id: vec4<u32>,
};

@fragment
fn fs_cap() -> @location(0) vec4<f32> {
    // Alpha = 128/255 (~0.502) marks unlit section-box cap pixels for the composite pass.
    return vec4<f32>(u.cap_color.rgb, 128.0 / 255.0);
}

@fragment
fn fs_cap_1x() -> Cap1xOut {
    var out: Cap1xOut;
    out.color = vec4<f32>(u.cap_color.rgb, 128.0 / 255.0);
    out.id = vec4<u32>(0u, 0u, 0u, 0u);
    return out;
}

@fragment
fn fs_cap_depth_id() -> @location(0) vec4<u32> {
    return vec4<u32>(0u, 0u, 0u, 0u);
}
"#;

const COMPOSITE_SHADER: &str = r#"
struct CompositeUniforms {
    proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    cam_fwd: vec4<f32>,
    cam_right: vec4<f32>,
    cam_up: vec4<f32>,
    bg_color: vec4<f32>,
    ssao_params: vec4<f32>, // x = radius, y = bias, z = strength, w = ssao_enabled
    flags: vec4<f32>,       // x = is_ortho, y = style (0/1/2), z = quality (0/1), w = has_site_terrain
};

@group(0) @binding(0)
var<uniform> u: CompositeUniforms;
@group(0) @binding(1)
var color_tex: texture_2d<f32>;
@group(0) @binding(2)
var normal_tex: texture_2d<f32>;
@group(0) @binding(3)
var depth_tex: texture_depth_2d;
@group(0) @binding(4)
var id_tex: texture_2d<u32>;

@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vi & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn view_pos_from_depth(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc_x = uv.x * 2.0 - 1.0;
    let ndc_y = 1.0 - uv.y * 2.0;
    if (u.flags.x > 0.5) {
        let z_v = u.inv_proj[2][2] * depth + u.inv_proj[3][2];
        return vec3<f32>(ndc_x * u.inv_proj[0][0], ndc_y * u.inv_proj[1][1], z_v);
    }
    let inv_w = 1.0 / (u.inv_proj[2][3] * depth + u.inv_proj[3][3]);
    return vec3<f32>(
        u.inv_proj[0][0] * ndc_x * inv_w,
        u.inv_proj[1][1] * ndc_y * inv_w,
        -inv_w,
    );
}

fn sky_color_srgb(uv: vec2<f32>) -> vec3<f32> {
    let ndc_x = uv.x * 2.0 - 1.0;
    let ndc_y = 1.0 - uv.y * 2.0;
    var dir = u.cam_fwd.xyz;
    if (u.flags.x > 0.5) {
        // Gentle vertical gradient even in ortho views.
        dir = normalize(u.cam_fwd.xyz + u.cam_up.xyz * (ndc_y * 0.25));
    } else {
        let t = u.cam_fwd.w;
        let aspect = u.cam_right.w;
        dir = normalize(u.cam_fwd.xyz + u.cam_right.xyz * (ndc_x * aspect * t) + u.cam_up.xyz * (ndc_y * t));
    }
    if (u.flags.y >= 1.5) {
        // Clean drafting background for technical style.
        return mix(vec3<f32>(0.94, 0.95, 0.97), vec3<f32>(0.88, 0.91, 0.95), clamp(dir.z * 0.5 + 0.5, 0.0, 1.0));
    }
    let horizon = vec3<f32>(0.86, 0.90, 0.95);
    let zenith = vec3<f32>(0.50, 0.68, 0.88);
    let ground = vec3<f32>(0.68, 0.71, 0.75);
    if (dir.z >= 0.0) {
        return mix(horizon, zenith, pow(clamp(dir.z, 0.0, 1.0), 0.7));
    }
    if (u.flags.w > 0.5) {
        return horizon * 0.98;
    }
    return mix(horizon * 0.96, ground, clamp(-dir.z * 2.2, 0.0, 1.0));
}

fn id_at(px: vec2<i32>, dims_i: vec2<i32>) -> u32 {
    let p = clamp(px, vec2<i32>(0), dims_i - vec2<i32>(1));
    let v = textureLoad(id_tex, p, 0);
    return v.x | (v.y << 8u) | (v.z << 16u);
}

const SAMPLE_COUNT: u32 = 24u;
const GOLDEN_ANGLE: f32 = 2.39996323;

@fragment
fn fs_composite(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let dims_u = textureDimensions(color_tex);
    let dims_i = vec2<i32>(dims_u);
    let dims_f = vec2<f32>(dims_u);
    let px = clamp(vec2<i32>(frag_coord.xy), vec2<i32>(0), dims_i - vec2<i32>(1));
    let uv = (vec2<f32>(px) + 0.5) / dims_f;
    let base = textureLoad(color_tex, px, 0);
    let depth = textureLoad(depth_tex, px, 0);
    let id_c = id_at(px, dims_i);
    let sky = sky_color_srgb(uv);

    // Pure background: no opaque geometry or cap at this pixel.
    if (depth >= 0.99999 && base.a < 0.01) {
        return vec4<f32>(sky, 1.0);
    }

    // Section-box cap pixel (flat unlit, no SSAO, no edge darkening).
    if (depth < 0.99999 && base.a >= 0.25 && base.a < 0.75 && id_c == 0u) {
        return vec4<f32>(base.rgb, 1.0);
    }

    // Silhouette antialiasing blend where MSAA edge hits background.
    if (depth >= 0.99999) {
        return vec4<f32>(mix(sky, base.rgb, base.a), 1.0);
    }
    if (id_c == 0u) {
        return vec4<f32>(base.rgb, 1.0);
    }

    var rgb = base.rgb;
    let style = u.flags.y;
    let is_presentation = u.flags.z > 0.5;
    let n_sample = textureLoad(normal_tex, px, 0);
    let n_v = normalize(n_sample.xyz * 2.0 - 1.0);
    let pos_v = view_pos_from_depth(uv, depth);

    // 1. SSAO (when enabled).
    if (u.ssao_params.w > 0.5) {
        let ref_vec = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n_v.z) > 0.9);
        let t0 = normalize(cross(ref_vec, n_v));
        let b0 = cross(n_v, t0);

        let rot_hash = fract(sin(dot(vec2<f32>(px), vec2<f32>(12.9898, 78.233))) * 43758.5453);
        let angle = rot_hash * 6.2831853;
        let ca = cos(angle);
        let sa = sin(angle);
        let tangent = t0 * ca + b0 * sa;
        let bitangent = -t0 * sa + b0 * ca;

        let radius = u.ssao_params.x;
        let bias = u.ssao_params.y;
        let strength = u.ssao_params.z;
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

            var s_uv = vec2<f32>(-1.0);
            if (u.flags.x > 0.5) {
                s_uv = vec2<f32>(
                    sample_pos.x * p00 * 0.5 + 0.5,
                    0.5 - sample_pos.y * p11 * 0.5,
                );
            } else {
                let s_w = -sample_pos.z;
                if (s_w <= 1e-5) {
                    continue;
                }
                let inv_sw = 1.0 / s_w;
                s_uv = vec2<f32>(
                    (pos_clip_x + p00 * sample_dir.x * dist_r) * inv_sw * 0.5 + 0.5,
                    0.5 - (pos_clip_y + p11 * sample_dir.y * dist_r) * inv_sw * 0.5,
                );
            }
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
        rgb = rgb * ao;
    }

    // 2. Crease edge accent (presentation) or crisp dark ink lines (technical).
    let do_edges = (style >= 1.5) || (is_presentation && u.ssao_params.w > 0.5);
    if (do_edges) {
        let lin_c = max(-pos_v.z, 0.1);
        let offsets = array<vec2<i32>, 4>(
            vec2<i32>(-1, 0),
            vec2<i32>(1, 0),
            vec2<i32>(0, -1),
            vec2<i32>(0, 1),
        );
        var max_n = 0.0;
        var max_d = 0.0;
        var id_edge = false;
        for (var k: i32 = 0; k < 4; k = k + 1) {
            let np = clamp(px + offsets[k], vec2<i32>(0), dims_i - vec2<i32>(1));
            let nd = textureLoad(depth_tex, np, 0);
            let nid = id_at(np, dims_i);
            if (nid != id_c) {
                id_edge = true;
            }
            if (nd < 0.99999) {
                let nuv = (vec2<f32>(np) + 0.5) / dims_f;
                let nn = normalize(textureLoad(normal_tex, np, 0).xyz * 2.0 - 1.0);
                let np_v = view_pos_from_depth(nuv, nd);
                max_n = max(max_n, 1.0 - dot(n_v, nn));
                max_d = max(max_d, abs(lin_c - max(-np_v.z, 0.1)) / lin_c);
            } else {
                max_d = 1.0;
            }
        }
        if (style >= 1.5) {
            let ink = id_edge || max_n > 0.16 || max_d > 0.025;
            if (ink) {
                rgb = vec3<f32>(0.09, 0.11, 0.15);
            }
        } else {
            let crease = smoothstep(0.22, 0.45, max_n) * 0.16 + smoothstep(0.03, 0.08, max_d) * 0.14;
            rgb = rgb * (1.0 - clamp(crease, 0.0, 0.22));
        }
    }

    return vec4<f32>(rgb, 1.0);
}
"#;

struct GpuMeshBuffer {
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    inst_buf: wgpu::Buffer,
    inst_cap: u32,
    opaque_count: u32,
    primary_mat_id: u32,
    is_closed: bool,
    has_site_inst: bool,
    trans_range: Option<(u32, u32)>,
    shadow: Vec<InstanceData>,
    tail_cluster: Option<u32>,
}

struct GpuLayerCap {
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    index_count: u32,
    mat_id: u32,
    bounds: Aabb,
}

/// Reusable headless `wgpu` two-tier PBR renderer holding compiled device, queue, and pipelines.
pub struct GpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    geom_bgl: wgpu::BindGroupLayout,
    composite_bgl: wgpu::BindGroupLayout,
    shadow_pipeline: wgpu::RenderPipeline,
    gbuffer_pipeline: wgpu::RenderPipeline,
    pbr_1x_pipeline: wgpu::RenderPipeline,
    pbr_msaa_pipeline: wgpu::RenderPipeline,
    stencil_1x_pipeline: wgpu::RenderPipeline,
    stencil_msaa_pipeline: wgpu::RenderPipeline,
    cap_1x_pipeline: wgpu::RenderPipeline,
    cap_msaa_pipeline: wgpu::RenderPipeline,
    cap_depth_1x_pipeline: wgpu::RenderPipeline,
    glass_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    dummy_shadow_view: wgpu::TextureView,
    shadow_sampler: wgpu::Sampler,
    msaa_samples: u32,
    uniform_align: u64,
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

        let color_ok = adapter
            .get_texture_format_features(COLOR_FORMAT)
            .flags
            .sample_count_supported(4);
        let depth_ok = adapter
            .get_texture_format_features(DEPTH_FORMAT)
            .flags
            .sample_count_supported(4);
        let msaa_samples = if color_ok && depth_ok { 4 } else { 1 };
        let align_base = UNIFORM_ALIGN.max(device.limits().min_uniform_buffer_offset_alignment as u64);
        let frame_size = std::mem::size_of::<FrameUniforms>() as u64;
        let uniform_align = frame_size.div_ceil(align_base) * align_base;

        let geom_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("geom-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });

        let composite_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("composite-bgl"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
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
        let comp_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("composite-shader"),
            source: wgpu::ShaderSource::Wgsl(COMPOSITE_SHADER.into()),
        });

        let geom_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("geom-layout"),
            bind_group_layouts: &[Some(&geom_bgl)],
            ..Default::default()
        });
        let comp_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("composite-layout"),
            bind_group_layouts: &[Some(&composite_bgl)],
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
                wgpu::VertexAttribute {
                    offset: 24,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Uint32,
                },
            ],
        };
        let inst_vbl = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceData>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 5,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 6,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 64,
                    shader_location: 7,
                    format: wgpu::VertexFormat::Uint32,
                },
                wgpu::VertexAttribute {
                    offset: 68,
                    shader_location: 8,
                    format: wgpu::VertexFormat::Uint32,
                },
            ],
        };
        let cap_vbl = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<[f32; 3]>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x3,
            }],
        };

        let msaa_1 = wgpu::MultisampleState::default();
        let msaa_n = wgpu::MultisampleState {
            count: msaa_samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        };

        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow-pipeline"),
            layout: Some(&geom_layout),
            vertex: wgpu::VertexState {
                module: &geom_module,
                entry_point: Some("vs_shadow"),
                buffers: &[Some(mesh_vbl.clone()), Some(inst_vbl.clone())],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: SHADOW_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: msaa_1,
            fragment: Some(wgpu::FragmentState {
                module: &geom_module,
                entry_point: Some("fs_shadow"),
                targets: &[],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        let gbuffer_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gbuffer-pipeline"),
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
            multisample: msaa_1,
            fragment: Some(wgpu::FragmentState {
                module: &geom_module,
                entry_point: Some("fs_gbuffer"),
                targets: &[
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

        let pbr_1x_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pbr-1x-pipeline"),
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
            multisample: msaa_1,
            fragment: Some(wgpu::FragmentState {
                module: &geom_module,
                entry_point: Some("fs_geom_mrt"),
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

        let pbr_msaa_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pbr-msaa-pipeline"),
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
            multisample: msaa_n,
            fragment: Some(wgpu::FragmentState {
                module: &geom_module,
                entry_point: Some("fs_color_only"),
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

        let mk_stencil_pipeline = |label, multisample| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&geom_layout),
                vertex: wgpu::VertexState {
                    module: &geom_module,
                    entry_point: Some("vs_stencil"),
                    buffers: &[Some(mesh_vbl.clone()), Some(inst_vbl.clone())],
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
                multisample,
                fragment: Some(wgpu::FragmentState {
                    module: &geom_module,
                    entry_point: Some("fs_stencil"),
                    targets: &[],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let stencil_1x_pipeline = mk_stencil_pipeline("stencil-1x-pipeline", msaa_1);
        let stencil_msaa_pipeline = mk_stencil_pipeline("stencil-msaa-pipeline", msaa_n);

        let cap_face_state = wgpu::StencilFaceState {
            compare: wgpu::CompareFunction::NotEqual,
            fail_op: wgpu::StencilOperation::Keep,
            depth_fail_op: wgpu::StencilOperation::Keep,
            pass_op: wgpu::StencilOperation::Keep,
        };
        let mk_cap_pipeline = |label, multisample, entry_point, color_targets: &[Option<wgpu::ColorTargetState>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&geom_layout),
                vertex: wgpu::VertexState {
                    module: &geom_module,
                    entry_point: Some("vs_cap"),
                    buffers: &[Some(cap_vbl.clone())],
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
                multisample,
                fragment: Some(wgpu::FragmentState {
                    module: &geom_module,
                    entry_point: Some(entry_point),
                    targets: color_targets,
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let cap_color_targets = [Some(wgpu::ColorTargetState {
            format: COLOR_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let cap_1x_color_targets = [
            Some(wgpu::ColorTargetState {
                format: COLOR_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
            Some(wgpu::ColorTargetState {
                format: ID_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
        ];
        let cap_depth_targets = [Some(wgpu::ColorTargetState {
            format: ID_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let cap_1x_pipeline = mk_cap_pipeline("cap-1x-pipeline", msaa_1, "fs_cap_1x", &cap_1x_color_targets);
        let cap_msaa_pipeline = mk_cap_pipeline("cap-msaa-pipeline", msaa_n, "fs_cap", &cap_color_targets);
        let cap_depth_1x_pipeline = mk_cap_pipeline("cap-depth-1x-pipeline", msaa_1, "fs_cap_depth_id", &cap_depth_targets);

        let glass_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("glass-pipeline"),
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
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: msaa_1,
            fragment: Some(wgpu::FragmentState {
                module: &geom_module,
                entry_point: Some("fs_glass"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        let composite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("composite-pipeline"),
            layout: Some(&comp_layout),
            vertex: wgpu::VertexState {
                module: &comp_module,
                entry_point: Some("vs_full"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: msaa_1,
            fragment: Some(wgpu::FragmentState {
                module: &comp_module,
                entry_point: Some("fs_composite"),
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

        let dummy_shadow = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dummy-shadow"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let dummy_shadow_view = dummy_shadow.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });

        Ok(Self {
            device,
            queue,
            geom_bgl,
            composite_bgl,
            shadow_pipeline,
            gbuffer_pipeline,
            pbr_1x_pipeline,
            pbr_msaa_pipeline,
            stencil_1x_pipeline,
            stencil_msaa_pipeline,
            cap_1x_pipeline,
            cap_msaa_pipeline,
            cap_depth_1x_pipeline,
            glass_pipeline,
            composite_pipeline,
            dummy_shadow_view,
            shadow_sampler,
            msaa_samples,
            uniform_align,
            adapter_info: info_str,
        })
    }

    /// Returns a human-readable description of the active `wgpu` backend/device.
    pub fn adapter_info(&self) -> &str {
        &self.adapter_info
    }

    /// Renders `scene` offscreen using `opts` and reads back top-down RGB color and ID images.
    pub fn render(&self, scene: &RenderScene, opts: &RenderOptions) -> Result<RenderOutput, RenderError> {
        let mut gpu = self.upload_scene(scene);
        self.render_cached(&mut gpu, scene, opts, true)?
            .ok_or_else(|| RenderError("render readback missing".into()))
    }

    /// Uploads `scene` into persistent, spatially clustered GPU buffers with a cluster BVH for
    /// fast frustum, section-box, and cap-plane culling across repeated frames.
    pub fn upload_scene(&self, scene: &RenderScene) -> GpuScene {
        let mut gpu = GpuScene::empty();
        gpu.rebuild_from_scene(&self.device, scene);
        gpu
    }

    /// Applies incremental `dirty` ranges from `scene` to `gpu`, updating only modified GPU
    /// instance slots and refitting touched clusters.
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
                inst_flags: if scene.is_site_instance(inst) { 1 } else { 0 },
                _pad: [0; 2],
            };
            if gpu.layer_cap_entities.contains(&gpu.entity_ids[inst]) {
                gpu.clear_layer_caps();
            }
            if new_mesh == old_mesh {
                let gm = &mut gpu.meshes[old_mesh as usize];
                gm.has_site_inst |= (data.inst_flags & 1) != 0;
                gm.shadow[old_slot as usize] = data;
                if !grown_meshes.contains(&(old_mesh as usize)) {
                    let off = (old_slot as u64) * inst_stride;
                    self.queue.write_buffer(&gm.inst_buf, off, bytemuck::bytes_of(&data));
                }
                touched_clusters.push(old_ci as usize);
                continue;
            }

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

            while gpu.meshes.len() <= new_mesh as usize {
                let mid = gpu.meshes.len() as u32;
                gpu.meshes.push(create_mesh_buffer(&self.device, scene, mid, CLUSTER_SIZE));
            }

            let gm = &mut gpu.meshes[new_mesh as usize];
            gm.has_site_inst |= (data.inst_flags & 1) != 0;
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

    /// Renders `gpu` using cached offscreen targets and BVH culling.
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

        let cam_mats = build_camera_matrices_f64(&opts.camera, w, h, scene)?;
        let presentation = opts.quality == RenderQuality::Presentation;
        let use_msaa = presentation && self.msaa_samples > 1;
        let sun_dir_f64 = sun_direction(opts.sun[0], opts.sun[1]);
        let shadow_vp = if presentation {
            build_shadow_matrix(scene, sun_dir_f64)
        } else {
            [[0.0; 4]; 4]
        };
        let style_id = match opts.style {
            RenderStyle::Realistic => 0.0,
            RenderStyle::Clay => 1.0,
            RenderStyle::Technical => 2.0,
        };
        let quality_id = if presentation { 1.0 } else { 0.0 };
        let has_site_f = if opts.has_site_terrain { 1.0 } else { 0.0 };

        let (box_min, box_max) = match opts.section_box {
            Some(b) => (
                [b[0] as f32, b[1] as f32, b[2] as f32, 1.0],
                [b[3] as f32, b[4] as f32, b[5] as f32, 1.0],
            ),
            None => ([0.0; 4], [0.0; 4]),
        };

        // Cull visible clusters against camera frustum + optional section box.
        let mut geom_planes = Vec::with_capacity(12);
        geom_planes.extend_from_slice(&frustum_planes_wgpu(&cam_mats.vp_f64));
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

        // Compute radial Site terrain horizon fade parameters from visible Site instances.
        let mut site_bounds = Aabb::EMPTY;
        if opts.has_site_terrain {
            let inst_bounds = scene.instance_bounds();
            for (inst, b) in inst_bounds.iter().enumerate() {
                if !b.is_empty() && scene.is_site_instance(inst) {
                    site_bounds = site_bounds.union(b);
                }
            }
        }
        let terrain_fade = if !site_bounds.is_empty() {
            let cx = 0.5 * (site_bounds.min[0] + site_bounds.max[0]);
            let cy = 0.5 * (site_bounds.min[1] + site_bounds.max[1]);
            let hx = 0.5 * (site_bounds.max[0] - site_bounds.min[0]);
            let hy = 0.5 * (site_bounds.max[1] - site_bounds.min[1]);
            let min_half = hx.min(hy);
            if min_half >= 2.0 {
                [cx as f32, cy as f32, (min_half * 0.62) as f32, (min_half * 0.99) as f32]
            } else {
                [0.0; 4]
            }
        } else {
            [0.0; 4]
        };

        // Select up to MAX_POINT_LIGHTS luminaire fill lights closest to camera target.
        let mut sorted_lights: Vec<(f64, [f32; 4])> = scene
            .point_lights()
            .iter()
            .copied()
            .filter(|l| l[3] > 0.0 && l[0].is_finite() && l[1].is_finite() && l[2].is_finite())
            .map(|l| {
                let dx = l[0] as f64 - opts.camera.target[0];
                let dy = l[1] as f64 - opts.camera.target[1];
                let dz = l[2] as f64 - opts.camera.target[2];
                (dx * dx + dy * dy + dz * dz, l)
            })
            .collect();
        sorted_lights.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut point_lights = [[0.0f32; 4]; MAX_POINT_LIGHTS];
        let light_count = sorted_lights.len().min(MAX_POINT_LIGHTS);
        for (i, &(_, lp)) in sorted_lights.iter().take(light_count).enumerate() {
            point_lights[i] = lp;
        }

        // Prepare section-box cap planes and per-material uniform records.
        let align = self.uniform_align;
        let base_uniform = FrameUniforms {
            view_proj: cam_mats.view_proj,
            view: cam_mats.view,
            shadow_view_proj: shadow_vp,
            cam_pos: [
                opts.camera.eye[0] as f32,
                opts.camera.eye[1] as f32,
                opts.camera.eye[2] as f32,
                1.0,
            ],
            sun_dir: [
                sun_dir_f64[0] as f32,
                sun_dir_f64[1] as f32,
                sun_dir_f64[2] as f32,
                if presentation { 1.0 } else { 0.0 },
            ],
            box_min,
            box_max,
            clip_plane: [0.0; 4],
            cap_color: [CAP_FALLBACK_SRGB[0], CAP_FALLBACK_SRGB[1], CAP_FALLBACK_SRGB[2], 0.0],
            bg_color: BG_COLOR,
            mode: [style_id, quality_id, 1.0 / (SHADOW_SIZE as f32), has_site_f],
            terrain_fade,
            light_info: [light_count as f32, 0.0, 0.0, 0.0],
            point_lights,
        };

        let mats = scene.material_uniforms();
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        struct CapKey {
            mat_id: u32,
            site_earth: bool,
        }
        #[derive(Default)]
        struct CapBatch {
            mesh_ranges: Vec<(u32, u32, u32)>,
            layer_cap_indices: Vec<usize>,
        }
        struct ActiveCapDraw {
            face_idx: usize,
            slot: u32,
            mesh_ranges: Vec<(u32, u32, u32)>,
            layer_cap_indices: Vec<usize>,
        }
        let mut active_caps = 0usize;
        let mut cap_draws: Vec<ActiveCapDraw> = Vec::new();
        let mut uniform_slots: Vec<FrameUniforms> = vec![base_uniform];
        let mut cap_verts: [[f32; 3]; 12] = [[0.0; 3]; 12];

        if let Some(b) = opts.section_box {
            let eye = opts.camera.eye;
            let [x0, y0, z0, x1, y1, z1] = b;
            let faces: [(usize, f64, [f64; 3], [f64; 3], [[f64; 3]; 4]); 6] = [
                (0, x0, [-1.0, 0.0, 0.0], [x0, y0, z0], [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]]),
                (0, x1, [1.0, 0.0, 0.0], [x1, y0, z0], [[x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1]]),
                (1, y0, [0.0, -1.0, 0.0], [x0, y0, z0], [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]]),
                (1, y1, [0.0, 1.0, 0.0], [x0, y1, z0], [[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]]),
                (2, z0, [0.0, 0.0, -1.0], [x0, y0, z0], [[x0, y0, z0], [x0, y1, z0], [x1, y1, z0], [x1, y0, z0]]),
                (2, z1, [0.0, 0.0, 1.0], [x0, y0, z1], [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]]),
            ];
            let view_dir = normalize3(sub3(opts.camera.target, eye)).unwrap_or([0.0, 1.0, 0.0]);
            let mut active_faces: Vec<(usize, f64, [f32; 4])> = Vec::with_capacity(3);
            for (axis, val, n, p0, verts_f64) in faces {
                let side = if opts.camera.ortho_height.is_some() {
                    -dot3(view_dir, n)
                } else {
                    dot3(sub3(eye, p0), n)
                };
                if side <= 0.0 || active_caps >= 3 {
                    continue;
                }
                let d = dot3(n, p0);
                let clip_plane = [n[0] as f32, n[1] as f32, n[2] as f32, d as f32];
                for vi in 0..4 {
                    cap_verts[active_caps * 4 + vi] = [
                        verts_f64[vi][0] as f32,
                        verts_f64[vi][1] as f32,
                        verts_f64[vi][2] as f32,
                    ];
                }
                let cap_planes = if opts.camera.ortho_height.is_some() {
                    let slab_eps = 1e-2;
                    [
                        [n[0], n[1], n[2], -d + slab_eps],
                        [-n[0], -n[1], -n[2], d + slab_eps],
                        [1.0, 0.0, 0.0, -x0 + slab_eps],
                        [-1.0, 0.0, 0.0, x1 + slab_eps],
                        [0.0, 1.0, 0.0, -y0 + slab_eps],
                        [0.0, -1.0, 0.0, y1 + slab_eps],
                    ]
                } else {
                    cap_pyramid_and_slab_planes(eye, n, d, &verts_f64)
                };
                vis_clusters.clear();
                gpu.cluster_bvh.cull_planes_visit(&cap_planes, |ci| {
                    vis_clusters.push(ci);
                });
                gpu.cap_ranges[active_caps].clear();
                coalesce_cluster_ranges(&gpu.clusters, &mut vis_clusters, &mut gpu.cap_ranges[active_caps]);
                active_faces.push((axis, val, clip_plane));
                active_caps += 1;
            }

            // Lazily upload per-layer WallLayer(i) cap buffers ONLY for walls actively cut by an
            // active camera-facing section-box plane.
            let mut excluded_insts: BTreeSet<(u32, u32)> = BTreeSet::new();
            if scene.has_wall_layer_caps() && !active_faces.is_empty() {
                let inst_bounds = scene.instance_bounds();
                let mut active_walls: Vec<EntityId> = Vec::new();
                for &eid in scene.wall_layer_cap_ids() {
                    let Some(inst) = scene.entity_instance(eid) else {
                        continue;
                    };
                    if !scene.is_instance_visible(inst) {
                        continue;
                    }
                    let wb = &inst_bounds[inst];
                    if active_faces
                        .iter()
                        .any(|&(axis, val, _)| aabb_intersects_box_face(wb, &b, axis, val))
                    {
                        active_walls.push(eid);
                    }
                }
                active_walls.sort_unstable();
                let cache_key = (scene.layer_caps_gen(), active_walls);
                if gpu.layer_caps_cache_key.as_ref() != Some(&cache_key) {
                    gpu.clear_layer_caps();
                    for &eid in &cache_key.1 {
                        let Some(layers) = scene.wall_layer_caps(eid) else {
                            continue;
                        };
                        let mut built_any = false;
                        for layer in layers {
                            let mat = mats.get(layer.material_id as usize).copied().unwrap_or_default();
                            if mat.is_transmissive() {
                                continue;
                            }
                            if let Some(glc) = build_layer_cap_geometry(&self.device, layer) {
                                gpu.layer_caps.push(glc);
                                built_any = true;
                            }
                        }
                        if built_any {
                            gpu.layer_cap_entities.insert(eid);
                        }
                    }
                    if !gpu.layer_caps.is_empty() {
                        let identity = InstanceData {
                            col0: [1.0, 0.0, 0.0, 0.0],
                            col1: [0.0, 1.0, 0.0, 0.0],
                            col2: [0.0, 0.0, 1.0, 0.0],
                            col3: [0.0, 0.0, 0.0, 1.0],
                            id_val: 0,
                            inst_flags: 0,
                            _pad: [0; 2],
                        };
                        gpu.identity_inst_buf = Some(self.device.create_buffer_init(
                            &wgpu::util::BufferInitDescriptor {
                                label: Some("layer-cap-identity-inst"),
                                contents: bytemuck::bytes_of(&identity),
                                usage: wgpu::BufferUsages::VERTEX,
                            },
                        ));
                    }
                    gpu.layer_caps_cache_key = Some(cache_key);
                }
                for &eid in &gpu.layer_cap_entities {
                    if let Some(inst) = scene.entity_instance(eid) {
                        let (mesh_id, slot, _) = gpu.inst_loc[inst];
                        excluded_insts.insert((mesh_id, slot));
                    }
                }
            } else if gpu.extra_layer_cap_buffers() > 0 || gpu.layer_caps_cache_key.is_some() {
                gpu.clear_layer_caps();
            }

            // Build per-face, per-material cap draws (grouping Site grass skirts into earth caps).
            for (fi, &(axis, val, clip_plane)) in active_faces.iter().enumerate() {
                let mut by_key: BTreeMap<CapKey, CapBatch> = BTreeMap::new();
                for &(mesh_id, start, end) in &gpu.cap_ranges[fi] {
                    let gm = &gpu.meshes[mesh_id as usize];
                    if !gm.is_closed || gm.opaque_count == 0 || start >= end {
                        continue;
                    }
                    let mat_id = gm.primary_mat_id;
                    let mat = mats.get(mat_id as usize).copied().unwrap_or_default();
                    let cut_color = scene.material_cut_color(mat_id);
                    let grass_no_cut = !has_explicit_cut_color(cut_color) && is_grass_mat(mat);
                    if !gm.has_site_inst && excluded_insts.is_empty() {
                        by_key
                            .entry(CapKey { mat_id, site_earth: false })
                            .or_default()
                            .mesh_ranges
                            .push((mesh_id, start, end));
                        continue;
                    }
                    let mut run_start: Option<(u32, bool)> = None;
                    for slot in start..end {
                        if excluded_insts.contains(&(mesh_id, slot)) {
                            if let Some((rs, se)) = run_start.take() {
                                by_key
                                    .entry(CapKey { mat_id, site_earth: se })
                                    .or_default()
                                    .mesh_ranges
                                    .push((mesh_id, rs, slot));
                            }
                            continue;
                        }
                        let se = grass_no_cut && (gm.shadow[slot as usize].inst_flags & 1) != 0;
                        match run_start {
                            Some((rs, prev_se)) if prev_se != se => {
                                by_key
                                    .entry(CapKey { mat_id, site_earth: prev_se })
                                    .or_default()
                                    .mesh_ranges
                                    .push((mesh_id, rs, slot));
                                run_start = Some((slot, se));
                            }
                            None => run_start = Some((slot, se)),
                            _ => {}
                        }
                    }
                    if let Some((rs, se)) = run_start {
                        by_key
                            .entry(CapKey { mat_id, site_earth: se })
                            .or_default()
                            .mesh_ranges
                            .push((mesh_id, rs, end));
                    }
                }
                for (li, lc) in gpu.layer_caps.iter().enumerate() {
                    if aabb_intersects_box_face(&lc.bounds, &b, axis, val) {
                        by_key
                            .entry(CapKey {
                                mat_id: lc.mat_id,
                                site_earth: false,
                            })
                            .or_default()
                            .layer_cap_indices
                            .push(li);
                    }
                }
                for (key, batch) in by_key {
                    let mat = mats.get(key.mat_id as usize).copied().unwrap_or_default();
                    let cut_color = scene.material_cut_color(key.mat_id);
                    let cap_rgb = cap_tint_srgb(mat, cut_color, opts.style, key.site_earth);
                    let slot = uniform_slots.len() as u32;
                    let mut u = base_uniform;
                    u.clip_plane = clip_plane;
                    u.cap_color = [cap_rgb[0], cap_rgb[1], cap_rgb[2], 0.0];
                    uniform_slots.push(u);
                    cap_draws.push(ActiveCapDraw {
                        face_idx: fi,
                        slot,
                        mesh_ranges: batch.mesh_ranges,
                        layer_cap_indices: batch.layer_cap_indices,
                    });
                }
            }
        } else if gpu.extra_layer_cap_buffers() > 0 || gpu.layer_caps_cache_key.is_some() {
            gpu.clear_layer_caps();
        }
        gpu.vis_scratch = vis_clusters;

        gpu.ensure_targets(
            &self.device,
            &self.geom_bgl,
            &self.composite_bgl,
            &self.dummy_shadow_view,
            &self.shadow_sampler,
            w,
            h,
            self.msaa_samples,
            presentation,
            mats.len(),
            uniform_slots.len(),
            align,
            readback,
        );
        let t = gpu.targets.as_ref().expect("targets initialized");

        // Upload materials.
        let gpu_mats: Vec<GpuMaterial> = mats.iter().copied().map(GpuMaterial::from).collect();
        self.queue
            .write_buffer(&t.mat_buf, 0, bytemuck::cast_slice(&gpu_mats));

        // Upload aligned frame + per-cap uniform slots.
        let mut raw_u = vec![0u8; uniform_slots.len() * (align as usize)];
        for (i, u) in uniform_slots.iter().enumerate() {
            let bytes = bytemuck::bytes_of(u);
            let off = i * (align as usize);
            raw_u[off..off + bytes.len()].copy_from_slice(bytes);
        }
        self.queue.write_buffer(&t.frame_buf, 0, &raw_u);

        for fi in 0..active_caps {
            let v = &cap_verts[fi * 4..fi * 4 + 4];
            self.queue.write_buffer(&t.cap_vbs[fi], 0, bytemuck::cast_slice(v));
        }

        let comp_uniform = CompositeUniforms {
            proj: cam_mats.proj,
            inv_proj: cam_mats.inv_proj,
            cam_fwd: [
                cam_mats.forward[0] as f32,
                cam_mats.forward[1] as f32,
                cam_mats.forward[2] as f32,
                if opts.camera.ortho_height.is_some() {
                    0.0
                } else {
                    (0.5 * opts.camera.fovy_deg.to_radians()).tan() as f32
                },
            ],
            cam_right: [
                cam_mats.right[0] as f32,
                cam_mats.right[1] as f32,
                cam_mats.right[2] as f32,
                (w as f32) / (h as f32),
            ],
            cam_up: [
                cam_mats.cam_up[0] as f32,
                cam_mats.cam_up[1] as f32,
                cam_mats.cam_up[2] as f32,
                0.0,
            ],
            bg_color: BG_COLOR,
            ssao_params: [
                SSAO_RADIUS,
                SSAO_BIAS,
                SSAO_STRENGTH,
                if opts.ssao { 1.0 } else { 0.0 },
            ],
            flags: [
                if opts.camera.ortho_height.is_some() { 1.0 } else { 0.0 },
                style_id,
                quality_id,
                has_site_f,
            ],
        };
        self.queue
            .write_buffer(&t.comp_buf, 0, bytemuck::bytes_of(&comp_uniform));

        // Gather transmissive glass instances sorted back-to-front by distance to eye.
        let mut glass_draws: Vec<(f32, u32, u32, u32, u32)> = Vec::new();
        let eye_f = [
            opts.camera.eye[0] as f32,
            opts.camera.eye[1] as f32,
            opts.camera.eye[2] as f32,
        ];
        for &(mesh_id, start, end) in &gpu.visible_ranges {
            let gm = &gpu.meshes[mesh_id as usize];
            if let Some((t_start, t_count)) = gm.trans_range {
                for slot in start..end {
                    let inst = &gm.shadow[slot as usize];
                    let dx = inst.col3[0] - eye_f[0];
                    let dy = inst.col3[1] - eye_f[1];
                    let dz = inst.col3[2] - eye_f[2];
                    let d2 = dx * dx + dy * dy + dz * dz;
                    glass_draws.push((d2, mesh_id, slot, t_start, t_count));
                }
            }
        }
        glass_draws.sort_by(|a, b| b.0.total_cmp(&a.0));

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("cached-render-encoder"),
            });

        let geom_bg = if presentation {
            t.geom_shadow_bg.as_ref().expect("shadow bg initialized")
        } else {
            &t.geom_noshadow_bg
        };

        // Pass 1 (Presentation only): 2048² PCF shadow map (opaque geometry only).
        if presentation {
            let shadow_view = t.shadow_view.as_ref().expect("shadow target initialized");
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadow-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: shadow_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.shadow_pipeline);
            pass.set_bind_group(0, &t.geom_noshadow_bg, &[0]);
            for (mid, gm) in gpu.meshes.iter().enumerate() {
                if gm.opaque_count == 0 || gm.shadow.is_empty() {
                    continue;
                }
                let _ = mid;
                pass.set_vertex_buffer(0, gm.vbuf.slice(..));
                pass.set_vertex_buffer(1, gm.inst_buf.slice(..));
                pass.set_index_buffer(gm.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..gm.opaque_count, 0, 0..gm.shadow.len() as u32);
            }
        }

        // Pass 2: Geometry pass.
        if presentation {
            // 2a. 1× G-buffer (normal + ID + depth) for crisp SSAO, edges, picking, and glass depth.
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("gbuffer-pass"),
                    color_attachments: &[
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
                pass.set_pipeline(&self.gbuffer_pipeline);
                pass.set_bind_group(0, geom_bg, &[0]);
                draw_opaque_ranges(&mut pass, &gpu.meshes, &gpu.visible_ranges);
            }

            // 2b. 4× MSAA (or 1× fallback) shaded opaque color pass resolving to `color_view`.
            let color_clear = wgpu::Color {
                r: BG_COLOR[0] as f64,
                g: BG_COLOR[1] as f64,
                b: BG_COLOR[2] as f64,
                a: 0.0,
            };
            let (attach_view, resolve_target, ds_view) = if use_msaa {
                (
                    t.color_msaa_view.as_ref().expect("msaa color"),
                    Some(&t.color_view),
                    t.depth_msaa_view.as_ref().expect("msaa depth"),
                )
            } else {
                (&t.color_view, None, &t.depth_stencil_view)
            };
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("pbr-presentation-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: attach_view,
                        depth_slice: None,
                        resolve_target,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(color_clear),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: ds_view,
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
                pass.set_pipeline(&self.pbr_msaa_pipeline);
                pass.set_bind_group(0, geom_bg, &[0]);
                draw_opaque_ranges(&mut pass, &gpu.meshes, &gpu.visible_ranges);
            }
        } else {
            // Interactive tier: single-pass Cook-Torrance PBR + hemisphere, 1× MSAA, no shadow pass.
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pbr-interactive-pass"),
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
            pass.set_pipeline(&self.pbr_1x_pipeline);
            pass.set_bind_group(0, geom_bg, &[0]);
            draw_opaque_ranges(&mut pass, &gpu.meshes, &gpu.visible_ranges);
        }

        // Pass 3: Per-material stencil-parity section-box cut caps.
        for cd in &cap_draws {
            let dyn_off = [(cd.slot as u64 * align) as u32];
            if presentation && use_msaa {
                let c_msaa = t.color_msaa_view.as_ref().expect("msaa color");
                let d_msaa = t.depth_msaa_view.as_ref().expect("msaa depth");
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("stencil-msaa-pass"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: d_msaa,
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
                    pass.set_pipeline(&self.stencil_msaa_pipeline);
                    pass.set_bind_group(0, &t.geom_noshadow_bg, &dyn_off);
                    draw_cap_stencil_batch(
                        &mut pass,
                        &gpu.meshes,
                        &gpu.layer_caps,
                        gpu.identity_inst_buf.as_ref(),
                        &cd.mesh_ranges,
                        &cd.layer_cap_indices,
                    );
                }
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("cap-msaa-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: c_msaa,
                            depth_slice: None,
                            resolve_target: Some(&t.color_view),
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: d_msaa,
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
                    pass.set_pipeline(&self.cap_msaa_pipeline);
                    pass.set_bind_group(0, &t.geom_noshadow_bg, &dyn_off);
                    pass.set_stencil_reference(0);
                    pass.set_vertex_buffer(0, t.cap_vbs[cd.face_idx].slice(..));
                    pass.set_index_buffer(t.cap_ib.slice(..), wgpu::IndexFormat::Uint16);
                    pass.draw_indexed(0..6, 0, 0..1);
                }
                // Stamp cap depth and clear ID into the 1× buffers so composite & glass respect cut faces.
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("stencil-1x-cap-depth"),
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
                    pass.set_pipeline(&self.stencil_1x_pipeline);
                    pass.set_bind_group(0, &t.geom_noshadow_bg, &dyn_off);
                    draw_cap_stencil_batch(
                        &mut pass,
                        &gpu.meshes,
                        &gpu.layer_caps,
                        gpu.identity_inst_buf.as_ref(),
                        &cd.mesh_ranges,
                        &cd.layer_cap_indices,
                    );
                }
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("cap-depth-1x-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &t.id_view,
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
                    pass.set_pipeline(&self.cap_depth_1x_pipeline);
                    pass.set_bind_group(0, &t.geom_noshadow_bg, &dyn_off);
                    pass.set_stencil_reference(0);
                    pass.set_vertex_buffer(0, t.cap_vbs[cd.face_idx].slice(..));
                    pass.set_index_buffer(t.cap_ib.slice(..), wgpu::IndexFormat::Uint16);
                    pass.draw_indexed(0..6, 0, 0..1);
                }
            } else {
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("stencil-1x-pass"),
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
                    pass.set_pipeline(&self.stencil_1x_pipeline);
                    pass.set_bind_group(0, &t.geom_noshadow_bg, &dyn_off);
                    draw_cap_stencil_batch(
                        &mut pass,
                        &gpu.meshes,
                        &gpu.layer_caps,
                        gpu.identity_inst_buf.as_ref(),
                        &cd.mesh_ranges,
                        &cd.layer_cap_indices,
                    );
                }
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("cap-1x-pass"),
                        color_attachments: &[
                            Some(wgpu::RenderPassColorAttachment {
                                view: &t.color_view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                            }),
                            Some(wgpu::RenderPassColorAttachment {
                                view: &t.id_view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                            }),
                        ],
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
                    pass.set_pipeline(&self.cap_1x_pipeline);
                    pass.set_bind_group(0, &t.geom_noshadow_bg, &dyn_off);
                    pass.set_stencil_reference(0);
                    pass.set_vertex_buffer(0, t.cap_vbs[cd.face_idx].slice(..));
                    pass.set_index_buffer(t.cap_ib.slice(..), wgpu::IndexFormat::Uint16);
                    pass.draw_indexed(0..6, 0, 0..1);
                }
            }
        }

        // Pass 4: Fullscreen composite (sky gradient, SSAO, crease/technical edges).
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("composite-pass"),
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
            pass.set_pipeline(&self.composite_pipeline);
            pass.set_bind_group(0, &t.comp_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // Pass 5: Back-to-front sorted alpha-blended transmissive glass pass.
        if !glass_draws.is_empty() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("glass-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.final_view,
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
            pass.set_pipeline(&self.glass_pipeline);
            pass.set_bind_group(0, &t.geom_noshadow_bg, &[0]);
            for &(_, mesh_id, slot, t_start, t_count) in &glass_draws {
                let gm = &gpu.meshes[mesh_id as usize];
                pass.set_vertex_buffer(0, gm.vbuf.slice(..));
                pass.set_vertex_buffer(1, gm.inst_buf.slice(..));
                pass.set_index_buffer(gm.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(t_start..(t_start + t_count), 0, slot..(slot + 1));
            }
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

#[inline]
fn linear_to_srgb_f32(x: f32) -> f32 {
    let c = x.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

#[inline]
fn has_explicit_cut_color(cut_color: [f32; 4]) -> bool {
    cut_color[3] > 0.0 && (cut_color[0] > 0.0 || cut_color[1] > 0.0 || cut_color[2] > 0.0)
}

#[inline]
fn is_grass_mat(mat: MaterialUniform) -> bool {
    (mat.texture_id - 6.0).abs() < 0.1
}

/// Computes the unlit sRGB section-box cap tint for `mat` under `style`.
///
/// Honors explicit `Material.cut_color` (linear RGBA with `alpha > 0` and non-zero RGB) first;
/// otherwise renders default `Site` grass skirts with dark earth-brown soil, or darkens the
/// material's own linear albedo directly (`* 0.32` in linear space → sRGB) with zero forced
/// terracotta tint on neutral solids.
fn cap_tint_srgb(
    mat: MaterialUniform,
    cut_color: [f32; 4],
    style: RenderStyle,
    site_earth: bool,
) -> [f32; 3] {
    match style {
        RenderStyle::Clay => [0.50, 0.46, 0.42],
        RenderStyle::Technical => [0.22, 0.25, 0.30],
        RenderStyle::Realistic => {
            const LINEAR_CAP_DARKEN: f32 = 0.32;
            let lin = if has_explicit_cut_color(cut_color) {
                [cut_color[0], cut_color[1], cut_color[2]]
            } else if site_earth {
                // Default Site grass skirt cut faces show dark soil rather than turf green.
                [0.22 * LINEAR_CAP_DARKEN, 0.14 * LINEAR_CAP_DARKEN, 0.08 * LINEAR_CAP_DARKEN]
            } else {
                [
                    mat.base_color[0] * LINEAR_CAP_DARKEN,
                    mat.base_color[1] * LINEAR_CAP_DARKEN,
                    mat.base_color[2] * LINEAR_CAP_DARKEN,
                ]
            };
            [
                linear_to_srgb_f32(lin[0]),
                linear_to_srgb_f32(lin[1]),
                linear_to_srgb_f32(lin[2]),
            ]
        }
    }
}

fn aabb_intersects_box_face(b: &Aabb, sbox: &[f64; 6], axis: usize, val: f64) -> bool {
    if b.is_empty() {
        return false;
    }
    let eps = 1e-5;
    if b.max[0] < sbox[0] - eps
        || b.min[0] > sbox[3] + eps
        || b.max[1] < sbox[1] - eps
        || b.min[1] > sbox[4] + eps
        || b.max[2] < sbox[2] - eps
        || b.min[2] > sbox[5] + eps
    {
        return false;
    }
    b.min[axis] < val - eps && b.max[axis] > val + eps
}

fn build_layer_cap_geometry(device: &wgpu::Device, cap: &WallLayerCap) -> Option<GpuLayerCap> {
    if cap.positions.is_empty() || cap.triangles.is_empty() {
        return None;
    }
    let nv = cap.positions.len();
    let mut accum_n = vec![[0.0f32; 3]; nv];
    let mut bounds = Aabb::EMPTY;
    let mut net_normal = [0.0f64; 3];
    let mut total_area2 = 0.0f64;
    let mut indices_out: Vec<u32> = Vec::with_capacity(cap.triangles.len() * 3);

    for p in &cap.positions {
        bounds.add_point([p.x, p.y, p.z]);
    }
    for &[i0, i1, i2] in &cap.triangles {
        let (a, b, c) = (i0 as usize, i1 as usize, i2 as usize);
        if a >= nv || b >= nv || c >= nv {
            return None;
        }
        let p0 = [cap.positions[a].x, cap.positions[a].y, cap.positions[a].z];
        let p1 = [cap.positions[b].x, cap.positions[b].y, cap.positions[b].z];
        let p2 = [cap.positions[c].x, cap.positions[c].y, cap.positions[c].z];
        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let fnrm = cross3(e1, e2);
        net_normal[0] += fnrm[0];
        net_normal[1] += fnrm[1];
        net_normal[2] += fnrm[2];
        total_area2 += norm3(fnrm);
        let fnrm_f = [fnrm[0] as f32, fnrm[1] as f32, fnrm[2] as f32];
        for &vi in &[a, b, c] {
            accum_n[vi][0] += fnrm_f[0];
            accum_n[vi][1] += fnrm_f[1];
            accum_n[vi][2] += fnrm_f[2];
        }
        indices_out.extend_from_slice(&[i0, i1, i2]);
    }
    let net_norm = norm3(net_normal);
    if !(total_area2 > 1e-12 && net_norm <= 1e-4 * total_area2) || indices_out.is_empty() {
        return None;
    }

    let verts: Vec<MeshVertex> = cap
        .positions
        .iter()
        .zip(accum_n.into_iter())
        .map(|(p, n)| MeshVertex {
            pos: [p.x as f32, p.y as f32, p.z as f32],
            normal: normalize3_f32(n),
            mat_id: cap.material_id,
        })
        .collect();
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("layer-cap-vb"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("layer-cap-ib"),
        contents: bytemuck::cast_slice(&indices_out),
        usage: wgpu::BufferUsages::INDEX,
    });
    Some(GpuLayerCap {
        vbuf,
        ibuf,
        index_count: indices_out.len() as u32,
        mat_id: cap.material_id,
        bounds,
    })
}

fn build_mesh_geometry(
    device: &wgpu::Device,
    scene: &RenderScene,
    mesh_id: u32,
) -> (wgpu::Buffer, wgpu::Buffer, u32, u32, bool, Option<(u32, u32)>) {
    let pos = scene.mesh_positions(mesh_id);
    let idx = scene.mesh_indices(mesh_id);
    let tri_mats = scene.mesh_triangle_materials(mesh_id);
    let opaque_range = scene.mesh_opaque_index_range(mesh_id);
    let trans_range_src = scene.mesh_transparent_index_range(mesh_id);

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
        return (vbuf, ibuf, 0, 0, false, None);
    }

    let nv = pos.len() / 3;
    let mut accum_n = vec![[0.0f32; 3]; nv];
    let op_start_tri = (opaque_range.start / 3) as usize;
    let op_end_tri = (opaque_range.end / 3) as usize;
    let mut net_normal = [0.0f64; 3];
    let mut total_area2 = 0.0f64;
    let mut area_by_mat: BTreeMap<u32, f64> = BTreeMap::new();
    for (ti, tri) in idx.chunks_exact(3).enumerate() {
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
        if ti >= op_start_tri && ti < op_end_tri {
            let nx = fnrm[0] as f64;
            let ny = fnrm[1] as f64;
            let nz = fnrm[2] as f64;
            let a2 = (nx * nx + ny * ny + nz * nz).sqrt();
            net_normal[0] += nx;
            net_normal[1] += ny;
            net_normal[2] += nz;
            total_area2 += a2;
            let mat_id = tri_mats.get(ti).copied().unwrap_or(0);
            *area_by_mat.entry(mat_id).or_insert(0.0) += a2;
        }
    }
    let net_norm = (net_normal[0] * net_normal[0] + net_normal[1] * net_normal[1] + net_normal[2] * net_normal[2]).sqrt();
    let is_closed = total_area2 > 1e-12 && net_norm <= 1e-4 * total_area2;
    let primary_mat_id = area_by_mat
        .into_iter()
        .max_by(|&(m1, a1), &(m2, a2)| a1.total_cmp(&a2).then_with(|| m2.cmp(&m1)))
        .map(|(m, _)| m)
        .unwrap_or(0);
    let normals: Vec<[f32; 3]> = accum_n.into_iter().map(normalize3_f32).collect();

    // Split vertices by `(orig_vi, mat_id)` so every triangle carries its exact material ID
    // without requiring optional `primitive_index` shader features.
    let mut verts: Vec<MeshVertex> = Vec::with_capacity(nv);
    let mut remap: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    let mut intern = |vi: u32, mat_id: u32| -> u32 {
        *remap.entry((vi, mat_id)).or_insert_with(|| {
            let id = verts.len() as u32;
            let v = vi as usize;
            verts.push(MeshVertex {
                pos: [pos[3 * v], pos[3 * v + 1], pos[3 * v + 2]],
                normal: normals[v],
                mat_id,
            });
            id
        })
    };

    let mut by_mat: BTreeMap<u32, Vec<[u32; 3]>> = BTreeMap::new();
    for t in op_start_tri..op_end_tri.min(idx.len() / 3) {
        let mat_id = tri_mats.get(t).copied().unwrap_or(0);
        let tri = [
            intern(idx[t * 3], mat_id),
            intern(idx[t * 3 + 1], mat_id),
            intern(idx[t * 3 + 2], mat_id),
        ];
        by_mat.entry(mat_id).or_default().push(tri);
    }

    let mut indices_out: Vec<u32> = Vec::with_capacity(idx.len());
    for (_, tris) in by_mat {
        for tri in tris {
            indices_out.extend_from_slice(&tri);
        }
    }
    let opaque_count = indices_out.len() as u32;

    let trans_range = trans_range_src.and_then(|tr| {
        let t_start = indices_out.len() as u32;
        let ts = (tr.start / 3) as usize;
        let te = (tr.end / 3) as usize;
        for t in ts..te.min(idx.len() / 3) {
            let mat_id = tri_mats.get(t).copied().unwrap_or(0);
            indices_out.push(intern(idx[t * 3], mat_id));
            indices_out.push(intern(idx[t * 3 + 1], mat_id));
            indices_out.push(intern(idx[t * 3 + 2], mat_id));
        }
        let t_count = (indices_out.len() as u32) - t_start;
        if t_count > 0 { Some((t_start, t_count)) } else { None }
    });

    if indices_out.is_empty() {
        indices_out.extend_from_slice(&[0, 0, 0]);
    }
    if verts.is_empty() {
        verts.push(MeshVertex::zeroed());
    }

    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mesh-vb"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mesh-ib"),
        contents: bytemuck::cast_slice(&indices_out),
        usage: wgpu::BufferUsages::INDEX,
    });
    (vbuf, ibuf, opaque_count, primary_mat_id, is_closed, trans_range)
}

fn create_mesh_buffer(
    device: &wgpu::Device,
    scene: &RenderScene,
    mesh_id: u32,
    init_cap: usize,
) -> GpuMeshBuffer {
    let inst_stride = std::mem::size_of::<InstanceData>() as u64;
    let cap = init_cap.max(1);
    let (vbuf, ibuf, opaque_count, primary_mat_id, is_closed, trans_range) =
        build_mesh_geometry(device, scene, mesh_id);
    let inst_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("empty-mesh-inst"),
        size: (cap as u64) * inst_stride,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    GpuMeshBuffer {
        vbuf,
        ibuf,
        inst_buf,
        inst_cap: cap as u32,
        opaque_count,
        primary_mat_id,
        is_closed,
        has_site_inst: false,
        trans_range,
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
    mat_cap: usize,
    frame_slots: usize,
    has_shadow: bool,
    color_view: wgpu::TextureView,
    color_msaa_view: Option<wgpu::TextureView>,
    depth_msaa_view: Option<wgpu::TextureView>,
    normal_view: wgpu::TextureView,
    id_view: wgpu::TextureView,
    depth_stencil_view: wgpu::TextureView,
    shadow_view: Option<wgpu::TextureView>,
    final_tex: wgpu::Texture,
    id_tex: wgpu::Texture,
    final_view: wgpu::TextureView,
    frame_buf: wgpu::Buffer,
    mat_buf: wgpu::Buffer,
    geom_noshadow_bg: wgpu::BindGroup,
    geom_shadow_bg: Option<wgpu::BindGroup>,
    cap_vbs: [wgpu::Buffer; 3],
    cap_ib: wgpu::Buffer,
    comp_buf: wgpu::Buffer,
    comp_bg: wgpu::BindGroup,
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
    /// Lazily uploaded closed per-layer cap buffers (empty whenever `section_box` is `None`).
    layer_caps: Vec<GpuLayerCap>,
    /// Walls currently replaced in Pass 3 by `layer_caps`.
    layer_cap_entities: BTreeSet<EntityId>,
    /// `(scene.layer_caps_gen(), sorted_active_wall_ids)` key for cached `layer_caps`.
    layer_caps_cache_key: Option<(u64, Vec<EntityId>)>,
    /// Shared identity instance buffer bound for `layer_caps` (`None` when `layer_caps` empty).
    identity_inst_buf: Option<wgpu::Buffer>,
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
            layer_caps: Vec::new(),
            layer_cap_entities: BTreeSet::new(),
            layer_caps_cache_key: None,
            identity_inst_buf: None,
        }
    }

    /// Number of extra GPU buffers currently allocated for lazy per-layer wall section-box caps.
    /// Always `0` when `section_box` is `None` or no multi-layer wall is actively cut.
    pub fn extra_layer_cap_buffers(&self) -> usize {
        self.layer_caps.len() * 2 + usize::from(self.identity_inst_buf.is_some())
    }

    fn clear_layer_caps(&mut self) {
        self.layer_caps.clear();
        self.layer_cap_entities.clear();
        self.layer_caps_cache_key = None;
        self.identity_inst_buf = None;
    }

    fn rebuild_from_scene(&mut self, device: &wgpu::Device, scene: &RenderScene) {
        self.meshes.clear();
        self.clusters.clear();
        self.cluster_bounds.clear();
        self.cluster_members.clear();
        self.clear_layer_caps();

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
        for (mesh_id, mut list) in per_mesh.into_iter().enumerate() {
            let (vbuf, ibuf, opaque_count, primary_mat_id, is_closed, trans_range) =
                build_mesh_geometry(device, scene, mesh_id as u32);
            if list.is_empty() || (opaque_count == 0 && trans_range.is_none()) {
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
                    opaque_count,
                    primary_mat_id,
                    is_closed,
                    has_site_inst: false,
                    trans_range,
                    shadow: Vec::new(),
                    tail_cluster: None,
                });
                continue;
            }

            list.sort_unstable_by_key(|&(m, i)| (m, i));
            let mut inst_data = Vec::with_capacity(list.len());
            let mut last_ci = None;
            let mut has_site_inst = false;
            for chunk in list.chunks(CLUSTER_SIZE) {
                let ci = self.clusters.len() as u32;
                let start = inst_data.len() as u32;
                let mut cb = Aabb::EMPTY;
                let mut members = Vec::with_capacity(chunk.len());
                for &(_, inst_u32) in chunk {
                    let inst = inst_u32 as usize;
                    let slot = inst_data.len() as u32;
                    let m = &inst_mats[inst * 16..inst * 16 + 16];
                    let is_site = scene.is_site_instance(inst);
                    has_site_inst |= is_site;
                    inst_data.push(InstanceData {
                        col0: [m[0], m[1], m[2], m[3]],
                        col1: [m[4], m[5], m[6], m[7]],
                        col2: [m[8], m[9], m[10], m[11]],
                        col3: [m[12], m[13], m[14], m[15]],
                        id_val: inst_u32 + 1,
                        inst_flags: if is_site { 1 } else { 0 },
                        _pad: [0; 2],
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
                opaque_count,
                primary_mat_id,
                is_closed,
                has_site_inst,
                trans_range,
                shadow: inst_data,
                tail_cluster: last_ci,
            });
        }

        self.cluster_bvh.rebuild(&self.cluster_bounds);
    }

    #[allow(clippy::too_many_arguments)]
    fn ensure_targets(
        &mut self,
        device: &wgpu::Device,
        geom_bgl: &wgpu::BindGroupLayout,
        comp_bgl: &wgpu::BindGroupLayout,
        dummy_shadow_view: &wgpu::TextureView,
        shadow_sampler: &wgpu::Sampler,
        w: u32,
        h: u32,
        msaa_samples: u32,
        need_shadow: bool,
        mat_count: usize,
        frame_slots_needed: usize,
        align: u64,
        need_readback: bool,
    ) {
        let mat_need = mat_count.max(1);
        let recreate = self.targets.as_ref().map_or(true, |t| {
            t.width != w
                || t.height != h
                || (need_shadow && !t.has_shadow)
                || mat_need > t.mat_cap
                || frame_slots_needed > t.frame_slots
        });
        if recreate {
            let tex_size = wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            };
            let mk_tex = |label, format, sample_count, usage| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: tex_size,
                    mip_level_count: 1,
                    sample_count,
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
                1,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
            );
            let normal_tex = mk_tex(
                "normal-tex",
                NORMAL_FORMAT,
                1,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let id_tex = mk_tex(
                "id-tex",
                ID_FORMAT,
                1,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
            );
            let depth_tex = mk_tex(
                "depth-stencil-tex",
                DEPTH_FORMAT,
                1,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let final_tex = mk_tex(
                "final-tex",
                COLOR_FORMAT,
                1,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            );

            let (color_msaa_view, depth_msaa_view) = if need_shadow && msaa_samples > 1 {
                let cm = mk_tex(
                    "color-msaa-tex",
                    COLOR_FORMAT,
                    msaa_samples,
                    wgpu::TextureUsages::RENDER_ATTACHMENT,
                );
                let dm = mk_tex(
                    "depth-msaa-tex",
                    DEPTH_FORMAT,
                    msaa_samples,
                    wgpu::TextureUsages::RENDER_ATTACHMENT,
                );
                (
                    Some(cm.create_view(&wgpu::TextureViewDescriptor::default())),
                    Some(dm.create_view(&wgpu::TextureViewDescriptor::default())),
                )
            } else {
                (None, None)
            };

            let shadow_view = if need_shadow {
                let st = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("shadow-tex"),
                    size: wgpu::Extent3d {
                        width: SHADOW_SIZE,
                        height: SHADOW_SIZE,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: SHADOW_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                Some(st.create_view(&wgpu::TextureViewDescriptor::default()))
            } else {
                None
            };

            let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let normal_view = normal_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let id_view = id_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let depth_stencil_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let depth_only_view = depth_tex.create_view(&wgpu::TextureViewDescriptor {
                aspect: wgpu::TextureAspect::DepthOnly,
                ..Default::default()
            });
            let final_view = final_tex.create_view(&wgpu::TextureViewDescriptor::default());

            let frame_slots = frame_slots_needed.max(16).next_power_of_two();
            let frame_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cached-frame-ub"),
                size: (frame_slots as u64) * align,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mat_cap = mat_need.max(16).next_power_of_two();
            let mat_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cached-mat-sb"),
                size: (mat_cap * std::mem::size_of::<GpuMaterial>()) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });

            let mk_geom_bg = |label, sv: &wgpu::TextureView| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: geom_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &frame_buf,
                                offset: 0,
                                size: std::num::NonZeroU64::new(align),
                            }),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: mat_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(sv),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Sampler(shadow_sampler),
                        },
                    ],
                })
            };
            let geom_noshadow_bg = mk_geom_bg("cached-geom-noshadow-bg", dummy_shadow_view);
            let geom_shadow_bg = shadow_view
                .as_ref()
                .map(|sv| mk_geom_bg("cached-geom-shadow-bg", sv));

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

            let comp_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cached-comp-ub"),
                size: std::mem::size_of::<CompositeUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let comp_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cached-comp-bg"),
                layout: comp_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: comp_buf.as_entire_binding(),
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
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&id_view),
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
                mat_cap,
                frame_slots,
                has_shadow: need_shadow,
                color_view,
                color_msaa_view,
                depth_msaa_view,
                normal_view,
                id_view,
                depth_stencil_view,
                shadow_view,
                final_tex,
                id_tex,
                final_view,
                frame_buf,
                mat_buf,
                geom_noshadow_bg,
                geom_shadow_bg,
                cap_vbs: [
                    mk_cap_vb("cached-cap-vb-0"),
                    mk_cap_vb("cached-cap-vb-1"),
                    mk_cap_vb("cached-cap-vb-2"),
                ],
                cap_ib,
                comp_buf,
                comp_bg,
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

fn draw_opaque_ranges<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    meshes: &'a [GpuMeshBuffer],
    ranges: &[(u32, u32, u32)],
) {
    let mut bound_mesh: Option<u32> = None;
    for &(mesh_id, start, end) in ranges {
        let m = &meshes[mesh_id as usize];
        if m.opaque_count == 0 || start >= end {
            continue;
        }
        if bound_mesh != Some(mesh_id) {
            pass.set_vertex_buffer(0, m.vbuf.slice(..));
            pass.set_vertex_buffer(1, m.inst_buf.slice(..));
            pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            bound_mesh = Some(mesh_id);
        }
        pass.draw_indexed(0..m.opaque_count, 0, start..end);
    }
}

fn draw_cap_stencil_batch<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    meshes: &'a [GpuMeshBuffer],
    layer_caps: &'a [GpuLayerCap],
    identity_inst_buf: Option<&'a wgpu::Buffer>,
    mesh_ranges: &[(u32, u32, u32)],
    layer_cap_indices: &[usize],
) {
    let mut bound_mesh: Option<u32> = None;
    for &(mesh_id, start, end) in mesh_ranges {
        let m = &meshes[mesh_id as usize];
        if !m.is_closed || m.opaque_count == 0 || start >= end {
            continue;
        }
        if bound_mesh != Some(mesh_id) {
            pass.set_vertex_buffer(0, m.vbuf.slice(..));
            pass.set_vertex_buffer(1, m.inst_buf.slice(..));
            pass.set_index_buffer(m.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            bound_mesh = Some(mesh_id);
        }
        pass.draw_indexed(0..m.opaque_count, 0, start..end);
    }
    if let (Some(id_buf), false) = (identity_inst_buf, layer_cap_indices.is_empty()) {
        pass.set_vertex_buffer(1, id_buf.slice(..));
        for &li in layer_cap_indices {
            let lc = &layer_caps[li];
            if lc.index_count == 0 {
                continue;
            }
            pass.set_vertex_buffer(0, lc.vbuf.slice(..));
            pass.set_index_buffer(lc.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..lc.index_count, 0, 0..1);
        }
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

/// Solar direction unit vector pointing toward the sun (`az_deg` clockwise from `+y` north,
/// `el_deg` above the XY horizon).
fn sun_direction(az_deg: f64, el_deg: f64) -> [f64; 3] {
    let az = az_deg.to_radians();
    let el = el_deg.clamp(1.0, 89.0).to_radians();
    let ce = el.cos();
    [az.sin() * ce, az.cos() * ce, el.sin()]
}

fn look_at_matrix(eye: [f64; 3], target: [f64; 3], up_in: [f64; 3]) -> Result<([[f64; 4]; 4], [f64; 3], [f64; 3], [f64; 3]), RenderError> {
    let fwd_raw = sub3(target, eye);
    let dist = norm3(fwd_raw);
    if !dist.is_finite() || dist < 1e-9 {
        return Err(RenderError("camera eye and target must be distinct".into()));
    }
    let forward = scale3(fwd_raw, 1.0 / dist);
    let up = normalize3(up_in).ok_or_else(|| RenderError("camera up vector is zero".into()))?;
    let right = normalize3(cross3(forward, up))
        .ok_or_else(|| RenderError("camera view direction is parallel to up vector".into()))?;
    let cam_up = cross3(right, forward);
    let z_axis = scale3(forward, -1.0);
    let view = [
        [right[0], cam_up[0], z_axis[0], 0.0],
        [right[1], cam_up[1], z_axis[1], 0.0],
        [right[2], cam_up[2], z_axis[2], 0.0],
        [-dot3(right, eye), -dot3(cam_up, eye), -dot3(z_axis, eye), 1.0],
    ];
    Ok((view, forward, right, cam_up))
}

fn build_shadow_matrix(scene: &RenderScene, sun_dir: [f64; 3]) -> [[f32; 4]; 4] {
    let bounds = scene.bounds().unwrap_or(Aabb {
        min: [-5.0; 3],
        max: [5.0; 3],
    });
    let center = bounds.center();
    let ext = sub3(bounds.max, bounds.min);
    let radius = (norm3(ext) * 0.5).max(5.0);
    let light_eye = [
        center[0] + sun_dir[0] * radius * 3.0,
        center[1] + sun_dir[1] * radius * 3.0,
        center[2] + sun_dir[2] * radius * 3.0,
    ];
    let up = if sun_dir[2].abs() > 0.99 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
    let Ok((light_view, _, _, _)) = look_at_matrix(light_eye, center, up) else {
        return [[0.0; 4]; 4];
    };

    let (mut lx0, mut ly0, mut lz0) = (f64::INFINITY, f64::INFINITY, f64::INFINITY);
    let (mut lx1, mut ly1, mut lz1) = (f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for &x in &[bounds.min[0], bounds.max[0]] {
        for &y in &[bounds.min[1], bounds.max[1]] {
            for &z in &[bounds.min[2], bounds.max[2]] {
                let vx = light_view[0][0] * x + light_view[1][0] * y + light_view[2][0] * z + light_view[3][0];
                let vy = light_view[0][1] * x + light_view[1][1] * y + light_view[2][1] * z + light_view[3][1];
                let vz = light_view[0][2] * x + light_view[1][2] * y + light_view[2][2] * z + light_view[3][2];
                lx0 = lx0.min(vx);
                lx1 = lx1.max(vx);
                ly0 = ly0.min(vy);
                ly1 = ly1.max(vy);
                lz0 = lz0.min(vz);
                lz1 = lz1.max(vz);
            }
        }
    }
    let pad = (radius * 0.1).max(1.0);
    let l = lx0 - pad;
    let r = lx1 + pad;
    let b = ly0 - pad;
    let t = ly1 + pad;
    let n = (-lz1 - pad * 4.0).max(0.1);
    let f = (-lz0 + pad * 4.0).max(n + 1.0);
    let shadow_proj = [
        [2.0 / (r - l), 0.0, 0.0, 0.0],
        [0.0, 2.0 / (t - b), 0.0, 0.0],
        [0.0, 0.0, 1.0 / (n - f), 0.0],
        [-(r + l) / (r - l), -(t + b) / (t - b), n / (n - f), 1.0],
    ];
    to_f32_mat4(mul_mat4(shadow_proj, light_view))
}

struct CameraMatrices {
    view: [[f32; 4]; 4],
    proj: [[f32; 4]; 4],
    view_proj: [[f32; 4]; 4],
    inv_proj: [[f32; 4]; 4],
    vp_f64: [[f64; 4]; 4],
    forward: [f64; 3],
    right: [f64; 3],
    cam_up: [f64; 3],
}

fn build_camera_matrices_f64(
    cam: &Camera,
    width: u32,
    height: u32,
    scene: &RenderScene,
) -> Result<CameraMatrices, RenderError> {
    let (view, forward, right, cam_up) = look_at_matrix(cam.eye, cam.target, cam.up)?;
    let dist = norm3(sub3(cam.target, cam.eye));

    let mut max_d = dist;
    if let Some(b) = scene.bounds() {
        for &x in &[b.min[0], b.max[0]] {
            for &y in &[b.min[1], b.max[1]] {
                for &z in &[b.min[2], b.max[2]] {
                    let d = norm3(sub3([x, y, z], cam.eye));
                    if d > max_d {
                        max_d = d;
                    }
                }
            }
        }
    }
    let aspect = (width as f64) / (height as f64);

    let (proj, inv_proj) = if let Some(ortho_h) = cam.ortho_height {
        if !(ortho_h > 0.0 && ortho_h.is_finite()) {
            return Err(RenderError("camera ortho_height must be positive".into()));
        }
        let half_h = ortho_h * 0.5;
        let half_w = half_h * aspect;
        let near = -(max_d + 50.0);
        let far = max_d * 2.5 + 100.0;
        let nf = 1.0 / (near - far);
        let p = [
            [1.0 / half_w, 0.0, 0.0, 0.0],
            [0.0, 1.0 / half_h, 0.0, 0.0],
            [0.0, 0.0, nf, 0.0],
            [0.0, 0.0, near * nf, 1.0],
        ];
        let ip = [
            [half_w, 0.0, 0.0, 0.0],
            [0.0, half_h, 0.0, 0.0],
            [0.0, 0.0, near - far, 0.0],
            [0.0, 0.0, -near, 1.0],
        ];
        (p, ip)
    } else {
        let near = (dist * 0.01).clamp(0.05, 0.5);
        let far = (max_d * 2.5 + 100.0).max(near + 10.0);
        let fovy_rad = cam.fovy_deg.to_radians();
        let f = 1.0 / (0.5 * fovy_rad).tan();
        let nf = 1.0 / (near - far);
        let p = [
            [f / aspect, 0.0, 0.0, 0.0],
            [0.0, f, 0.0, 0.0],
            [0.0, 0.0, far * nf, -1.0],
            [0.0, 0.0, far * near * nf, 0.0],
        ];
        let ip = [
            [aspect / f, 0.0, 0.0, 0.0],
            [0.0, 1.0 / f, 0.0, 0.0],
            [0.0, 0.0, 0.0, (near - far) / (far * near)],
            [0.0, 0.0, -1.0, 1.0 / near],
        ];
        (p, ip)
    };

    let vp_f64 = mul_mat4(proj, view);
    Ok(CameraMatrices {
        view: to_f32_mat4(view),
        proj: to_f32_mat4(proj),
        view_proj: to_f32_mat4(vp_f64),
        inv_proj: to_f32_mat4(inv_proj),
        vp_f64,
        forward,
        right,
        cam_up,
    })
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
        for quality in [RenderQuality::Interactive, RenderQuality::Presentation] {
            let opts = RenderOptions {
                width: 128,
                height: 96,
                camera: Camera::new([8.0, -7.0, 6.0], [2.5, 1.0, 1.0]),
                section_box: Some([-1.0, -1.0, -1.0, 5.0, 3.0, 1.5]),
                ssao: true,
                sun: DEFAULT_SUN,
                style: RenderStyle::Realistic,
                quality,
                has_site_terrain: false,
            };
            let ref_out = renderer.render(&scene, &opts).unwrap();
            let cached_out = renderer.render_cached(&mut gpu, &scene, &opts, true).unwrap().unwrap();
            assert_eq!(ref_out.id_rgb, cached_out.id_rgb, "ID buffer mismatch ({quality:?})");
            assert_eq!(ref_out.color_rgb, cached_out.color_rgb, "color buffer mismatch ({quality:?})");
        }

        // Move box0 up via incremental update_scene and verify equality with fresh render.
        scene.set_entity(id0, &box_solid(0.0, 0.0, 0.5, 2.0, 2.0, 2.0));
        let dirty = scene.flush();
        renderer.update_scene(&mut gpu, &scene, &dirty);
        let opts = RenderOptions {
            width: 128,
            height: 96,
            camera: Camera::new([8.0, -7.0, 6.0], [2.5, 1.0, 1.0]),
            section_box: Some([-1.0, -1.0, -1.0, 5.0, 3.0, 1.5]),
            ssao: true,
            sun: DEFAULT_SUN,
            style: RenderStyle::Realistic,
            quality: RenderQuality::Presentation,
            has_site_terrain: false,
        };
        let ref_out2 = renderer.render(&scene, &opts).unwrap();
        let cached_out2 = renderer.render_cached(&mut gpu, &scene, &opts, true).unwrap().unwrap();
        assert_eq!(ref_out2.id_rgb, cached_out2.id_rgb, "ID buffer mismatch after update");
        assert_eq!(ref_out2.color_rgb, cached_out2.color_rgb, "color buffer mismatch after update");
    }

    #[test]
    fn cap_tint_srgb_is_material_faithful_and_honors_cut_color() {
        let unset = [0.0, 0.0, 0.0, 1.0];
        let mk = |rgb: [f32; 3], tex_id: f32| MaterialUniform {
            base_color: [rgb[0], rgb[1], rgb[2], 1.0],
            texture_id: tex_id,
            ..Default::default()
        };

        // Neutral concrete, porcelain, gypsum, and steel must have zero forced terracotta tint.
        for (name, rgb) in [
            ("concrete", [0.50, 0.50, 0.48]),
            ("porcelain", [0.90, 0.90, 0.88]),
            ("gypsum", [0.81, 0.77, 0.69]),
            ("steel", [0.22, 0.24, 0.26]),
        ] {
            let cap = cap_tint_srgb(mk(rgb, 0.0), unset, RenderStyle::Realistic, false);
            let spread = cap[0].max(cap[1]).max(cap[2]) - cap[0].min(cap[1]).min(cap[2]);
            let want_r = linear_to_srgb_f32(rgb[0] * 0.32);
            let want_g = linear_to_srgb_f32(rgb[1] * 0.32);
            let want_b = linear_to_srgb_f32(rgb[2] * 0.32);
            assert!(
                (cap[0] - want_r).abs() < 1e-5
                    && (cap[1] - want_g).abs() < 1e-5
                    && (cap[2] - want_b).abs() < 1e-5,
                "{name} cap drifted from darkened linear albedo: {cap:?}"
            );
            assert!(spread < 0.08, "{name} neutral cap gained chromatic tint: {cap:?}");
        }

        // Brick stays deep terracotta, timber stays warm brown, Site grass skirt becomes soil brown.
        let brick = cap_tint_srgb(mk([0.39, 0.06, 0.03], 1.0), unset, RenderStyle::Realistic, false);
        assert!(brick[0] > brick[1] * 2.0 && brick[1] > brick[2]);
        let timber = cap_tint_srgb(mk([0.42, 0.26, 0.13], 3.0), unset, RenderStyle::Realistic, false);
        assert!(timber[0] > timber[1] && timber[1] > timber[2]);
        let site_soil = cap_tint_srgb(mk([0.10, 0.25, 0.05], 6.0), unset, RenderStyle::Realistic, true);
        assert!(site_soil[0] > site_soil[1] && site_soil[1] > site_soil[2], "Site skirt cap should be soil brown, got {site_soil:?}");

        // Explicit cut_color overrides darkened albedo and Site grass soil fallback.
        let explicit = [0.05, 0.25, 0.65, 1.0];
        let cut = cap_tint_srgb(mk([0.5, 0.5, 0.5], 6.0), explicit, RenderStyle::Realistic, true);
        assert!((cut[0] - linear_to_srgb_f32(explicit[0])).abs() < 1e-5);
        assert!((cut[1] - linear_to_srgb_f32(explicit[1])).abs() < 1e-5);
        assert!((cut[2] - linear_to_srgb_f32(explicit[2])).abs() < 1e-5);

        // Zero-alpha cut_color is treated as unset.
        let zero_a = cap_tint_srgb(mk([0.5, 0.5, 0.5], 0.0), [0.9, 0.1, 0.1, 0.0], RenderStyle::Realistic, false);
        let fallback = cap_tint_srgb(mk([0.5, 0.5, 0.5], 0.0), unset, RenderStyle::Realistic, false);
        assert_eq!(zero_a, fallback);

        // Clay and Technical styles preserve flat architectural cut colors.
        assert_eq!(cap_tint_srgb(mk([0.9, 0.1, 0.1], 1.0), explicit, RenderStyle::Clay, false), [0.50, 0.46, 0.42]);
        assert_eq!(cap_tint_srgb(mk([0.9, 0.1, 0.1], 1.0), explicit, RenderStyle::Technical, false), [0.22, 0.25, 0.30]);
    }

    #[test]
    fn lazy_layer_caps_zero_buffers_without_section_box_or_uncut_wall() {
        use bim_geom::Point3;

        let solid_to_cap = |s: &Solid, mat_id: u32| -> WallLayerCap {
            let positions: Vec<Point3> = s.vertices.iter().map(|v| v.point).collect();
            let mut triangles = Vec::new();
            for f in &s.faces {
                for t in &f.triangles {
                    triangles.push([t[0] as u32, t[1] as u32, t[2] as u32]);
                }
            }
            WallLayerCap { material_id: mat_id, positions, triangles }
        };

        let mut scene = RenderScene::new();
        scene.set_materials(&[
            MaterialUniform::default(),
            MaterialUniform { base_color: [0.45, 0.08, 0.04, 1.0], ..Default::default() }, // brick
            MaterialUniform { base_color: [0.80, 0.60, 0.12, 1.0], ..Default::default() }, // insulation
            MaterialUniform { base_color: [0.28, 0.30, 0.32, 1.0], ..Default::default() }, // block
        ]);
        let wid = EntityId::derive("cavity_wall");
        let whole = box_solid(0.0, -0.3, 0.0, 4.0, 0.6, 2.0);
        scene.set_entity_with_material(
            wid,
            &whole,
            1,
            crate::EntityMeta { discipline: "arch".into(), kind: "Wall".into(), level: Some("L0".into()) },
        );
        scene.set_wall_layer_caps(
            wid,
            vec![
                solid_to_cap(&box_solid(0.0, -0.3, 0.0, 4.0, 0.2, 2.0), 1),
                solid_to_cap(&box_solid(0.0, -0.1, 0.0, 4.0, 0.2, 2.0), 2),
                solid_to_cap(&box_solid(0.0, 0.1, 0.0, 4.0, 0.2, 2.0), 3),
            ],
        );
        scene.flush();

        let renderer = GpuRenderer::new().expect("headless wgpu adapter");
        let mut gpu = renderer.upload_scene(&scene);
        assert_eq!(gpu.extra_layer_cap_buffers(), 0, "upload_scene must allocate zero layer cap buffers");

        let base_opts = RenderOptions {
            width: 192,
            height: 128,
            camera: Camera {
                eye: [-3.0, 0.0, 1.0],
                target: [2.0, 0.0, 1.0],
                up: [0.0, 0.0, 1.0],
                fovy_deg: 45.0,
                ortho_height: Some(1.0),
            },
            section_box: None,
            ssao: false,
            sun: DEFAULT_SUN,
            style: RenderStyle::Realistic,
            quality: RenderQuality::Presentation,
            has_site_terrain: false,
        };

        // 1. No section box -> zero extra layer cap buffers.
        renderer.render_cached(&mut gpu, &scene, &base_opts, false).unwrap();
        assert_eq!(gpu.extra_layer_cap_buffers(), 0);

        // 2. Section box strictly enclosing the wall (no plane cuts it) -> zero extra layer cap buffers.
        let enclosing = RenderOptions {
            section_box: Some([-1.0, -2.0, -1.0, 6.0, 2.0, 4.0]),
            ..base_opts
        };
        renderer.render_cached(&mut gpu, &scene, &enclosing, false).unwrap();
        assert_eq!(gpu.extra_layer_cap_buffers(), 0);

        // 3. Section box cutting the wall at x = 2.0 facing the camera -> layer cap buffers uploaded & distinct stripes rendered.
        let cutting = RenderOptions {
            section_box: Some([2.0, -2.0, -1.0, 6.0, 2.0, 4.0]),
            ..base_opts
        };
        let out = renderer.render_cached(&mut gpu, &scene, &cutting, true).unwrap().unwrap();
        assert!(gpu.extra_layer_cap_buffers() > 0, "active cut wall must upload layer cap buffers");
        let cy = (out.height / 2) as usize;
        let px = |x: usize| {
            let i = (cy * (out.width as usize) + x) * 3;
            [out.color_rgb[i] as i32, out.color_rgb[i + 1] as i32, out.color_rgb[i + 2] as i32]
        };
        let p_left = px((out.width as usize) / 2 - 22);
        let p_mid = px((out.width as usize) / 2);
        let p_right = px((out.width as usize) / 2 + 22);
        let dist = |a: [i32; 3], b: [i32; 3]| (a[0] - b[0]).abs().max((a[1] - b[1]).abs()).max((a[2] - b[2]).abs());
        assert!(dist(p_left, p_mid) > 30 && dist(p_mid, p_right) > 30 && dist(p_left, p_right) > 30,
            "expected 3 distinct layer cap stripes, got left={p_left:?} mid={p_mid:?} right={p_right:?}");

        // 4. Turning section box back off frees extra layer cap buffers back to zero.
        renderer.render_cached(&mut gpu, &scene, &base_opts, false).unwrap();
        assert_eq!(gpu.extra_layer_cap_buffers(), 0);
    }
}
