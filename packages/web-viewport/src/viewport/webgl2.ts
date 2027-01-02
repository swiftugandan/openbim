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
  computeSceneBounds,
  computeTerrainFade,
  computeViewProj,
  cssToCanvasPixel,
  defaultCamera,
  defaultSun,
  extractFrustumPlanes,
  hasTransmissiveMaterial,
  isAabbInFrustum,
  isIdentityIndices,
  isPointInsideBox,
  normalizeSectionBox,
  styleToCode,
  sunDirection,
} from "./math";
import { type InstancedTile, buildInstancedPrototypes } from "./instancing";
import {
  GLSL_FRAG_BOX,
  GLSL_FRAG_EMPTY,
  GLSL_FRAG_PICK,
  GLSL_FRAG_SHADED,
  GLSL_FRAG_SHADOW,
  GLSL_FRAG_SKY,
  GLSL_VERT_BOX,
  GLSL_VERT_FAST,
  GLSL_VERT_FAST_SHADED,
  GLSL_VERT_INDEXED,
  GLSL_VERT_INSTANCED,
  GLSL_VERT_INSTANCED_SHADED,
  GLSL_VERT_SKY,
} from "./shaders";

const SHADOW_SIZE = 2048;
const REFINE_DELAY_MS = 100;

interface ModelWithFlags extends BimModel {
  entityFlags?(): Uint32Array;
}

interface ModelProgram {
  program: WebGLProgram;
  viewProj: WebGLUniformLocation | null;
  triEntity: WebGLUniformLocation | null;
  triWidth: WebGLUniformLocation | null;
  triMat: WebGLUniformLocation | null;
  triMatWidth: WebGLUniformLocation | null;
  hasTriMat: WebGLUniformLocation | null;
  positions: WebGLUniformLocation | null;
  normals: WebGLUniformLocation | null;
  indices: WebGLUniformLocation | null;
  posWidth: WebGLUniformLocation | null;
  normWidth: WebGLUniformLocation | null;
  idxWidth: WebGLUniformLocation | null;
  clipEnabled: WebGLUniformLocation | null;
  boxMin: WebGLUniformLocation | null;
  boxMax: WebGLUniformLocation | null;
  eyePos: WebGLUniformLocation | null;
  sunDir: WebGLUniformLocation | null;
  style: WebGLUniformLocation | null;
  quality: WebGLUniformLocation | null;
  passMode: WebGLUniformLocation | null;
  materials: WebGLUniformLocation | null;
  matWidth: WebGLUniformLocation | null;
  matCount: WebGLUniformLocation | null;
  lightViewProj: WebGLUniformLocation | null;
  shadowMap: WebGLUniformLocation | null;
  shadowEnabled: WebGLUniformLocation | null;
  invShadowSize: WebGLUniformLocation | null;
  hasSiteTerrain: WebGLUniformLocation | null;
  terrainFade: WebGLUniformLocation | null;
  entityFlags: WebGLUniformLocation | null;
  entFlagsWidth: WebGLUniformLocation | null;
}

interface SkyProgram {
  program: WebGLProgram;
  camFwd: WebGLUniformLocation | null;
  camRight: WebGLUniformLocation | null;
  camUp: WebGLUniformLocation | null;
  style: WebGLUniformLocation | null;
  hasSiteTerrain: WebGLUniformLocation | null;
}

interface BoxProgram {
  program: WebGLProgram;
  viewProj: WebGLUniformLocation | null;
  boxMin: WebGLUniformLocation | null;
  boxMax: WebGLUniformLocation | null;
  capColor: WebGLUniformLocation | null;
}

