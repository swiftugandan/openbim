// src/viewport/math.ts
var BG_COLOR = [0.92, 0.94, 0.97, 1];
var CAP_COLOR = [0.82, 0.36, 0.24, 1];
function defaultCamera() {
  return {
    eye: [10, -10, 8],
    target: [0, 0, 1.5],
    fovY: 0.8
  };
}
function normalizeSectionBox(min, max) {
  if (max === null) return null;
  return {
    min: [Math.min(min[0], max[0]), Math.min(min[1], max[1]), Math.min(min[2], max[2])],
    max: [Math.max(min[0], max[0]), Math.max(min[1], max[1]), Math.max(min[2], max[2])]
  };
}
function isPointInsideBox(p, box, eps = 1e-4) {
  return p[0] >= box.min[0] - eps && p[0] <= box.max[0] + eps && p[1] >= box.min[1] - eps && p[1] <= box.max[1] + eps && p[2] >= box.min[2] - eps && p[2] <= box.max[2] + eps;
}
function computeViewProj(camera, width, height, zeroToOne, out) {
  const { eye, target, fovY } = camera;
  let fx = target[0] - eye[0];
  let fy = target[1] - eye[1];
  let fz = target[2] - eye[2];
  const dist = Math.hypot(fx, fy, fz);
  if (dist > 1e-12) {
    fx /= dist;
    fy /= dist;
    fz /= dist;
  } else {
    fx = 0;
    fy = 1;
    fz = 0;
  }
  const useYUp = Math.abs(fz) > 0.9999;
  const upx = 0;
  const upy = useYUp ? 1 : 0;
  const upz = useYUp ? 0 : 1;
  let rx = fy * upz - fz * upy;
  let ry = fz * upx - fx * upz;
  let rz = fx * upy - fy * upx;
  const rLen = Math.hypot(rx, ry, rz) || 1;
  rx /= rLen;
  ry /= rLen;
  rz /= rLen;
  const ux = ry * fz - rz * fy;
  const uy = rz * fx - rx * fz;
  const uz = rx * fy - ry * fx;
  const aspect = height > 0 ? width / height : 1;
  const clampedFov = Math.max(1e-4, Math.min(Math.PI - 1e-4, fovY));
  const pY = 1 / Math.tan(clampedFov * 0.5);
  const pX = pY / aspect;
  const near = Math.min(0.5, Math.max(0.05, dist * 0.01));
  const far = Math.max(2e3, dist * 100);
  const tx = -(rx * eye[0] + ry * eye[1] + rz * eye[2]);
  const ty = -(ux * eye[0] + uy * eye[1] + uz * eye[2]);
  const tz = fx * eye[0] + fy * eye[1] + fz * eye[2];
  const a = zeroToOne ? -far / (far - near) : -(far + near) / (far - near);
  const b = zeroToOne ? -(far * near) / (far - near) : -(2 * far * near) / (far - near);
  out[0] = pX * rx;
  out[1] = pY * ux;
  out[2] = -a * fx;
  out[3] = fx;
  out[4] = pX * ry;
  out[5] = pY * uy;
  out[6] = -a * fy;
  out[7] = fy;
  out[8] = pX * rz;
  out[9] = pY * uz;
  out[10] = -a * fz;
  out[11] = fz;
  out[12] = pX * tx;
  out[13] = pY * ty;
  out[14] = a * tz + b;
  out[15] = -tz;
  return out;
}
function cssToCanvasPixel(canvas, cssX, cssY, flipY) {
  const w = canvas.width;
  const h = canvas.height;
  if (w <= 0 || h <= 0) return null;
  const rect = canvas.getBoundingClientRect();
  const cw = rect.width > 0 ? rect.width : w;
  const ch = rect.height > 0 ? rect.height : h;
  const px = Math.floor(cssX / cw * w);
  const pyTop = Math.floor(cssY / ch * h);
  if (px < 0 || px >= w || pyTop < 0 || pyTop >= h) return null;
  return [px, flipY ? h - 1 - pyTop : pyTop];
}
function isIdentityIndices(indices, vertexCount) {
  if (indices.length !== vertexCount) return false;
  for (let i = 0; i < indices.length; i++) {
    if (indices[i] !== i) return false;
  }
  return true;
}
var FrameTimer = class {
  samples;
  scratch;
  count = 0;
  cursor = 0;
  total = 0;
  constructor(capacity = 240) {
    this.samples = new Float64Array(capacity);
    this.scratch = new Float64Array(capacity);
  }
  record(ms) {
    const safe = Number.isFinite(ms) && ms >= 0 ? ms : 0;
    this.samples[this.cursor] = safe;
    this.cursor = (this.cursor + 1) % this.samples.length;
    if (this.count < this.samples.length) this.count++;
    this.total++;
  }
  stats() {
    if (this.count === 0) {
      return { p50: 0, p95: 0, frames: 0 };
    }
    const view = this.scratch.subarray(0, this.count);
    for (let i = 0; i < this.count; i++) {
      view[i] = this.samples[i] ?? 0;
    }
    view.sort();
    const p50 = view[Math.floor(0.5 * (this.count - 1))] ?? 0;
    const p95 = view[Math.floor(0.95 * (this.count - 1))] ?? p50;
    return { p50, p95, frames: this.total };
  }
};

