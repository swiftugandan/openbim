// Shared GLSL ES 3.00 (WebGL2) and WGSL (WebGPU) v2 PBR shaders.
// Supports two-tier Render Graph (interactive & presentation), Cook-Torrance GGX PBR,
// directional sun + 3x3 PCF soft shadows, realistic/clay/technical styles, transmissive glass,
// stencil-capped 6-plane section boxes, and 24-bit GPU entity ID picking.

const CUBE_VERTS: readonly (readonly [number, number, number])[] = [
  // -X face
  [0, 0, 0], [0, 0, 1], [0, 1, 1],
  [0, 0, 0], [0, 1, 1], [0, 1, 0],
  // +X face
  [1, 0, 0], [1, 1, 0], [1, 1, 1],
  [1, 0, 0], [1, 1, 1], [1, 0, 1],
  // -Y face
  [0, 0, 0], [1, 0, 0], [1, 0, 1],
  [0, 0, 0], [1, 0, 1], [0, 0, 1],
  // +Y face
  [0, 1, 0], [0, 1, 1], [1, 1, 1],
  [0, 1, 0], [1, 1, 1], [1, 1, 0],
  // -Z face
  [0, 0, 0], [0, 1, 0], [1, 1, 0],
  [0, 0, 0], [1, 1, 0], [1, 0, 0],
  // +Z face
  [0, 0, 1], [1, 0, 1], [1, 1, 1],
  [0, 0, 1], [1, 1, 1], [0, 1, 1],
];

const glslCubeList = CUBE_VERTS.map(([x, y, z]) => `vec3(${x}.0, ${y}.0, ${z}.0)`).join(",\n  ");
const wgslCubeList = CUBE_VERTS.map(([x, y, z]) => `vec3<f32>(${x}.0, ${y}.0, ${z}.0)`).join(",\n  ");

export const GLSL_VERT_FAST = `#version 300 es
precision highp float;
precision highp int;
precision highp usampler2D;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;

uniform mat4 u_viewProj;
uniform usampler2D u_triEntity;
uniform int u_triWidth;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;
flat out uint v_mat;

void main() {
  uint triIdx = uint(gl_VertexID) / 3u;
  uint w = uint(max(u_triWidth, 1));
  ivec2 tc = ivec2(int(triIdx % w), int(triIdx / w));
  v_entity = texelFetch(u_triEntity, tc, 0).r + 1u;
  v_mat = 0u;
  v_worldPos = a_position;
  v_normal = a_normal;
  gl_Position = u_viewProj * vec4(a_position, 1.0);
}
`;

export const GLSL_VERT_FAST_SHADED = `#version 300 es
precision highp float;
precision highp int;
precision highp usampler2D;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;

uniform mat4 u_viewProj;
uniform usampler2D u_triMat;
uniform int u_triMatWidth;
uniform int u_hasTriMat;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;
flat out uint v_mat;

void main() {
  v_entity = 0u;
  if (u_hasTriMat != 0) {
    uint triIdx = uint(gl_VertexID) / 3u;
    uint w = uint(max(u_triMatWidth, 1));
    v_mat = texelFetch(u_triMat, ivec2(int(triIdx % w), int(triIdx / w)), 0).r;
  } else {
    v_mat = 0u;
  }
  v_worldPos = a_position;
  v_normal = a_normal;
  gl_Position = u_viewProj * vec4(a_position, 1.0);
}
`;

export const GLSL_VERT_INSTANCED = `#version 300 es
precision highp float;
precision highp int;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;
layout(location = 2) in vec3 a_offset;
layout(location = 3) in uint a_entity;
layout(location = 4) in uint a_mat;

uniform mat4 u_viewProj;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;
flat out uint v_mat;

void main() {
  vec3 pos = a_position + a_offset;
  v_worldPos = pos;
  v_normal = a_normal;
  v_entity = a_entity;
  v_mat = a_mat;
  gl_Position = u_viewProj * vec4(pos, 1.0);
}
`;