function compileShader(gl: WebGL2RenderingContext, type: number, source: string): WebGLShader {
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

function linkProgram(gl: WebGL2RenderingContext, vertSrc: string, fragSrc: string): WebGLProgram {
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

function createModelProgram(gl: WebGL2RenderingContext, vertSrc: string, fragSrc: string): ModelProgram {
  const program = linkProgram(gl, vertSrc, fragSrc);
  return {
    program,
    viewProj: gl.getUniformLocation(program, "u_viewProj"),
    triEntity: gl.getUniformLocation(program, "u_triEntity"),
    triWidth: gl.getUniformLocation(program, "u_triWidth"),
    triMat: gl.getUniformLocation(program, "u_triMat"),
    triMatWidth: gl.getUniformLocation(program, "u_triMatWidth"),
    hasTriMat: gl.getUniformLocation(program, "u_hasTriMat"),
    positions: gl.getUniformLocation(program, "u_positions"),
    normals: gl.getUniformLocation(program, "u_normals"),
    indices: gl.getUniformLocation(program, "u_indices"),
    posWidth: gl.getUniformLocation(program, "u_posWidth"),
    normWidth: gl.getUniformLocation(program, "u_normWidth"),
    idxWidth: gl.getUniformLocation(program, "u_idxWidth"),
    clipEnabled: gl.getUniformLocation(program, "u_clipEnabled"),
    boxMin: gl.getUniformLocation(program, "u_boxMin"),
    boxMax: gl.getUniformLocation(program, "u_boxMax"),
    eyePos: gl.getUniformLocation(program, "u_eyePos"),
    sunDir: gl.getUniformLocation(program, "u_sunDir"),
    style: gl.getUniformLocation(program, "u_style"),
    quality: gl.getUniformLocation(program, "u_quality"),
    passMode: gl.getUniformLocation(program, "u_passMode"),
    materials: gl.getUniformLocation(program, "u_materials"),
    matWidth: gl.getUniformLocation(program, "u_matWidth"),
    matCount: gl.getUniformLocation(program, "u_matCount"),
    lightViewProj: gl.getUniformLocation(program, "u_lightViewProj"),
    shadowMap: gl.getUniformLocation(program, "u_shadowMap"),
    shadowEnabled: gl.getUniformLocation(program, "u_shadowEnabled"),
    invShadowSize: gl.getUniformLocation(program, "u_invShadowSize"),
    hasSiteTerrain: gl.getUniformLocation(program, "u_hasSiteTerrain"),
    terrainFade: gl.getUniformLocation(program, "u_terrainFade"),
    entityFlags: gl.getUniformLocation(program, "u_entityFlags"),
    entFlagsWidth: gl.getUniformLocation(program, "u_entFlagsWidth"),
  };
}

function createSkyProgram(gl: WebGL2RenderingContext): SkyProgram {
  const program = linkProgram(gl, GLSL_VERT_SKY, GLSL_FRAG_SKY);
  return {
    program,
    camFwd: gl.getUniformLocation(program, "u_camFwd"),
    camRight: gl.getUniformLocation(program, "u_camRight"),
    camUp: gl.getUniformLocation(program, "u_camUp"),
    style: gl.getUniformLocation(program, "u_style"),
    hasSiteTerrain: gl.getUniformLocation(program, "u_hasSiteTerrain"),
  };
}

function createBoxProgram(gl: WebGL2RenderingContext): BoxProgram {
  const program = linkProgram(gl, GLSL_VERT_BOX, GLSL_FRAG_BOX);
  return {
    program,
    viewProj: gl.getUniformLocation(program, "u_viewProj"),
    boxMin: gl.getUniformLocation(program, "u_boxMin"),
    boxMax: gl.getUniformLocation(program, "u_boxMax"),
    capColor: gl.getUniformLocation(program, "u_capColor"),
  };
}

function configureDataTexture(gl: WebGL2RenderingContext, tex: WebGLTexture): void {
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
}

/**
 * Copies already-uploaded GPU buffer contents (from a zero-copy wasm view upload) into a 2D
 * R32F/R32UI data texture via PIXEL_UNPACK_BUFFER so shaders can index arbitrary triangles
 * and materials with zero JS memory copies.
 */
function populateTextureFromPbo(
  gl: WebGL2RenderingContext,
  tex: WebGLTexture,
  pbo: WebGLBuffer,
  scalarCount: number,
  isUint: boolean,
  maxTexSize: number,
): number {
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

function mustCreateBuffer(gl: WebGL2RenderingContext): WebGLBuffer {
  const b = gl.createBuffer();
  if (!b) throw new Error("failed to create WebGL2 buffer");
  return b;
}

function mustCreateTexture(gl: WebGL2RenderingContext): WebGLTexture {
  const t = gl.createTexture();
  if (!t) throw new Error("failed to create WebGL2 texture");
  return t;
}

function mustCreateVao(gl: WebGL2RenderingContext): WebGLVertexArrayObject {
  const v = gl.createVertexArray();
  if (!v) throw new Error("failed to create WebGL2 VAO");
  return v;
}

interface GpuTile {
  vao: WebGLVertexArrayObject;
  count: number;
  minX: number;
  minY: number;
  minZ: number;
  maxX: number;
  maxY: number;
  maxZ: number;
}

interface GpuPrototype {
  posBuf: WebGLBuffer;
  normBuf: WebGLBuffer;
  matIdBuf: WebGLBuffer;
  instBuf: WebGLBuffer;
  vertexCount: number;
  tiles: GpuTile[];
}

export function createWebGL2Viewport(canvas: HTMLCanvasElement, model: BimModel): Viewport {
  const gl = canvas.getContext("webgl2", {
    antialias: true,
    depth: true,
    stencil: true,
    alpha: false,
    preserveDrawingBuffer: true,
  });
  if (!gl) {
    throw new Error("WebGL2 context unavailable");
  }

  const maxTexSize = Math.max(256, gl.getParameter(gl.MAX_TEXTURE_SIZE) as number);

  const fastShaded = createModelProgram(gl, GLSL_VERT_FAST_SHADED, GLSL_FRAG_SHADED);
  const fastShadow = createModelProgram(gl, GLSL_VERT_FAST_SHADED, GLSL_FRAG_SHADOW);
  const fastStencil = createModelProgram(gl, GLSL_VERT_FAST_SHADED, GLSL_FRAG_EMPTY);
  const fastPick = createModelProgram(gl, GLSL_VERT_FAST, GLSL_FRAG_PICK);

  const idxShaded = createModelProgram(gl, GLSL_VERT_INDEXED, GLSL_FRAG_SHADED);
  const idxShadow = createModelProgram(gl, GLSL_VERT_INDEXED, GLSL_FRAG_SHADOW);
  const idxStencil = createModelProgram(gl, GLSL_VERT_INDEXED, GLSL_FRAG_EMPTY);
  const idxPick = createModelProgram(gl, GLSL_VERT_INDEXED, GLSL_FRAG_PICK);

  const instShaded = createModelProgram(gl, GLSL_VERT_INSTANCED_SHADED, GLSL_FRAG_SHADED);
  const instShadow = createModelProgram(gl, GLSL_VERT_INSTANCED_SHADED, GLSL_FRAG_SHADOW);
  const instStencil = createModelProgram(gl, GLSL_VERT_INSTANCED_SHADED, GLSL_FRAG_EMPTY);
  const instPick = createModelProgram(gl, GLSL_VERT_INSTANCED, GLSL_FRAG_PICK);

  const skyProg = createSkyProgram(gl);
  const boxProg = createBoxProgram(gl);

  const posBuf = mustCreateBuffer(gl);
  const normBuf = mustCreateBuffer(gl);
  const idxBuf = mustCreateBuffer(gl);
  const triBuf = mustCreateBuffer(gl);
  const triMatBuf = mustCreateBuffer(gl);
  const matBuf = mustCreateBuffer(gl);
  const entFlagsBuf = mustCreateBuffer(gl);

  const triTex = mustCreateTexture(gl);
  const triMatTex = mustCreateTexture(gl);
  const matTex = mustCreateTexture(gl);
  const entFlagsTex = mustCreateTexture(gl);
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

  // Offscreen shadow depth framebuffer (2048x2048 DEPTH_COMPONENT24).
  const shadowFbo = gl.createFramebuffer();
  if (!shadowFbo) throw new Error("failed to create WebGL2 shadow framebuffer");
  const shadowTex = mustCreateTexture(gl);
  configureDataTexture(gl, shadowTex);
  gl.texImage2D(
    gl.TEXTURE_2D,
    0,
    gl.DEPTH_COMPONENT24,
    SHADOW_SIZE,
    SHADOW_SIZE,
    0,
    gl.DEPTH_COMPONENT,
    gl.UNSIGNED_INT,
    null,
  );
  gl.bindFramebuffer(gl.FRAMEBUFFER, shadowFbo);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, shadowTex, 0);
  gl.drawBuffers([gl.NONE]);
  gl.readBuffer(gl.NONE);
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);

  // Offscreen pick framebuffer (RGBA8 + DEPTH_COMPONENT24).
  const pickFbo = gl.createFramebuffer();
  if (!pickFbo) throw new Error("failed to create WebGL2 pick framebuffer");
  const pickTex = mustCreateTexture(gl);
  const pickDepth = gl.createRenderbuffer();
  if (!pickDepth) throw new Error("failed to create WebGL2 pick depth renderbuffer");
  let pickW = 0;
  let pickH = 0;

  let triWidth = 1;
  let triMatWidth = 1;
  let hasTriMat = 0;
  let matWidth = 1;
  let matCount = 1;
  let entFlagsWidth = 1;
  let hasSiteTerrain = false;
  let terrainFade: readonly [number, number, number, number] = [0, 0, 0, 0];
  let sceneHasGlass = false;
  let posWidth = 1;
  let normWidth = 1;
  let idxWidth = 1;
  let useFastPath = true;
  let drawVertexCount = 0;
  let gpuPrototypes: GpuPrototype[] | null = null;
  let uploadedGeneration = -1;
  let sceneBounds: SceneBounds = computeSceneBounds(new Float32Array(0));

  let camera: CameraState = defaultCamera();
  let sun: SunState = defaultSun();
  let style: RenderStyle = "realistic";
  let requestedQuality: QualityMode = "presentation";
  let effectiveQuality: QualityMode = "interactive";
  let sectionBox: SectionBox | null = null;
  const viewProj = new Float32Array(16);
  const lightViewProj = new Float32Array(16);
  const frustumPlanes = new Float32Array(24);
  const pickPixel = new Uint8Array(4);
  const timer = new FrameTimer();

  let dirty = true;
  let rafId = 0;
  let refineTimer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;

  function disposePrototypes(): void {
    if (!gpuPrototypes) return;
    for (const proto of gpuPrototypes) {
      for (const tile of proto.tiles) {
        gl!.deleteVertexArray(tile.vao);
      }
      gl!.deleteBuffer(proto.posBuf);
      gl!.deleteBuffer(proto.normBuf);
      gl!.deleteBuffer(proto.matIdBuf);
      gl!.deleteBuffer(proto.instBuf);
    }
    gpuPrototypes = null;
  }

  function ensurePickTarget(w: number, h: number): void {
    if (pickW === w && pickH === h) return;
    pickW = w;
    pickH = h;
    configureDataTexture(gl!, pickTex);
    gl!.texImage2D(gl!.TEXTURE_2D, 0, gl!.RGBA8, w, h, 0, gl!.RGBA, gl!.UNSIGNED_BYTE, null);

    gl!.bindRenderbuffer(gl!.RENDERBUFFER, pickDepth);
    gl!.renderbufferStorage(gl!.RENDERBUFFER, gl!.DEPTH_COMPONENT24, w, h);

    gl!.bindFramebuffer(gl!.FRAMEBUFFER, pickFbo);
    gl!.framebufferTexture2D(gl!.FRAMEBUFFER, gl!.COLOR_ATTACHMENT0, gl!.TEXTURE_2D, pickTex, 0);
    gl!.framebufferRenderbuffer(gl!.FRAMEBUFFER, gl!.DEPTH_ATTACHMENT, gl!.RENDERBUFFER, pickDepth);
    const status = gl!.checkFramebufferStatus(gl!.FRAMEBUFFER);
    gl!.bindFramebuffer(gl!.FRAMEBUFFER, null);
    if (status !== gl!.FRAMEBUFFER_COMPLETE) {
      throw new Error(`WebGL2 pick framebuffer incomplete: 0x${status.toString(16)}`);
    }
  }

  function uploadMaterials(rawMats: Float32Array | undefined): void {
    const mats = rawMats && rawMats.length >= MATERIAL_STRIDE ? rawMats : DEFAULT_MATERIAL_DATA;
    matCount = Math.max(1, Math.floor(mats.length / MATERIAL_STRIDE));
    sceneHasGlass = hasTransmissiveMaterial(mats);
    gl!.bindBuffer(gl!.PIXEL_UNPACK_BUFFER, matBuf);
    gl!.bufferData(gl!.PIXEL_UNPACK_BUFFER, mats, gl!.STATIC_DRAW);
    matWidth = populateTextureFromPbo(gl!, matTex, matBuf, mats.length, false, maxTexSize);
    gl!.bindBuffer(gl!.PIXEL_UNPACK_BUFFER, null);
  }

  function uploadEntityFlags(rawFlags: Uint32Array | undefined): void {
    const flags = rawFlags && rawFlags.length > 0 ? rawFlags : new Uint32Array(1);
    gl!.bindBuffer(gl!.PIXEL_UNPACK_BUFFER, entFlagsBuf);
    gl!.bufferData(gl!.PIXEL_UNPACK_BUFFER, flags, gl!.STATIC_DRAW);
    entFlagsWidth = populateTextureFromPbo(gl!, entFlagsTex, entFlagsBuf, flags.length, true, maxTexSize);
    gl!.bindBuffer(gl!.PIXEL_UNPACK_BUFFER, null);
  }

  function uploadGeometry(): void {
    disposePrototypes();
    // Re-fetch every view fresh from wasm memory on generation bump (never retain stale views).
    const positions = model.positions();
    const normals = model.normals();
    const indices = model.indices();
    const triEntity = model.triangleEntity();
    const triMaterial = model.triangleMaterial?.();
    const rawMats = model.materials?.();
    const rawFlags = (model as ModelWithFlags).entityFlags?.();

    gl!.bindVertexArray(null);
    uploadMaterials(rawMats);
    uploadEntityFlags(rawFlags);
    const tf = computeTerrainFade(positions, indices, triEntity, rawFlags);
    hasSiteTerrain = tf.hasSite;
    terrainFade = tf.fade;
    sceneBounds = computeSceneBounds(positions);

    drawVertexCount = Math.min(triEntity.length * 3, indices.length);

    const protos = buildInstancedPrototypes(positions, normals, indices, triEntity, triMaterial);
    if (protos !== null) {
      const built: GpuPrototype[] = [];
      for (const proto of protos) {
        const pBuf = mustCreateBuffer(gl!);
        gl!.bindBuffer(gl!.ARRAY_BUFFER, pBuf);
        gl!.bufferData(gl!.ARRAY_BUFFER, proto.positions, gl!.STATIC_DRAW);

        const nBuf = mustCreateBuffer(gl!);
        gl!.bindBuffer(gl!.ARRAY_BUFFER, nBuf);
        gl!.bufferData(gl!.ARRAY_BUFFER, proto.normals, gl!.STATIC_DRAW);

        const mBuf = mustCreateBuffer(gl!);
        gl!.bindBuffer(gl!.ARRAY_BUFFER, mBuf);
        gl!.bufferData(gl!.ARRAY_BUFFER, proto.matIds, gl!.STATIC_DRAW);

        const iBuf = mustCreateBuffer(gl!);
        gl!.bindBuffer(gl!.ARRAY_BUFFER, iBuf);
        gl!.bufferData(gl!.ARRAY_BUFFER, proto.instanceData, gl!.STATIC_DRAW);

        const tiles: GpuTile[] = proto.tiles.map((t: InstancedTile) => {
          const vao = mustCreateVao(gl!);
          gl!.bindVertexArray(vao);

          gl!.bindBuffer(gl!.ARRAY_BUFFER, pBuf);
          gl!.enableVertexAttribArray(0);
          gl!.vertexAttribPointer(0, 3, gl!.FLOAT, false, 0, 0);
          gl!.vertexAttribDivisor(0, 0);

          gl!.bindBuffer(gl!.ARRAY_BUFFER, nBuf);
          gl!.enableVertexAttribArray(1);
          gl!.vertexAttribPointer(1, 3, gl!.FLOAT, false, 0, 0);
          gl!.vertexAttribDivisor(1, 0);

          const byteOffset = t.start * 16;
          gl!.bindBuffer(gl!.ARRAY_BUFFER, iBuf);
          gl!.enableVertexAttribArray(2);
          gl!.vertexAttribPointer(2, 3, gl!.FLOAT, false, 16, byteOffset);
          gl!.vertexAttribDivisor(2, 1);

          gl!.enableVertexAttribArray(3);
          gl!.vertexAttribIPointer(3, 1, gl!.UNSIGNED_INT, 16, byteOffset + 12);
          gl!.vertexAttribDivisor(3, 1);

          gl!.bindBuffer(gl!.ARRAY_BUFFER, mBuf);
          gl!.enableVertexAttribArray(4);
          gl!.vertexAttribIPointer(4, 1, gl!.UNSIGNED_INT, 0, 0);
          gl!.vertexAttribDivisor(4, 0);

          gl!.bindVertexArray(null);
          return {
            vao,
            count: t.count,
            minX: t.minX,
            minY: t.minY,
            minZ: t.minZ,
            maxX: t.maxX,
            maxY: t.maxY,
            maxZ: t.maxZ,
          };
        });

        built.push({
          posBuf: pBuf,
          normBuf: nBuf,
          matIdBuf: mBuf,
          instBuf: iBuf,
          vertexCount: proto.vertexCount,
          tiles,
        });
      }
      gl!.bindBuffer(gl!.ARRAY_BUFFER, null);
      gpuPrototypes = built;
      uploadedGeneration = model.generation();
      return;
    }

    // Zero-copy uploads directly from WebAssembly linear-memory views.
    gl!.bindBuffer(gl!.ARRAY_BUFFER, posBuf);
    gl!.bufferData(gl!.ARRAY_BUFFER, positions, gl!.STATIC_DRAW);

    gl!.bindBuffer(gl!.ARRAY_BUFFER, normBuf);
    gl!.bufferData(gl!.ARRAY_BUFFER, normals, gl!.STATIC_DRAW);

    gl!.bindBuffer(gl!.ELEMENT_ARRAY_BUFFER, idxBuf);
    gl!.bufferData(gl!.ELEMENT_ARRAY_BUFFER, indices, gl!.STATIC_DRAW);

    gl!.bindBuffer(gl!.PIXEL_UNPACK_BUFFER, triBuf);
    gl!.bufferData(gl!.PIXEL_UNPACK_BUFFER, triEntity, gl!.STATIC_DRAW);
    triWidth = populateTextureFromPbo(gl!, triTex, triBuf, triEntity.length, true, maxTexSize);

    if (triMaterial && triMaterial.length > 0) {
      gl!.bindBuffer(gl!.PIXEL_UNPACK_BUFFER, triMatBuf);
      gl!.bufferData(gl!.PIXEL_UNPACK_BUFFER, triMaterial, gl!.STATIC_DRAW);
      triMatWidth = populateTextureFromPbo(gl!, triMatTex, triMatBuf, triMaterial.length, true, maxTexSize);
      hasTriMat = 1;
    } else {
      hasTriMat = 0;
      triMatWidth = 1;
    }

    const vertexCount = positions.length / 3;
    useFastPath = isIdentityIndices(indices, vertexCount);

    if (!useFastPath) {
      posWidth = populateTextureFromPbo(gl!, posTex, posBuf, positions.length, false, maxTexSize);
      normWidth = populateTextureFromPbo(gl!, normTex, normBuf, normals.length, false, maxTexSize);
      idxWidth = populateTextureFromPbo(gl!, idxTex, idxBuf, indices.length, true, maxTexSize);
    }

    gl!.bindBuffer(gl!.ARRAY_BUFFER, null);
    gl!.bindBuffer(gl!.ELEMENT_ARRAY_BUFFER, null);
    gl!.bindBuffer(gl!.PIXEL_UNPACK_BUFFER, null);

    uploadedGeneration = model.generation();
  }

  function bindClipUniforms(prog: ModelProgram, clipEnabled: boolean): void {
    if (clipEnabled && sectionBox !== null) {
      gl!.uniform1i(prog.clipEnabled, 1);
      gl!.uniform3f(prog.boxMin, sectionBox.min[0], sectionBox.min[1], sectionBox.min[2]);
      gl!.uniform3f(prog.boxMax, sectionBox.max[0], sectionBox.max[1], sectionBox.max[2]);
    } else if (prog.clipEnabled !== null) {
      gl!.uniform1i(prog.clipEnabled, 0);
    }
  }

  function bindShadingUniforms(
    prog: ModelProgram,
    vpMatrix: Float32Array,
    clipEnabled: boolean,
    passMode: number,
    shadowEnabled: boolean,
  ): void {
    gl!.useProgram(prog.program);
    gl!.uniformMatrix4fv(prog.viewProj, false, vpMatrix);
    bindClipUniforms(prog, clipEnabled);

    if (prog.triMat !== null) {
      gl!.activeTexture(gl!.TEXTURE4);
      gl!.bindTexture(gl!.TEXTURE_2D, triMatTex);
      gl!.uniform1i(prog.triMat, 4);
      gl!.uniform1i(prog.triMatWidth, triMatWidth);
      gl!.uniform1i(prog.hasTriMat, hasTriMat);
    }
    if (prog.materials !== null) {
      gl!.activeTexture(gl!.TEXTURE5);
      gl!.bindTexture(gl!.TEXTURE_2D, matTex);
      gl!.uniform1i(prog.materials, 5);
      gl!.uniform1i(prog.matWidth, matWidth);
      gl!.uniform1i(prog.matCount, matCount);
    }
    if (prog.entityFlags !== null) {
      gl!.activeTexture(gl!.TEXTURE7);
      gl!.bindTexture(gl!.TEXTURE_2D, entFlagsTex);
      gl!.uniform1i(prog.entityFlags, 7);
      gl!.uniform1i(prog.entFlagsWidth, entFlagsWidth);
    }
    if (prog.eyePos !== null) {
      gl!.uniform3f(prog.eyePos, camera.eye[0], camera.eye[1], camera.eye[2]);
    }
    if (prog.sunDir !== null) {
      const sd = sunDirection(sun.azimuthDeg, sun.elevationDeg);
      gl!.uniform3f(prog.sunDir, sd[0], sd[1], sd[2]);
    }
    if (prog.style !== null) {
      gl!.uniform1i(prog.style, styleToCode(style));
    }
    if (prog.quality !== null) {
      gl!.uniform1i(prog.quality, effectiveQuality === "presentation" ? 1 : 0);
    }
    if (prog.passMode !== null) {
      gl!.uniform1i(prog.passMode, passMode);
    }
    if (prog.lightViewProj !== null) {
      gl!.uniformMatrix4fv(prog.lightViewProj, false, lightViewProj);
    }
    if (prog.shadowMap !== null) {
      gl!.activeTexture(gl!.TEXTURE6);
      gl!.bindTexture(gl!.TEXTURE_2D, shadowTex);
      gl!.uniform1i(prog.shadowMap, 6);
      gl!.uniform1i(prog.shadowEnabled, shadowEnabled ? 1 : 0);
    }
    if (prog.invShadowSize !== null) {
      gl!.uniform1f(prog.invShadowSize, 1.0 / SHADOW_SIZE);
    }
    if (prog.hasSiteTerrain !== null) {
      gl!.uniform1i(prog.hasSiteTerrain, hasSiteTerrain ? 1 : 0);
    }
    if (prog.terrainFade !== null) {
      gl!.uniform4f(prog.terrainFade, terrainFade[0], terrainFade[1], terrainFade[2], terrainFade[3]);
    }
  }

  function drawSkyPass(w: number, h: number): void {
    const basis = computeCameraBasis(camera, w, h);
    gl!.disable(gl!.DEPTH_TEST);
    gl!.depthMask(false);
    gl!.disable(gl!.STENCIL_TEST);
    gl!.disable(gl!.BLEND);
    gl!.disable(gl!.CULL_FACE);
    gl!.useProgram(skyProg.program);
    gl!.uniform4f(skyProg.camFwd, basis.fwd[0], basis.fwd[1], basis.fwd[2], basis.tanHalfFov);
    gl!.uniform4f(skyProg.camRight, basis.right[0], basis.right[1], basis.right[2], basis.aspect);
    gl!.uniform4f(skyProg.camUp, basis.up[0], basis.up[1], basis.up[2], 0.0);
    gl!.uniform1i(skyProg.style, styleToCode(style));
    gl!.uniform1i(skyProg.hasSiteTerrain, hasSiteTerrain ? 1 : 0);
    gl!.bindVertexArray(emptyVao);
    gl!.drawArrays(gl!.TRIANGLES, 0, 3);
    gl!.depthMask(true);
  }

  function drawInstanced(
    prog: ModelProgram,
    vpMatrix: Float32Array,
    clipEnabled: boolean,
    passMode: number,
    shadowEnabled: boolean,
    frustumCull: boolean,
  ): void {
    const protos = gpuPrototypes;
    if (!protos) return;
    bindShadingUniforms(prog, vpMatrix, clipEnabled, passMode, shadowEnabled);

    const box = clipEnabled ? sectionBox : null;
    for (let p = 0; p < protos.length; p++) {
      const proto = protos[p]!;
      const tiles = proto.tiles;
      const vc = proto.vertexCount;
      for (let t = 0; t < tiles.length; t++) {
        const tile = tiles[t]!;
        if (box !== null) {
          if (
            tile.maxX < box.min[0] || tile.minX > box.max[0] ||
            tile.maxY < box.min[1] || tile.minY > box.max[1] ||
            tile.maxZ < box.min[2] || tile.minZ > box.max[2]
          ) {
            continue;
          }
        }
        if (frustumCull && !isAabbInFrustum(frustumPlanes, tile.minX, tile.minY, tile.minZ, tile.maxX, tile.maxY, tile.maxZ)) {
          continue;
        }
        gl!.bindVertexArray(tile.vao);
        gl!.drawArraysInstanced(gl!.TRIANGLES, 0, vc, tile.count);
      }
    }
  }

  function bindModelProgram(
    prog: ModelProgram,
    vpMatrix: Float32Array,
    clipEnabled: boolean,
    passMode: number,
    shadowEnabled: boolean,
  ): void {
    bindShadingUniforms(prog, vpMatrix, clipEnabled, passMode, shadowEnabled);

    if (prog.triEntity !== null) {
      gl!.activeTexture(gl!.TEXTURE0);
      gl!.bindTexture(gl!.TEXTURE_2D, triTex);
      gl!.uniform1i(prog.triEntity, 0);
      gl!.uniform1i(prog.triWidth, triWidth);
    }

    if (!useFastPath) {
      gl!.activeTexture(gl!.TEXTURE1);
      gl!.bindTexture(gl!.TEXTURE_2D, posTex);
      gl!.uniform1i(prog.positions, 1);
      gl!.uniform1i(prog.posWidth, posWidth);

      gl!.activeTexture(gl!.TEXTURE2);
      gl!.bindTexture(gl!.TEXTURE_2D, normTex);
      gl!.uniform1i(prog.normals, 2);
      gl!.uniform1i(prog.normWidth, normWidth);

      gl!.activeTexture(gl!.TEXTURE3);
      gl!.bindTexture(gl!.TEXTURE_2D, idxTex);
      gl!.uniform1i(prog.indices, 3);
      gl!.uniform1i(prog.idxWidth, idxWidth);

      gl!.bindVertexArray(emptyVao);
    } else {
      gl!.bindVertexArray(fastVao);
    }
  }

  function bindBoxProgram(box: SectionBox): void {
    const cap = capColorForStyle(style);
    gl!.useProgram(boxProg.program);
    gl!.uniformMatrix4fv(boxProg.viewProj, false, viewProj);
    gl!.uniform3f(boxProg.boxMin, box.min[0], box.min[1], box.min[2]);
    gl!.uniform3f(boxProg.boxMax, box.max[0], box.max[1], box.max[2]);
    gl!.uniform4f(boxProg.capColor, cap[0], cap[1], cap[2], cap[3]);
    gl!.bindVertexArray(emptyVao);
  }

  function drawScenePass(
    prog: ModelProgram,
    vpMatrix: Float32Array,
    clipEnabled: boolean,
    passMode: number,
    shadowEnabled: boolean,
    frustumCull = true,
  ): void {
    if (gpuPrototypes !== null) {
      drawInstanced(prog, vpMatrix, clipEnabled, passMode, shadowEnabled, frustumCull);
    } else {
      bindModelProgram(prog, vpMatrix, clipEnabled, passMode, shadowEnabled);
      gl!.drawArrays(gl!.TRIANGLES, 0, drawVertexCount);
    }
  }

  function renderShadowPass(clipEnabled: boolean): void {
    const sd = sunDirection(sun.azimuthDeg, sun.elevationDeg);
    computeLightViewProj(sceneBounds, sd, false, lightViewProj);

    // Ensure shadowTex is not bound as a sampler while rendering into shadowFbo.
    gl!.activeTexture(gl!.TEXTURE6);
    gl!.bindTexture(gl!.TEXTURE_2D, null);

    gl!.bindFramebuffer(gl!.FRAMEBUFFER, shadowFbo);
    gl!.viewport(0, 0, SHADOW_SIZE, SHADOW_SIZE);
    gl!.colorMask(false, false, false, false);
    gl!.depthMask(true);
    gl!.enable(gl!.DEPTH_TEST);
    gl!.depthFunc(gl!.LESS);
    gl!.disable(gl!.STENCIL_TEST);
    gl!.disable(gl!.BLEND);
    gl!.disable(gl!.CULL_FACE);
    gl!.clearDepth(1.0);
    gl!.clear(gl!.DEPTH_BUFFER_BIT);

    const shadowProg = gpuPrototypes !== null ? instShadow : useFastPath ? fastShadow : idxShadow;
    drawScenePass(shadowProg, lightViewProj, clipEnabled, 1, false, false);

    gl!.bindFramebuffer(gl!.FRAMEBUFFER, null);
    gl!.colorMask(true, true, true, true);
  }

  function renderFrame(): void {
    if (disposed) return;
    const t0 = performance.now();
    dirty = false;

    if (model.generation() !== uploadedGeneration) {
      uploadGeometry();
    }

    const w = canvas.width;
    const h = canvas.height;
    if (w <= 0 || h <= 0) return;

    const useShadows = effectiveQuality === "presentation" && drawVertexCount > 0;
    if (useShadows) {
      renderShadowPass(sectionBox !== null);
    }

    gl!.bindFramebuffer(gl!.FRAMEBUFFER, null);
    gl!.viewport(0, 0, w, h);
    gl!.frontFace(gl!.CCW);
    gl!.disable(gl!.SCISSOR_TEST);
    gl!.disable(gl!.BLEND);
    gl!.disable(gl!.DITHER);

    gl!.colorMask(true, true, true, true);
    gl!.depthMask(true);
    gl!.stencilMask(0xFF);
    gl!.clearColor(BG_COLOR[0], BG_COLOR[1], BG_COLOR[2], BG_COLOR[3]);
    gl!.clearDepth(1.0);
    gl!.clearStencil(0);
    gl!.clear(gl!.COLOR_BUFFER_BIT | gl!.DEPTH_BUFFER_BIT | gl!.STENCIL_BUFFER_BIT);

    // Fullscreen horizon-to-zenith sky dome gradient.
    drawSkyPass(w, h);

    if (drawVertexCount > 0) {
      computeViewProj(camera, w, h, false, viewProj);
      if (gpuPrototypes !== null) {
        extractFrustumPlanes(viewProj, frustumPlanes);
      }
      const shaded = gpuPrototypes !== null ? instShaded : useFastPath ? fastShaded : idxShaded;
      const stencil = gpuPrototypes !== null ? instStencil : useFastPath ? fastStencil : idxStencil;
      const opaquePassMode = sceneHasGlass ? 1 : 0;

      if (sectionBox !== null && !isPointInsideBox(camera.eye, sectionBox)) {
        // 1. Write depth of the front-facing section box entry surface.
        gl!.colorMask(false, false, false, false);
        gl!.depthMask(true);
        gl!.enable(gl!.DEPTH_TEST);
        gl!.depthFunc(gl!.ALWAYS);
        gl!.disable(gl!.STENCIL_TEST);
        gl!.enable(gl!.CULL_FACE);
        gl!.cullFace(gl!.BACK);
        bindBoxProgram(sectionBox);
        gl!.drawArrays(gl!.TRIANGLES, 0, 36);

        // 2. Count unclipped front/back faces strictly in front of the entry surface.
        gl!.depthMask(false);
        gl!.depthFunc(gl!.LESS);
        gl!.enable(gl!.STENCIL_TEST);
        gl!.stencilMask(0xFF);
        gl!.stencilFunc(gl!.ALWAYS, 0, 0xFF);
        gl!.stencilOpSeparate(gl!.FRONT, gl!.KEEP, gl!.KEEP, gl!.INCR_WRAP);
        gl!.stencilOpSeparate(gl!.BACK, gl!.KEEP, gl!.KEEP, gl!.DECR_WRAP);
        gl!.disable(gl!.CULL_FACE);
        drawScenePass(stencil, viewProj, false, 0, false);

        // 3. Reset depth and emit flat cap faces wherever the entry surface lies inside a solid.
        gl!.depthMask(true);
        gl!.clear(gl!.DEPTH_BUFFER_BIT);
        gl!.colorMask(true, true, true, true);
        gl!.depthFunc(gl!.ALWAYS);
        gl!.stencilMask(0x00);
        gl!.stencilFunc(gl!.NOTEQUAL, 0, 0xFF);
        gl!.stencilOp(gl!.KEEP, gl!.KEEP, gl!.KEEP);
        gl!.enable(gl!.CULL_FACE);
        gl!.cullFace(gl!.BACK);
        bindBoxProgram(sectionBox);
        gl!.drawArrays(gl!.TRIANGLES, 0, 36);

        // 4. Draw shaded opaque geometry clipped to the section box behind the caps.
        gl!.disable(gl!.STENCIL_TEST);
        gl!.stencilMask(0xFF);
        gl!.depthFunc(gl!.LESS);
        drawScenePass(shaded, viewProj, true, opaquePassMode, useShadows);
      } else {
        gl!.enable(gl!.DEPTH_TEST);
        gl!.depthFunc(gl!.LESS);
        gl!.disable(gl!.STENCIL_TEST);
        gl!.enable(gl!.CULL_FACE);
        gl!.cullFace(gl!.BACK);
        drawScenePass(shaded, viewProj, sectionBox !== null, opaquePassMode, useShadows);
      }

      // Transmissive glass pass (alpha-blended over opaque geometry).
      if (sceneHasGlass) {
        gl!.enable(gl!.BLEND);
        gl!.blendFunc(gl!.SRC_ALPHA, gl!.ONE_MINUS_SRC_ALPHA);
        gl!.depthMask(false);
        gl!.disable(gl!.CULL_FACE);
        drawScenePass(shaded, viewProj, sectionBox !== null, 2, useShadows);
        gl!.depthMask(true);
        gl!.disable(gl!.BLEND);
      }
    }

    gl!.bindVertexArray(null);
    timer.record(performance.now() - t0);
  }

  function scheduleRender(): void {
    dirty = true;
    if (rafId !== 0 || disposed) return;
    rafId = requestAnimationFrame(() => {
      rafId = 0;
      if (dirty && !disposed) {
        renderFrame();
      }
    });
  }

  function clearRefineTimer(): void {
    if (refineTimer !== null) {
      clearTimeout(refineTimer);
      refineTimer = null;
    }
  }

  function scheduleRefine(): void {
    if (requestedQuality !== "presentation") return;
    effectiveQuality = "interactive";
    clearRefineTimer();
    refineTimer = setTimeout(() => {
      refineTimer = null;
      if (!disposed && requestedQuality === "presentation") {
        effectiveQuality = "presentation";
        scheduleRender();
      }
    }, REFINE_DELAY_MS);
  }

  uploadGeometry();
  scheduleRender();
  scheduleRefine();

  return {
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
      scheduleRender();
    },
    setQuality(mode: QualityMode): void {
      clearRefineTimer();
      requestedQuality = mode;
      effectiveQuality = mode;
      scheduleRender();
    },
    setSun(azimuthDeg: number, elevationDeg: number): void {
      sun = { azimuthDeg, elevationDeg };
      scheduleRender();
    },
    setStyle(nextStyle: RenderStyle): void {
      style = nextStyle;
      scheduleRender();
    },
    setVisibility(mask: VisibilityMask): void {
      if (disposed) return;
      model.setVisibility?.(JSON.stringify(mask));
      if (model.generation() !== uploadedGeneration) {
        uploadGeometry();
      }
      scheduleRender();
    },
    async pick(x: number, y: number): Promise<string | null> {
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
      if (gpuPrototypes !== null) {
        extractFrustumPlanes(viewProj, frustumPlanes);
      }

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
      gl.clearDepth(1.0);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

      const pickProg = gpuPrototypes !== null ? instPick : useFastPath ? fastPick : idxPick;
      drawScenePass(pickProg, viewProj, sectionBox !== null, 0, false);
      gl.readPixels(coords[0], coords[1], 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pickPixel);

      gl.bindVertexArray(null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);

      const id = (pickPixel[0] ?? 0) | ((pickPixel[1] ?? 0) << 8) | ((pickPixel[2] ?? 0) << 16);
      if (id === 0) return null;
      return model.entityName(id - 1) || null;
    },
    refresh(): void {
      if (disposed) return;
      if (model.generation() !== uploadedGeneration) {
        uploadGeometry();
      }
      scheduleRender();
    },
    frameStats(): FrameStats {
      return timer.stats();
    },
    dispose(): void {
      if (disposed) return;
      disposed = true;
      clearRefineTimer();
      if (rafId !== 0) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      disposePrototypes();
      gl.deleteBuffer(posBuf);
      gl.deleteBuffer(normBuf);
      gl.deleteBuffer(idxBuf);
      gl.deleteBuffer(triBuf);
      gl.deleteBuffer(triMatBuf);
      gl.deleteBuffer(matBuf);
      gl.deleteBuffer(entFlagsBuf);
      gl.deleteTexture(triTex);
      gl.deleteTexture(triMatTex);
      gl.deleteTexture(matTex);
      gl.deleteTexture(entFlagsTex);
      gl.deleteTexture(posTex);
      gl.deleteTexture(normTex);
      gl.deleteTexture(idxTex);
      gl.deleteTexture(shadowTex);
      gl.deleteFramebuffer(shadowFbo);
      gl.deleteTexture(pickTex);
      gl.deleteRenderbuffer(pickDepth);
      gl.deleteFramebuffer(pickFbo);
      gl.deleteVertexArray(fastVao);
      gl.deleteVertexArray(emptyVao);
      for (const p of [
        fastShaded, fastShadow, fastStencil, fastPick,
        idxShaded, idxShadow, idxStencil, idxPick,
        instShaded, instShadow, instStencil, instPick,
        skyProg, boxProg,
      ]) {
        gl.deleteProgram(p.program);
      }
    },
  };
}
