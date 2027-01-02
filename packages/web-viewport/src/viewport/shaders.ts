// Shared GLSL ES 3.00 (WebGL2) and WGSL (WebGPU) v3 PBR shaders.
// Parity with native `crates/bim-render/src/gpu.rs`:
// - 12-float (3 × vec4<f32>, 48 B) material stride with texture_id & texture_scale
// - Cook-Torrance GGX PBR + cool sky-bounce fill + sky hemisphere indirect lighting
// - ACES Filmic tone mapping + exact linear→sRGB transfer encoding
// - Zero-asset world-space triplanar procedural PBR textures (brick, slate, wood, concrete,
//   plaster, grass, tile; strictly disabled in Clay and Technical styles)
// - Horizon-to-zenith sky dome gradient + smooth radial Site terrain horizon fade
// - Directional sun + 3×3 PCF soft shadows (presentation tier) + transmissive glass
// - Stencil-capped 6-plane section boxes and 24-bit GPU entity ID picking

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

export const GLSL_VERT_SKY = `#version 300 es
precision highp float;

out vec2 v_ndc;

void main() {
  float x = float((gl_VertexID << 1) & 2) * 2.0 - 1.0;
  float y = float(gl_VertexID & 2) * 2.0 - 1.0;
  v_ndc = vec2(x, y);
  gl_Position = vec4(x, y, 0.0, 1.0);
}
`;

export const GLSL_FRAG_SKY = `#version 300 es
precision highp float;
precision highp int;

in vec2 v_ndc;

uniform vec4 u_camFwd;   // xyz = forward, w = tan(fovY / 2)
uniform vec4 u_camRight; // xyz = right, w = aspect
uniform vec4 u_camUp;    // xyz = up
uniform int u_style;
uniform int u_hasSiteTerrain;

out vec4 fragColor;

vec3 skyColorSrgbDir(vec3 dir, float hasSite) {
  vec3 horizon = vec3(0.86, 0.90, 0.95);
  vec3 zenith = vec3(0.50, 0.68, 0.88);
  vec3 ground = vec3(0.68, 0.71, 0.75);
  if (dir.z >= 0.0) {
    return mix(horizon, zenith, pow(max(clamp(dir.z, 0.0, 1.0), 1e-6), 0.7));
  }
  if (hasSite > 0.5) {
    return horizon * 0.98;
  }
  return mix(horizon * 0.96, ground, clamp(-dir.z * 2.2, 0.0, 1.0));
}

void main() {
  vec3 dir = normalize(
    u_camFwd.xyz
    + u_camRight.xyz * (v_ndc.x * u_camRight.w * u_camFwd.w)
    + u_camUp.xyz * (v_ndc.y * u_camFwd.w)
  );
  if (u_style >= 2) {
    vec3 tech = mix(vec3(0.94, 0.95, 0.97), vec3(0.88, 0.91, 0.95), clamp(dir.z * 0.5 + 0.5, 0.0, 1.0));
    fragColor = vec4(tech, 1.0);
    return;
  }
  fragColor = vec4(skyColorSrgbDir(dir, float(u_hasSiteTerrain)), 1.0);
}
`;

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
uniform usampler2D u_triEntity;
uniform int u_triWidth;
uniform int u_hasSiteTerrain;
uniform usampler2D u_triMat;
uniform int u_triMatWidth;
uniform int u_hasTriMat;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;
flat out uint v_mat;

void main() {
  uint triIdx = uint(gl_VertexID) / 3u;
  if (u_hasSiteTerrain != 0) {
    uint ew = uint(max(u_triWidth, 1));
    v_entity = texelFetch(u_triEntity, ivec2(int(triIdx % ew), int(triIdx / ew)), 0).r + 1u;
  } else {
    v_entity = 0u;
  }
  if (u_hasTriMat != 0) {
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
precision highp usampler2D;

in vec3 v_worldPos;
in vec3 v_normal;
flat in uint v_entity;
flat in uint v_mat;

uniform int u_clipEnabled;
uniform vec3 u_boxMin;
uniform vec3 u_boxMax;
uniform vec3 u_eyePos;
uniform vec3 u_sunDir;
uniform int u_style;          // 0 = realistic, 1 = clay, 2 = technical
uniform int u_quality;        // 0 = interactive, 1 = presentation
uniform int u_passMode;       // 0 = all, 1 = opaque only, 2 = glass only
uniform sampler2D u_materials;
uniform int u_matWidth;
uniform int u_matCount;
uniform mat4 u_lightViewProj;
uniform sampler2D u_shadowMap;
uniform int u_shadowEnabled;
uniform float u_invShadowSize;
uniform int u_hasSiteTerrain;
uniform vec4 u_terrainFade;   // xy = site center, z = inner radius, w = outer radius
uniform usampler2D u_entityFlags;
uniform int u_entFlagsWidth;

out vec4 fragColor;

const float PI = 3.14159265359;

float fetchMat(uint idx) {
  uint w = uint(max(u_matWidth, 1));
  return texelFetch(u_materials, ivec2(int(idx % w), int(idx / w)), 0).r;
}

float hash12(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

vec2 hash22(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * vec3(0.1031, 0.1030, 0.0973));
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.xx + p3.yz) * p3.zy);
}

float valueNoise(vec2 p) {
  vec2 i = floor(p);
  vec2 f = fract(p);
  vec2 s = f * f * (3.0 - 2.0 * f);
  float a = hash12(i);
  float b = hash12(i + vec2(1.0, 0.0));
  float c = hash12(i + vec2(0.0, 1.0));
  float d = hash12(i + vec2(1.0, 1.0));
  return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}

float fbm3(vec2 pIn) {
  vec2 p = pIn;
  float v = 0.0;
  float a = 0.5;
  for (int i = 0; i < 3; i++) {
    v += a * valueNoise(p);
    p = p * 2.03 + vec2(17.1, 31.7);
    a *= 0.5;
  }
  return v;
}

