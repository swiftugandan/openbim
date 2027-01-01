import type { BimModel, CameraState, FrameStats, SectionBox, Vec3, Viewport } from "../types";
import {
  BG_COLOR,
  CAP_COLOR,
  FrameTimer,
  computeViewProj,
  cssToCanvasPixel,
  defaultCamera,
  isPointInsideBox,
  normalizeSectionBox,
} from "./math";
import { WGSL_SHADER } from "./shaders";

const UNIFORM_BYTES = 112; // mat4 (64) + 3 * vec4 (48)
const READBACK_BYTES_PER_ROW = 256;

function alignBytesPerRow(width: number): number {
  return Math.ceil((width * 4) / 256) * 256;
}

function createStorageBuffer(device: GPUDevice, view: Float32Array | Uint32Array, label: string): GPUBuffer {
  const size = Math.max(4, Math.ceil(view.byteLength / 4) * 4);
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

  const bindGroupLayout = device.createBindGroupLayout({
    label: "openbim-bgl",
    entries: [
      { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
      { binding: 1, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 2, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 3, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 4, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
    ],
  });
  const pipelineLayout = device.createPipelineLayout({ bindGroupLayouts: [bindGroupLayout] });

  const boxDepthPipeline = device.createRenderPipeline({
    label: "box-depth",
    layout: pipelineLayout,
    vertex: { module: shaderModule, entryPoint: "vs_box" },
    fragment: { module: shaderModule, entryPoint: "fs_empty", targets: [{ format, writeMask: 0 }] },
    primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
    depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "always" },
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
      stencilReadMask: 0xff,
      stencilWriteMask: 0xff,
    },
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
      stencilReadMask: 0xff,
      stencilWriteMask: 0x00,
    },
  });

  const shadedPipeline = device.createRenderPipeline({
    label: "shaded",
    layout: pipelineLayout,
    vertex: { module: shaderModule, entryPoint: "vs_main" },
    fragment: { module: shaderModule, entryPoint: "fs_shaded", targets: [{ format }] },
    primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
    depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "less" },
  });

  const pickPipeline = device.createRenderPipeline({
    label: "pick",
    layout: pipelineLayout,
    vertex: { module: shaderModule, entryPoint: "vs_main" },
    fragment: { module: shaderModule, entryPoint: "fs_pick", targets: [{ format: "rgba8unorm" }] },
    primitive: { topology: "triangle-list", cullMode: "none", frontFace: "ccw" },
    depthStencil: { format: "depth24plus", depthWriteEnabled: true, depthCompare: "less" },
  });

  const uniformBuffer = device.createBuffer({
    label: "openbim-uniforms",
    size: UNIFORM_BYTES,
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
  });
  const uniformData = new Float32Array(UNIFORM_BYTES / 4);
  const viewProjView = uniformData.subarray(0, 16);

  const pickReadbackBuffer = device.createBuffer({
    label: "openbim-pick-readback",
    size: READBACK_BYTES_PER_ROW,
    usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
  });

  let posBuf: GPUBuffer | null = null;
  let normBuf: GPUBuffer | null = null;
  let idxBuf: GPUBuffer | null = null;
  let triBuf: GPUBuffer | null = null;
  let bindGroup: GPUBindGroup | null = null;
  let drawVertexCount = 0;
  let uploadedGeneration = -1;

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
  let sectionBox: SectionBox | null = null;
  const timer = new FrameTimer();
  let dirty = true;
  let rafId = 0;
  let presenting = false;
  let disposed = false;
  let pickChain: Promise<unknown> = Promise.resolve();

  function destroyGeometryBuffers(): void {
    posBuf?.destroy();
    normBuf?.destroy();
    idxBuf?.destroy();
    triBuf?.destroy();
    posBuf = normBuf = idxBuf = triBuf = null;
    bindGroup = null;
  }

  function uploadGeometry(): void {
    destroyGeometryBuffers();
    // Re-fetch every view fresh from wasm memory on generation bump (never retain stale views).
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
        { binding: 4, resource: { buffer: triBuf } },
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

  function writeUniforms(w: number, h: number): void {
    computeViewProj(camera, w, h, true, viewProjView);
    if (sectionBox !== null) {
      uniformData[16] = sectionBox.min[0];
      uniformData[17] = sectionBox.min[1];
      uniformData[18] = sectionBox.min[2];
      uniformData[19] = 1.0;
      uniformData[20] = sectionBox.max[0];
      uniformData[21] = sectionBox.max[1];
      uniformData[22] = sectionBox.max[2];
      uniformData[23] = 0.0;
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
    device.queue.writeBuffer(uniformBuffer, 0, uniformData.buffer as ArrayBuffer, uniformData.byteOffset, UNIFORM_BYTES);
  }

  function encodeScene(
    encoder: GPUCommandEncoder,
    colorView: GPUTextureView,
    dsView: GPUTextureView,
  ): void {
    const clearValue = { r: BG_COLOR[0], g: BG_COLOR[1], b: BG_COLOR[2], a: BG_COLOR[3] };
    if (drawVertexCount === 0 || !bindGroup) {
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
      pass.end();
      return;
    }

    if (sectionBox !== null && !isPointInsideBox(camera.eye, sectionBox)) {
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
          depthClearValue: 1.0,
          depthLoadOp: "clear",
          depthStoreOp: "discard",
          stencilLoadOp: "load",
          stencilStoreOp: "discard",
        },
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
        depthClearValue: 1.0,
        depthLoadOp: "clear",
        depthStoreOp: "discard",
        stencilClearValue: 0,
        stencilLoadOp: "clear",
        stencilStoreOp: "discard",
      },
    });
    pass.setBindGroup(0, bindGroup);
    pass.setPipeline(shadedPipeline);
    pass.draw(drawVertexCount);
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

    const dsView = ensureDepthStencil(w, h).createView();
    writeUniforms(w, h);

    if (gpuCtx) {
      const colorView = gpuCtx.getCurrentTexture().createView();
      const encoder = device.createCommandEncoder();
      encodeScene(encoder, colorView, dsView);
      device.queue.submit([encoder.finish()]);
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

  async function doPick(x: number, y: number): Promise<string | null> {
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
    pass.setBindGroup(0, bindGroup);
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

  return {
    backend: "webgpu",
    setCamera(eye: Vec3, target: Vec3, fovY: number): void {
      camera = {
        eye: [eye[0], eye[1], eye[2]],
        target: [target[0], target[1], target[2]],
        fovY,
      };
      scheduleRender();
    },
    setSectionBox(min: Vec3, max: Vec3 | null): void {
      sectionBox = normalizeSectionBox(min, max);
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
    },
  };
}
