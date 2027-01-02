import type {
  BimModel,
  CameraState,
  FrameStats,
  QualityMode,
  RenderStyle,
  SceneBounds,
  SectionBox,
  SunState,
  Vec3,
  Viewport,
  ViewportOptions,
  VisibilityMask,
} from "../types";
import {
  BG_COLOR,
  DEFAULT_MATERIAL_DATA,
  FrameTimer,
  MATERIAL_STRIDE,
  capColorForStyle,
  computeCameraBasis,
  computeLightViewProj,
  computeViewProj,
  cssToCanvasPixel,
  defaultCamera,
  defaultSun,
  extractFrustumPlanes,
  normalizeSectionBox,
  styleToCode,
  sunDirection,
} from "./math";
import {
  type CanonicalSceneData,
  INSTANCE_STRIDE_BYTES,
  type SpatialChunk,
  extractCanonicalScene,
  selectVisibleChunks,
} from "./scene_data";
import { BIM_SHADERS } from "./shaders";
import { solarPositionIso } from "./solar";
import { type ViewportGizmos, mountViewportGizmos } from "./gizmos";

const SHADOW_SIZE = 2048;
const REFINE_DELAY_MS = 100;
const FRAME_UNIFORM_FLOATS = 120; // 480 bytes std140
const COMPOSITE_UNIFORM_FLOATS = 60; // 240 bytes std140

interface FamilyGpuBuffers {
  readonly familyId: number;
  readonly posBuf: WebGLBuffer;
  readonly normBuf: WebGLBuffer;
  readonly matBuf: WebGLBuffer;
  readonly instBuf: WebGLBuffer;
  readonly vaoMain: WebGLVertexArrayObject;
  readonly opaqueVertexCount: number;
  readonly transparentVertexCount: number;
  readonly instanceCount: number;
  readonly chunks: readonly SpatialChunk[];
}

function compileShader(gl: WebGL2RenderingContext, type: number, source: string, label: string): WebGLShader {
  const shader = gl.createShader(type);
  if (!shader) throw new Error(`failed to create WebGL2 shader (${label})`);
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(shader) ?? "unknown compile error";
    gl.deleteShader(shader);
    throw new Error(`WebGL2 shader compile failed (${label}): ${log}`);
  }
  return shader;
}

function linkProgram(
  gl: WebGL2RenderingContext,
  vertSrc: string,
  fragSrc: string,
  label: string,
): WebGLProgram {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vertSrc, `${label}:vs`);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fragSrc, `${label}:fs`);
  const program = gl.createProgram();
  if (!program) {
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    throw new Error(`failed to create WebGL2 program (${label})`);
  }
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(program) ?? "unknown link error";
    gl.deleteProgram(program);
    throw new Error(`WebGL2 program link failed (${label}): ${log}`);
  }
  bindStandardBlocks(gl, program);
  return program;
}

function bindStandardBlocks(gl: WebGL2RenderingContext, program: WebGLProgram): void {
  for (const name of [
    "FrameUniforms_block_0Vertex",
    "FrameUniforms_block_0Fragment",
    "CompositeUniforms_block_0Fragment",
  ]) {
    const idx = gl.getUniformBlockIndex(program, name);
    if (idx !== gl.INVALID_INDEX) {
      gl.uniformBlockBinding(program, idx, 0);
    }
  }
  gl.useProgram(program);
  const b1 = gl.getUniformLocation(program, "_group_0_binding_1_fs");
  if (b1 !== null) gl.uniform1i(b1, 0);
  const b2 = gl.getUniformLocation(program, "_group_0_binding_2_fs");
  if (b2 !== null) gl.uniform1i(b2, 1);
}

function computeViewMatrix(camera: CameraState, out: Float32Array): void {
  const { eye, target } = camera;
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
  const upx = 0, upy = useYUp ? 1 : 0, upz = useYUp ? 0 : 1;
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

  const tx = -(rx * eye[0] + ry * eye[1] + rz * eye[2]);
  const ty = -(ux * eye[0] + uy * eye[1] + uz * eye[2]);
  const tz = fx * eye[0] + fy * eye[1] + fz * eye[2];

  out[0] = rx; out[1] = ux; out[2] = -fx; out[3] = 0;
  out[4] = ry; out[5] = uy; out[6] = -fy; out[7] = 0;
  out[8] = rz; out[9] = uz; out[10] = -fz; out[11] = 0;
  out[12] = tx; out[13] = ty; out[14] = tz; out[15] = 1;
}