// src/viewport/shaders.ts
var CUBE_VERTS = [
  // -X face
  [0, 0, 0],
  [0, 0, 1],
  [0, 1, 1],
  [0, 0, 0],
  [0, 1, 1],
  [0, 1, 0],
  // +X face
  [1, 0, 0],
  [1, 1, 0],
  [1, 1, 1],
  [1, 0, 0],
  [1, 1, 1],
  [1, 0, 1],
  // -Y face
  [0, 0, 0],
  [1, 0, 0],
  [1, 0, 1],
  [0, 0, 0],
  [1, 0, 1],
  [0, 0, 1],
  // +Y face
  [0, 1, 0],
  [0, 1, 1],
  [1, 1, 1],
  [0, 1, 0],
  [1, 1, 1],
  [1, 1, 0],
  // -Z face
  [0, 0, 0],
  [0, 1, 0],
  [1, 1, 0],
  [0, 0, 0],
  [1, 1, 0],
  [1, 0, 0],
  // +Z face
  [0, 0, 1],
  [1, 0, 1],
  [1, 1, 1],
  [0, 0, 1],
  [1, 1, 1],
  [0, 1, 1]
];
var glslCubeList = CUBE_VERTS.map(([x, y, z]) => `vec3(${x}.0, ${y}.0, ${z}.0)`).join(",\n  ");
var wgslCubeList = CUBE_VERTS.map(([x, y, z]) => `vec3<f32>(${x}.0, ${y}.0, ${z}.0)`).join(",\n  ");
var GLSL_VERT_FAST = `#version 300 es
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
var GLSL_VERT_INDEXED = `#version 300 es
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
var GLSL_FRAG_SHADED = `#version 300 es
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
var GLSL_FRAG_EMPTY = `#version 300 es
precision highp float;
out vec4 fragColor;
void main() {
  fragColor = vec4(0.0);
}
`;
var GLSL_FRAG_PICK = `#version 300 es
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
var GLSL_VERT_BOX = `#version 300 es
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
var GLSL_FRAG_BOX = `#version 300 es
precision highp float;

uniform vec4 u_capColor;
out vec4 fragColor;

void main() {
  fragColor = u_capColor;
}
`;
var WGSL_SHADER = `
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