export const GLSL_VERT_INSTANCED_SHADED = `#version 300 es
precision highp float;
precision highp int;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;
layout(location = 2) in vec3 a_offset;
layout(location = 4) in uint a_mat;

uniform mat4 u_viewProj;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;
flat out uint v_mat;

void main() {
  vec3 pos = a_position + a_offset;
  v_worldPos = pos;
  v_normal = a_normal;
  v_entity = 0u;
  v_mat = a_mat;
  gl_Position = u_viewProj * vec4(pos, 1.0);
}
`;

export const GLSL_VERT_INDEXED = `#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;
precision highp usampler2D;

uniform mat4 u_viewProj;
uniform sampler2D u_positions;
uniform sampler2D u_normals;
uniform usampler2D u_indices;
uniform usampler2D u_triEntity;
uniform usampler2D u_triMat;
uniform int u_posWidth;
uniform int u_normWidth;
uniform int u_idxWidth;
uniform int u_triWidth;
uniform int u_triMatWidth;
uniform int u_hasTriMat;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;
flat out uint v_mat;

float fetchF(sampler2D tex, int width, uint i) {
  uint w = uint(max(width, 1));
  return texelFetch(tex, ivec2(int(i % w), int(i / w)), 0).r;
}

uint fetchU(usampler2D tex, int width, uint i) {
  uint w = uint(max(width, 1));
  return texelFetch(tex, ivec2(int(i % w), int(i / w)), 0).r;
}

void main() {
  uint corner = uint(gl_VertexID);
  uint triIdx = corner / 3u;
  uint vIdx = fetchU(u_indices, u_idxWidth, corner);
  uint base = vIdx * 3u;
  vec3 pos = vec3(
    fetchF(u_positions, u_posWidth, base),
    fetchF(u_positions, u_posWidth, base + 1u),
    fetchF(u_positions, u_posWidth, base + 2u)
  );
  vec3 nrm = vec3(
    fetchF(u_normals, u_normWidth, base),
    fetchF(u_normals, u_normWidth, base + 1u),
    fetchF(u_normals, u_normWidth, base + 2u)
  );
  v_entity = fetchU(u_triEntity, u_triWidth, triIdx) + 1u;
  v_mat = u_hasTriMat != 0 ? fetchU(u_triMat, u_triMatWidth, triIdx) : 0u;
  v_worldPos = pos;
  v_normal = nrm;
  gl_Position = u_viewProj * vec4(pos, 1.0);
}
`;

