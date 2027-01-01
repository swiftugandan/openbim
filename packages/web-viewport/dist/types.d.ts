export type Vec3 = readonly [number, number, number];
export type BackendKind = "webgpu" | "webgl2";
export interface ViewportOptions {
    backend?: "webgpu" | "webgl2" | "auto";
}
export interface FrameStats {
    p50: number;
    p95: number;
    frames: number;
}
export interface Viewport {
    readonly backend: BackendKind;
    setCamera(eye: Vec3, target: Vec3, fovY: number): void;
    setSectionBox(min: Vec3, max: Vec3 | null): void;
    pick(x: number, y: number): Promise<string | null>;
    refresh(): void;
    frameStats(): FrameStats;
    dispose(): void;
}
/**
 * Structural contract matching `bim-wasm`'s `Model` class (spec/web.md).
 * Typed-array getters return zero-copy views directly over WebAssembly memory.
 */
export interface BimModel {
    generation(): number;
    positions(): Float32Array;
    normals(): Float32Array;
    indices(): Uint32Array;
    triangleEntity(): Uint32Array;
    entityName(index: number): string;
    instances?(): Float32Array;
    instanceMesh?(): Uint32Array;
}
export interface SectionBox {
    min: [number, number, number];
    max: [number, number, number];
}
export interface CameraState {
    eye: [number, number, number];
    target: [number, number, number];
    fovY: number;
}
