export type Vec3 = readonly [number, number, number];
export type BackendKind = "webgpu" | "webgl2";
export type QualityMode = "interactive" | "presentation";
export type RenderStyle = "realistic" | "clay" | "technical";
export interface VisibilityMask {
    disciplines?: string[] | null;
    hideKinds?: string[] | null;
    hideLevels?: string[] | null;
}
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
    setQuality(mode: QualityMode): void;
    setSun(azimuthDeg: number, elevationDeg: number): void;
    setStyle(style: RenderStyle): void;
    setVisibility(mask: VisibilityMask): void;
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
    triangleMaterial?(): Uint32Array;
    materials?(): Float32Array;
    setVisibility?(json: string): void;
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
export interface SunState {
    azimuthDeg: number;
    elevationDeg: number;
}
export interface SceneBounds {
    minX: number;
    minY: number;
    minZ: number;
    maxX: number;
    maxY: number;
    maxZ: number;
    cx: number;
    cy: number;
    cz: number;
    radius: number;
}