export const GLSL_FRAG_SHADED = `#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;

in vec3 v_worldPos;
in vec3 v_normal;
flat in uint v_entity;
flat in uint v_mat;

uniform int u_clipEnabled;
uniform vec3 u_boxMin;
uniform vec3 u_boxMax;
uniform vec3 u_eyePos;
uniform vec3 u_sunDir;
uniform int u_style;         // 0 = realistic, 1 = clay, 2 = technical
uniform int u_quality;       // 0 = interactive, 1 = presentation
uniform int u_passMode;      // 0 = all, 1 = opaque only, 2 = glass only
uniform sampler2D u_materials;
uniform int u_matWidth;
uniform int u_matCount;
uniform mat4 u_lightViewProj;
uniform sampler2D u_shadowMap;
uniform int u_shadowEnabled;

out vec4 fragColor;

float fetchMat(uint idx) {
  uint w = uint(max(u_matWidth, 1));
  return texelFetch(u_materials, ivec2(int(idx % w), int(idx / w)), 0).r;
}

float distributionGGX(float ndh, float rough) {
  float a = rough * rough;
  float a2 = a * a;
  float d = (ndh * ndh) * (a2 - 1.0) + 1.0;
  return a2 / max(3.14159265 * d * d, 1e-5);
}

float geometrySchlickGGX(float ndx, float rough) {
  float r = rough + 1.0;
  float k = (r * r) * 0.125;
  return ndx / max(ndx * (1.0 - k) + k, 1e-5);
}

float geometrySmith(float ndv, float ndl, float rough) {
  return geometrySchlickGGX(ndv, rough) * geometrySchlickGGX(ndl, rough);
}

vec3 fresnelSchlick(float cosTheta, vec3 f0) {
  return f0 + (1.0 - f0) * pow(clamp(1.0 - cosTheta, 0.0, 1.0), 5.0);
}

float sampleShadowPcf(vec3 worldPos, vec3 n, float ndl) {
  if (u_shadowEnabled == 0 || ndl <= 0.0) return 1.0;
  vec4 lp = u_lightViewProj * vec4(worldPos + n * 0.04, 1.0);
  vec3 ndc = lp.xyz / max(lp.w, 1e-5);
  vec3 uv = ndc * 0.5 + 0.5;
  if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || uv.z < 0.0 || uv.z > 1.0) {
    return 1.0;
  }
  float bias = max(0.0018 * (1.0 - ndl), 0.0006);
  float texel = 1.0 / 1024.0;
  float lit = 0.0;
  for (int dy = -1; dy <= 1; dy++) {
    for (int dx = -1; dx <= 1; dx++) {
      float depth = texture(u_shadowMap, uv.xy + vec2(float(dx), float(dy)) * texel).r;
      lit += (uv.z - bias <= depth) ? 1.0 : 0.0;
    }
  }
  return mix(0.32, 1.0, lit / 9.0);
}

void main() {
  if (u_clipEnabled != 0) {
    if (any(lessThan(v_worldPos, u_boxMin)) || any(greaterThan(v_worldPos, u_boxMax))) {
      discard;
    }
  }

  uint mIdx = u_matCount > 0 ? min(v_mat, uint(u_matCount - 1)) : 0u;
  uint mBase = mIdx * 8u;
  vec4 baseCol = vec4(
    fetchMat(mBase),
    fetchMat(mBase + 1u),
    fetchMat(mBase + 2u),
    fetchMat(mBase + 3u)
  );
  float roughness = clamp(fetchMat(mBase + 4u), 0.05, 1.0);
  float metallic = clamp(fetchMat(mBase + 5u), 0.0, 1.0);
  float transmission = clamp(fetchMat(mBase + 6u), 0.0, 1.0);

  bool isGlass = (transmission > 0.05 || baseCol.a < 0.98);
  if (u_passMode == 1 && isGlass) discard;
  if (u_passMode == 2 && !isGlass) discard;

  float nLen = length(v_normal);
  vec3 n = nLen > 1e-6 ? v_normal / nLen : vec3(0.0, 0.0, 1.0);
  if (!gl_FrontFacing) n = -n;

  vec3 albedo = baseCol.rgb;
  if (u_style == 1) {
    // Clay: uniform warm matte architectural clay.
    albedo = isGlass ? vec3(0.75, 0.77, 0.79) : vec3(0.76, 0.74, 0.71);
    roughness = 0.88;
    metallic = 0.0;
  } else if (u_style == 2) {
    // Technical: crisp light drafting surface with dark ink creases.
    albedo = isGlass ? vec3(0.86, 0.92, 0.96) : vec3(0.94, 0.95, 0.96);
    roughness = 0.95;
    metallic = 0.0;
  }

  vec3 v = normalize(u_eyePos - v_worldPos);
  float ndv = max(dot(n, v), 0.001);
  vec3 f0 = mix(vec3(0.04), albedo, metallic);

  vec3 sunDir = normalize(u_sunDir);
  vec3 fillDir = normalize(vec3(-sunDir.x, -sunDir.y, max(0.35, sunDir.z * 0.85)));

  float ndlSun = max(dot(n, sunDir), 0.0);
  vec3 hSun = normalize(sunDir + v);
  float dSun = distributionGGX(max(dot(n, hSun), 0.0), roughness);
  float gSun = geometrySmith(ndv, ndlSun, roughness);
  vec3 fSun = fresnelSchlick(max(dot(hSun, v), 0.0), f0);
  vec3 specSun = (dSun * gSun * fSun) / max(4.0 * ndv * max(ndlSun, 0.001), 1e-4);
  vec3 kdSun = (vec3(1.0) - fSun) * (1.0 - metallic);
  float shadow = sampleShadowPcf(v_worldPos, n, ndlSun);
  vec3 sunRad = vec3(1.18, 1.14, 1.07);
  vec3 loSun = (kdSun * albedo + specSun * 0.35) * sunRad * ndlSun * shadow;

  float ndlFill = max(dot(n, fillDir), 0.0);
  vec3 fillRad = vec3(0.28, 0.31, 0.36);
  vec3 loFill = albedo * (1.0 - 0.5 * metallic) * fillRad * ndlFill;

  vec3 skyCol = vec3(0.64, 0.70, 0.78);
  vec3 gndCol = vec3(0.36, 0.34, 0.32);
  vec3 hemi = mix(gndCol, skyCol, n.z * 0.5 + 0.5);
  vec3 ambient = hemi * albedo * (1.0 - 0.45 * metallic) * 0.54;

  // Metallic sky reflection approximation so high-metallic materials stay distinct.
  vec3 refl = reflect(-v, n);
  vec3 envRefl = mix(vec3(0.35, 0.37, 0.40), vec3(0.75, 0.82, 0.92), clamp(refl.z * 0.5 + 0.5, 0.0, 1.0));
  vec3 specAmb = envRefl * f0 * (1.0 - roughness * 0.7) * 0.45;

  vec3 color = ambient + loSun + loFill + specAmb;

  if (u_style == 2 || u_quality == 1) {
    float edge = clamp(length(dFdx(n)) + length(dFdy(n)), 0.0, 1.0);
    if (u_style == 2) {
      color = mix(color, vec3(0.10, 0.12, 0.16), smoothstep(0.12, 0.40, edge));
    } else {
      color *= (1.0 - 0.14 * smoothstep(0.25, 0.65, edge));
    }
  }

  color = clamp(color, 0.0, 1.0);

  if (isGlass) {
    float fresnel = 0.04 + 0.96 * pow(1.0 - ndv, 5.0);
    float alpha = clamp((1.0 - transmission) * baseCol.a + fresnel * 0.38 + 0.12, 0.18, 0.92);
    vec3 glassRgb = mix(color, vec3(0.90, 0.95, 1.0), fresnel * 0.50);
    fragColor = vec4(glassRgb, alpha);
  } else {
    fragColor = vec4(color, 1.0);
  }
}
`;

