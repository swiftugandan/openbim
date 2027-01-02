import type { BimModel, Viewport, ViewportOptions } from "../types";
export declare function createWebGPUViewport(canvas: HTMLCanvasElement, model: BimModel, adapter: GPUAdapter, useOffscreenPresent?: boolean, opts?: ViewportOptions): Promise<Viewport>;
