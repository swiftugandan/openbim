import type { BimModel, Viewport, ViewportOptions } from "../types";
export declare function createViewport(canvas: HTMLCanvasElement, model: BimModel, opts?: ViewportOptions): Promise<Viewport>;
export { mountThree } from "./three";
