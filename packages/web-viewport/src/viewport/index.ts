import type { BimModel, Viewport, ViewportOptions } from "../types";
import { createWebGL2Viewport } from "./webgl2";
import { createWebGPUViewport } from "./webgpu";

function isSoftwareAdapter(adapter: GPUAdapter): boolean {
  const extended = adapter as GPUAdapter & {
    info?: { architecture?: string; description?: string };
    isFallbackAdapter?: boolean;
  };
  if (extended.isFallbackAdapter === true) {
    return true;
  }
  const arch = extended.info?.architecture?.toLowerCase() ?? "";
  const desc = extended.info?.description?.toLowerCase() ?? "";
  return arch === "swiftshader" || desc.includes("swiftshader");
}

async function tryRequestAdapter(): Promise<GPUAdapter | null> {
  if (typeof navigator === "undefined" || !navigator.gpu) {
    return null;
  }
  try {
    return await navigator.gpu.requestAdapter();
  } catch {
    return null;
  }
}

export async function createViewport(
  canvas: HTMLCanvasElement,
  model: BimModel,
  opts?: ViewportOptions,
): Promise<Viewport> {
  const requested = opts?.backend ?? "auto";

  if (requested === "webgl2") {
    return createWebGL2Viewport(canvas, model, opts);
  }

  if (requested === "webgpu") {
    const adapter = await tryRequestAdapter();
    if (!adapter) {
      throw new Error("WebGPU adapter unavailable");
    }
    return createWebGPUViewport(canvas, model, adapter, isSoftwareAdapter(adapter), opts);
  }

  const adapter = await tryRequestAdapter();
  if (adapter && !isSoftwareAdapter(adapter)) {
    try {
      return await createWebGPUViewport(canvas, model, adapter, false, opts);
    } catch {
      // Fall back to WebGL2 if hardware adapter cannot open a usable device/surface.
    }
  }
  return createWebGL2Viewport(canvas, model, opts);
}

export { mountThree } from "./three";