export const GLSL_FRAG_SHADOW = `#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;

in vec3 v_worldPos;
flat in uint v_mat;

uniform int u_clipEnabled;
uniform vec3 u_boxMin;
uniform vec3 u_boxMax;
uniform sampler2D u_materials;
uniform int u_matWidth;
uniform int u_matCount;

out vec4 fragColor;

float fetchMat(uint idx) {
  uint w = uint(max(u_matWidth, 1));
  return texelFetch(u_materials, ivec2(int(idx % w), int(idx / w)), 0).r;
}

void main() {
  if (u_clipEnabled != 0) {
    if (any(lessThan(v_worldPos, u_boxMin)) || any(greaterThan(v_worldPos, u_boxMax))) {
      discard;
    }
  }
  uint mIdx = u_matCount > 0 ? min(v_mat, uint(u_matCount - 1)) : 0u;
  uint mBase = mIdx * 8u;
  float alpha = fetchMat(mBase + 3u);
  float transmission = fetchMat(mBase + 6u);
  if (transmission > 0.05 || alpha < 0.98) {
    discard;
  }
  fragColor = vec4(0.0);
}
`;

export const GLSL_FRAG_EMPTY = `#version 300 es
precision highp float;
out vec4 fragColor;
void main() {
  fragColor = vec4(0.0);
}
`;

