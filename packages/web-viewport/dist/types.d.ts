export type Vec3 = readonly [number, number, number];
export type BackendKind = "webgpu" | "webgl2";
export type QualityMode = "interactive" | "presentation";
export type RenderStyle = "realistic" | "clay" | "technical";
export interface VisibilityMask {
    disciplines?: string[] | null;
    hideKinds?: string[] | null;
    hideLevels?: string[] | null;
}
export interface LodOptions {
    /** Spatial grid chunk size in metres for progressive streaming (default 24m). */
    chunkSize?: number;
    /** Maximum visible instances submitted per progressive pass (default 250000). */
    maxInstancesPerFrame?: number;
}
export interface ViewportOptions {
    backend?: "webgpu" | "webgl2" | "auto";
    /** Mount interactive orientation view cube, 6-face section-box handles, and live dimension handles (default true). */
    gizmos?: boolean;
    /** Spatial-chunk progressive LOD streaming options for 100k+ element models. */
    lod?: LodOptions;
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
    setDateTime(iso: string): void;
    setPhase(phaseId: string | null, optionId: string | null): void;
    setStyle(style: RenderStyle): void;
    setVisibility(mask: VisibilityMask): void;
    pick(x: number, y: number): Promise<string | null>;
    refresh(): void;
    frameStats(): FrameStats;
    dispose(): void;
}
/**
 * Canonical instanced structural contract matching `bim-wasm`'s `Model` class (`spec/web.md`).
 * Typed-array getters return zero-copy views directly over WebAssembly linear memory.
 * There are no flat world-space vertex/index buffers.
 */
export interface BimModel {
    generation(): number;
    familyPositions(): Float32Array;
    familyNormals(): Float32Array;
    familyIndices(): Uint32Array;
    familyTriangleMaterial(): Uint32Array;
    familyRanges(): Uint32Array;
    instances(): Float32Array;
    instanceMesh(): Uint32Array;
    instanceEntity(): Uint32Array;
    materials(): Float32Array;
    entityFlags(): Uint32Array;
    setVisibility?(json: string): void;
    setPhase?(phaseId: string | null, optionId: string | null): void;
    solarPosition?(iso: string): string;
    entityName(index: number): string;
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
export declare const ENTITY_FLAG_SITE = 1;
export declare const ENTITY_FLAG_PHASE_DEMOLISHED = 2;
export declare const ENTITY_FLAG_SELECTED = 4;
