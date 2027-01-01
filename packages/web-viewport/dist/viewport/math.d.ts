import type { CameraState, FrameStats, SectionBox, Vec3 } from "../types";
export declare const BG_COLOR: readonly [number, number, number, number];
export declare const CAP_COLOR: readonly [number, number, number, number];
export declare function defaultCamera(): CameraState;
export declare function normalizeSectionBox(min: Vec3, max: Vec3 | null): SectionBox | null;
export declare function isPointInsideBox(p: Vec3, box: SectionBox, eps?: number): boolean;
/**
 * Right-handed perspective view-projection matrix (up = +z, vertical fovY in radians).
 * `zeroToOne` selects WebGPU NDC depth [0, 1] instead of WebGL2 [-1, 1].
 */
export declare function computeViewProj(camera: CameraState, width: number, height: number, zeroToOne: boolean, out: Float32Array): Float32Array;
export declare function cssToCanvasPixel(canvas: HTMLCanvasElement, cssX: number, cssY: number, flipY: boolean): [number, number] | null;
export declare function isIdentityIndices(indices: Uint32Array, vertexCount: number): boolean;
export declare class FrameTimer {
    private readonly samples;
    private readonly scratch;
    private count;
    private cursor;
    private total;
    constructor(capacity?: number);
    record(ms: number): void;
    stats(): FrameStats;
}