struct ProcSample {
  vec3 albedo;
  float roughness;
  float height;
};

ProcSample evalProcedural2d(vec2 uv, uint texId, vec3 baseCol, float baseRough) {
  if (texId == 1u) {
    vec2 grid = vec2(4.0, 11.0);
    float rowF = floor(uv.y * grid.y);
    float stagger = (fract(rowF * 0.5) > 0.25) ? 0.5 : 0.0;
    vec2 bp = vec2(uv.x * grid.x + stagger, uv.y * grid.y);
    vec2 bid = floor(bp);
    vec2 cell = fract(bp);
    vec2 rnd = hash22(bid);
    float jitter = (valueNoise(uv * 36.0) - 0.5) * 0.012;
    float edgeU = min(cell.x, 1.0 - cell.x) + jitter * 0.45;
    float edgeV = min(cell.y, 1.0 - cell.y) + jitter;
    float mortarU = 1.0 - smoothstep(0.022, 0.036, edgeU);
    float mortarV = 1.0 - smoothstep(0.065, 0.092, edgeV);
    float mortar = clamp(max(mortarU, mortarV), 0.0, 1.0);
    float grain = fbm3(uv * 22.0 + rnd * 5.7);
    float val = 0.78 + 0.38 * rnd.x;
    float warm = (rnd.y - 0.5) * 0.18;
    vec3 brickMul = val * vec3(1.0 + warm, 1.0 - warm * 0.35, 1.0 - warm * 0.65) * (0.88 + 0.24 * grain);
    vec3 brickCol = baseCol * brickMul;
    vec3 mortarCol = vec3(0.42, 0.40, 0.36) * (0.86 + 0.28 * fbm3(uv * 16.0));
    return ProcSample(
      mix(brickCol, mortarCol, mortar),
      mix(clamp(baseRough - 0.04 + (rnd.x - 0.5) * 0.10, 0.45, 0.96), 0.96, mortar),
      (1.0 - mortar) * (0.82 + 0.18 * grain)
    );
  }
  if (texId == 2u) {
    vec2 grid = vec2(3.0, 5.0);
    float rowF = floor(uv.y * grid.y);
    float stagger = (fract(rowF * 0.5) > 0.25) ? 0.5 : 0.0;
    vec2 sp = vec2(uv.x * grid.x + stagger, uv.y * grid.y);
    vec2 sid = floor(sp);
    vec2 cell = fract(sp);
    vec2 rnd = hash22(sid);
    float seamU = 1.0 - smoothstep(0.012, 0.026, min(cell.x, 1.0 - cell.x));
    float seamV = 1.0 - smoothstep(0.020, 0.055, cell.y);
    float seam = clamp(max(seamU, seamV), 0.0, 1.0);
    float cleave = fbm3(vec2(uv.x * 9.0, uv.y * 38.0) + rnd * 11.3);
    float val = 0.72 + 0.52 * rnd.x;
    vec3 tint = vec3(0.96 + rnd.y * 0.08, 0.97 + rnd.y * 0.04, 1.00 + rnd.y * 0.10);
    vec3 col = baseCol * val * tint * (0.84 + 0.30 * cleave) * (1.0 - seam * 0.50);
    float h = (0.28 + 0.62 * (1.0 - cell.y) + 0.10 * cleave) * (1.0 - seam * 0.85);
    return ProcSample(
      col,
      clamp(baseRough + (rnd.x - 0.5) * 0.24 + (cleave - 0.5) * 0.12 + seam * 0.22, 0.30, 0.96),
      h
    );
  }
  if (texId == 3u) {
    float planks = 6.0;
    float py = uv.y * planks;
    float rowF = floor(py);
    float cellY = fract(py);
    float buttShift = hash12(vec2(rowF, 3.7)) * 3.0;
    float px = uv.x * 0.5 + buttShift;
    float colF = floor(px);
    float cellX = fract(px);
    vec2 rnd = hash22(vec2(colF, rowF));
    float seamY = 1.0 - smoothstep(0.018, 0.042, min(cellY, 1.0 - cellY));
    float seamX = 1.0 - smoothstep(0.004, 0.010, min(cellX, 1.0 - cellX));
    float seam = clamp(max(seamY, seamX), 0.0, 1.0);
    float g = fbm3(vec2(uv.x * 3.2, uv.y * 44.0) + rnd * 19.3);
    float rings = 0.5 + 0.5 * sin(py * 6.2 + g * 5.2 + rnd.y * 6.28318);
    float fiber = valueNoise(vec2(uv.x * 6.0, uv.y * 120.0) + rnd * 7.1);
    float grain = 0.55 * rings + 0.45 * fiber;
    float delta = grain - 0.5;
    float tone = 0.78 + 0.32 * rnd.x;
    vec3 warmShift = vec3(1.0 + delta * 0.24, 1.0 + delta * 0.07, 1.0 - delta * 0.18);
    return ProcSample(
      baseCol * tone * warmShift * (1.0 - seam * 0.52),
      clamp(baseRough + delta * 0.20 + (rnd.y - 0.5) * 0.10 + seam * 0.24, 0.25, 0.96),
      (0.76 + 0.24 * grain) * (1.0 - seam * 0.90)
    );
  }
  if (texId == 4u) {
    float macroN = fbm3(uv * 2.1);
    float speckle = valueNoise(uv * 36.0) * 0.62 + valueNoise(uv * 88.0) * 0.38;
    float formU = 1.0 - smoothstep(0.004, 0.011, min(fract(uv.x), 1.0 - fract(uv.x)));
    float formV = 1.0 - smoothstep(0.005, 0.014, min(fract(uv.y * 2.0), 1.0 - fract(uv.y * 2.0)));
    float joint = clamp(max(formU, formV), 0.0, 1.0);
    float shade = (0.80 + 0.34 * macroN) * (0.90 + 0.20 * speckle) * (1.0 - joint * 0.16);
    return ProcSample(
      baseCol * shade,
      clamp(baseRough + (macroN - 0.5) * 0.16 + (speckle - 0.5) * 0.12, 0.55, 0.98),
      0.55 * macroN + 0.35 * speckle + 0.10 - joint * 0.30
    );
  }
  if (texId == 5u) {
    float trowel = fbm3(uv * 3.0);
    float micro = valueNoise(uv * 44.0);
    float shade = 0.93 + 0.08 * trowel + 0.05 * micro;
    return ProcSample(
      baseCol * shade,
      clamp(baseRough + (micro - 0.5) * 0.08, 0.72, 0.98),
      0.45 * trowel + 0.55 * micro
    );
  }
  if (texId == 6u) {
    float turfPatch = fbm3(uv * 2.4);
    float clump = fbm3(uv * 11.0 + vec2(5.2, 1.3));
    float blade = valueNoise(uv * 56.0);
    vec3 bot = vec3(0.76 + turfPatch * 0.46, 0.84 + clump * 0.38, 0.66 + turfPatch * 0.24);
    float micro = 0.80 + 0.38 * blade;
    return ProcSample(
      baseCol * bot * micro,
      clamp(0.86 + (1.0 - clump) * 0.12, 0.80, 0.99),
      0.35 * clump + 0.65 * blade
    );
  }
  // 7: Ceramic/terracotta tile grid with crisp grout lines.
  vec2 grid = vec2(2.0, 2.0);
  vec2 tp = uv * grid;
  vec2 tid = floor(tp);
  vec2 cell = fract(tp);
  vec2 rnd = hash22(tid);
  float edge = min(min(cell.x, 1.0 - cell.x), min(cell.y, 1.0 - cell.y));
  float grout = 1.0 - smoothstep(0.022, 0.036, edge);
  float pillow = smoothstep(0.022, 0.09, edge);
  float glz = valueNoise(uv * 14.0 + rnd * 9.1);
  vec3 tileCol = baseCol * (0.86 + 0.28 * rnd.x) * (0.93 + 0.14 * glz)
    * vec3(1.0 + (rnd.y - 0.5) * 0.07, 1.0, 1.0 - (rnd.y - 0.5) * 0.07);
  vec3 groutCol = vec3(0.44, 0.43, 0.41) * (0.90 + 0.20 * valueNoise(uv * 32.0));
  return ProcSample(
    mix(tileCol, groutCol, grout),
    mix(clamp(baseRough - 0.14 + (rnd.x - 0.5) * 0.08, 0.18, 0.90), 0.94, grout),
    (0.75 + 0.25 * pillow) * (1.0 - grout)
  );
}

