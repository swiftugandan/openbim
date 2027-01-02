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
  hasTransmissiveMaterial,
  isPointInsideBox,
  normalizeSectionBox,
  styleToCode,
  sunDirection,
} from "./math";
import { WGSL_SHADER } from "./shaders";

const UNIFORM_BYTES = 288; // 2 * mat4 (128) + 10 * vec4 (160)
const SHADOW_SIZE = 2048;
const READBACK_BYTES_PER_ROW = 256;
const REFINE_DELAY_MS = 100;

interface ModelWithFlags extends BimModel {
  entityFlags?(): Uint32Array;
}

function alignBytesPerRow(width: number): number {
  return Math.ceil((width * 4) / 256) * 256;
}

function createStorageBuffer(device: GPUDevice, view: Float32Array | Uint32Array, label: string): GPUBuffer {
  const size = Math.max(16, Math.ceil(view.byteLength / 4) * 4);
  const buffer = device.createBuffer({
    label,
    size,
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
  });
  if (view.byteLength > 0) {
    // Zero-copy upload straight from the WebAssembly linear-memory view.
    device.queue.writeBuffer(buffer, 0, view.buffer as ArrayBuffer, view.byteOffset, view.byteLength);
  }
  return buffer;
}

export async function createWebGPUViewport(
  canvas: HTMLCanvasElement,
  model: BimModel,
  adapter: GPUAdapter,
  useOffscreenPresent = false,
): Promise<Viewport> {
  // On software SwiftShader adapters in headless Chrome, swapchain presentation through
  // canvas.getContext("webgpu") destroys the Dawn device even on an empty clear pass.
  // Rendering to an offscreen rgba8unorm texture and blitting to Canvas2D runs the exact
  // same WebGPU shaders, buffers, stencil caps, and pick pass without triggering that crash.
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

  const device = await adapter.requestDevice();
  const format: GPUTextureFormat = useOffscreenPresent
    ? "rgba8unorm"
    : navigator.gpu.getPreferredCanvasFormat();
  if (gpuCtx) {
    gpuCtx.configure({ device, format, alphaMode: "opaque" });
  }

  const shaderModule = device.createShaderModule({ label: "openbim-wgsl", code: WGSL_SHADER });

  // Interactive / shadow / sky / pick bind group layout (without shadowMap to avoid attachment conflict).
  const shadowBindGroupLayout = device.createBindGroupLayout({
    label: "openbim-shadow-bgl",
    entries: [
      { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
      { binding: 1, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 2, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 3, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 4, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 5, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 6, visibility: GPUShaderStage.FRAGMENT, buffer: { type: "read-only-storage" } },
      { binding: 9, visibility: GPUShaderStage.FRAGMENT, buffer: { type: "read-only-storage" } },
    ],
  });
  const shadowPipelineLayout = device.createPipelineLayout({ bindGroupLayouts: [shadowBindGroupLayout] });

  // Main presentation bind group layout (includes shadowMap + comparison sampler).
  const mainBindGroupLayout = device.createBindGroupLayout({
    label: "openbim-main-bgl",
    entries: [
      { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
      { binding: 1, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 2, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 3, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 4, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 5, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 6, visibility: GPUShaderStage.FRAGMENT, buffer: { type: "read-only-storage" } },
      { binding: 7, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: "depth" } },
      { binding: 8, visibility: GPUShaderStage.FRAGMENT, sampler: { type: "comparison" } },
      { binding: 9, visibility: GPUShaderStage.FRAGMENT, buffer: { type: "read-only-storage" } },
    ],
  });
  const mainPipelineLayout = device.createPipelineLayout({ bindGroupLayouts: [mainBindGroupLayout] });

  const [skyPipeline, interactivePipeline, pickPipeline] = await Promise.all([
    device.createRenderPipelineAsync({
      label: "sky",
      layout: shadowPipelineLayout,
      vertex: { module: shaderModule, entryPoint: "vs_sky" },
      fragment: { module: shaderModule, entryPoint: "fs_sky", targets: [{ format }] },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: {
        format: "depth24plus-stencil8",
        depthWriteEnabled: false,
        depthCompare: "always",
        stencilFront: { compare: "always", failOp: "keep", depthFailOp: "keep", passOp: "keep" },
        stencilBack: { compare: "always", failOp: "keep", depthFailOp: "keep", passOp: "keep" },
        stencilReadMask: 0x00,
        stencilWriteMask: 0x00,
      },
    }),
    device.createRenderPipelineAsync({
      label: "interactive",
      layout: shadowPipelineLayout,
      vertex: { module: shaderModule, entryPoint: "vs_main" },
      fragment: { module: shaderModule, entryPoint: "fs_interactive", targets: [{ format }] },
      primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
      depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "less" },
    }),
    device.createRenderPipelineAsync({
      label: "pick",
      layout: shadowPipelineLayout,
      vertex: { module: shaderModule, entryPoint: "vs_main" },
      fragment: { module: shaderModule, entryPoint: "fs_pick", targets: [{ format: "rgba8unorm" }] },
      primitive: { topology: "triangle-list", cullMode: "none", frontFace: "ccw" },
      depthStencil: { format: "depth24plus", depthWriteEnabled: true, depthCompare: "less" },
    }),
  ]);

  let shadowPipeline: GPURenderPipeline | null = null;
  let shadedPipeline: GPURenderPipeline | null = null;
  let glassPipeline: GPURenderPipeline | null = null;
  let boxDepthPipeline: GPURenderPipeline | null = null;
  let stencilCountPipeline: GPURenderPipeline | null = null;
  let boxCapPipeline: GPURenderPipeline | null = null;

  function getShadowPipeline(): GPURenderPipeline {
    if (!shadowPipeline) {
      shadowPipeline = device.createRenderPipeline({
        label: "shadow",
        layout: shadowPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_shadow" },
        fragment: { module: shaderModule, entryPoint: "fs_shadow", targets: [] },
        primitive: { topology: "triangle-list", cullMode: "none", frontFace: "ccw" },
        depthStencil: { format: "depth32float", depthWriteEnabled: true, depthCompare: "less" },
      });
    }
    return shadowPipeline;
  }

  function getShadedPipeline(): GPURenderPipeline {
    if (!shadedPipeline) {
      shadedPipeline = device.createRenderPipeline({
        label: "shaded",
        layout: mainPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_main" },
        fragment: { module: shaderModule, entryPoint: "fs_shaded", targets: [{ format }] },
        primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
        depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "less" },
      });
    }
    return shadedPipeline;
  }

  function getGlassPipeline(): GPURenderPipeline {
    if (!glassPipeline) {
      glassPipeline = device.createRenderPipeline({
        label: "glass",
        layout: mainPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_main" },
        fragment: {
          module: shaderModule,
          entryPoint: "fs_shaded",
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
        primitive: { topology: "triangle-list", cullMode: "none", frontFace: "ccw" },
        depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: false, depthCompare: "less" },
      });
    }
    return glassPipeline;
  }

  function getBoxPipelines(): { depth: GPURenderPipeline; stencil: GPURenderPipeline; cap: GPURenderPipeline } {
    if (!boxDepthPipeline) {
      boxDepthPipeline = device.createRenderPipeline({
        label: "box-depth",
        layout: shadowPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_box" },
        fragment: { module: shaderModule, entryPoint: "fs_empty", targets: [{ format, writeMask: 0 }] },
        primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
        depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "always" },
      });
      stencilCountPipeline = device.createRenderPipeline({
        label: "stencil-count",
        layout: shadowPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_main" },
        fragment: { module: shaderModule, entryPoint: "fs_empty", targets: [{ format, writeMask: 0 }] },
        primitive: { topology: "triangle-list", cullMode: "none", frontFace: "ccw" },
        depthStencil: {
          format: "depth24plus-stencil8",
          depthWriteEnabled: false,
          depthCompare: "less",
          stencilFront: { compare: "always", failOp: "keep", depthFailOp: "keep", passOp: "increment-wrap" },
          stencilBack: { compare: "always", failOp: "keep", depthFailOp: "keep", passOp: "decrement-wrap" },
          stencilReadMask: 0xff,
          stencilWriteMask: 0xff,
        },
      });
      boxCapPipeline = device.createRenderPipeline({
        label: "box-cap",
        layout: shadowPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_box" },
        fragment: { module: shaderModule, entryPoint: "fs_box", targets: [{ format }] },
        primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
        depthStencil: {
          format: "depth24plus-stencil8",
          depthWriteEnabled: true,
          depthCompare: "always",
          stencilFront: { compare: "not-equal", failOp: "keep", depthFailOp: "keep", passOp: "keep" },
          stencilBack: { compare: "not-equal", failOp: "keep", depthFailOp: "keep", passOp: "keep" },
          stencilReadMask: 0xff,
          stencilWriteMask: 0x00,
        },
      });
    }
    return { depth: boxDepthPipeline, stencil: stencilCountPipeline!, cap: boxCapPipeline! };
  }

  const shadowTex = device.createTexture({
    label: "openbim-shadow-map",
    size: [SHADOW_SIZE, SHADOW_SIZE],
    format: "depth32float",
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING,
  });
  const shadowTexView = shadowTex.createView();
  const shadowSampler = device.createSampler({
    label: "openbim-shadow-sampler",
    compare: "less-equal",
    magFilter: "linear",
    minFilter: "linear",
  });

  const opaqueUniformBuffer = device.createBuffer({
    label: "openbim-uniforms-opaque",
    size: UNIFORM_BYTES,
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
  });
  const glassUniformBuffer = device.createBuffer({
    label: "openbim-uniforms-glass",
    size: UNIFORM_BYTES,
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
  });
  const uniformData = new Float32Array(UNIFORM_BYTES / 4);
  const viewProjView = uniformData.subarray(0, 16);
  const lightViewProjView = uniformData.subarray(16, 32);

  const pickReadbackBuffer = device.createBuffer({
    label: "openbim-pick-readback",
    size: READBACK_BYTES_PER_ROW,
    usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
  });

  let posBuf: GPUBuffer | null = null;
  let normBuf: GPUBuffer | null = null;
  let idxBuf: GPUBuffer | null = null;
  let triBuf: GPUBuffer | null = null;
  let triMatBuf: GPUBuffer | null = null;
  let matBuf: GPUBuffer | null = null;
  let entFlagsBuf: GPUBuffer | null = null;
  let shadowBindGroup: GPUBindGroup | null = null;
  let opaqueBindGroup: GPUBindGroup | null = null;
  let glassBindGroup: GPUBindGroup | null = null;
  let drawVertexCount = 0;
  let matCount = 1;
  let hasTriMat = 0;
  let hasSiteTerrain = false;
  let terrainFade: readonly [number, number, number, number] = [0, 0, 0, 0];
  let sceneHasGlass = false;
  let uploadedGeneration = -1;
  let sceneBounds: SceneBounds = computeSceneBounds(new Float32Array(0));

  let dsTex: GPUTexture | null = null;
  let dsW = 0;
  let dsH = 0;

  let presentTex: GPUTexture | null = null;
  let presentReadback: GPUBuffer | null = null;
  let presentBytesPerRow = 0;
  let presentPixels: Uint8ClampedArray<ArrayBuffer> | null = null;
  let presentW = 0;
  let presentH = 0;

  let pickTex: GPUTexture | null = null;
  let pickDepthTex: GPUTexture | null = null;
  let pickW = 0;
  let pickH = 0;

  let camera: CameraState = defaultCamera();
  let sun: SunState = defaultSun();
  let style: RenderStyle = "realistic";
  let requestedQuality: QualityMode = "presentation";
  let effectiveQuality: QualityMode = "interactive";
  let sectionBox: SectionBox | null = null;
  const timer = new FrameTimer();
  let dirty = true;
  let rafId = 0;
  let refineTimer: ReturnType<typeof setTimeout> | null = null;
  let presenting = false;
  let disposed = false;
  let pickChain: Promise<unknown> = Promise.resolve();

  function destroyGeometryBuffers(): void {
    posBuf?.destroy();
    normBuf?.destroy();
    idxBuf?.destroy();
    triBuf?.destroy();
    triMatBuf?.destroy();
    matBuf?.destroy();
    entFlagsBuf?.destroy();
    posBuf = normBuf = idxBuf = triBuf = triMatBuf = matBuf = entFlagsBuf = null;
    shadowBindGroup = opaqueBindGroup = glassBindGroup = null;
  }

  function uploadGeometry(): void {
    destroyGeometryBuffers();
    // Re-fetch every view fresh from wasm memory on generation bump (never retain stale views).
    const positions = model.positions();
    const normals = model.normals();
    const indices = model.indices();
    const triEntity = model.triangleEntity();
    const triMaterial = model.triangleMaterial?.();
    const rawMats = model.materials?.();
    const rawFlags = (model as ModelWithFlags).entityFlags?.();
    const mats = rawMats && rawMats.length >= MATERIAL_STRIDE ? rawMats : DEFAULT_MATERIAL_DATA;

    matCount = Math.max(1, Math.floor(mats.length / MATERIAL_STRIDE));
    sceneHasGlass = hasTransmissiveMaterial(mats);
    hasTriMat = triMaterial && triMaterial.length > 0 ? 1 : 0;
    const tf = computeTerrainFade(positions, indices, triEntity, rawFlags);
    hasSiteTerrain = tf.hasSite;
    terrainFade = tf.fade;
    sceneBounds = computeSceneBounds(positions);

    posBuf = createStorageBuffer(device, positions, "positions");
    normBuf = createStorageBuffer(device, normals, "normals");
    idxBuf = createStorageBuffer(device, indices, "indices");
    triBuf = createStorageBuffer(device, triEntity, "triEntity");
    triMatBuf = createStorageBuffer(
      device,
      triMaterial && triMaterial.length > 0 ? triMaterial : new Uint32Array(1),
      "triMaterial",
    );
    matBuf = createStorageBuffer(device, mats, "materials");
    entFlagsBuf = createStorageBuffer(
      device,
      rawFlags && rawFlags.length > 0 ? rawFlags : new Uint32Array(1),
      "entityFlags",
    );

    shadowBindGroup = device.createBindGroup({
      layout: shadowBindGroupLayout,
      entries: [
        { binding: 0, resource: { buffer: opaqueUniformBuffer } },
        { binding: 1, resource: { buffer: posBuf } },
        { binding: 2, resource: { buffer: normBuf } },
        { binding: 3, resource: { buffer: idxBuf } },
        { binding: 4, resource: { buffer: triBuf } },
        { binding: 5, resource: { buffer: triMatBuf } },
        { binding: 6, resource: { buffer: matBuf } },
        { binding: 9, resource: { buffer: entFlagsBuf } },
      ],
    });

    opaqueBindGroup = device.createBindGroup({
      layout: mainBindGroupLayout,
      entries: [
        { binding: 0, resource: { buffer: opaqueUniformBuffer } },
        { binding: 1, resource: { buffer: posBuf } },
        { binding: 2, resource: { buffer: normBuf } },
        { binding: 3, resource: { buffer: idxBuf } },
        { binding: 4, resource: { buffer: triBuf } },
        { binding: 5, resource: { buffer: triMatBuf } },
        { binding: 6, resource: { buffer: matBuf } },
        { binding: 7, resource: shadowTexView },
        { binding: 8, resource: shadowSampler },
        { binding: 9, resource: { buffer: entFlagsBuf } },
      ],
    });

    glassBindGroup = device.createBindGroup({
      layout: mainBindGroupLayout,
      entries: [
        { binding: 0, resource: { buffer: glassUniformBuffer } },
        { binding: 1, resource: { buffer: posBuf } },
        { binding: 2, resource: { buffer: normBuf } },
        { binding: 3, resource: { buffer: idxBuf } },
        { binding: 4, resource: { buffer: triBuf } },
        { binding: 5, resource: { buffer: triMatBuf } },
        { binding: 6, resource: { buffer: matBuf } },
        { binding: 7, resource: shadowTexView },
        { binding: 8, resource: shadowSampler },
        { binding: 9, resource: { buffer: entFlagsBuf } },
      ],
    });

    drawVertexCount = Math.min(triEntity.length * 3, indices.length);
    uploadedGeneration = model.generation();
  }

  function ensureDepthStencil(w: number, h: number): GPUTexture {
    if (dsTex && dsW === w && dsH === h) return dsTex;
    dsTex?.destroy();
    dsW = w;
    dsH = h;
    dsTex = device.createTexture({
      size: [w, h],
      format: "depth24plus-stencil8",
      usage: GPUTextureUsage.RENDER_ATTACHMENT,
    });
    return dsTex;
  }

  function ensurePresentTargets(w: number, h: number): {
    texture: GPUTexture;
    readback: GPUBuffer;
    bytesPerRow: number;
    pixels: Uint8ClampedArray<ArrayBuffer>;
  } {
    if (presentTex && presentReadback && presentPixels && presentW === w && presentH === h) {
      return {
        texture: presentTex,
        readback: presentReadback,
        bytesPerRow: presentBytesPerRow,
        pixels: presentPixels,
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
      usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC,
    });
    presentReadback = device.createBuffer({
      size: presentBytesPerRow * h,
      usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
    });
    presentPixels = new Uint8ClampedArray(new ArrayBuffer(w * h * 4));
    return {
      texture: presentTex,
      readback: presentReadback,
      bytesPerRow: presentBytesPerRow,
      pixels: presentPixels,
    };
  }

  function ensurePickTargets(w: number, h: number): { color: GPUTexture; depth: GPUTexture } {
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
      usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC,
    });
    pickDepthTex = device.createTexture({
      size: [w, h],
      format: "depth24plus",
      usage: GPUTextureUsage.RENDER_ATTACHMENT,
    });
    return { color: pickTex, depth: pickDepthTex };
  }

  function writeUniforms(w: number, h: number, useShadows: boolean): void {
    computeViewProj(camera, w, h, true, viewProjView);
    const sd = sunDirection(sun.azimuthDeg, sun.elevationDeg);
    computeLightViewProj(sceneBounds, sd, true, lightViewProjView);
    const basis = computeCameraBasis(camera, w, h);
    const cap = capColorForStyle(style);

    if (sectionBox !== null) {
      uniformData[32] = sectionBox.min[0];
      uniformData[33] = sectionBox.min[1];
      uniformData[34] = sectionBox.min[2];
      uniformData[35] = 1.0;
      uniformData[36] = sectionBox.max[0];
      uniformData[37] = sectionBox.max[1];
      uniformData[38] = sectionBox.max[2];
      uniformData[39] = matCount;
    } else {
      uniformData[32] = 0;
      uniformData[33] = 0;
      uniformData[34] = 0;
      uniformData[35] = 0;
      uniformData[36] = 0;
      uniformData[37] = 0;
      uniformData[38] = 0;
      uniformData[39] = matCount;
    }
    uniformData[40] = cap[0];
    uniformData[41] = cap[1];
    uniformData[42] = cap[2];
    uniformData[43] = cap[3];

    uniformData[44] = camera.eye[0];
    uniformData[45] = camera.eye[1];
    uniformData[46] = camera.eye[2];
    uniformData[47] = sceneHasGlass ? 1.0 : 0.0; // opaque passMode

    uniformData[48] = sd[0];
    uniformData[49] = sd[1];
    uniformData[50] = sd[2];
    uniformData[51] = useShadows ? 1.0 : 0.0;

    uniformData[52] = styleToCode(style);
    uniformData[53] = effectiveQuality === "presentation" ? 1.0 : 0.0;
    uniformData[54] = hasTriMat;
    uniformData[55] = hasSiteTerrain ? 1.0 : 0.0;

    uniformData[56] = basis.fwd[0];
    uniformData[57] = basis.fwd[1];
    uniformData[58] = basis.fwd[2];
    uniformData[59] = basis.tanHalfFov;

    uniformData[60] = basis.right[0];
    uniformData[61] = basis.right[1];
    uniformData[62] = basis.right[2];
    uniformData[63] = basis.aspect;

    uniformData[64] = basis.up[0];
    uniformData[65] = basis.up[1];
    uniformData[66] = basis.up[2];
    uniformData[67] = 0;

    uniformData[68] = terrainFade[0];
    uniformData[69] = terrainFade[1];
    uniformData[70] = terrainFade[2];
    uniformData[71] = terrainFade[3];

    device.queue.writeBuffer(opaqueUniformBuffer, 0, uniformData.buffer as ArrayBuffer, uniformData.byteOffset, UNIFORM_BYTES);

    if (sceneHasGlass) {
      uniformData[47] = 2.0; // glass passMode
      device.queue.writeBuffer(glassUniformBuffer, 0, uniformData.buffer as ArrayBuffer, uniformData.byteOffset, UNIFORM_BYTES);
    }
  }

  function encodeScene(
    encoder: GPUCommandEncoder,
    colorView: GPUTextureView,
    dsView: GPUTextureView,
    useShadows: boolean,
  ): void {
    const clearValue = { r: BG_COLOR[0], g: BG_COLOR[1], b: BG_COLOR[2], a: BG_COLOR[3] };
    if (drawVertexCount === 0 || !opaqueBindGroup || !shadowBindGroup) {
      const pass = encoder.beginRenderPass({
        colorAttachments: [{ view: colorView, clearValue, loadOp: "clear", storeOp: "store" }],
        depthStencilAttachment: {
          view: dsView,
          depthClearValue: 1.0,
          depthLoadOp: "clear",
          depthStoreOp: "discard",
          stencilClearValue: 0,
          stencilLoadOp: "clear",
          stencilStoreOp: "discard",
        },
      });
      if (shadowBindGroup) {
        pass.setBindGroup(0, shadowBindGroup);
        pass.setPipeline(skyPipeline);
        pass.draw(3);
      }
      pass.end();
      return;
    }

    if (useShadows) {
      const shadowPass = encoder.beginRenderPass({
        colorAttachments: [],
        depthStencilAttachment: {
          view: shadowTexView,
          depthClearValue: 1.0,
          depthLoadOp: "clear",
          depthStoreOp: "store",
        },
      });
      shadowPass.setBindGroup(0, shadowBindGroup);
      shadowPass.setPipeline(getShadowPipeline());
      shadowPass.draw(drawVertexCount);
      shadowPass.end();
    }

    const activeBindGroup = useShadows ? opaqueBindGroup : shadowBindGroup;
    const activeOpaquePipeline = useShadows ? getShadedPipeline() : interactivePipeline;

    if (sectionBox !== null && !isPointInsideBox(camera.eye, sectionBox)) {
      const box = getBoxPipelines();
      const stencilPass = encoder.beginRenderPass({
        colorAttachments: [{ view: colorView, clearValue, loadOp: "clear", storeOp: "store" }],
        depthStencilAttachment: {
          view: dsView,
          depthClearValue: 1.0,
          depthLoadOp: "clear",
          depthStoreOp: "store",
          stencilClearValue: 0,
          stencilLoadOp: "clear",
          stencilStoreOp: "store",
        },
      });
      stencilPass.setBindGroup(0, shadowBindGroup);
      stencilPass.setPipeline(box.depth);
      stencilPass.draw(36);
      stencilPass.setPipeline(box.stencil);
      stencilPass.draw(drawVertexCount);
      stencilPass.end();

      const mainPass = encoder.beginRenderPass({
        colorAttachments: [{ view: colorView, loadOp: "load", storeOp: "store" }],
        depthStencilAttachment: {
          view: dsView,
          depthClearValue: 1.0,
          depthLoadOp: "clear",
          depthStoreOp: "discard",
          stencilLoadOp: "load",
          stencilStoreOp: "discard",
        },
      });
      mainPass.setBindGroup(0, shadowBindGroup);
      mainPass.setPipeline(skyPipeline);
      mainPass.draw(3);
      mainPass.setStencilReference(0);
      mainPass.setPipeline(box.cap);
      mainPass.draw(36);
      mainPass.setBindGroup(0, activeBindGroup);
      mainPass.setPipeline(activeOpaquePipeline);
      mainPass.draw(drawVertexCount);
      if (sceneHasGlass && glassBindGroup) {
        mainPass.setBindGroup(0, glassBindGroup);
        mainPass.setPipeline(getGlassPipeline());
        mainPass.draw(drawVertexCount);
      }
      mainPass.end();
      return;
    }

    const pass = encoder.beginRenderPass({
      colorAttachments: [{ view: colorView, clearValue, loadOp: "clear", storeOp: "store" }],
      depthStencilAttachment: {
        view: dsView,
        depthClearValue: 1.0,
        depthLoadOp: "clear",
        depthStoreOp: "discard",
        stencilClearValue: 0,
        stencilLoadOp: "clear",
        stencilStoreOp: "discard",
      },
    });
    pass.setBindGroup(0, shadowBindGroup);
    pass.setPipeline(skyPipeline);
    pass.draw(3);
    pass.setBindGroup(0, activeBindGroup);
    pass.setPipeline(activeOpaquePipeline);
    pass.draw(drawVertexCount);
    if (sceneHasGlass && glassBindGroup) {
      pass.setBindGroup(0, glassBindGroup);
      pass.setPipeline(getGlassPipeline());
      pass.draw(drawVertexCount);
    }
    pass.end();
  }

  function renderFrame(): void {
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

    const useShadows = effectiveQuality === "presentation" && drawVertexCount > 0;
    const dsView = ensureDepthStencil(w, h).createView();
    writeUniforms(w, h, useShadows);

    if (gpuCtx) {
      const colorView = gpuCtx.getCurrentTexture().createView();
      const encoder = device.createCommandEncoder();
      encodeScene(encoder, colorView, dsView, useShadows);
      device.queue.submit([encoder.finish()]);
      timer.record(performance.now() - t0);
      return;
    }

    presenting = true;
    const target = ensurePresentTargets(w, h);
    const encoder = device.createCommandEncoder();
    encodeScene(encoder, target.texture.createView(), dsView, useShadows);
    encoder.copyTextureToBuffer(
      { texture: target.texture },
      { buffer: target.readback, bytesPerRow: target.bytesPerRow },
      { width: w, height: h },
    );
    device.queue.submit([encoder.finish()]);

    const rowBytes = w * 4;
    void target.readback
      .mapAsync(GPUMapMode.READ)
      .then(() => {
        if (disposed) return;
        const mapped = new Uint8Array(target.readback.getMappedRange());
        for (let y = 0; y < h; y++) {
          const srcStart = y * target.bytesPerRow;
          target.pixels.set(mapped.subarray(srcStart, srcStart + rowBytes), y * rowBytes);
        }
        target.readback.unmap();
        ctx2d!.putImageData(new ImageData(target.pixels, w, h), 0, 0);
        timer.record(performance.now() - t0);
      })
      .catch(() => {
        // Ignore cancellation if disposed while mapping.
      })
      .finally(() => {
        presenting = false;
        if (dirty && !disposed) {
          scheduleRender();
        }
      });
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

  async function doPick(x: number, y: number): Promise<string | null> {
    if (disposed) return null;
    if (model.generation() !== uploadedGeneration) {
      uploadGeometry();
    }
    const w = canvas.width;
    const h = canvas.height;
    const coords = cssToCanvasPixel(canvas, x, y, false);
    if (!coords || drawVertexCount === 0 || !shadowBindGroup) return null;

    const targets = ensurePickTargets(w, h);
    writeUniforms(w, h, false);

    const encoder = device.createCommandEncoder();
    const pass = encoder.beginRenderPass({
      colorAttachments: [
        {
          view: targets.color.createView(),
          clearValue: { r: 0, g: 0, b: 0, a: 0 },
          loadOp: "clear",
          storeOp: "store",
        },
      ],
      depthStencilAttachment: {
        view: targets.depth.createView(),
        depthClearValue: 1.0,
        depthLoadOp: "clear",
        depthStoreOp: "discard",
      },
    });
    pass.setBindGroup(0, shadowBindGroup);
    pass.setPipeline(pickPipeline);
    pass.draw(drawVertexCount);
    pass.end();

    encoder.copyTextureToBuffer(
      { texture: targets.color, origin: { x: coords[0], y: coords[1] } },
      { buffer: pickReadbackBuffer, bytesPerRow: READBACK_BYTES_PER_ROW },
      { width: 1, height: 1 },
    );
    device.queue.submit([encoder.finish()]);

    await pickReadbackBuffer.mapAsync(GPUMapMode.READ);
    const bytes = new Uint8Array(pickReadbackBuffer.getMappedRange(0, 4));
    const id = (bytes[0] ?? 0) | ((bytes[1] ?? 0) << 8) | ((bytes[2] ?? 0) << 16);
    pickReadbackBuffer.unmap();

    if (id === 0) return null;
    return model.entityName(id - 1) || null;
  }

  uploadGeometry();
  scheduleRender();
  scheduleRefine();

  return {
    backend: "webgpu",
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
    pick(x: number, y: number): Promise<string | null> {
      const next = pickChain.then(() => doPick(x, y));
      pickChain = next.catch(() => undefined);
      return next;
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
      destroyGeometryBuffers();
      shadowTex.destroy();
      dsTex?.destroy();
      presentTex?.destroy();
      presentReadback?.destroy();
      pickTex?.destroy();
      pickDepthTex?.destroy();
      opaqueUniformBuffer.destroy();
      glassUniformBuffer.destroy();
      pickReadbackBuffer.destroy();
      device.destroy();
    },
  };
}