// src/viewport/webgl2.ts
function compileShader(gl, type, source) {
  const shader = gl.createShader(type);
  if (!shader) throw new Error("failed to create WebGL2 shader");
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(shader) ?? "unknown shader compile error";
    gl.deleteShader(shader);
    throw new Error(`WebGL2 shader compile failed: ${log}`);
  }
  return shader;
}
function linkProgram(gl, vertSrc, fragSrc) {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vertSrc);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fragSrc);
  const program = gl.createProgram();
  if (!program) {
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    throw new Error("failed to create WebGL2 program");
  }
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(program) ?? "unknown program link error";
    gl.deleteProgram(program);
    throw new Error(`WebGL2 program link failed: ${log}`);
  }
  return program;
}
function createModelProgram(gl, vertSrc, fragSrc) {
  const program = linkProgram(gl, vertSrc, fragSrc);
  return {
    program,
    viewProj: gl.getUniformLocation(program, "u_viewProj"),
    triEntity: gl.getUniformLocation(program, "u_triEntity"),
    triWidth: gl.getUniformLocation(program, "u_triWidth"),
    positions: gl.getUniformLocation(program, "u_positions"),
    normals: gl.getUniformLocation(program, "u_normals"),
    indices: gl.getUniformLocation(program, "u_indices"),
    posWidth: gl.getUniformLocation(program, "u_posWidth"),
    normWidth: gl.getUniformLocation(program, "u_normWidth"),
    idxWidth: gl.getUniformLocation(program, "u_idxWidth"),
    clipEnabled: gl.getUniformLocation(program, "u_clipEnabled"),
    boxMin: gl.getUniformLocation(program, "u_boxMin"),
    boxMax: gl.getUniformLocation(program, "u_boxMax")
  };
}
function createBoxProgram(gl) {
  const program = linkProgram(gl, GLSL_VERT_BOX, GLSL_FRAG_BOX);
  return {
    program,
    viewProj: gl.getUniformLocation(program, "u_viewProj"),
    boxMin: gl.getUniformLocation(program, "u_boxMin"),
    boxMax: gl.getUniformLocation(program, "u_boxMax"),
    capColor: gl.getUniformLocation(program, "u_capColor")
  };
}
function configureDataTexture(gl, tex) {
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
}
function populateTextureFromPbo(gl, tex, pbo, scalarCount, isUint, maxTexSize) {
  configureDataTexture(gl, tex);
  const internalFmt = isUint ? gl.R32UI : gl.R32F;
  const fmt = isUint ? gl.RED_INTEGER : gl.RED;
  const type = isUint ? gl.UNSIGNED_INT : gl.FLOAT;
  if (scalarCount <= 0) {
    gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, null);
    gl.texImage2D(gl.TEXTURE_2D, 0, internalFmt, 1, 1, 0, fmt, type, null);
    return 1;
  }
  const width = Math.min(4096, maxTexSize, scalarCount);
  const height = Math.ceil(scalarCount / width);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
  gl.pixelStorei(gl.UNPACK_ROW_LENGTH, 0);
  gl.pixelStorei(gl.UNPACK_SKIP_PIXELS, 0);
  gl.pixelStorei(gl.UNPACK_SKIP_ROWS, 0);
  gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, null);
  gl.texImage2D(gl.TEXTURE_2D, 0, internalFmt, width, height, 0, fmt, type, null);
  gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, pbo);
  const fullRows = Math.floor(scalarCount / width);
  const rem = scalarCount - fullRows * width;
  if (fullRows > 0) {
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, width, fullRows, fmt, type, 0);
  }
  if (rem > 0) {
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, fullRows, rem, 1, fmt, type, fullRows * width * 4);
  }
  gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, null);
  return width;
}
function mustCreateBuffer(gl) {
  const b = gl.createBuffer();
  if (!b) throw new Error("failed to create WebGL2 buffer");
  return b;
}
function mustCreateTexture(gl) {
  const t = gl.createTexture();
  if (!t) throw new Error("failed to create WebGL2 texture");
  return t;
}
function mustCreateVao(gl) {
  const v = gl.createVertexArray();
  if (!v) throw new Error("failed to create WebGL2 VAO");
  return v;
}
function createWebGL2Viewport(canvas, model) {
  const gl = canvas.getContext("webgl2", {
    antialias: true,
    depth: true,
    stencil: true,
    alpha: false,
    preserveDrawingBuffer: true
  });
  if (!gl) {
    throw new Error("WebGL2 context unavailable");
  }
  const maxTexSize = Math.max(256, gl.getParameter(gl.MAX_TEXTURE_SIZE));
  const fastShaded = createModelProgram(gl, GLSL_VERT_FAST, GLSL_FRAG_SHADED);
  const fastStencil = createModelProgram(gl, GLSL_VERT_FAST, GLSL_FRAG_EMPTY);
  const fastPick = createModelProgram(gl, GLSL_VERT_FAST, GLSL_FRAG_PICK);
  const idxShaded = createModelProgram(gl, GLSL_VERT_INDEXED, GLSL_FRAG_SHADED);
  const idxStencil = createModelProgram(gl, GLSL_VERT_INDEXED, GLSL_FRAG_EMPTY);
  const idxPick = createModelProgram(gl, GLSL_VERT_INDEXED, GLSL_FRAG_PICK);
  const boxProg = createBoxProgram(gl);
  const posBuf = mustCreateBuffer(gl);
  const normBuf = mustCreateBuffer(gl);
  const idxBuf = mustCreateBuffer(gl);
  const triBuf = mustCreateBuffer(gl);
  const triTex = mustCreateTexture(gl);
  const posTex = mustCreateTexture(gl);
  const normTex = mustCreateTexture(gl);
  const idxTex = mustCreateTexture(gl);
  const fastVao = mustCreateVao(gl);
  gl.bindVertexArray(fastVao);
  gl.bindBuffer(gl.ARRAY_BUFFER, posBuf);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
  gl.bindBuffer(gl.ARRAY_BUFFER, normBuf);
  gl.enableVertexAttribArray(1);
  gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 0, 0);
  gl.bindVertexArray(null);
  const emptyVao = mustCreateVao(gl);
  const pickFbo = gl.createFramebuffer();
  if (!pickFbo) throw new Error("failed to create WebGL2 pick framebuffer");
  const pickTex = mustCreateTexture(gl);
  const pickDepth = gl.createRenderbuffer();
  if (!pickDepth) throw new Error("failed to create WebGL2 pick depth renderbuffer");
  let pickW = 0;
  let pickH = 0;
  let triWidth = 1;
  let posWidth = 1;
  let normWidth = 1;
  let idxWidth = 1;
  let useFastPath = true;
  let drawVertexCount = 0;
  let uploadedGeneration = -1;
  let camera = defaultCamera();
  let sectionBox = null;
  const viewProj = new Float32Array(16);
  const pickPixel = new Uint8Array(4);
  const timer = new FrameTimer();
  let dirty = true;
  let rafId = 0;
  let disposed = false;
  function ensurePickTarget(w, h) {
    if (pickW === w && pickH === h) return;
    pickW = w;
    pickH = h;
    configureDataTexture(gl, pickTex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.bindRenderbuffer(gl.RENDERBUFFER, pickDepth);
    gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, w, h);
    gl.bindFramebuffer(gl.FRAMEBUFFER, pickFbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, pickTex, 0);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, pickDepth);
    const status = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    if (status !== gl.FRAMEBUFFER_COMPLETE) {
      throw new Error(`WebGL2 pick framebuffer incomplete: 0x${status.toString(16)}`);
    }
  }
  function uploadGeometry() {
    const positions = model.positions();
    const normals = model.normals();
    const indices = model.indices();
    const triEntity = model.triangleEntity();
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, posBuf);
    gl.bufferData(gl.ARRAY_BUFFER, positions, gl.STATIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, normBuf);
    gl.bufferData(gl.ARRAY_BUFFER, normals, gl.STATIC_DRAW);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, idxBuf);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, indices, gl.STATIC_DRAW);
    gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, triBuf);
    gl.bufferData(gl.PIXEL_UNPACK_BUFFER, triEntity, gl.STATIC_DRAW);
    triWidth = populateTextureFromPbo(gl, triTex, triBuf, triEntity.length, true, maxTexSize);
    const vertexCount = positions.length / 3;
    useFastPath = isIdentityIndices(indices, vertexCount);
    drawVertexCount = triEntity.length * 3;
    if (indices.length < drawVertexCount) {
      drawVertexCount = indices.length;
    }
    if (!useFastPath) {
      posWidth = populateTextureFromPbo(gl, posTex, posBuf, positions.length, false, maxTexSize);
      normWidth = populateTextureFromPbo(gl, normTex, normBuf, normals.length, false, maxTexSize);
      idxWidth = populateTextureFromPbo(gl, idxTex, idxBuf, indices.length, true, maxTexSize);
    }
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, null);
    gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, null);
    uploadedGeneration = model.generation();
  }
  function bindModelProgram(prog, clipEnabled) {
    gl.useProgram(prog.program);
    gl.uniformMatrix4fv(prog.viewProj, false, viewProj);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, triTex);
    gl.uniform1i(prog.triEntity, 0);
    gl.uniform1i(prog.triWidth, triWidth);
    if (!useFastPath) {
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, posTex);
      gl.uniform1i(prog.positions, 1);
      gl.uniform1i(prog.posWidth, posWidth);
      gl.activeTexture(gl.TEXTURE2);
      gl.bindTexture(gl.TEXTURE_2D, normTex);
      gl.uniform1i(prog.normals, 2);
      gl.uniform1i(prog.normWidth, normWidth);
      gl.activeTexture(gl.TEXTURE3);
      gl.bindTexture(gl.TEXTURE_2D, idxTex);
      gl.uniform1i(prog.indices, 3);
      gl.uniform1i(prog.idxWidth, idxWidth);
      gl.bindVertexArray(emptyVao);
    } else {
      gl.bindVertexArray(fastVao);
    }
    if (clipEnabled && sectionBox !== null) {
      gl.uniform1i(prog.clipEnabled, 1);
      gl.uniform3f(prog.boxMin, sectionBox.min[0], sectionBox.min[1], sectionBox.min[2]);
      gl.uniform3f(prog.boxMax, sectionBox.max[0], sectionBox.max[1], sectionBox.max[2]);
    } else {
      gl.uniform1i(prog.clipEnabled, 0);
    }
  }
  function bindBoxProgram(box) {
    gl.useProgram(boxProg.program);
    gl.uniformMatrix4fv(boxProg.viewProj, false, viewProj);
    gl.uniform3f(boxProg.boxMin, box.min[0], box.min[1], box.min[2]);
    gl.uniform3f(boxProg.boxMax, box.max[0], box.max[1], box.max[2]);
    gl.uniform4f(boxProg.capColor, CAP_COLOR[0], CAP_COLOR[1], CAP_COLOR[2], CAP_COLOR[3]);
    gl.bindVertexArray(emptyVao);
  }
  function renderFrame() {
    if (disposed) return;
    const t0 = performance.now();
    dirty = false;
    if (model.generation() !== uploadedGeneration) {
      uploadGeometry();
    }
    const w = canvas.width;
    const h = canvas.height;
    if (w <= 0 || h <= 0) return;
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, w, h);
    gl.frontFace(gl.CCW);
    gl.disable(gl.SCISSOR_TEST);
    gl.disable(gl.BLEND);
    gl.disable(gl.DITHER);
    gl.colorMask(true, true, true, true);
    gl.depthMask(true);
    gl.stencilMask(255);
    gl.clearColor(BG_COLOR[0], BG_COLOR[1], BG_COLOR[2], BG_COLOR[3]);
    gl.clearDepth(1);
    gl.clearStencil(0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT | gl.STENCIL_BUFFER_BIT);
    if (drawVertexCount > 0) {
      computeViewProj(camera, w, h, false, viewProj);
      const shaded = useFastPath ? fastShaded : idxShaded;
      const stencil = useFastPath ? fastStencil : idxStencil;
      if (sectionBox !== null && !isPointInsideBox(camera.eye, sectionBox)) {
        gl.colorMask(false, false, false, false);
        gl.depthMask(true);
        gl.enable(gl.DEPTH_TEST);
        gl.depthFunc(gl.ALWAYS);
        gl.disable(gl.STENCIL_TEST);
        gl.enable(gl.CULL_FACE);
        gl.cullFace(gl.BACK);
        bindBoxProgram(sectionBox);
        gl.drawArrays(gl.TRIANGLES, 0, 36);
        gl.depthMask(false);
        gl.depthFunc(gl.LESS);
        gl.enable(gl.STENCIL_TEST);
        gl.stencilMask(255);
        gl.stencilFunc(gl.ALWAYS, 0, 255);
        gl.stencilOpSeparate(gl.FRONT, gl.KEEP, gl.KEEP, gl.INCR_WRAP);
        gl.stencilOpSeparate(gl.BACK, gl.KEEP, gl.KEEP, gl.DECR_WRAP);
        gl.disable(gl.CULL_FACE);
        bindModelProgram(stencil, false);
        gl.drawArrays(gl.TRIANGLES, 0, drawVertexCount);
        gl.depthMask(true);
        gl.clear(gl.DEPTH_BUFFER_BIT);
        gl.colorMask(true, true, true, true);
        gl.depthFunc(gl.ALWAYS);
        gl.stencilMask(0);
        gl.stencilFunc(gl.NOTEQUAL, 0, 255);
        gl.stencilOp(gl.KEEP, gl.KEEP, gl.KEEP);
        gl.enable(gl.CULL_FACE);
        gl.cullFace(gl.BACK);
        bindBoxProgram(sectionBox);
        gl.drawArrays(gl.TRIANGLES, 0, 36);
        gl.disable(gl.STENCIL_TEST);
        gl.stencilMask(255);
        gl.depthFunc(gl.LESS);
        bindModelProgram(shaded, true);
        gl.drawArrays(gl.TRIANGLES, 0, drawVertexCount);
      } else {
        gl.enable(gl.DEPTH_TEST);
        gl.depthFunc(gl.LESS);
        gl.disable(gl.STENCIL_TEST);
        gl.enable(gl.CULL_FACE);
        gl.cullFace(gl.BACK);
        bindModelProgram(shaded, sectionBox !== null);
        gl.drawArrays(gl.TRIANGLES, 0, drawVertexCount);
      }
    }
    gl.bindVertexArray(null);
    timer.record(performance.now() - t0);
  }
  function scheduleRender() {
    dirty = true;
    if (rafId !== 0 || disposed) return;
    rafId = requestAnimationFrame(() => {
      rafId = 0;
      if (dirty && !disposed) {
        renderFrame();
      }
    });
  }
  uploadGeometry();
  scheduleRender();
  return {
    backend: "webgl2",
    setCamera(eye, target, fovY) {
      camera = {
        eye: [eye[0], eye[1], eye[2]],
        target: [target[0], target[1], target[2]],
        fovY
      };
      scheduleRender();
    },
    setSectionBox(min, max) {
      sectionBox = normalizeSectionBox(min, max);
      scheduleRender();
    },
    async pick(x, y) {
      if (disposed) return null;
      if (model.generation() !== uploadedGeneration) {
        uploadGeometry();
      }
      const w = canvas.width;
      const h = canvas.height;
      const coords = cssToCanvasPixel(canvas, x, y, true);
      if (!coords || drawVertexCount === 0) return null;
      ensurePickTarget(w, h);
      computeViewProj(camera, w, h, false, viewProj);
      gl.bindFramebuffer(gl.FRAMEBUFFER, pickFbo);
      gl.viewport(0, 0, w, h);
      gl.disable(gl.SCISSOR_TEST);
      gl.disable(gl.BLEND);
      gl.disable(gl.DITHER);
      gl.disable(gl.STENCIL_TEST);
      gl.disable(gl.CULL_FACE);
      gl.colorMask(true, true, true, true);
      gl.depthMask(true);
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LESS);
      gl.clearColor(0, 0, 0, 0);
      gl.clearDepth(1);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      const pickProg = useFastPath ? fastPick : idxPick;
      bindModelProgram(pickProg, sectionBox !== null);
      gl.drawArrays(gl.TRIANGLES, 0, drawVertexCount);
      gl.readPixels(coords[0], coords[1], 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pickPixel);
      gl.bindVertexArray(null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      const id = (pickPixel[0] ?? 0) | (pickPixel[1] ?? 0) << 8 | (pickPixel[2] ?? 0) << 16;
      if (id === 0) return null;
      return model.entityName(id - 1) || null;
    },
    refresh() {
      if (disposed) return;
      if (model.generation() !== uploadedGeneration) {
        uploadGeometry();
      }
      scheduleRender();
    },
    frameStats() {
      return timer.stats();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      if (rafId !== 0) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      gl.deleteBuffer(posBuf);
      gl.deleteBuffer(normBuf);
      gl.deleteBuffer(idxBuf);
      gl.deleteBuffer(triBuf);
      gl.deleteTexture(triTex);
      gl.deleteTexture(posTex);
      gl.deleteTexture(normTex);
      gl.deleteTexture(idxTex);
      gl.deleteTexture(pickTex);
      gl.deleteRenderbuffer(pickDepth);
      gl.deleteFramebuffer(pickFbo);
      gl.deleteVertexArray(fastVao);
      gl.deleteVertexArray(emptyVao);
      for (const p of [fastShaded, fastStencil, fastPick, idxShaded, idxStencil, idxPick, boxProg]) {
        gl.deleteProgram(p.program);
      }
    }
  };
}