struct TriplanarSample {
  vec3 albedo;
  float roughness;
  vec3 normal;
};

TriplanarSample sampleTriplanar(
  vec3 worldPos,
  vec3 n,
  uint texId,
  float texScale,
  vec3 baseCol,
  float baseRough,
  float camDist,
  bool withBump
) {
  float scale = max(texScale, 0.05);
  vec3 an = max(abs(n), vec3(1e-5));
  vec3 p4 = (an * an) * (an * an);
  vec3 w = p4 / max(p4.x + p4.y + p4.z, 1e-5);
  float eps = 0.008;
  float bumpGain = 1.10;
  if (texId == 1u) bumpGain = 1.45;
  else if (texId == 2u) bumpGain = 1.15;
  else if (texId == 3u) bumpGain = 0.85;
  else if (texId == 4u) bumpGain = 0.75;
  else if (texId == 5u) bumpGain = 0.32;
  else if (texId == 6u) bumpGain = 0.95;

  float detailFade = 1.0 - smoothstep(18.0, 58.0, camDist);
  int tapCount = withBump ? 3 : 1;

  vec3 accCol = vec3(0.0);
  float accRough = 0.0;
  vec3 accPert = vec3(0.0);

  for (int axis = 0; axis < 3; axis++) {
    float wa = (axis == 0) ? w.x : ((axis == 1) ? w.y : w.z);
    if (wa <= 0.01) continue;
    vec2 uv = (axis == 0)
      ? vec2(worldPos.y, worldPos.z) / scale
      : ((axis == 1) ? vec2(worldPos.x, worldPos.z) / scale : vec2(worldPos.x, worldPos.y) / scale);
    vec3 aCol = vec3(0.0);
    float aRough = 0.0;
    float h0 = 0.0;
    float hx = 0.0;
    float hy = 0.0;
    for (int tap = 0; tap < 3; tap++) {
      if (tap >= tapCount) break;
      vec2 tuv = uv + ((tap == 1) ? vec2(eps, 0.0) : ((tap == 2) ? vec2(0.0, eps) : vec2(0.0)));
      ProcSample s = evalProcedural2d(tuv, texId, baseCol, baseRough);
      if (tap == 0) {
        aCol = s.albedo;
        aRough = s.roughness;
        h0 = s.height;
      } else if (tap == 1) {
        hx = s.height - h0;
      } else {
        hy = s.height - h0;
      }
    }
    accCol += aCol * wa;
    accRough += aRough * wa;
    if (withBump) {
      if (axis == 0) accPert += vec3(0.0, -hx, -hy) * wa;
      else if (axis == 1) accPert += vec3(-hx, 0.0, -hy) * wa;
      else accPert += vec3(-hx, -hy, 0.0) * wa;
    }
  }

  vec3 nPert = withBump ? normalize(n + accPert * (bumpGain * detailFade)) : n;
  return TriplanarSample(clamp(accCol, 0.0, 1.0), clamp(accRough, 0.05, 1.0), nPert);
}

float distributionGGX(float ndh, float rough) {
  float a = max(rough * rough, 0.002);
  float a2 = a * a;
  float d = ndh * ndh * (a2 - 1.0) + 1.0;
  return a2 / max(PI * d * d, 1e-6);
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
  float t = clamp(1.0 - cosTheta, 0.0, 1.0);
  float t2 = t * t;
  return f0 + (1.0 - f0) * (t2 * t2 * t);
}

