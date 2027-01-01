// Shared GLSL ES 3.00 (WebGL2) and WGSL (WebGPU) shaders.
// Both backends render a single draw call from zero-copy wasm buffers and use a procedural
// 36-vertex unit cube for stencil-capped 6-plane section boxes.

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

void main() {
  uint triIdx = uint(gl_VertexID) / 3u;
  uint w = uint(max(u_triWidth, 1));
  ivec2 tc = ivec2(int(triIdx % w), int(triIdx / w));
  v_entity = texelFetch(u_triEntity, tc, 0).r + 1u;
  v_worldPos = a_position;
  v_normal = a_normal;
  gl_Position = u_viewProj * vec4(a_position, 1.0);
}
`;

export const GLSL_VERT_FAST_SHADED = `#version 300 es
precision highp float;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;

uniform mat4 u_viewProj;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;

void main() {
  v_entity = 0u;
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

uniform mat4 u_viewProj;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;

void main() {
  vec3 pos = a_position + a_offset;
  v_worldPos = pos;
  v_normal = a_normal;
  v_entity = a_entity;
  gl_Position = u_viewProj * vec4(pos, 1.0);
}
`;

export const GLSL_VERT_INSTANCED_SHADED = `#version 300 es
precision highp float;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;
layout(location = 2) in vec3 a_offset;

uniform mat4 u_viewProj;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;

void main() {
  vec3 pos = a_position + a_offset;
  v_worldPos = pos;
  v_normal = a_normal;
  v_entity = 0u;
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
uniform int u_posWidth;
uniform int u_normWidth;
uniform int u_idxWidth;
uniform int u_triWidth;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;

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
  v_worldPos = pos;
  v_normal = nrm;
  gl_Position = u_viewProj * vec4(pos, 1.0);
}
`;

export const GLSL_FRAG_SHADED = `#version 300 es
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
  float nLen = length(v_normal);
  vec3 n = nLen > 1e-6 ? v_normal / nLen : vec3(0.0, 0.0, 1.0);
  if (!gl_FrontFacing) n = -n;
  vec3 keyDir = normalize(vec3(-0.45, -0.7, 0.55));
  vec3 fillDir = normalize(vec3(0.55, 0.6, 0.3));
  float keyDiff = max(dot(n, keyDir), 0.0);
  float fillDiff = max(dot(n, fillDir), 0.0);
  float hemi = mix(0.32, 0.50, n.z * 0.5 + 0.5);
  float shade = clamp(hemi + 0.48 * keyDiff + 0.16 * fillDiff, 0.0, 1.0);
  vec3 base = vec3(0.55, 0.59, 0.65);
  fragColor = vec4(base * shade, 1.0);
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
  boxMin: vec4<f32>,
  boxMax: vec4<f32>,
  capColor: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var<storage, read> positions: array<f32>;
@group(0) @binding(2) var<storage, read> normals: array<f32>;
@group(0) @binding(3) var<storage, read> indices: array<u32>;
@group(0) @binding(4) var<storage, read> triEntity: array<u32>;

struct VsOut {
  @builtin(position) clipPos: vec4<f32>,
  @location(0) worldPos: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) @interpolate(flat) entity: u32,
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
  return out;
}

@fragment
fn fs_shaded(in: VsOut, @builtin(front_facing) isFront: bool) -> @location(0) vec4<f32> {
  if (u.boxMin.w > 0.5) {
    if (any(in.worldPos < u.boxMin.xyz) || any(in.worldPos > u.boxMax.xyz)) {
      discard;
    }
  }
  let nLen = length(in.normal);
  var n = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / nLen, nLen > 1e-6);
  if (!isFront) {
    n = -n;
  }
  let keyDir = normalize(vec3<f32>(-0.45, -0.7, 0.55));
  let fillDir = normalize(vec3<f32>(0.55, 0.6, 0.3));
  let keyDiff = max(dot(n, keyDir), 0.0);
  let fillDiff = max(dot(n, fillDir), 0.0);
  let hemi = mix(0.32, 0.50, n.z * 0.5 + 0.5);
  let shade = clamp(hemi + 0.48 * keyDiff + 0.16 * fillDiff, 0.0, 1.0);
  let baseColor = vec3<f32>(0.55, 0.59, 0.65);
  return vec4<f32>(baseColor * shade, 1.0);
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
