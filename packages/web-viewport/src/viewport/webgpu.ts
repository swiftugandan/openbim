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
const FRAME_UNIFORM_BYTES = 480;
const COMPOSITE_UNIFORM_BYTES = 240;

interface FamilyGpuEntry {
  readonly familyId: number;
  readonly posBuf: GPUBuffer;
  readonly normBuf: GPUBuffer;
  readonly matBuf: GPUBuffer;
  readonly instBuf: GPUBuffer;
  readonly opaqueVertexCount: number;
  readonly transparentVertexCount: number;
  readonly instanceCount: number;
}

function makeBuffer(device: GPUDevice, data: ArrayBufferView, usage: GPUBufferUsageFlags, label: string): GPUBuffer {
  const size = Math.max(16, Math.ceil(data.byteLength / 4) * 4);
  const buf = device.createBuffer({ label, size, usage: usage | GPUBufferUsage.COPY_DST });
  if (data.byteLength > 0) {
    device.queue.writeBuffer(buf, 0, data.buffer as ArrayBuffer, data.byteOffset, data.byteLength);
  }
  return buf;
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

const VERTEX_BUFFER_LAYOUTS: GPUVertexBufferLayout[] = [
  { arrayStride: 12, stepMode: "vertex", attributes: [{ shaderLocation: 0, offset: 0, format: "float32x3" }] },
  { arrayStride: 12, stepMode: "vertex", attributes: [{ shaderLocation: 1, offset: 0, format: "float32x3" }] },
  { arrayStride: 4, stepMode: "vertex", attributes: [{ shaderLocation: 2, offset: 0, format: "uint32" }] },
  {
    arrayStride: INSTANCE_STRIDE_BYTES,
    stepMode: "instance",
    attributes: [
      { shaderLocation: 3, offset: 0, format: "float32x4" },
      { shaderLocation: 4, offset: 16, format: "float32x4" },
      { shaderLocation: 5, offset: 32, format: "float32x4" },
      { shaderLocation: 6, offset: 48, format: "float32x4" },
      { shaderLocation: 7, offset: 64, format: "uint32" },
      { shaderLocation: 8, offset: 68, format: "uint32" },
    ],
  },
];

export async function createWebGPUViewport(
  canvas: HTMLCanvasElement,
  model: BimModel,
  adapter: GPUAdapter,
  useOffscreenPresent = false,
  opts?: ViewportOptions,
): Promise<Viewport> {
  let gpuCtx: GPUCanvasContext | null = null;
  let ctx2d: CanvasRenderingContext2D | null = null;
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

  const chunkSize = opts?.lod?.chunkSize ?? 24;
  const maxInstancesPerFrame = opts?.lod?.maxInstancesPerFrame ?? 250_000;

  const device = await adapter.requestDevice();
  const format: GPUTextureFormat = useOffscreenPresent
    ? "rgba8unorm"
    : navigator.gpu.getPreferredCanvasFormat();
  if (gpuCtx) {
    gpuCtx.configure({ device, format, alphaMode: "opaque" });
  }

  // Single-source WGSL modules directly from crates/bim-shaders.
  const pbrMod = device.createShaderModule({ label: "bim-pbr", code: BIM_SHADERS.modules.pbr.wgsl });
  const pickMod = device.createShaderModule({ label: "bim-pick", code: BIM_SHADERS.modules.pick.wgsl });
  const shadowMod = device.createShaderModule({ label: "bim-shadow", code: BIM_SHADERS.modules.shadow.wgsl });
  const skyMod = device.createShaderModule({ label: "bim-sky", code: BIM_SHADERS.modules.sky.wgsl });

  const frameUbo = device.createBuffer({
    label: "frame-ubo",
    size: FRAME_UNIFORM_BYTES,
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
  });
  const compUbo = device.createBuffer({
    label: "composite-ubo",
    size: COMPOSITE_UNIFORM_BYTES,
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
  });

  const shadowTex = device.createTexture({
    label: "shadow-depth",
    size: [SHADOW_SIZE, SHADOW_SIZE],
    format: "depth32float",
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING,
  });
  const shadowView = shadowTex.createView();
  const shadowSampler = device.createSampler({
    compare: "less-equal",
    magFilter: "linear",
    minFilter: "linear",
  });

  const pbrBgl = device.createBindGroupLayout({
    entries: [
      { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
      { binding: 1, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: "unfilterable-float" } },
      { binding: 2, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: "depth" } },
      { binding: 3, visibility: GPUShaderStage.FRAGMENT, sampler: { type: "comparison" } },
    ],
  });
  const shadowBgl = device.createBindGroupLayout({
    entries: [
      { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
    ],
  });
  const skyBgl = device.createBindGroupLayout({
    entries: [
      { binding: 0, visibility: GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
      { binding: 1, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: "float" } },
    ],
  });

  const [opaquePipeline, glassPipeline, pickPipeline, shadowPipeline, skyPipeline] = await Promise.all([
    device.createRenderPipelineAsync({
      label: "pbr-opaque",
      layout: device.createPipelineLayout({ bindGroupLayouts: [pbrBgl] }),
      vertex: { module: pbrMod, entryPoint: "vs_main", buffers: VERTEX_BUFFER_LAYOUTS },
      fragment: { module: pbrMod, entryPoint: "fs_color_only", targets: [{ format }] },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "less" },
    }),
    device.createRenderPipelineAsync({
      label: "pbr-glass",
      layout: device.createPipelineLayout({ bindGroupLayouts: [pbrBgl] }),
      vertex: { module: pbrMod, entryPoint: "vs_main", buffers: VERTEX_BUFFER_LAYOUTS },
      fragment: {
        module: pbrMod,
        entryPoint: "fs_glass",
        targets: [
          {
            format,
            blend: {
              color: { srcFactor: "src-alpha", dstFactor: "one-minus-src-alpha", operation: "add" },
              alpha: { srcFactor: "one", dstFactor: "one-minus-src-alpha", operation: "add" },
            },
          },
        ],
      },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: false, depthCompare: "less" },
    }),
    device.createRenderPipelineAsync({
      label: "pick",
      layout: device.createPipelineLayout({ bindGroupLayouts: [shadowBgl] }),
      vertex: { module: pickMod, entryPoint: "vs_pick", buffers: VERTEX_BUFFER_LAYOUTS },
      fragment: { module: pickMod, entryPoint: "fs_pick", targets: [{ format: "rgba8uint" }] },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: { format: "depth24plus", depthWriteEnabled: true, depthCompare: "less" },
    }),
    device.createRenderPipelineAsync({
      label: "shadow",
      layout: device.createPipelineLayout({ bindGroupLayouts: [shadowBgl] }),
      vertex: { module: shadowMod, entryPoint: "vs_shadow", buffers: VERTEX_BUFFER_LAYOUTS },
      fragment: { module: shadowMod, entryPoint: "fs_shadow", targets: [] },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: { format: "depth32float", depthWriteEnabled: true, depthCompare: "less" },
    }),
    device.createRenderPipelineAsync({
      label: "sky",
      layout: device.createPipelineLayout({ bindGroupLayouts: [skyBgl] }),
      vertex: { module: skyMod, entryPoint: "vs_full" },
      fragment: { module: skyMod, entryPoint: "fs_sky", targets: [{ format }] },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: false, depthCompare: "always" },
    }),
  ]);

  const shadowBindGroup = device.createBindGroup({
    layout: shadowBgl,
    entries: [{ binding: 0, resource: { buffer: frameUbo } }],
  });

  let materialsTex: GPUTexture | null = null;
  let pbrBindGroup: GPUBindGroup | null = null;
  let depthTex: GPUTexture | null = null;
  let skyDimsTex: GPUTexture | null = null;
  let skyBindGroup: GPUBindGroup | null = null;
  let targetW = 0;
  let targetH = 0;

  let families: FamilyGpuEntry[] = [];
  let allChunks: SpatialChunk[] = [];
  let sceneBounds: SceneBounds = {
    minX: -5, minY: -5, minZ: 0, maxX: 5, maxY: 5, maxZ: 5, cx: 0, cy: 0, cz: 2.5, radius: 10,
  };
  let hasSiteTerrain = false;
  let terrainFade: readonly [number, number, number, number] = [0, 0, 0, 0];
  let hasTransmissive = false;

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
  let gizmos: ViewportGizmos | null = null;

  const frameData = new Float32Array(FRAME_UNIFORM_BYTES / 4);
  const compData = new Float32Array(COMPOSITE_UNIFORM_BYTES / 4);
  const viewProj = new Float32Array(16);
  const viewMat = new Float32Array(16);
  const lightViewProj = new Float32Array(16);
  const frustumPlanes = new Float32Array(24);
  const frustumPlanesGl = new Float32Array(24);

  function freeFamilies(): void {
    for (const f of families) {
      f.posBuf.destroy();
      f.normBuf.destroy();
      f.matBuf.destroy();
      f.instBuf.destroy();
    }
    families = [];
    allChunks = [];
  }

  function uploadScene(data: CanonicalSceneData): void {
    freeFamilies();
    materialsTex?.destroy();

    const matSrc = data.materials.length >= MATERIAL_STRIDE ? data.materials : DEFAULT_MATERIAL_DATA;
    const matCount = Math.max(1, Math.floor(matSrc.length / MATERIAL_STRIDE));
    const texData = new Float32Array(matCount * 3 * 4);
    for (let m = 0; m < matCount; m++) {
      const s = m * MATERIAL_STRIDE;
      const d = m * 12;
      for (let k = 0; k < 12; k++) {
        texData[d + k] = matSrc[s + k] ?? 0;
      }
    }
    materialsTex = device.createTexture({
      label: "materials-tex",
      size: [3, matCount],
      format: "rgba32float",
      usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
    });
    device.queue.writeTexture(
      { texture: materialsTex },
      texData,
      { bytesPerRow: 3 * 16 },
      [3, matCount],
    );
    pbrBindGroup = device.createBindGroup({
      layout: pbrBgl,
      entries: [
        { binding: 0, resource: { buffer: frameUbo } },
        { binding: 1, resource: materialsTex.createView() },
        { binding: 2, resource: shadowView },
        { binding: 3, resource: shadowSampler },
      ],
    });

    sceneBounds = data.bounds;
    hasSiteTerrain = data.hasSiteTerrain;
    terrainFade = data.terrainFade;
    hasTransmissive = data.hasTransmissive;

    const nextFams: FamilyGpuEntry[] = [];
    const nextChunks: SpatialChunk[] = [];
    for (const fData of data.families) {
      const fam = fData.family;
      if (fam.vertexCount === 0 || fData.instanceCount === 0) continue;
      nextFams.push({
        familyId: fam.familyId,
        posBuf: makeBuffer(device, fam.positions, GPUBufferUsage.VERTEX, `fam-${fam.familyId}-pos`),
        normBuf: makeBuffer(device, fam.normals, GPUBufferUsage.VERTEX, `fam-${fam.familyId}-norm`),
        matBuf: makeBuffer(device, fam.matIds, GPUBufferUsage.VERTEX, `fam-${fam.familyId}-mat`),
        instBuf: makeBuffer(device, new Uint8Array(fData.instanceData), GPUBufferUsage.VERTEX, `fam-${fam.familyId}-inst`),
        opaqueVertexCount: fam.opaqueVertexCount,
        transparentVertexCount: fam.transparentVertexCount,
        instanceCount: fData.instanceCount,
      });
      for (const ch of fData.chunks) nextChunks.push(ch);
    }
    families = nextFams;
    allChunks = nextChunks;
    lastGeneration = model.generation();
    shadowDirty = true;
    gizmos?.sync();
  }

  function ensureSizeTargets(w: number, h: number): void {
    if (targetW === w && targetH === h && depthTex && skyDimsTex && skyBindGroup) return;
    targetW = w;
    targetH = h;
    depthTex?.destroy();
    skyDimsTex?.destroy();
    depthTex = device.createTexture({
      label: "main-depth",
      size: [w, h],
      format: "depth24plus-stencil8",
      usage: GPUTextureUsage.RENDER_ATTACHMENT,
    });
    skyDimsTex = device.createTexture({
      label: "sky-dims",
      size: [w, h],
      format: "rgba8unorm",
      usage: GPUTextureUsage.TEXTURE_BINDING,
    });
    skyBindGroup = device.createBindGroup({
      layout: skyBgl,
      entries: [
        { binding: 0, resource: { buffer: compUbo } },
        { binding: 1, resource: skyDimsTex.createView() },
      ],
    });
  }

  function syncUniforms(w: number, h: number, tier: QualityMode): void {
    const sDir = sunDirection(sun.azimuthDeg, sun.elevationDeg);
    computeViewProj(camera, w, h, true, viewProj);
    computeViewProj(camera, w, h, false, frustumPlanesGl);
    extractFrustumPlanes(frustumPlanesGl, frustumPlanes);
    computeViewMatrix(camera, viewMat);
    computeLightViewProj(sceneBounds, sDir, true, lightViewProj);

    frameData.fill(0);
    frameData.set(viewProj, 0);
    frameData.set(viewMat, 16);
    frameData.set(lightViewProj, 32);
    frameData[48] = camera.eye[0];
    frameData[49] = camera.eye[1];
    frameData[50] = camera.eye[2];
    frameData[51] = 1;
    frameData[52] = sDir[0];
    frameData[53] = sDir[1];
    frameData[54] = sDir[2];
    frameData[55] = tier === "presentation" ? 1 : 0;
    if (sectionBox) {
      frameData[56] = sectionBox.min[0];
      frameData[57] = sectionBox.min[1];
      frameData[58] = sectionBox.min[2];
      frameData[59] = 1;
      frameData[60] = sectionBox.max[0];
      frameData[61] = sectionBox.max[1];
      frameData[62] = sectionBox.max[2];
      frameData[63] = 1;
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
    frameData[77] = tier === "presentation" ? 1 : 0;
    frameData[78] = 1 / SHADOW_SIZE;
    frameData[79] = hasSiteTerrain ? 1 : 0;
    frameData[80] = terrainFade[0];
    frameData[81] = terrainFade[1];
    frameData[82] = terrainFade[2];
    frameData[83] = terrainFade[3];
    device.queue.writeBuffer(frameUbo, 0, frameData);

    const basis = computeCameraBasis(camera, w, h);
    compData.fill(0);
    compData[32] = basis.fwd[0];
    compData[33] = basis.fwd[1];
    compData[34] = basis.fwd[2];
    compData[35] = basis.tanHalfFov;
    compData[36] = basis.right[0];
    compData[37] = basis.right[1];
    compData[38] = basis.right[2];
    compData[39] = basis.aspect;
    compData[40] = basis.up[0];
    compData[41] = basis.up[1];
    compData[42] = basis.up[2];
    compData[53] = styleToCode(style);
    compData[54] = tier === "presentation" ? 1 : 0;
    compData[55] = hasSiteTerrain ? 1 : 0;
    compData[56] = sDir[0];
    compData[57] = sDir[1];
    compData[58] = sDir[2];
    device.queue.writeBuffer(compUbo, 0, compData);
  }

  function renderFrame(): void {
    if (disposed) return;
    if (model.generation() !== lastGeneration) {
      uploadScene(extractCanonicalScene(model, chunkSize));
    }
    const t0 = performance.now();
    const w = Math.max(1, canvas.width);
    const h = Math.max(1, canvas.height);
    ensureSizeTargets(w, h);
    syncUniforms(w, h, effectiveTier);

    const encoder = device.createCommandEncoder();
    if (effectiveTier === "presentation" && shadowDirty) {
      const sp = encoder.beginRenderPass({
        colorAttachments: [],
        depthStencilAttachment: {
          view: shadowView,
          depthClearValue: 1,
          depthLoadOp: "clear",
          depthStoreOp: "store",
        },
      });
      sp.setPipeline(shadowPipeline);
      sp.setBindGroup(0, shadowBindGroup);
      for (const f of families) {
        if (f.opaqueVertexCount === 0) continue;
        sp.setVertexBuffer(0, f.posBuf);
        sp.setVertexBuffer(1, f.normBuf);
        sp.setVertexBuffer(2, f.matBuf);
        sp.setVertexBuffer(3, f.instBuf);
        sp.draw(f.opaqueVertexCount, f.instanceCount, 0, 0);
      }
      sp.end();
      shadowDirty = false;
    }

    const visibleChunks = selectVisibleChunks(allChunks, frustumPlanes, camera.eye, maxInstancesPerFrame);
    const famMap = new Map<number, FamilyGpuEntry>();
    for (const f of families) famMap.set(f.familyId, f);

    const offTex = useOffscreenPresent
      ? device.createTexture({
          size: [w, h],
          format,
          usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC,
        })
      : null;
    const colorView = offTex ? offTex.createView() : gpuCtx!.getCurrentTexture().createView();

    const pass = encoder.beginRenderPass({
      colorAttachments: [
        {
          view: colorView,
          clearValue: { r: BG_COLOR[0], g: BG_COLOR[1], b: BG_COLOR[2], a: 1 },
          loadOp: "clear",
          storeOp: "store",
        },
      ],
      depthStencilAttachment: {
        view: depthTex!.createView(),
        depthClearValue: 1,
        depthLoadOp: "clear",
        depthStoreOp: "store",
        stencilClearValue: 0,
        stencilLoadOp: "clear",
        stencilStoreOp: "store",
      },
    });

    pass.setPipeline(skyPipeline);
    pass.setBindGroup(0, skyBindGroup!);
    pass.draw(3, 1, 0, 0);

    if (pbrBindGroup) {
      pass.setPipeline(opaquePipeline);
      pass.setBindGroup(0, pbrBindGroup);
      for (const ch of visibleChunks) {
        const f = famMap.get(ch.familyId);
        if (!f || f.opaqueVertexCount === 0) continue;
        pass.setVertexBuffer(0, f.posBuf);
        pass.setVertexBuffer(1, f.normBuf);
        pass.setVertexBuffer(2, f.matBuf);
        pass.setVertexBuffer(3, f.instBuf);
        pass.draw(f.opaqueVertexCount, ch.count, 0, ch.start);
      }

      if (hasTransmissive) {
        pass.setPipeline(glassPipeline);
        pass.setBindGroup(0, pbrBindGroup);
        for (const ch of visibleChunks) {
          const f = famMap.get(ch.familyId);
          if (!f || f.transparentVertexCount === 0) continue;
          pass.setVertexBuffer(0, f.posBuf);
          pass.setVertexBuffer(1, f.normBuf);
          pass.setVertexBuffer(2, f.matBuf);
          pass.setVertexBuffer(3, f.instBuf);
          pass.draw(f.transparentVertexCount, ch.count, f.opaqueVertexCount, ch.start);
        }
      }
    }
    pass.end();
    device.queue.submit([encoder.finish()]);
    offTex?.destroy();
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
    if (typeof requestAnimationFrame === "function") requestAnimationFrame(run);
    else setTimeout(run, 0);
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
    backend: "webgpu",
    setCamera(eye: Vec3, target: Vec3, fovY: number): void {
      camera = { eye: [eye[0], eye[1], eye[2]], target: [target[0], target[1], target[2]], fovY };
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
      shadowDirty = true;
      scheduleRender();
    },
    setSun(azimuthDeg: number, elevationDeg: number): void {
      sun = { azimuthDeg, elevationDeg };
      shadowDirty = true;
      scheduleRender();
    },
    setDateTime(iso: string): void {
      if (typeof model.solarPosition === "function") {
        const parsed = JSON.parse(model.solarPosition(iso)) as { azimuthDeg: number; elevationDeg: number };
        sun = { azimuthDeg: parsed.azimuthDeg, elevationDeg: parsed.elevationDeg };
      } else {
        const angles = solarPositionIso(iso, 0, 0, 0);
        sun = { azimuthDeg: angles.azimuthModelDeg, elevationDeg: angles.elevationDeg };
      }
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
      const px = cssToCanvasPixel(canvas, x, y, false);
      if (!px) return null;
      syncUniforms(w, h, effectiveTier);

      const pTex = device.createTexture({
        size: [w, h],
        format: "rgba8uint",
        usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC,
      });
      const pDepth = device.createTexture({
        size: [w, h],
        format: "depth24plus",
        usage: GPUTextureUsage.RENDER_ATTACHMENT,
      });
      const readBuf = device.createBuffer({
        size: 256,
        usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
      });
      const enc = device.createCommandEncoder();
      const pass = enc.beginRenderPass({
        colorAttachments: [
          { view: pTex.createView(), clearValue: { r: 0, g: 0, b: 0, a: 0 }, loadOp: "clear", storeOp: "store" },
        ],
        depthStencilAttachment: { view: pDepth.createView(), depthClearValue: 1, depthLoadOp: "clear", depthStoreOp: "store" },
      });
      pass.setPipeline(pickPipeline);
      pass.setBindGroup(0, shadowBindGroup);
      for (const f of families) {
        const vc = f.opaqueVertexCount + f.transparentVertexCount;
        if (vc === 0) continue;
        pass.setVertexBuffer(0, f.posBuf);
        pass.setVertexBuffer(1, f.normBuf);
        pass.setVertexBuffer(2, f.matBuf);
        pass.setVertexBuffer(3, f.instBuf);
        pass.draw(vc, f.instanceCount, 0, 0);
      }
      pass.end();
      enc.copyTextureToBuffer(
        { texture: pTex, origin: { x: px[0], y: px[1] } },
        { buffer: readBuf, bytesPerRow: 256 },
        { width: 1, height: 1 },
      );
      device.queue.submit([enc.finish()]);
      await readBuf.mapAsync(GPUMapMode.READ);
      const data = new Uint8Array(readBuf.getMappedRange(0, 4));
      const idVal = data[0]! | (data[1]! << 8) | (data[2]! << 16);
      readBuf.unmap();
      readBuf.destroy();
      pTex.destroy();
      pDepth.destroy();
      if (idVal === 0) return null;
      return model.entityName(idVal - 1) || null;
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
      if (refineTimer !== null) clearTimeout(refineTimer);
      gizmos?.dispose();
      freeFamilies();
      materialsTex?.destroy();
      depthTex?.destroy();
      skyDimsTex?.destroy();
      shadowTex.destroy();
      frameUbo.destroy();
      compUbo.destroy();
      device.destroy();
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