vec3 sampleSkyLinear(vec3 dir) {
  vec3 horizon = vec3(0.72, 0.78, 0.86);
  vec3 zenith = vec3(0.24, 0.44, 0.76);
  vec3 ground = vec3(0.28, 0.27, 0.25);
  if (dir.z >= 0.0) {
    return mix(horizon, zenith, pow(max(clamp(dir.z, 0.0, 1.0), 1e-6), 0.65));
  }
  return mix(horizon * 0.75, ground, clamp(-dir.z * 2.5, 0.0, 1.0));
}

vec3 skyColorSrgbDir(vec3 dir, float hasSite) {
  vec3 horizon = vec3(0.86, 0.90, 0.95);
  vec3 zenith = vec3(0.50, 0.68, 0.88);
  vec3 ground = vec3(0.68, 0.71, 0.75);
  if (dir.z >= 0.0) {
    return mix(horizon, zenith, pow(max(clamp(dir.z, 0.0, 1.0), 1e-6), 0.7));
  }
  if (hasSite > 0.5) {
    return horizon * 0.98;
  }
  return mix(horizon * 0.96, ground, clamp(-dir.z * 2.2, 0.0, 1.0));
}

float sampleShadowPcf(vec3 worldPos, vec3 nGeom, float ndlGeom) {
  if (u_shadowEnabled == 0 || ndlGeom <= 0.0) return 1.0;
  float offset = max(0.025, 0.05 * (1.0 - ndlGeom));
  vec4 lp = u_lightViewProj * vec4(worldPos + nGeom * offset, 1.0);
  if (abs(lp.w) < 1e-6) return 1.0;
  vec3 ndc = lp.xyz / lp.w;
  vec3 uv = ndc * 0.5 + 0.5;
  if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || uv.z < 0.0 || uv.z > 1.0) {
    return 1.0;
  }
  float texel = u_invShadowSize > 0.0 ? u_invShadowSize : (1.0 / 2048.0);
  float lit = 0.0;
  for (int dy = -1; dy <= 1; dy++) {
    for (int dx = -1; dx <= 1; dx++) {
      float depth = texture(u_shadowMap, uv.xy + vec2(float(dx), float(dy)) * texel).r;
      lit += (uv.z - 0.0012 <= depth) ? 1.0 : 0.0;
    }
  }
  return lit / 9.0;
}

vec3 linearToSrgb(vec3 c) {
  vec3 x = clamp(c, 0.0, 1.0);
  vec3 lo = x * 12.92;
  vec3 hi = 1.055 * pow(max(x, vec3(1e-6)), vec3(1.0 / 2.4)) - 0.055;
  return mix(hi, lo, vec3(lessThanEqual(x, vec3(0.0031308))));
}

vec3 acesFilmic(vec3 xIn) {
  vec3 x = max(xIn, 0.0);
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
}