// src/viewport/webgpu.ts
var UNIFORM_BYTES = 112;
var READBACK_BYTES_PER_ROW = 256;
function alignBytesPerRow(width) {
  return Math.ceil(width * 4 / 256) * 256;
}
function createStorageBuffer(device, view, label) {
  const size = Math.max(4, Math.ceil(view.byteLength / 4) * 4);
  const buffer = device.createBuffer({
    label,
    size,
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST
  });
  if (view.byteLength > 0) {
    device.queue.writeBuffer(buffer, 0, view.buffer, view.byteOffset, view.byteLength);
  }
  return buffer;
}
async function createWebGPUViewport(canvas, model, adapter, useOffscreenPresent = false) {
  let gpuCtx = null;
  let ctx2d = null;
  if (useOffscreenPresent) {
    ctx2d = canvas.getContext("2d");
    if (!ctx2d) {
      throw new Error("2D presentation context unavailable for offscreen WebGPU fallback");
    }
  } else {
    gpuCtx = canvas.getContext("webgpu");
    if (!gpuCtx) {
      throw new Error("WebGPU canvas context unavailable");
    }
  }
  const device = await adapter.requestDevice();
  const format = useOffscreenPresent ? "rgba8unorm" : navigator.gpu.getPreferredCanvasFormat();
  if (gpuCtx) {
    gpuCtx.configure({ device, format, alphaMode: "opaque" });
  }
  const shaderModule = device.createShaderModule({ label: "openbim-wgsl", code: WGSL_SHADER });
  const bindGroupLayout = device.createBindGroupLayout({
    label: "openbim-bgl",
    entries: [
      { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
      { binding: 1, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 2, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 3, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 4, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } }
    ]
  });
  const pipelineLayout = device.createPipelineLayout({ bindGroupLayouts: [bindGroupLayout] });
  const boxDepthPipeline = device.createRenderPipeline({
    label: "box-depth",
    layout: pipelineLayout,
    vertex: { module: shaderModule, entryPoint: "vs_box" },
    fragment: { module: shaderModule, entryPoint: "fs_empty", targets: [{ format, writeMask: 0 }] },
    primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
    depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "always" }
  });
  const stencilCountPipeline = device.createRenderPipeline({
    label: "stencil-count",
    layout: pipelineLayout,
    vertex: { module: shaderModule, entryPoint: "vs_main" },
    fragment: { module: shaderModule, entryPoint: "fs_empty", targets: [{ format, writeMask: 0 }] },
    primitive: { topology: "triangle-list", cullMode: "none", frontFace: "ccw" },
    depthStencil: {
      format: "depth24plus-stencil8",
      depthWriteEnabled: false,
      depthCompare: "less",
      stencilFront: { compare: "always", failOp: "keep", depthFailOp: "keep", passOp: "increment-wrap" },
      stencilBack: { compare: "always", failOp: "keep", depthFailOp: "keep", passOp: "decrement-wrap" },
      stencilReadMask: 255,
      stencilWriteMask: 255
    }
  });
  const boxCapPipeline = device.createRenderPipeline({
    label: "box-cap",
    layout: pipelineLayout,
    vertex: { module: shaderModule, entryPoint: "vs_box" },
    fragment: { module: shaderModule, entryPoint: "fs_box", targets: [{ format }] },
    primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
    depthStencil: {
      format: "depth24plus-stencil8",
      depthWriteEnabled: true,
      depthCompare: "always",
      stencilFront: { compare: "not-equal", failOp: "keep", depthFailOp: "keep", passOp: "keep" },
      stencilBack: { compare: "not-equal", failOp: "keep", depthFailOp: "keep", passOp: "keep" },
      stencilReadMask: 255,
      stencilWriteMask: 0
    }
  });
  const shadedPipeline = device.createRenderPipeline({
    label: "shaded",
    layout: pipelineLayout,
    vertex: { module: shaderModule, entryPoint: "vs_main" },
    fragment: { module: shaderModule, entryPoint: "fs_shaded", targets: [{ format }] },
    primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
    depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "less" }
  });
  const pickPipeline = device.createRenderPipeline({
    label: "pick",
    layout: pipelineLayout,
    vertex: { module: shaderModule, entryPoint: "vs_main" },
    fragment: { module: shaderModule, entryPoint: "fs_pick", targets: [{ format: "rgba8unorm" }] },
    primitive: { topology: "triangle-list", cullMode: "none", frontFace: "ccw" },
    depthStencil: { format: "depth24plus", depthWriteEnabled: true, depthCompare: "less" }
  });
  const uniformBuffer = device.createBuffer({
    label: "openbim-uniforms",
    size: UNIFORM_BYTES,
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST
  });
  const uniformData = new Float32Array(UNIFORM_BYTES / 4);
  const viewProjView = uniformData.subarray(0, 16);
  const pickReadbackBuffer = device.createBuffer({
    label: "openbim-pick-readback",
    size: READBACK_BYTES_PER_ROW,
    usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ
  });
  let posBuf = null;
  let normBuf = null;
  let idxBuf = null;
  let triBuf = null;
  let bindGroup = null;
  let drawVertexCount = 0;
  let uploadedGeneration = -1;
  let dsTex = null;
  let dsW = 0;
  let dsH = 0;
  let presentTex = null;
  let presentReadback = null;
  let presentBytesPerRow = 0;
  let presentPixels = null;
  let presentW = 0;
  let presentH = 0;
  let pickTex = null;
  let pickDepthTex = null;
  let pickW = 0;
  let pickH = 0;
  let camera = defaultCamera();
  let sectionBox = null;
  const timer = new FrameTimer();
  let dirty = true;
  let rafId = 0;
  let presenting = false;
  let disposed = false;
  let pickChain = Promise.resolve();
  function destroyGeometryBuffers() {
    posBuf?.destroy();
    normBuf?.destroy();
    idxBuf?.destroy();
    triBuf?.destroy();
    posBuf = normBuf = idxBuf = triBuf = null;
    bindGroup = null;
  }
  function uploadGeometry() {
    destroyGeometryBuffers();
    const positions = model.positions();
    const normals = model.normals();
    const indices = model.indices();
    const triEntity = model.triangleEntity();
    posBuf = createStorageBuffer(device, positions, "positions");
    normBuf = createStorageBuffer(device, normals, "normals");
    idxBuf = createStorageBuffer(device, indices, "indices");
    triBuf = createStorageBuffer(device, triEntity, "triEntity");
    bindGroup = device.createBindGroup({
      layout: bindGroupLayout,
      entries: [
        { binding: 0, resource: { buffer: uniformBuffer } },
        { binding: 1, resource: { buffer: posBuf } },
        { binding: 2, resource: { buffer: normBuf } },
        { binding: 3, resource: { buffer: idxBuf } },
        { binding: 4, resource: { buffer: triBuf } }
      ]
    });
    drawVertexCount = Math.min(triEntity.length * 3, indices.length);
    uploadedGeneration = model.generation();
  }
  function ensureDepthStencil(w, h) {
    if (dsTex && dsW === w && dsH === h) return dsTex;
    dsTex?.destroy();
    dsW = w;
    dsH = h;
    dsTex = device.createTexture({
      size: [w, h],
      format: "depth24plus-stencil8",
      usage: GPUTextureUsage.RENDER_ATTACHMENT
    });
    return dsTex;
  }
  function ensurePresentTargets(w, h) {
    if (presentTex && presentReadback && presentPixels && presentW === w && presentH === h) {
      return {
        texture: presentTex,
        readback: presentReadback,
        bytesPerRow: presentBytesPerRow,
        pixels: presentPixels
      };
    }
    presentTex?.destroy();
    presentReadback?.destroy();
    presentW = w;
    presentH = h;
    presentBytesPerRow = alignBytesPerRow(w);
    presentTex = device.createTexture({
      size: [w, h],
      format: "rgba8unorm",
      usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC
    });
    presentReadback = device.createBuffer({
      size: presentBytesPerRow * h,
      usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ
    });
    presentPixels = new Uint8ClampedArray(new ArrayBuffer(w * h * 4));
    return {
      texture: presentTex,
      readback: presentReadback,
      bytesPerRow: presentBytesPerRow,
      pixels: presentPixels
    };
  }
  function ensurePickTargets(w, h) {
    if (pickTex && pickDepthTex && pickW === w && pickH === h) {
      return { color: pickTex, depth: pickDepthTex };
    }
    pickTex?.destroy();
    pickDepthTex?.destroy();
    pickW = w;
    pickH = h;
    pickTex = device.createTexture({
      size: [w, h],
      format: "rgba8unorm",
      usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC
    });
    pickDepthTex = device.createTexture({
      size: [w, h],
      format: "depth24plus",
      usage: GPUTextureUsage.RENDER_ATTACHMENT
    });
    return { color: pickTex, depth: pickDepthTex };
  }
  function writeUniforms(w, h) {
    computeViewProj(camera, w, h, true, viewProjView);
    if (sectionBox !== null) {
      uniformData[16] = sectionBox.min[0];
      uniformData[17] = sectionBox.min[1];
      uniformData[18] = sectionBox.min[2];
      uniformData[19] = 1;
      uniformData[20] = sectionBox.max[0];
      uniformData[21] = sectionBox.max[1];
      uniformData[22] = sectionBox.max[2];
      uniformData[23] = 0;
    } else {
      uniformData[16] = 0;
      uniformData[17] = 0;
      uniformData[18] = 0;
      uniformData[19] = 0;
      uniformData[20] = 0;
      uniformData[21] = 0;
      uniformData[22] = 0;
      uniformData[23] = 0;
    }
    uniformData[24] = CAP_COLOR[0];
    uniformData[25] = CAP_COLOR[1];
    uniformData[26] = CAP_COLOR[2];
    uniformData[27] = CAP_COLOR[3];
    device.queue.writeBuffer(uniformBuffer, 0, uniformData.buffer, uniformData.byteOffset, UNIFORM_BYTES);
  }
  function encodeScene(encoder, colorView, dsView) {
    const clearValue = { r: BG_COLOR[0], g: BG_COLOR[1], b: BG_COLOR[2], a: BG_COLOR[3] };
    if (drawVertexCount === 0 || !bindGroup) {
      const pass2 = encoder.beginRenderPass({
        colorAttachments: [{ view: colorView, clearValue, loadOp: "clear", storeOp: "store" }],
        depthStencilAttachment: {
          view: dsView,
          depthClearValue: 1,
          depthLoadOp: "clear",
          depthStoreOp: "discard",
          stencilClearValue: 0,
          stencilLoadOp: "clear",
          stencilStoreOp: "discard"
        }
      });
      pass2.end();
      return;
    }
    if (sectionBox !== null && !isPointInsideBox(camera.eye, sectionBox)) {
      const stencilPass = encoder.beginRenderPass({
        colorAttachments: [{ view: colorView, clearValue, loadOp: "clear", storeOp: "store" }],
        depthStencilAttachment: {
          view: dsView,
          depthClearValue: 1,
          depthLoadOp: "clear",
          depthStoreOp: "store",
          stencilClearValue: 0,
          stencilLoadOp: "clear",
          stencilStoreOp: "store"
        }
      });
      stencilPass.setBindGroup(0, bindGroup);
      stencilPass.setPipeline(boxDepthPipeline);
      stencilPass.draw(36);
      stencilPass.setPipeline(stencilCountPipeline);
      stencilPass.draw(drawVertexCount);
      stencilPass.end();
      const mainPass = encoder.beginRenderPass({
        colorAttachments: [{ view: colorView, loadOp: "load", storeOp: "store" }],
        depthStencilAttachment: {
          view: dsView,
          depthClearValue: 1,
          depthLoadOp: "clear",
          depthStoreOp: "discard",
          stencilLoadOp: "load",
          stencilStoreOp: "discard"
        }
      });
      mainPass.setBindGroup(0, bindGroup);
      mainPass.setStencilReference(0);
      mainPass.setPipeline(boxCapPipeline);
      mainPass.draw(36);
      mainPass.setPipeline(shadedPipeline);
      mainPass.draw(drawVertexCount);
      mainPass.end();
      return;
    }
    const pass = encoder.beginRenderPass({
      colorAttachments: [{ view: colorView, clearValue, loadOp: "clear", storeOp: "store" }],
      depthStencilAttachment: {
        view: dsView,
        depthClearValue: 1,
        depthLoadOp: "clear",
        depthStoreOp: "discard",
        stencilClearValue: 0,
        stencilLoadOp: "clear",
        stencilStoreOp: "discard"
      }
    });
    pass.setBindGroup(0, bindGroup);
    pass.setPipeline(shadedPipeline);
    pass.draw(drawVertexCount);
    pass.end();
  }
  function renderFrame() {
    if (disposed) return;
    if (useOffscreenPresent && presenting) {
      return;
    }
    const t0 = performance.now();
    dirty = false;
    if (model.generation() !== uploadedGeneration) {
      uploadGeometry();
    }
    const w = canvas.width;
    const h = canvas.height;
    if (w <= 0 || h <= 0) return;
    const dsView = ensureDepthStencil(w, h).createView();
    writeUniforms(w, h);
    if (gpuCtx) {
      const colorView = gpuCtx.getCurrentTexture().createView();
      const encoder2 = device.createCommandEncoder();
      encodeScene(encoder2, colorView, dsView);
      device.queue.submit([encoder2.finish()]);
      timer.record(performance.now() - t0);
      return;
    }
    presenting = true;
    const target = ensurePresentTargets(w, h);
    const encoder = device.createCommandEncoder();
    encodeScene(encoder, target.texture.createView(), dsView);
    encoder.copyTextureToBuffer(
      { texture: target.texture },
      { buffer: target.readback, bytesPerRow: target.bytesPerRow },
      { width: w, height: h }
    );
    device.queue.submit([encoder.finish()]);
    const rowBytes = w * 4;
    void target.readback.mapAsync(GPUMapMode.READ).then(() => {
      if (disposed) return;
      const mapped = new Uint8Array(target.readback.getMappedRange());
      for (let y = 0; y < h; y++) {
        const srcStart = y * target.bytesPerRow;
        target.pixels.set(mapped.subarray(srcStart, srcStart + rowBytes), y * rowBytes);
      }
      target.readback.unmap();
      ctx2d.putImageData(new ImageData(target.pixels, w, h), 0, 0);
      timer.record(performance.now() - t0);
    }).catch(() => {
    }).finally(() => {
      presenting = false;
      if (dirty && !disposed) {
        scheduleRender();
      }
    });
  }
  function scheduleRender() {
    dirty = true;
    if (rafId !== 0 || disposed) return;
    rafId = requestAnimationFrame(() => {
      rafId = 0;
      if (dirty && !disposed) {
        renderFrame();
      }
    });
  }
  async function doPick(x, y) {
    if (disposed) return null;
    if (model.generation() !== uploadedGeneration) {
      uploadGeometry();
    }
    const w = canvas.width;
    const h = canvas.height;
    const coords = cssToCanvasPixel(canvas, x, y, false);
    if (!coords || drawVertexCount === 0 || !bindGroup) return null;
    const targets = ensurePickTargets(w, h);
    writeUniforms(w, h);
    const encoder = device.createCommandEncoder();
    const pass = encoder.beginRenderPass({
      colorAttachments: [
        {
          view: targets.color.createView(),
          clearValue: { r: 0, g: 0, b: 0, a: 0 },
          loadOp: "clear",
          storeOp: "store"
        }
      ],
      depthStencilAttachment: {
        view: targets.depth.createView(),
        depthClearValue: 1,
        depthLoadOp: "clear",
        depthStoreOp: "discard"
      }
    });
    pass.setBindGroup(0, bindGroup);
    pass.setPipeline(pickPipeline);
    pass.draw(drawVertexCount);
    pass.end();
    encoder.copyTextureToBuffer(
      { texture: targets.color, origin: { x: coords[0], y: coords[1] } },
      { buffer: pickReadbackBuffer, bytesPerRow: READBACK_BYTES_PER_ROW },
      { width: 1, height: 1 }
    );
    device.queue.submit([encoder.finish()]);
    await pickReadbackBuffer.mapAsync(GPUMapMode.READ);
    const bytes = new Uint8Array(pickReadbackBuffer.getMappedRange(0, 4));
    const id = (bytes[0] ?? 0) | (bytes[1] ?? 0) << 8 | (bytes[2] ?? 0) << 16;
    pickReadbackBuffer.unmap();
    if (id === 0) return null;
    return model.entityName(id - 1) || null;
  }
  uploadGeometry();
  scheduleRender();
  return {
    backend: "webgpu",
    setCamera(eye, target, fovY) {
      camera = {
        eye: [eye[0], eye[1], eye[2]],
        target: [target[0], target[1], target[2]],
        fovY
      };
      scheduleRender();
    },
    setSectionBox(min, max) {
      sectionBox = normalizeSectionBox(min, max);
      scheduleRender();
    },
    pick(x, y) {
      const next = pickChain.then(() => doPick(x, y));
      pickChain = next.catch(() => void 0);
      return next;
    },
    refresh() {
      if (disposed) return;
      if (model.generation() !== uploadedGeneration) {
        uploadGeometry();
      }
      scheduleRender();
    },
    frameStats() {
      return timer.stats();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      if (rafId !== 0) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      destroyGeometryBuffers();
      dsTex?.destroy();
      presentTex?.destroy();
      presentReadback?.destroy();
      pickTex?.destroy();
      pickDepthTex?.destroy();
      uniformBuffer.destroy();
      pickReadbackBuffer.destroy();
      device.destroy();
    }
  };
}