function makeSectionCapQuad(
  box: SectionBox,
  axis: 0 | 1 | 2,
  isMax: boolean,
  out: Float32Array,
): void {
  const x0 = box.min[0], y0 = box.min[1], z0 = box.min[2];
  const x1 = box.max[0], y1 = box.max[1], z1 = box.max[2];
  const c = isMax ? box.max[axis] : box.min[axis];
  let pts: number[];
  if (axis === 0) {
    pts = isMax
      ? [c, y0, z0, c, y1, z0, c, y1, z1, c, y0, z0, c, y1, z1, c, y0, z1]
      : [c, y0, z0, c, y1, z1, c, y1, z0, c, y0, z0, c, y0, z1, c, y1, z1];
  } else if (axis === 1) {
    pts = isMax
      ? [x0, c, z0, x0, c, z1, x1, c, z1, x0, c, z0, x1, c, z1, x1, c, z0]
      : [x0, c, z0, x1, c, z1, x0, c, z1, x0, c, z0, x1, c, z0, x1, c, z1];
  } else {
    pts = isMax
      ? [x0, y0, c, x1, y0, c, x1, y1, c, x0, y0, c, x1, y1, c, x0, y1, c]
      : [x0, y0, c, x1, y1, c, x1, y0, c, x0, y0, c, x0, y1, c, x1, y1, c];
  }
  out.set(pts);
}