void main() {
  if (u_clipEnabled != 0) {
    if (any(lessThan(v_worldPos, u_boxMin)) || any(greaterThan(v_worldPos, u_boxMax))) {
      discard;
    }
  }

  uint mIdx = u_matCount > 0 ? min(v_mat, uint(u_matCount - 1)) : 0u;
  uint mBase = mIdx * 12u;
  vec4 baseCol = vec4(
    fetchMat(mBase),
    fetchMat(mBase + 1u),
    fetchMat(mBase + 2u),
    fetchMat(mBase + 3u)
  );
  float roughness = clamp(fetchMat(mBase + 4u), 0.05, 1.0);
  float metallic = clamp(fetchMat(mBase + 5u), 0.0, 1.0);
  float transmission = clamp(fetchMat(mBase + 6u), 0.0, 1.0);
  float texIdF = fetchMat(mBase + 8u);
  float texScale = fetchMat(mBase + 9u);

  bool isGlass = (transmission > 0.05 || baseCol.a < 0.98);
  if (u_passMode == 1 && isGlass) discard;
  if (u_passMode == 2 && !isGlass) discard;

  float nLen = length(v_normal);
  vec3 nGeom = nLen > 1e-6 ? v_normal / nLen : vec3(0.0, 0.0, 1.0);
  if (!gl_FrontFacing) nGeom = -nGeom;

  vec3 camVec = u_eyePos - v_worldPos;
  float camDist = length(camVec);
  vec3 v = camVec / max(camDist, 1e-5);
  vec3 sunDir = normalize(u_sunDir);

  if (isGlass) {
    float ndvG = max(dot(nGeom, v), 0.001);
    vec3 hG = normalize(sunDir + v);
    float fG = 0.04 + 0.96 * pow(max(1.0 - ndvG, 1e-6), 5.0);
    vec3 reflSky = sampleSkyLinear(reflect(-v, nGeom));
    float specG = distributionGGX(max(dot(nGeom, hG), 0.0), clamp(roughness, 0.04, 0.6)) * 0.25;
    vec3 colG = mix(baseCol.rgb * 0.85, reflSky, 0.35 + fG * 0.55) + vec3(1.0, 0.98, 0.94) * specG;
    float alphaG = clamp((1.0 - transmission * 0.82) * baseCol.a + fG * 0.18, 0.10, 0.92);
    if (u_style == 1) {
      colG = vec3(0.72, 0.74, 0.76);
      alphaG = 0.30;
    } else if (u_style >= 2) {
      colG = vec3(0.68, 0.82, 0.92);
      alphaG = 0.24;
    }
    fragColor = vec4(linearToSrgb(acesFilmic(colG)), alphaG);
    return;
  }

  vec3 albedo = baseCol.rgb;
  vec3 n = nGeom;
  // Procedural textures strictly disabled in Clay and Technical render styles.
  uint rawTexId = (u_style == 0) ? uint(max(texIdF + 0.5, 0.0)) : 0u;

  if (u_style == 1) {
    albedo = vec3(0.68, 0.65, 0.61);
    roughness = 0.90;
    metallic = 0.0;
  } else if (u_style >= 2) {
    albedo = vec3(0.88, 0.90, 0.93);
    roughness = 0.95;
    metallic = 0.0;
  } else if (u_quality == 1 && rawTexId >= 1u && rawTexId <= 7u) {
    TriplanarSample s = sampleTriplanar(v_worldPos, nGeom, rawTexId, texScale, albedo, roughness, camDist, u_quality == 1);
    albedo = s.albedo;
    roughness = s.roughness;
    n = s.normal;
  }

  float ndv = max(dot(n, v), 0.001);
  vec3 fillDir = normalize(vec3(-sunDir.x, -sunDir.y, max(0.35, sunDir.z * 0.85)));
  vec3 f0 = mix(vec3(0.04), albedo, metallic);

  // Key sun light (Cook-Torrance BRDF + 3×3 PCF soft shadows in presentation tier).
  float ndlSun = max(dot(n, sunDir), 0.0);
  float ndlGeom = max(dot(nGeom, sunDir), 0.0);
  vec3 hSun = normalize(sunDir + v);
  float dSun = distributionGGX(max(dot(n, hSun), 0.0), roughness);
  float gSun = geometrySmith(ndv, ndlSun, roughness);
  vec3 fSun = fresnelSchlick(max(dot(hSun, v), 0.0), f0);
  vec3 specSun = (dSun * gSun * fSun) / max(4.0 * ndv * max(ndlSun, 0.001), 1e-4);
  vec3 kdSun = (vec3(1.0) - fSun) * (1.0 - metallic);
  vec3 sunRad = vec3(1.28, 1.22, 1.12);
  float shadow = ndlGeom > 0.0 ? sampleShadowPcf(v_worldPos, nGeom, ndlGeom) : 1.0;
  vec3 loSun = (kdSun * albedo + specSun * 0.35) * sunRad * ndlSun * shadow;

  // Soft cool sky-bounce fill opposite the sun.
  float ndlFill = max(dot(n, fillDir), 0.0);
  vec3 hFill = normalize(fillDir + v);
  float dFill = distributionGGX(max(dot(n, hFill), 0.0), roughness);
  float gFill = geometrySmith(ndv, ndlFill, roughness);
  vec3 fFill = fresnelSchlick(max(dot(hFill, v), 0.0), f0);
  vec3 specFill = (dFill * gFill * fFill) / max(4.0 * ndv * max(ndlFill, 0.001), 1e-4);
  vec3 kdFill = (vec3(1.0) - fFill) * (1.0 - metallic);
  vec3 fillRad = vec3(0.30, 0.34, 0.42);
  vec3 loFill = (kdFill * albedo + specFill * 0.22) * fillRad * ndlFill;

  // Balanced sky-to-ground indirect hemisphere bounce + environment reflection for metals.
  float hemiT = clamp(0.5 * n.z + 0.5, 0.0, 1.0);
  vec3 hemiLight = mix(vec3(0.26, 0.24, 0.20), vec3(0.44, 0.49, 0.58), hemiT);
  vec3 fEnv = fresnelSchlick(ndv, f0);
  vec3 kdEnv = (vec3(1.0) - fEnv) * (1.0 - metallic);
  vec3 reflDir = reflect(-v, n);
  vec3 envCol = sampleSkyLinear(reflDir);
  float reflWeight = 1.0 - roughness * 0.65;
  vec3 ambient = kdEnv * albedo * hemiLight + fEnv * mix(envCol, albedo * 0.95, metallic * 0.55) * reflWeight * 0.65;

  vec3 color = ambient + loSun + loFill;
  vec3 srgb = linearToSrgb(acesFilmic(color));
  if (u_style >= 2) {
    float flatL = clamp(0.76 + 0.14 * ndlSun + 0.08 * hemiT, 0.72, 1.0);
    srgb = linearToSrgb(acesFilmic(vec3(0.88, 0.90, 0.93) * flatL));
  }

  // Crease edge accent (presentation) or crisp dark ink lines (technical), on geometric normal.
  if (u_style >= 2 || u_quality == 1) {
    float edge = clamp(length(dFdx(nGeom)) + length(dFdy(nGeom)), 0.0, 1.0);
    if (u_style >= 2) {
      srgb = mix(srgb, vec3(0.09, 0.11, 0.15), smoothstep(0.12, 0.40, edge));
    } else {
      srgb *= (1.0 - 0.14 * smoothstep(0.25, 0.65, edge));
    }
  }

  // Smooth radial terrain horizon fade blending distant Site edges into the sky horizon.
  if (
    u_hasSiteTerrain != 0 &&
    u_terrainFade.w > u_terrainFade.z &&
    nGeom.z > 0.35 &&
    u_clipEnabled == 0 &&
    u_style < 2 &&
    v_entity > 0u
  ) {
    uint efIdx = v_entity - 1u;
    uint efW = uint(max(u_entFlagsWidth, 1));
    uint eFlags = texelFetch(u_entityFlags, ivec2(int(efIdx % efW), int(efIdx / efW)), 0).r;
    if ((eFlags & 1u) != 0u) {
      float r = length(v_worldPos.xy - u_terrainFade.xy);
      float fade = smoothstep(u_terrainFade.z, u_terrainFade.w, r);
      if (fade > 0.0) {
        vec3 skySrgb = skyColorSrgbDir(-v, 1.0);
        srgb = mix(srgb, skySrgb, fade);
      }
    }
  }

  fragColor = vec4(srgb, 1.0);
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
  uint mBase = mIdx * 12u;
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
  boxMin: vec4<f32>,       // xyz = min, w = clipEnabled (0/1)
  boxMax: vec4<f32>,       // xyz = max, w = matCount
  capColor: vec4<f32>,
  eyePos: vec4<f32>,       // xyz = camera eye, w = passMode (0 all, 1 opaque, 2 glass)
  sunDir: vec4<f32>,       // xyz = unit sun dir, w = shadowEnabled (0/1)
  params: vec4<f32>,       // x = style (0/1/2), y = quality (0/1), z = hasTriMat (0/1), w = hasSiteTerrain (0/1)
  camFwd: vec4<f32>,       // xyz = forward, w = tan(fovY / 2)
  camRight: vec4<f32>,     // xyz = right, w = aspect
  camUp: vec4<f32>,        // xyz = up, w = 0
  terrainFade: vec4<f32>,  // xy = site center, z = inner radius, w = outer radius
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
@group(0) @binding(9) var<storage, read> entityFlags: array<u32>;

struct VsOut {
  @builtin(position) clipPos: vec4<f32>,
  @location(0) worldPos: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) @interpolate(flat) entity: u32,
  @location(3) @interpolate(flat) matId: u32,
};