// src/viewport/three.ts
function mountThree(model, THREE) {
  const group = new THREE.Group();
  const positions = model.positions();
  const normals = model.normals();
  const indices = model.indices();
  if (positions.length > 0 && indices.length > 0) {
    const geometry = new THREE.BufferGeometry();
    geometry.setAttribute("position", new THREE.BufferAttribute(positions, 3));
    geometry.setAttribute("normal", new THREE.BufferAttribute(normals, 3));
    geometry.setIndex(new THREE.BufferAttribute(indices, 1));
    const material = new THREE.MeshStandardMaterial({
      color: 9213606,
      roughness: 0.78,
      metalness: 0.05
    });
    const mesh = new THREE.Mesh(geometry, material);
    mesh.name = "openbim-model";
    mesh.frustumCulled = false;
    group.add(mesh);
  }
  return group;
}

// src/viewport/index.ts
function isSoftwareAdapter(adapter) {
  const extended = adapter;
  if (extended.isFallbackAdapter === true) {
    return true;
  }
  const arch = extended.info?.architecture?.toLowerCase() ?? "";
  const desc = extended.info?.description?.toLowerCase() ?? "";
  return arch === "swiftshader" || desc.includes("swiftshader");
}
async function tryRequestAdapter() {
  if (typeof navigator === "undefined" || !navigator.gpu) {
    return null;
  }
  try {
    return await navigator.gpu.requestAdapter();
  } catch {
    return null;
  }
}
async function createViewport(canvas, model, opts) {
  const requested = opts?.backend ?? "auto";
  if (requested === "webgl2") {
    return createWebGL2Viewport(canvas, model);
  }
  if (requested === "webgpu") {
    const adapter2 = await tryRequestAdapter();
    if (!adapter2) {
      throw new Error("WebGPU adapter unavailable");
    }
    return createWebGPUViewport(canvas, model, adapter2, isSoftwareAdapter(adapter2));
  }
  const adapter = await tryRequestAdapter();
  if (adapter && !isSoftwareAdapter(adapter)) {
    try {
      return await createWebGPUViewport(canvas, model, adapter, false);
    } catch {
    }
  }
  return createWebGL2Viewport(canvas, model);
}

// src/sheet/index.ts
function createSheetView(_canvas, _svgOrDrawing, _opts) {
  throw new Error("not implemented until T8.2");
}
export {
  createSheetView,
  createViewport,
  mountThree
};