export const GLSL_FRAG_PICK = `#version 300 es
precision highp float;
precision highp int;

in vec3 v_worldPos;
in vec3 v_normal;
flat in uint v_entity;

uniform int u_clipEnabled;
uniform vec3 u_boxMin;
uniform vec3 u_boxMax;

out vec4 fragColor;

void main() {
  if (u_clipEnabled != 0) {
    if (any(lessThan(v_worldPos, u_boxMin)) || any(greaterThan(v_worldPos, u_boxMax))) {
      discard;
    }
  }
  float r = float(v_entity & 0xFFu) / 255.0;
  float g = float((v_entity >> 8u) & 0xFFu) / 255.0;
  float b = float((v_entity >> 16u) & 0xFFu) / 255.0;
  fragColor = vec4(r, g, b, 1.0);
}
`;

export const GLSL_VERT_BOX = `#version 300 es
precision highp float;

uniform mat4 u_viewProj;
uniform vec3 u_boxMin;
uniform vec3 u_boxMax;

const vec3 CUBE[36] = vec3[36](
  ${glslCubeList}
);

void main() {
  vec3 p = mix(u_boxMin, u_boxMax, CUBE[gl_VertexID]);
  gl_Position = u_viewProj * vec4(p, 1.0);
}
`;

export const GLSL_FRAG_BOX = `#version 300 es
precision highp float;

uniform vec4 u_capColor;
out vec4 fragColor;

void main() {
  fragColor = u_capColor;
}
`;