struct SkyVsOut {
  @builtin(position) clipPos: vec4<f32>,
  @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) vid: u32) -> SkyVsOut {
  let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;
  let y = f32(vid & 2u) * 2.0 - 1.0;
  var out: SkyVsOut;
  out.clipPos = vec4<f32>(x, y, 0.0, 1.0);
  out.ndc = vec2<f32>(x, y);
  return out;
}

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

const PI: f32 = 3.14159265359;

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

fn eval_procedural_2d(uv: vec2<f32>, tex_id: u32, base_col: vec3<f32>, base_rough: f32) -> ProcSample {
  if (tex_id == 1u) {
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
  with_bump: bool,
) -> TriplanarSample {
  let scale = max(tex_scale, 0.05);
  let an = max(abs(n), vec3<f32>(1e-5));
  let p4 = (an * an) * (an * an);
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
  let tap_count = select(1u, 3u, with_bump);

  var acc_col = vec3<f32>(0.0);
  var acc_rough = 0.0;
  var acc_pert = vec3<f32>(0.0);

  for (var axis: u32 = 0u; axis < 3u; axis = axis + 1u) {
    var wa = w.x;
    var uv = vec2<f32>(world_pos.y, world_pos.z) / scale;
    if (axis == 1u) {
      wa = w.y;
      uv = vec2<f32>(world_pos.x, world_pos.z) / scale;
    } else if (axis == 2u) {
      wa = w.z;
      uv = vec2<f32>(world_pos.x, world_pos.y) / scale;
    }
    if (wa <= 0.01) {
      continue;
    }
    var a_col = vec3<f32>(0.0);
    var a_rough = 0.0;
    var h0 = 0.0;
    var hx = 0.0;
    var hy = 0.0;
    for (var tap: u32 = 0u; tap < 3u; tap = tap + 1u) {
      if (tap >= tap_count) {
        break;
      }
      var tuv = uv;
      if (tap == 1u) {
        tuv = uv + vec2<f32>(eps, 0.0);
      } else if (tap == 2u) {
        tuv = uv + vec2<f32>(0.0, eps);
      }
      let s = eval_procedural_2d(tuv, tex_id, base_col, base_rough);
      if (tap == 0u) {
        a_col = s.albedo;
        a_rough = s.roughness;
        h0 = s.height;
      } else if (tap == 1u) {
        hx = s.height - h0;
      } else {
        hy = s.height - h0;
      }
    }
    acc_col = acc_col + a_col * wa;
    acc_rough = acc_rough + a_rough * wa;
    if (with_bump) {
      if (axis == 0u) {
        acc_pert = acc_pert + vec3<f32>(0.0, -hx, -hy) * wa;
      } else if (axis == 1u) {
        acc_pert = acc_pert + vec3<f32>(-hx, 0.0, -hy) * wa;
      } else {
        acc_pert = acc_pert + vec3<f32>(-hx, -hy, 0.0) * wa;
      }
    }
  }

  let n_pert = select(n, normalize(n + acc_pert * (bump_gain * detail_fade)), with_bump);
  return TriplanarSample(clamp(acc_col, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(acc_rough, 0.05, 1.0), n_pert);
}

fn distribution_ggx(ndh: f32, rough: f32) -> f32 {
  let a = max(rough * rough, 0.002);
  let a2 = a * a;
  let d = ndh * ndh * (a2 - 1.0) + 1.0;
  return a2 / max(PI * d * d, 1e-6);
}

fn geometry_schlick_ggx(ndx: f32, rough: f32) -> f32 {
  let r = rough + 1.0;
  let k = (r * r) * 0.125;
  return ndx / max(ndx * (1.0 - k) + k, 1e-5);
}

fn geometry_smith(ndv: f32, ndl: f32, rough: f32) -> f32 {
  return geometry_schlick_ggx(ndv, rough) * geometry_schlick_ggx(ndl, rough);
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
    return mix(horizon, zenith, pow(max(clamp(dir.z, 0.0, 1.0), 1e-6), 0.65));
  }
  return mix(horizon * 0.75, ground, clamp(-dir.z * 2.5, 0.0, 1.0));
}

fn sky_color_srgb_dir(dir: vec3<f32>, has_site: f32) -> vec3<f32> {
  let horizon = vec3<f32>(0.86, 0.90, 0.95);
  let zenith = vec3<f32>(0.50, 0.68, 0.88);
  let ground = vec3<f32>(0.68, 0.71, 0.75);
  if (dir.z >= 0.0) {
    return mix(horizon, zenith, pow(max(clamp(dir.z, 0.0, 1.0), 1e-6), 0.7));
  }
  if (has_site > 0.5) {
    return horizon * 0.98;
  }
  return mix(horizon * 0.96, ground, clamp(-dir.z * 2.2, 0.0, 1.0));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
  let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
  let lo = x * 12.92;
  let hi = 1.055 * pow(max(x, vec3<f32>(1e-6)), vec3<f32>(1.0 / 2.4)) - 0.055;
  return select(hi, lo, x <= vec3<f32>(0.0031308));
}

fn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {
  let x = max(x_in, vec3<f32>(0.0));
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn sample_shadow_pcf(worldPos: vec3<f32>, nGeom: vec3<f32>, ndlGeom: f32) -> f32 {
  let offset = max(0.025, 0.05 * (1.0 - ndlGeom));
  let lp = u.lightViewProj * vec4<f32>(worldPos + nGeom * offset, 1.0);
  let ndc = lp.xyz / max(abs(lp.w), 1e-6);
  let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
  let cmpZ = clamp(ndc.z - 0.0012, 0.0, 1.0);
  let texel = 1.0 / 2048.0;
  var lit = 0.0;
  for (var dy = -1; dy <= 1; dy = dy + 1) {
    for (var dx = -1; dx <= 1; dx = dx + 1) {
      let off = vec2<f32>(f32(dx), f32(dy)) * texel;
      lit = lit + textureSampleCompare(shadowMap, shadowSampler, clamp(uv + off, vec2<f32>(0.0), vec2<f32>(1.0)), cmpZ);
    }
  }
  let inBounds = uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0 && ndc.z >= 0.0 && ndc.z <= 1.0;
  let useShadow = u.sunDir.w > 0.5 && ndlGeom > 0.0 && inBounds;
  return select(1.0, lit / 9.0, useShadow);
}

fn eval_glass(worldPos: vec3<f32>, nGeom: vec3<f32>, baseCol: vec4<f32>, rawRough: f32, transmission: f32) -> vec4<f32> {
  let v = normalize(u.eyePos.xyz - worldPos);
  let ndv = max(dot(nGeom, v), 0.001);
  let sunDir = normalize(u.sunDir.xyz);
  let h = normalize(sunDir + v);
  let roughness = clamp(rawRough, 0.04, 0.6);
  let f = 0.04 + 0.96 * pow(max(1.0 - ndv, 1e-6), 5.0);
  let reflSky = sample_sky_linear(reflect(-v, nGeom));
  let spec = distribution_ggx(max(dot(nGeom, h), 0.0), roughness) * 0.25;
  var col = mix(baseCol.rgb * 0.85, reflSky, 0.35 + f * 0.55) + vec3<f32>(1.0, 0.98, 0.94) * spec;
  var alpha = clamp((1.0 - transmission * 0.82) * baseCol.a + f * 0.18, 0.10, 0.92);
  let style = u.params.x;
  if (style > 0.5 && style < 1.5) {
    col = vec3<f32>(0.72, 0.74, 0.76);
    alpha = 0.30;
  } else if (style >= 1.5) {
    col = vec3<f32>(0.68, 0.82, 0.92);
    alpha = 0.24;
  }
  return vec4<f32>(linear_to_srgb(aces_filmic(col)), alpha);
}

fn eval_pbr_srgb(
  worldPos: vec3<f32>,
  nGeom: vec3<f32>,
  baseCol: vec4<f32>,
  pbr: vec4<f32>,
  tex: vec4<f32>,
  entity: u32,
  shadow: f32,
  applyEdges: bool,
  edge: f32,
) -> vec3<f32> {
  let style = u.params.x;
  let camVec = u.eyePos.xyz - worldPos;
  let camDist = length(camVec);
  let v = camVec / max(camDist, 1e-5);
  let sunDir = normalize(u.sunDir.xyz);

  var albedo = baseCol.rgb;
  var roughness = clamp(pbr.x, 0.05, 1.0);
  var metallic = clamp(pbr.y, 0.0, 1.0);
  var n = nGeom;
  let rawTexId = select(0u, u32(max(tex.x + 0.5, 0.0)), style < 0.5);

  if (style > 0.5 && style < 1.5) {
    albedo = vec3<f32>(0.68, 0.65, 0.61);
    roughness = 0.90;
    metallic = 0.0;
  } else if (style >= 1.5) {
    albedo = vec3<f32>(0.88, 0.90, 0.93);
    roughness = 0.95;
    metallic = 0.0;
  } else if (applyEdges && rawTexId >= 1u && rawTexId <= 7u) {
    let s = sample_triplanar(worldPos, nGeom, rawTexId, tex.y, albedo, roughness, camDist, applyEdges);
    albedo = s.albedo;
    roughness = s.roughness;
    n = s.normal;
  }

  let ndv = max(dot(n, v), 0.001);
  let fillDir = normalize(vec3<f32>(-sunDir.x, -sunDir.y, max(0.35, sunDir.z * 0.85)));
  let f0 = mix(vec3<f32>(0.04), albedo, metallic);

  let ndlSun = max(dot(n, sunDir), 0.0);
  let hSun = normalize(sunDir + v);
  let dSun = distribution_ggx(max(dot(n, hSun), 0.0), roughness);
  let gSun = geometry_smith(ndv, ndlSun, roughness);
  let fSun = fresnel_schlick(max(dot(hSun, v), 0.0), f0);
  let specSun = (dSun * gSun * fSun) / max(4.0 * ndv * max(ndlSun, 0.001), 1e-4);
  let kdSun = (vec3<f32>(1.0) - fSun) * (1.0 - metallic);
  let sunRad = vec3<f32>(1.28, 1.22, 1.12);
  let loSun = (kdSun * albedo + specSun * 0.35) * sunRad * ndlSun * shadow;

  let ndlFill = max(dot(n, fillDir), 0.0);
  let hFill = normalize(fillDir + v);
  let dFill = distribution_ggx(max(dot(n, hFill), 0.0), roughness);
  let gFill = geometry_smith(ndv, ndlFill, roughness);
  let fFill = fresnel_schlick(max(dot(hFill, v), 0.0), f0);
  let specFill = (dFill * gFill * fFill) / max(4.0 * ndv * max(ndlFill, 0.001), 1e-4);
  let kdFill = (vec3<f32>(1.0) - fFill) * (1.0 - metallic);
  let fillRad = vec3<f32>(0.30, 0.34, 0.42);
  let loFill = (kdFill * albedo + specFill * 0.22) * fillRad * ndlFill;

  let hemiT = clamp(0.5 * n.z + 0.5, 0.0, 1.0);
  let hemiLight = mix(vec3<f32>(0.26, 0.24, 0.20), vec3<f32>(0.44, 0.49, 0.58), hemiT);
  let fEnv = fresnel_schlick(ndv, f0);
  let kdEnv = (vec3<f32>(1.0) - fEnv) * (1.0 - metallic);
  let reflDir = reflect(-v, n);
  let envCol = sample_sky_linear(reflDir);
  let reflWeight = 1.0 - roughness * 0.65;
  let ambient = kdEnv * albedo * hemiLight + fEnv * mix(envCol, albedo * 0.95, metallic * 0.55) * reflWeight * 0.65;

  let color = ambient + loSun + loFill;
  var srgb = linear_to_srgb(aces_filmic(color));
  if (style >= 1.5) {
    let flatL = clamp(0.76 + 0.14 * ndlSun + 0.08 * hemiT, 0.72, 1.0);
    srgb = linear_to_srgb(aces_filmic(vec3<f32>(0.88, 0.90, 0.93) * flatL));
  }

  if (applyEdges) {
    if (style >= 1.5) {
      srgb = mix(srgb, vec3<f32>(0.09, 0.11, 0.15), smoothstep(0.12, 0.40, edge));
    } else if (u.params.y > 0.5) {
      srgb = srgb * (1.0 - 0.14 * smoothstep(0.25, 0.65, edge));
    }
  }

  if (
    u.params.w > 0.5 &&
    u.terrainFade.w > u.terrainFade.z &&
    nGeom.z > 0.35 &&
    u.boxMin.w < 0.5 &&
    style < 1.5 &&
    entity > 0u
  ) {
    let efIdx = entity - 1u;
    if (efIdx < arrayLength(&entityFlags) && (entityFlags[efIdx] & 1u) != 0u) {
      let r = length(worldPos.xy - u.terrainFade.xy);
      let fade = smoothstep(u.terrainFade.z, u.terrainFade.w, r);
      if (fade > 0.0) {
        let skySrgb = sky_color_srgb_dir(-v, 1.0);
        srgb = mix(srgb, skySrgb, fade);
      }
    }
  }
  return srgb;
}

@fragment
fn fs_sky(in: SkyVsOut) -> @location(0) vec4<f32> {
  let dir = normalize(
    u.camFwd.xyz
    + u.camRight.xyz * (in.ndc.x * u.camRight.w * u.camFwd.w)
    + u.camUp.xyz * (in.ndc.y * u.camFwd.w)
  );
  if (u.params.x >= 1.5) {
    let tech = mix(vec3<f32>(0.94, 0.95, 0.97), vec3<f32>(0.88, 0.91, 0.95), clamp(dir.z * 0.5 + 0.5, 0.0, 1.0));
    return vec4<f32>(tech, 1.0);
  }
  return vec4<f32>(sky_color_srgb_dir(dir, u.params.w), 1.0);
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
  let baseCol = materials[mIdx * 3u];
  let pbr = materials[mIdx * 3u + 1u];
  let tex = materials[mIdx * 3u + 2u];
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
  var nGeom = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / nLen, nLen > 1e-6);
  if (!isFront) {
    nGeom = -nGeom;
  }
  if (isGlass) {
    return eval_glass(in.worldPos, nGeom, baseCol, pbr.x, transmission);
  }
  let srgb = eval_pbr_srgb(in.worldPos, nGeom, baseCol, pbr, tex, in.entity, 1.0, false, 0.0);
  return vec4<f32>(srgb, 1.0);
}

@fragment
fn fs_shaded(in: VsOut, @builtin(front_facing) isFront: bool) -> @location(0) vec4<f32> {
  // Compute derivatives and shadow sampling in uniform control flow before any discard.
  let nLen = length(in.normal);
  var nGeom = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / nLen, nLen > 1e-6);
  if (!isFront) {
    nGeom = -nGeom;
  }
  let edge = clamp(length(dpdx(nGeom)) + length(dpdy(nGeom)), 0.0, 1.0);
  let sunDir = normalize(u.sunDir.xyz);
  let ndlGeom = max(dot(nGeom, sunDir), 0.0);
  var shadow = 1.0;
  if (u.sunDir.w > 0.5) {
    shadow = sample_shadow_pcf(in.worldPos, nGeom, ndlGeom);
  }

  if (u.boxMin.w > 0.5) {
    if (any(in.worldPos < u.boxMin.xyz) || any(in.worldPos > u.boxMax.xyz)) {
      discard;
    }
  }

  let maxMat = max(u32(u.boxMax.w), 1u) - 1u;
  let mIdx = min(in.matId, maxMat);
  let baseCol = materials[mIdx * 3u];
  let pbr = materials[mIdx * 3u + 1u];
  let tex = materials[mIdx * 3u + 2u];
  let transmission = clamp(pbr.z, 0.0, 1.0);

  let isGlass = transmission > 0.05 || baseCol.a < 0.98;
  let passMode = u.eyePos.w;
  if (passMode > 0.5 && passMode < 1.5 && isGlass) {
    discard;
  }
  if (passMode >= 1.5 && !isGlass) {
    discard;
  }

  if (isGlass) {
    return eval_glass(in.worldPos, nGeom, baseCol, pbr.x, transmission);
  }
  let srgb = eval_pbr_srgb(in.worldPos, nGeom, baseCol, pbr, tex, in.entity, shadow, true, edge);
  return vec4<f32>(srgb, 1.0);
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
  let baseCol = materials[mIdx * 3u];
  let pbr = materials[mIdx * 3u + 1u];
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