export function createWebGL2Viewport(
  canvas: HTMLCanvasElement,
  model: BimModel,
  opts?: ViewportOptions,
): Viewport {
  const rawGl = canvas.getContext("webgl2", {
    alpha: false,
    antialias: true,
    depth: true,
    stencil: true,
    preserveDrawingBuffer: true,
    powerPreference: "high-performance",
  });
  if (!rawGl) {
    throw new Error("WebGL2 context unavailable");
  }
  const gl: WebGL2RenderingContext = rawGl;

  const chunkSize = opts?.lod?.chunkSize ?? 24;
  const maxInstancesPerFrame = opts?.lod?.maxInstancesPerFrame ?? 250_000;

  // Single-source GLSL ES 3.00 programs transpiled from crates/bim-shaders via naga.
  const pbrGlsl = BIM_SHADERS.modules.pbr.glsl;
  const pickGlsl = BIM_SHADERS.modules.pick.glsl;
  const shadowGlsl = BIM_SHADERS.modules.shadow.glsl;
  const capGlsl = BIM_SHADERS.modules.cap.glsl;
  const skyGlsl = BIM_SHADERS.modules.sky.glsl;

  const opaqueProgram = linkProgram(gl, pbrGlsl.vs_main!, pbrGlsl.fs_color_only!, "pbr-opaque");
  const glassProgram = linkProgram(gl, pbrGlsl.vs_main!, pbrGlsl.fs_glass!, "pbr-glass");
  const pickProgram = linkProgram(gl, pickGlsl.vs_pick!, pickGlsl.fs_pick!, "pick");
  const shadowProgram = linkProgram(gl, shadowGlsl.vs_shadow!, shadowGlsl.fs_shadow!, "shadow");
  const stencilProgram = linkProgram(gl, capGlsl.vs_stencil!, capGlsl.fs_stencil!, "cap-stencil");
  const capProgram = linkProgram(gl, capGlsl.vs_cap!, capGlsl.fs_cap!, "cap-quad");
  const skyProgram = linkProgram(gl, skyGlsl.vs_full!, skyGlsl.fs_sky!, "sky");

  // Uniform buffers shared across all programs at binding 0.
  const frameUbo = gl.createBuffer()!;
  const frameData = new Float32Array(FRAME_UNIFORM_FLOATS);
  gl.bindBuffer(gl.UNIFORM_BUFFER, frameUbo);
  gl.bufferData(gl.UNIFORM_BUFFER, frameData.byteLength, gl.DYNAMIC_DRAW);

  const compUbo = gl.createBuffer()!;
  const compData = new Float32Array(COMPOSITE_UNIFORM_FLOATS);
  gl.bindBuffer(gl.UNIFORM_BUFFER, compUbo);
  gl.bufferData(gl.UNIFORM_BUFFER, compData.byteLength, gl.DYNAMIC_DRAW);

  // Materials texture: 3 × matCount RGBA32F NEAREST (col 0 = base_color, col 1 = pbr, col 2 = tex).
  const materialsTex = gl.createTexture()!;
  gl.bindTexture(gl.TEXTURE_2D, materialsTex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);

  // Dummy viewport-sized texture supplying textureSize() to sky::fs_sky.
  const skyDimsTex = gl.createTexture()!;
  let skyTexW = 0;
  let skyTexH = 0;
  gl.bindTexture(gl.TEXTURE_2D, skyDimsTex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);

  // Shadow depth texture (always valid sampler2DShadow for WebGL2 completeness).
  const shadowTex = gl.createTexture()!;
  gl.bindTexture(gl.TEXTURE_2D, shadowTex);
  gl.texImage2D(
    gl.TEXTURE_2D,
    0,
    gl.DEPTH_COMPONENT32F,
    SHADOW_SIZE,
    SHADOW_SIZE,
    0,
    gl.DEPTH_COMPONENT,
    gl.FLOAT,
    null,
  );
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_FUNC, gl.LEQUAL);

  const shadowFbo = gl.createFramebuffer()!;
  gl.bindFramebuffer(gl.FRAMEBUFFER, shadowFbo);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, shadowTex, 0);
  gl.drawBuffers([gl.NONE]);
  gl.readBuffer(gl.NONE);
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);

  // Pick offscreen RGBA8UI framebuffer for exact 24-bit entity IDs.
  const pickFbo = gl.createFramebuffer()!;
  const pickTex = gl.createTexture()!;
  const pickDepth = gl.createRenderbuffer()!;
  let pickW = 0;
  let pickH = 0;
  const pickPixel = new Uint8Array(4);

  // Empty VAO for fullscreen sky triangle.
  const skyVao = gl.createVertexArray()!;

  // Cap quad VBO + VAO.
  const capQuadBuf = gl.createBuffer()!;
  const capQuadVerts = new Float32Array(18);
  const capVao = gl.createVertexArray()!;
  gl.bindVertexArray(capVao);
  gl.bindBuffer(gl.ARRAY_BUFFER, capQuadBuf);
  gl.bufferData(gl.ARRAY_BUFFER, capQuadVerts.byteLength, gl.DYNAMIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
  gl.bindVertexArray(null);

  const timer = new FrameTimer();
  let camera: CameraState = defaultCamera();
  let sectionBox: SectionBox | null = null;
  let quality: QualityMode = "interactive";
  let effectiveTier: QualityMode = "interactive";
  let sun: SunState = defaultSun();
  let style: RenderStyle = "realistic";
  let lastGeneration = -1;
  let shadowDirty = true;
  let renderPending = false;
  let disposed = false;
  let refineTimer: ReturnType<typeof setTimeout> | null = null;

  const viewProj = new Float32Array(16);
  const viewMat = new Float32Array(16);
  const lightViewProj = new Float32Array(16);
  const frustumPlanes = new Float32Array(24);

  let familyBuffers: FamilyGpuBuffers[] = [];
  let allChunks: SpatialChunk[] = [];
  let sceneBounds: SceneBounds = {
    minX: -5, minY: -5, minZ: 0, maxX: 5, maxY: 5, maxZ: 5, cx: 0, cy: 0, cz: 2.5, radius: 10,
  };
  let hasSiteTerrain = false;
  let terrainFade: readonly [number, number, number, number] = [0, 0, 0, 0];
  let hasTransmissive = false;
  let gizmos: ViewportGizmos | null = null;

  function freeFamilyBuffers(): void {
    for (const fb of familyBuffers) {
      gl.deleteBuffer(fb.posBuf);
      gl.deleteBuffer(fb.normBuf);
      gl.deleteBuffer(fb.matBuf);
      gl.deleteBuffer(fb.instBuf);
      gl.deleteVertexArray(fb.vaoMain);
    }
    familyBuffers = [];
    allChunks = [];
  }

  function uploadMaterials(matTable: Float32Array): void {
    const src = matTable.length >= MATERIAL_STRIDE ? matTable : DEFAULT_MATERIAL_DATA;
    const matCount = Math.max(1, Math.floor(src.length / MATERIAL_STRIDE));
    const texData = new Float32Array(matCount * 3 * 4);
    for (let m = 0; m < matCount; m++) {
      const s = m * MATERIAL_STRIDE;
      const d = m * 12;
      for (let k = 0; k < 12; k++) {
        texData[d + k] = src[s + k] ?? 0;
      }
    }
    gl.bindTexture(gl.TEXTURE_2D, materialsTex);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA32F, 3, matCount, 0, gl.RGBA, gl.FLOAT, texData);
  }

  function uploadScene(data: CanonicalSceneData): void {
    freeFamilyBuffers();
    uploadMaterials(data.materials);

    sceneBounds = data.bounds;
    hasSiteTerrain = data.hasSiteTerrain;
    terrainFade = data.terrainFade;
    hasTransmissive = data.hasTransmissive;

    const nextBuffers: FamilyGpuBuffers[] = [];
    const nextChunks: SpatialChunk[] = [];
    for (const fData of data.families) {
      const fam = fData.family;
      if (fam.vertexCount === 0 || fData.instanceCount === 0) continue;

      const posBuf = gl.createBuffer()!;
      gl.bindBuffer(gl.ARRAY_BUFFER, posBuf);
      gl.bufferData(gl.ARRAY_BUFFER, fam.positions, gl.STATIC_DRAW);

      const normBuf = gl.createBuffer()!;
      gl.bindBuffer(gl.ARRAY_BUFFER, normBuf);
      gl.bufferData(gl.ARRAY_BUFFER, fam.normals, gl.STATIC_DRAW);

      const matBuf = gl.createBuffer()!;
      gl.bindBuffer(gl.ARRAY_BUFFER, matBuf);
      gl.bufferData(gl.ARRAY_BUFFER, fam.matIds, gl.STATIC_DRAW);

      const instBuf = gl.createBuffer()!;
      gl.bindBuffer(gl.ARRAY_BUFFER, instBuf);
      gl.bufferData(gl.ARRAY_BUFFER, fData.instanceData, gl.STATIC_DRAW);

      const vaoMain = gl.createVertexArray()!;
      gl.bindVertexArray(vaoMain);

      gl.bindBuffer(gl.ARRAY_BUFFER, posBuf);
      gl.enableVertexAttribArray(0);
      gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, normBuf);
      gl.enableVertexAttribArray(1);
      gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, matBuf);
      gl.enableVertexAttribArray(2);
      gl.vertexAttribIPointer(2, 1, gl.UNSIGNED_INT, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, instBuf);
      for (let c = 0; c < 4; c++) {
        gl.enableVertexAttribArray(3 + c);
        gl.vertexAttribPointer(3 + c, 4, gl.FLOAT, false, INSTANCE_STRIDE_BYTES, c * 16);
        gl.vertexAttribDivisor(3 + c, 1);
      }
      gl.enableVertexAttribArray(7);
      gl.vertexAttribIPointer(7, 1, gl.UNSIGNED_INT, INSTANCE_STRIDE_BYTES, 64);
      gl.vertexAttribDivisor(7, 1);

      gl.enableVertexAttribArray(8);
      gl.vertexAttribIPointer(8, 1, gl.UNSIGNED_INT, INSTANCE_STRIDE_BYTES, 68);
      gl.vertexAttribDivisor(8, 1);

      gl.bindVertexArray(null);

      nextBuffers.push({
        familyId: fam.familyId,
        posBuf,
        normBuf,
        matBuf,
        instBuf,
        vaoMain,
        opaqueVertexCount: fam.opaqueVertexCount,
        transparentVertexCount: fam.transparentVertexCount,
        instanceCount: fData.instanceCount,
        chunks: fData.chunks,
      });
      for (const ch of fData.chunks) {
        nextChunks.push(ch);
      }
    }
    familyBuffers = nextBuffers;
    allChunks = nextChunks;
    lastGeneration = model.generation();
    shadowDirty = true;
    gizmos?.sync();
  }

  function ensureSkyDimsTex(w: number, h: number): void {
    if (skyTexW === w && skyTexH === h) return;
    skyTexW = w;
    skyTexH = h;
    gl.bindTexture(gl.TEXTURE_2D, skyDimsTex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
  }

  function ensurePickTarget(w: number, h: number): void {
    if (pickW === w && pickH === h) return;
    pickW = w;
    pickH = h;
    gl.bindTexture(gl.TEXTURE_2D, pickTex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8UI, w, h, 0, gl.RGBA_INTEGER, gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);

    gl.bindRenderbuffer(gl.RENDERBUFFER, pickDepth);
    gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, w, h);

    gl.bindFramebuffer(gl.FRAMEBUFFER, pickFbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, pickTex, 0);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, pickDepth);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  function syncFrameUniforms(w: number, h: number, tier: QualityMode): void {
    const sDir = sunDirection(sun.azimuthDeg, sun.elevationDeg);
    computeViewProj(camera, w, h, false, viewProj);
    computeViewMatrix(camera, viewMat);
    computeLightViewProj(sceneBounds, sDir, false, lightViewProj);
    extractFrustumPlanes(viewProj, frustumPlanes);

    frameData.fill(0);
    frameData.set(viewProj, 0);
    frameData.set(viewMat, 16);
    frameData.set(lightViewProj, 32);

    frameData[48] = camera.eye[0];
    frameData[49] = camera.eye[1];
    frameData[50] = camera.eye[2];
    frameData[51] = 1.0;

    frameData[52] = sDir[0];
    frameData[53] = sDir[1];
    frameData[54] = sDir[2];
    frameData[55] = tier === "presentation" ? 1.0 : 0.0;

    if (sectionBox) {
      frameData[56] = sectionBox.min[0];
      frameData[57] = sectionBox.min[1];
      frameData[58] = sectionBox.min[2];
      frameData[59] = 1.0;
      frameData[60] = sectionBox.max[0];
      frameData[61] = sectionBox.max[1];
      frameData[62] = sectionBox.max[2];
      frameData[63] = 1.0;
    }

    const cap = capColorForStyle(style);
    frameData[68] = cap[0];
    frameData[69] = cap[1];
    frameData[70] = cap[2];
    frameData[71] = cap[3];

    frameData[72] = BG_COLOR[0];
    frameData[73] = BG_COLOR[1];
    frameData[74] = BG_COLOR[2];
    frameData[75] = BG_COLOR[3];

    frameData[76] = styleToCode(style);
    frameData[77] = tier === "presentation" ? 1.0 : 0.0;
    frameData[78] = 1.0 / SHADOW_SIZE;
    frameData[79] = hasSiteTerrain ? 1.0 : 0.0;

    frameData[80] = terrainFade[0];
    frameData[81] = terrainFade[1];
    frameData[82] = terrainFade[2];
    frameData[83] = terrainFade[3];

    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, frameData);
  }

  function bindChunkInstances(fb: FamilyGpuBuffers, startInstance: number): void {
    const byteOff = startInstance * INSTANCE_STRIDE_BYTES;
    gl.bindBuffer(gl.ARRAY_BUFFER, fb.instBuf);
    for (let c = 0; c < 4; c++) {
      gl.vertexAttribPointer(3 + c, 4, gl.FLOAT, false, INSTANCE_STRIDE_BYTES, byteOff + c * 16);
    }
    gl.vertexAttribIPointer(7, 1, gl.UNSIGNED_INT, INSTANCE_STRIDE_BYTES, byteOff + 64);
    gl.vertexAttribIPointer(8, 1, gl.UNSIGNED_INT, INSTANCE_STRIDE_BYTES, byteOff + 68);
  }

  function renderShadowPass(): void {
    gl.bindFramebuffer(gl.FRAMEBUFFER, shadowFbo);
    gl.viewport(0, 0, SHADOW_SIZE, SHADOW_SIZE);
    gl.enable(gl.DEPTH_TEST);
    gl.depthMask(true);
    gl.disable(gl.CULL_FACE);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.useProgram(shadowProgram);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);

    for (const fb of familyBuffers) {
      if (fb.opaqueVertexCount === 0) continue;
      gl.bindVertexArray(fb.vaoMain);
      bindChunkInstances(fb, 0);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, fb.opaqueVertexCount, fb.instanceCount);
    }
    gl.bindVertexArray(null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    shadowDirty = false;
  }

  function renderSkyPass(w: number, h: number): void {
    ensureSkyDimsTex(w, h);
    const basis = computeCameraBasis(camera, w, h);
    const sDir = sunDirection(sun.azimuthDeg, sun.elevationDeg);
    compData.fill(0);
    compData[32] = basis.fwd[0];
    compData[33] = basis.fwd[1];
    compData[34] = basis.fwd[2];
    compData[35] = basis.tanHalfFov;
    compData[36] = basis.right[0];
    compData[37] = basis.right[1];
    compData[38] = basis.right[2];
    compData[39] = basis.aspect;
    // Invert cam_up because WebGL2 gl_FragCoord.y runs bottom-up while WGSL runs top-down.
    compData[40] = -basis.up[0];
    compData[41] = -basis.up[1];
    compData[42] = -basis.up[2];
    compData[43] = 0;
    compData[52] = 0;
    compData[53] = styleToCode(style);
    compData[54] = effectiveTier === "presentation" ? 1 : 0;
    compData[55] = hasSiteTerrain ? 1 : 0;
    compData[56] = sDir[0];
    compData[57] = sDir[1];
    compData[58] = sDir[2];

    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, compUbo);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, compData);

    gl.useProgram(skyProgram);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, skyDimsTex);
    gl.disable(gl.DEPTH_TEST);
    gl.depthMask(false);
    gl.disable(gl.CULL_FACE);
    gl.bindVertexArray(skyVao);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.bindVertexArray(null);
  }

  function renderSectionCaps(fbMap: Map<number, FamilyGpuBuffers>): void {
    if (!sectionBox) return;
    const planes: { axis: 0 | 1 | 2; isMax: boolean; n: [number, number, number, number] }[] = [
      { axis: 0, isMax: false, n: [-1, 0, 0, -sectionBox.min[0]] },
      { axis: 0, isMax: true, n: [1, 0, 0, sectionBox.max[0]] },
      { axis: 1, isMax: false, n: [0, -1, 0, -sectionBox.min[1]] },
      { axis: 1, isMax: true, n: [0, 1, 0, sectionBox.max[1]] },
      { axis: 2, isMax: false, n: [0, 0, -1, -sectionBox.min[2]] },
      { axis: 2, isMax: true, n: [0, 0, 1, sectionBox.max[2]] },
    ];

    gl.enable(gl.STENCIL_TEST);
    for (const p of planes) {
      // Update clip_plane uniform in FrameUniforms (offset 256 bytes = 64 floats).
      frameData[64] = p.n[0];
      frameData[65] = p.n[1];
      frameData[66] = p.n[2];
      frameData[67] = p.n[3];
      gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);
      gl.bufferSubData(gl.UNIFORM_BUFFER, 256, frameData.subarray(64, 68));

      gl.clearStencil(0);
      gl.clear(gl.STENCIL_BUFFER_BIT);
      gl.colorMask(false, false, false, false);
      gl.depthMask(false);
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LESS);
      gl.disable(gl.CULL_FACE);
      gl.stencilFunc(gl.ALWAYS, 0, 0xff);
      gl.stencilOpSeparate(gl.FRONT, gl.KEEP, gl.KEEP, gl.INCR_WRAP);
      gl.stencilOpSeparate(gl.BACK, gl.KEEP, gl.KEEP, gl.DECR_WRAP);
      gl.stencilMask(0xff);

      gl.useProgram(stencilProgram);
      for (const fb of fbMap.values()) {
        if (fb.opaqueVertexCount === 0) continue;
        gl.bindVertexArray(fb.vaoMain);
        bindChunkInstances(fb, 0);
        gl.drawArraysInstanced(gl.TRIANGLES, 0, fb.opaqueVertexCount, fb.instanceCount);
      }

      // Draw material-neutral cap quad where stencil parity != 0.
      gl.colorMask(true, true, true, true);
      gl.depthMask(true);
      gl.depthFunc(gl.LEQUAL);
      gl.stencilFunc(gl.NOTEQUAL, 0, 0xff);
      gl.stencilOp(gl.KEEP, gl.KEEP, gl.KEEP);
      gl.stencilMask(0x00);

      makeSectionCapQuad(sectionBox, p.axis, p.isMax, capQuadVerts);
      gl.bindBuffer(gl.ARRAY_BUFFER, capQuadBuf);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, capQuadVerts);
      gl.useProgram(capProgram);
      gl.bindVertexArray(capVao);
      gl.drawArrays(gl.TRIANGLES, 0, 6);
    }
    gl.stencilMask(0xff);
    gl.disable(gl.STENCIL_TEST);
    gl.bindVertexArray(null);
  }

  function renderFrame(): void {
    if (disposed) return;
    if (model.generation() !== lastGeneration) {
      uploadScene(extractCanonicalScene(model, chunkSize));
    }

    const t0 = performance.now();
    const w = Math.max(1, canvas.width);
    const h = Math.max(1, canvas.height);
    const tier = effectiveTier;

    syncFrameUniforms(w, h, tier);

    if (tier === "presentation" && shadowDirty) {
      renderShadowPass();
      // Restore binding 0 FrameUniforms after shadow pass.
      gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);
    }

    const visibleChunks = selectVisibleChunks(
      allChunks,
      frustumPlanes,
      camera.eye,
      maxInstancesPerFrame,
    );
    const fbMap = new Map<number, FamilyGpuBuffers>();
    for (const fb of familyBuffers) fbMap.set(fb.familyId, fb);

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, w, h);
    gl.clearColor(BG_COLOR[0], BG_COLOR[1], BG_COLOR[2], 1.0);
    gl.clearDepth(1.0);
    gl.clearStencil(0);
    gl.colorMask(true, true, true, true);
    gl.depthMask(true);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT | gl.STENCIL_BUFFER_BIT);

    renderSkyPass(w, h);

    // Opaque PBR pass from canonical instanced family chunks.
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);
    gl.useProgram(opaqueProgram);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, materialsTex);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, shadowTex);
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LESS);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    gl.disable(gl.CULL_FACE);

    for (const ch of visibleChunks) {
      const fb = fbMap.get(ch.familyId);
      if (!fb || fb.opaqueVertexCount === 0) continue;
      gl.bindVertexArray(fb.vaoMain);
      bindChunkInstances(fb, ch.start);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, fb.opaqueVertexCount, ch.count);
    }

    // Section-box stencil caps.
    if (sectionBox && tier === "presentation") {
      renderSectionCaps(fbMap);
    }

    // Sorted alpha-blended transmissive glass pass.
    if (hasTransmissive) {
      gl.useProgram(glassProgram);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, materialsTex);
      gl.enable(gl.BLEND);
      gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      gl.depthMask(false);
      gl.disable(gl.CULL_FACE);

      for (const ch of visibleChunks) {
        const fb = fbMap.get(ch.familyId);
        if (!fb || fb.transparentVertexCount === 0) continue;
        gl.bindVertexArray(fb.vaoMain);
        bindChunkInstances(fb, ch.start);
        gl.drawArraysInstanced(
          gl.TRIANGLES,
          fb.opaqueVertexCount,
          fb.transparentVertexCount,
          ch.count,
        );
      }
      gl.depthMask(true);
      gl.disable(gl.BLEND);
    }

    gl.bindVertexArray(null);
    gl.finish();
    timer.record(performance.now() - t0);
    gizmos?.sync();
  }

  function scheduleRender(): void {
    if (disposed || renderPending) return;
    renderPending = true;
    const run = (): void => {
      renderPending = false;
      renderFrame();
    };
    if (typeof requestAnimationFrame === "function") {
      requestAnimationFrame(run);
    } else {
      setTimeout(run, 0);
    }
  }

  function scheduleRefine(): void {
    if (refineTimer !== null) {
      clearTimeout(refineTimer);
      refineTimer = null;
    }
    if (quality === "presentation") {
      effectiveTier = "interactive";
      refineTimer = setTimeout(() => {
        refineTimer = null;
        if (!disposed && quality === "presentation") {
          effectiveTier = "presentation";
          renderFrame();
        }
      }, REFINE_DELAY_MS);
    }
  }

  uploadScene(extractCanonicalScene(model, chunkSize));
  renderFrame();

  const api: Viewport = {
    backend: "webgl2",

    setCamera(eye: Vec3, target: Vec3, fovY: number): void {
      camera = {
        eye: [eye[0], eye[1], eye[2]],
        target: [target[0], target[1], target[2]],
        fovY,
      };
      scheduleRefine();
      scheduleRender();
    },

    setSectionBox(min: Vec3, max: Vec3 | null): void {
      sectionBox = normalizeSectionBox(min, max);
      shadowDirty = true;
      gizmos?.sync();
      scheduleRender();
    },

    setQuality(mode: QualityMode): void {
      quality = mode;
      effectiveTier = mode;
      if (refineTimer !== null) {
        clearTimeout(refineTimer);
        refineTimer = null;
      }
      shadowDirty = true;
      scheduleRender();
    },

    setSun(azimuthDeg: number, elevationDeg: number): void {
      sun = { azimuthDeg, elevationDeg };
      shadowDirty = true;
      scheduleRender();
    },

    setDateTime(iso: string): void {
      let az: number;
      let el: number;
      if (typeof model.solarPosition === "function") {
        const parsed = JSON.parse(model.solarPosition(iso)) as {
          azimuthDeg: number;
          elevationDeg: number;
        };
        az = parsed.azimuthDeg;
        el = parsed.elevationDeg;
      } else {
        const angles = solarPositionIso(iso, 0, 0, 0);
        az = angles.azimuthModelDeg;
        el = angles.elevationDeg;
      }
      sun = { azimuthDeg: az, elevationDeg: el };
      shadowDirty = true;
      scheduleRender();
    },

    setPhase(phaseId: string | null, optionId: string | null): void {
      if (typeof model.setPhase === "function") {
        model.setPhase(phaseId, optionId);
      }
      uploadScene(extractCanonicalScene(model, chunkSize));
      renderFrame();
    },

    setStyle(nextStyle: RenderStyle): void {
      style = nextStyle;
      scheduleRender();
    },

    setVisibility(mask: VisibilityMask): void {
      if (typeof model.setVisibility === "function") {
        model.setVisibility(JSON.stringify(mask));
      }
      uploadScene(extractCanonicalScene(model, chunkSize));
      renderFrame();
    },

    async pick(x: number, y: number): Promise<string | null> {
      if (disposed) return null;
      if (model.generation() !== lastGeneration) {
        uploadScene(extractCanonicalScene(model, chunkSize));
      }
      const w = Math.max(1, canvas.width);
      const h = Math.max(1, canvas.height);
      const pxCoord = cssToCanvasPixel(canvas, x, y, true);
      if (!pxCoord) return null;

      ensurePickTarget(w, h);
      syncFrameUniforms(w, h, effectiveTier);

      gl.bindFramebuffer(gl.FRAMEBUFFER, pickFbo);
      gl.viewport(0, 0, w, h);
      gl.clearBufferuiv(gl.COLOR, 0, new Uint32Array([0, 0, 0, 0]));
      gl.clearDepth(1.0);
      gl.clear(gl.DEPTH_BUFFER_BIT);
      gl.enable(gl.DEPTH_TEST);
      gl.depthMask(true);
      gl.disable(gl.BLEND);
      gl.disable(gl.CULL_FACE);

      gl.useProgram(pickProgram);
      gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);
      for (const fb of familyBuffers) {
        if (fb.opaqueVertexCount + fb.transparentVertexCount === 0) continue;
        gl.bindVertexArray(fb.vaoMain);
        bindChunkInstances(fb, 0);
        gl.drawArraysInstanced(
          gl.TRIANGLES,
          0,
          fb.opaqueVertexCount + fb.transparentVertexCount,
          fb.instanceCount,
        );
      }
      gl.readPixels(pxCoord[0], pxCoord[1], 1, 1, gl.RGBA_INTEGER, gl.UNSIGNED_BYTE, pickPixel);
      gl.bindVertexArray(null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);

      const idVal = pickPixel[0]! | (pickPixel[1]! << 8) | (pickPixel[2]! << 16);
      if (idVal === 0) return null;
      const name = model.entityName(idVal - 1);
      return name || null;
    },

    refresh(): void {
      uploadScene(extractCanonicalScene(model, chunkSize));
      renderFrame();
    },

    frameStats(): FrameStats {
      return timer.stats();
    },

    dispose(): void {
      if (disposed) return;
      disposed = true;
      if (refineTimer !== null) {
        clearTimeout(refineTimer);
        refineTimer = null;
      }
      gizmos?.dispose();
      freeFamilyBuffers();
      gl.deleteBuffer(frameUbo);
      gl.deleteBuffer(compUbo);
      gl.deleteBuffer(capQuadBuf);
      gl.deleteVertexArray(skyVao);
      gl.deleteVertexArray(capVao);
      gl.deleteTexture(materialsTex);
      gl.deleteTexture(skyDimsTex);
      gl.deleteTexture(shadowTex);
      gl.deleteTexture(pickTex);
      gl.deleteRenderbuffer(pickDepth);
      gl.deleteFramebuffer(shadowFbo);
      gl.deleteFramebuffer(pickFbo);
      gl.deleteProgram(opaqueProgram);
      gl.deleteProgram(glassProgram);
      gl.deleteProgram(pickProgram);
      gl.deleteProgram(shadowProgram);
      gl.deleteProgram(stencilProgram);
      gl.deleteProgram(capProgram);
      gl.deleteProgram(skyProgram);
    },
  };

  if (opts?.gizmos !== false) {
    gizmos = mountViewportGizmos(canvas, {
      getCamera: () => camera,
      getBounds: () => sceneBounds,
      getSectionBox: () => sectionBox,
      setCamera: (eye, target, fovY) => api.setCamera(eye, target, fovY),
      setSectionBox: (min, max) => api.setSectionBox(min, max),
    });
  }

  return api;
}
