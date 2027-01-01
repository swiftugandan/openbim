import type { BimModel, Viewport } from "../types";
export declare function createWebGPUViewport(canvas: HTMLCanvasElement, model: BimModel, adapter: GPUAdapter, useOffscreenPresent?: boolean): Promise<Viewport>;