export const WGSL_SHADER = `
struct Uniforms {
  viewProj: mat4x4<f32>,
  lightViewProj: mat4x4<f32>,
  boxMin: vec4<f32>,     // xyz = min, w = clipEnabled (0/1)
  boxMax: vec4<f32>,     // xyz = max, w = matCount
  capColor: vec4<f32>,
  eyePos: vec4<f32>,     // xyz = camera eye, w = passMode (0 all, 1 opaque, 2 glass)
  sunDir: vec4<f32>,     // xyz = unit sun dir, w = shadowEnabled (0/1)
  params: vec4<f32>,     // x = style (0/1/2), y = quality (0/1), z = hasTriMat (0/1), w = 0
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var<storage, read> positions: array<f32>;
@group(0) @binding(2) var<storage, read> normals: array<f32>;
@group(0) @binding(3) var<storage, read> indices: array<u32>;
@group(0) @binding(4) var<storage, read> triEntity: array<u32>;
@group(0) @binding(5) var<storage, read> triMaterial: array<u32>;
@group(0) @binding(6) var<storage, read> materials: array<vec4<f32>>;
@group(0) @binding(7) var shadowMap: texture_depth_2d;
@group(0) @binding(8) var shadowSampler: sampler_comparison;

struct VsOut {
  @builtin(position) clipPos: vec4<f32>,
  @location(0) worldPos: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) @interpolate(flat) entity: u32,
  @location(3) @interpolate(flat) matId: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  let triIdx = vid / 3u;
  let vIdx = indices[vid];
  let base = vIdx * 3u;
  let pos = vec3<f32>(positions[base], positions[base + 1u], positions[base + 2u]);
  let nrm = vec3<f32>(normals[base], normals[base + 1u], normals[base + 2u]);
  var out: VsOut;
  out.clipPos = u.viewProj * vec4<f32>(pos, 1.0);
  out.worldPos = pos;
  out.normal = nrm;
  out.entity = triEntity[triIdx] + 1u;
  out.matId = select(0u, triMaterial[triIdx], u.params.z > 0.5);
  return out;
}

@vertex
fn vs_shadow(@builtin(vertex_index) vid: u32) -> VsOut {
  let triIdx = vid / 3u;
  let vIdx = indices[vid];
  let base = vIdx * 3u;
  let pos = vec3<f32>(positions[base], positions[base + 1u], positions[base + 2u]);
  let nrm = vec3<f32>(normals[base], normals[base + 1u], normals[base + 2u]);
  var out: VsOut;
  out.clipPos = u.lightViewProj * vec4<f32>(pos, 1.0);
  out.worldPos = pos;
  out.normal = nrm;
  out.entity = 0u;
  out.matId = select(0u, triMaterial[triIdx], u.params.z > 0.5);
  return out;
}

fn distribution_ggx(ndh: f32, rough: f32) -> f32 {
  let a = rough * rough;
  let a2 = a * a;
  let d = (ndh * ndh) * (a2 - 1.0) + 1.0;
  return a2 / max(3.14159265 * d * d, 1e-5);
}

fn geometry_schlick_ggx(ndx: f32, rough: f32) -> f32 {
  let r = rough + 1.0;
  let k = (r * r) * 0.125;
  return ndx / max(ndx * (1.0 - k) + k, 1e-5);
}

fn geometry_smith(ndv: f32, ndl: f32, rough: f32) -> f32 {
  return geometry_schlick_ggx(ndv, rough) * geometry_schlick_ggx(ndl, rough);
}

fn fresnel_schlick(cosTheta: f32, f0: vec3<f32>) -> vec3<f32> {
  return f0 + (vec3<f32>(1.0) - f0) * pow(clamp(1.0 - cosTheta, 0.0, 1.0), 5.0);
}

fn sample_shadow_pcf(worldPos: vec3<f32>, n: vec3<f32>, ndl: f32) -> f32 {
  let lp = u.lightViewProj * vec4<f32>(worldPos + n * 0.04, 1.0);
  let ndc = lp.xyz / max(lp.w, 1e-5);
  let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
  let z = ndc.z;
  let bias = max(0.0018 * (1.0 - ndl), 0.0006);
  let cmpZ = clamp(z - bias, 0.0, 1.0);
  let texel = 1.0 / 1024.0;
  var lit = 0.0;
  for (var dy = -1; dy <= 1; dy = dy + 1) {
    for (var dx = -1; dx <= 1; dx = dx + 1) {
      let off = vec2<f32>(f32(dx), f32(dy)) * texel;
      lit = lit + textureSampleCompare(shadowMap, shadowSampler, clamp(uv + off, vec2<f32>(0.0), vec2<f32>(1.0)), cmpZ);
    }
  }
  let inBounds = uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0 && z >= 0.0 && z <= 1.0;
  let useShadow = u.sunDir.w > 0.5 && ndl > 0.0 && inBounds;
  return select(1.0, mix(0.32, 1.0, lit / 9.0), useShadow);
}

@fragment
fn fs_interactive(in: VsOut, @builtin(front_facing) isFront: bool) -> @location(0) vec4<f32> {
  if (u.boxMin.w > 0.5) {
    if (any(in.worldPos < u.boxMin.xyz) || any(in.worldPos > u.boxMax.xyz)) {
      discard;
    }
  }
  let maxMat = max(u32(u.boxMax.w), 1u) - 1u;
  let mIdx = min(in.matId, maxMat);
  let baseCol = materials[mIdx * 2u];
  let pbr = materials[mIdx * 2u + 1u];
  let roughness = clamp(pbr.x, 0.05, 1.0);
  let metallic = clamp(pbr.y, 0.0, 1.0);
  let transmission = clamp(pbr.z, 0.0, 1.0);

  let isGlass = transmission > 0.05 || baseCol.a < 0.98;
  let passMode = u.eyePos.w;
  if (passMode > 0.5 && passMode < 1.5 && isGlass) {
    discard;
  }
  if (passMode >= 1.5 && !isGlass) {
    discard;
  }

  let nLen = length(in.normal);
  var n = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / nLen, nLen > 1e-6);
  if (!isFront) {
    n = -n;
  }
  let style = u.params.x;
  var albedo = baseCol.rgb;
  if (style > 0.5 && style < 1.5) {
    albedo = select(vec3<f32>(0.76, 0.74, 0.71), vec3<f32>(0.75, 0.77, 0.79), isGlass);
  } else if (style >= 1.5) {
    albedo = select(vec3<f32>(0.94, 0.95, 0.96), vec3<f32>(0.86, 0.92, 0.96), isGlass);
  }
  let sunDir = normalize(u.sunDir.xyz);
  let fillDir = normalize(vec3<f32>(-sunDir.x, -sunDir.y, max(0.35, sunDir.z * 0.85)));
  let ndlSun = max(dot(n, sunDir), 0.0);
  let ndlFill = max(dot(n, fillDir), 0.0);
  let hemi = mix(vec3<f32>(0.36, 0.34, 0.32), vec3<f32>(0.64, 0.70, 0.78), n.z * 0.5 + 0.5);
  let v = normalize(u.eyePos.xyz - in.worldPos);
  let ndv = max(dot(n, v), 0.001);
  let specPow = mix(64.0, 4.0, roughness);
  let h = normalize(sunDir + v);
  let spec = pow(max(dot(n, h), 0.0), specPow) * mix(0.15, 0.85, metallic);
  let color = clamp(albedo * (hemi * 0.54 + vec3<f32>(1.1, 1.06, 1.0) * ndlSun * (1.0 - 0.3 * metallic) + vec3<f32>(0.28, 0.31, 0.36) * ndlFill) + vec3<f32>(spec), vec3<f32>(0.0), vec3<f32>(1.0));
  if (isGlass) {
    let fresnel = 0.04 + 0.96 * pow(1.0 - ndv, 5.0);
    let alpha = clamp((1.0 - transmission) * baseCol.a + fresnel * 0.38 + 0.12, 0.18, 0.92);
    return vec4<f32>(mix(color, vec3<f32>(0.90, 0.95, 1.0), fresnel * 0.50), alpha);
  }
  return vec4<f32>(color, 1.0);
}

@fragment
fn fs_shaded(in: VsOut, @builtin(front_facing) isFront: bool) -> @location(0) vec4<f32> {
  // Compute derivatives and shadow sampling in uniform control flow before any discard.
  let nLen = length(in.normal);
  var n = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / nLen, nLen > 1e-6);
  if (!isFront) {
    n = -n;
  }
  let edge = clamp(length(dpdx(n)) + length(dpdy(n)), 0.0, 1.0);
  let sunDir = normalize(u.sunDir.xyz);
  let ndlSun = max(dot(n, sunDir), 0.0);
  var shadow = 1.0;
  if (u.sunDir.w > 0.5) {
    shadow = sample_shadow_pcf(in.worldPos, n, ndlSun);
  }

  if (u.boxMin.w > 0.5) {
    if (any(in.worldPos < u.boxMin.xyz) || any(in.worldPos > u.boxMax.xyz)) {
      discard;
    }
  }

  let maxMat = max(u32(u.boxMax.w), 1u) - 1u;
  let mIdx = min(in.matId, maxMat);
  let baseCol = materials[mIdx * 2u];
  let pbr = materials[mIdx * 2u + 1u];
  var roughness = clamp(pbr.x, 0.05, 1.0);
  var metallic = clamp(pbr.y, 0.0, 1.0);
  let transmission = clamp(pbr.z, 0.0, 1.0);

  let isGlass = transmission > 0.05 || baseCol.a < 0.98;
  let passMode = u.eyePos.w;
  if (passMode > 0.5 && passMode < 1.5 && isGlass) {
    discard;
  }
  if (passMode >= 1.5 && !isGlass) {
    discard;
  }

  let style = u.params.x;
  let quality = u.params.y;
  var albedo = baseCol.rgb;
  if (style > 0.5 && style < 1.5) {
    albedo = select(vec3<f32>(0.76, 0.74, 0.71), vec3<f32>(0.75, 0.77, 0.79), isGlass);
    roughness = 0.88;
    metallic = 0.0;
  } else if (style >= 1.5) {
    albedo = select(vec3<f32>(0.94, 0.95, 0.96), vec3<f32>(0.86, 0.92, 0.96), isGlass);
    roughness = 0.95;
    metallic = 0.0;
  }

  let v = normalize(u.eyePos.xyz - in.worldPos);
  let ndv = max(dot(n, v), 0.001);
  let f0 = mix(vec3<f32>(0.04), albedo, metallic);

  let fillDir = normalize(vec3<f32>(-sunDir.x, -sunDir.y, max(0.35, sunDir.z * 0.85)));

  let hSun = normalize(sunDir + v);
  let dSun = distribution_ggx(max(dot(n, hSun), 0.0), roughness);
  let gSun = geometry_smith(ndv, ndlSun, roughness);
  let fSun = fresnel_schlick(max(dot(hSun, v), 0.0), f0);
  let specSun = (dSun * gSun * fSun) / max(4.0 * ndv * max(ndlSun, 0.001), 1e-4);
  let kdSun = (vec3<f32>(1.0) - fSun) * (1.0 - metallic);
  let sunRad = vec3<f32>(1.18, 1.14, 1.07);
  let loSun = (kdSun * albedo + specSun * 0.35) * sunRad * ndlSun * shadow;

  let ndlFill = max(dot(n, fillDir), 0.0);
  let fillRad = vec3<f32>(0.28, 0.31, 0.36);
  let loFill = albedo * (1.0 - 0.5 * metallic) * fillRad * ndlFill;

  let skyCol = vec3<f32>(0.64, 0.70, 0.78);
  let gndCol = vec3<f32>(0.36, 0.34, 0.32);
  let hemi = mix(gndCol, skyCol, n.z * 0.5 + 0.5);
  let ambient = hemi * albedo * (1.0 - 0.45 * metallic) * 0.54;

  let refl = reflect(-v, n);
  let envRefl = mix(vec3<f32>(0.35, 0.37, 0.40), vec3<f32>(0.75, 0.82, 0.92), clamp(refl.z * 0.5 + 0.5, 0.0, 1.0));
  let specAmb = envRefl * f0 * (1.0 - roughness * 0.7) * 0.45;

  var color = ambient + loSun + loFill + specAmb;
  if (style >= 1.5) {
    color = mix(color, vec3<f32>(0.10, 0.12, 0.16), smoothstep(0.12, 0.40, edge));
  } else if (quality > 0.5) {
    color = color * (1.0 - 0.14 * smoothstep(0.25, 0.65, edge));
  }
  color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));

  if (isGlass) {
    let fresnel = 0.04 + 0.96 * pow(1.0 - ndv, 5.0);
    let alpha = clamp((1.0 - transmission) * baseCol.a + fresnel * 0.38 + 0.12, 0.18, 0.92);
    let glassRgb = mix(color, vec3<f32>(0.90, 0.95, 1.0), fresnel * 0.50);
    return vec4<f32>(glassRgb, alpha);
  }
  return vec4<f32>(color, 1.0);
}

@fragment
fn fs_shadow(in: VsOut) {
  if (u.boxMin.w > 0.5) {
    if (any(in.worldPos < u.boxMin.xyz) || any(in.worldPos > u.boxMax.xyz)) {
      discard;
    }
  }
  let maxMat = max(u32(u.boxMax.w), 1u) - 1u;
  let mIdx = min(in.matId, maxMat);
  let baseCol = materials[mIdx * 2u];
  let pbr = materials[mIdx * 2u + 1u];
  if (pbr.z > 0.05 || baseCol.a < 0.98) {
    discard;
  }
}

@fragment
fn fs_empty() -> @location(0) vec4<f32> {
  return vec4<f32>(0.0);
}

@fragment
fn fs_pick(in: VsOut) -> @location(0) vec4<f32> {
  if (u.boxMin.w > 0.5) {
    if (any(in.worldPos < u.boxMin.xyz) || any(in.worldPos > u.boxMax.xyz)) {
      discard;
    }
  }
  let r = f32(in.entity & 0xFFu) / 255.0;
  let g = f32((in.entity >> 8u) & 0xFFu) / 255.0;
  let b = f32((in.entity >> 16u) & 0xFFu) / 255.0;
  return vec4<f32>(r, g, b, 1.0);
}

const CUBE = array<vec3<f32>, 36>(
  ${wgslCubeList}
);

@vertex
fn vs_box(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {
  let p = mix(u.boxMin.xyz, u.boxMax.xyz, CUBE[vid]);
  return u.viewProj * vec4<f32>(p, 1.0);
}

@fragment
fn fs_box() -> @location(0) vec4<f32> {
  return u.capColor;
}
`;
