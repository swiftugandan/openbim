import type { CameraState, FrameStats, RenderStyle, SceneBounds, SectionBox, SunState, Vec3 } from "../types";
export declare const BG_COLOR: readonly [number, number, number, number];
/** Neutral architectural slate-grey cap color (no forced terracotta on neutral cut solids). */
export declare const CAP_COLOR: readonly [number, number, number, number];
/** Number of f32 scalars per packed material entry (3 × vec4<f32>, 48 B, spec/web.md). */
export declare const MATERIAL_STRIDE = 12;
/**
 * Fallback 12-float packed PBR material:
 * [r, g, b, a, roughness, metallic, transmission, hatch, texture_id, texture_scale, 0, 0].
 */
export declare const DEFAULT_MATERIAL_DATA: Float32Array<ArrayBuffer>;
/** Style-aware section-box cap tint matching native wgpu neutral fallbacks without forcing terracotta. */
export declare function capColorForStyle(style: RenderStyle): readonly [number, number, number, number];
export interface CameraBasis {
    readonly fwd: [number, number, number];
    readonly right: [number, number, number];
    readonly up: [number, number, number];
    readonly tanHalfFov: number;
    readonly aspect: number;
}
/** Computes orthonormal world-space camera basis vectors matching `computeViewProj` (up = +z). */
export declare function computeCameraBasis(camera: CameraState, width: number, height: number): CameraBasis;
export interface TerrainFadeInfo {
    readonly hasSite: boolean;
    /** [centerX, centerY, innerRadius, outerRadius] (outer <= inner disables fade). */
    readonly fade: readonly [number, number, number, number];
}
/**
 * Computes radial Site terrain horizon fade parameters matching `crates/bim-render/src/gpu.rs`
 * from entity flag bit 0 (`Site`).
 */
export declare function computeTerrainFade(positions: Float32Array, indices: Uint32Array, triEntity: Uint32Array, entityFlags: Uint32Array | undefined): TerrainFadeInfo;
export declare function defaultCamera(): CameraState;
export declare function defaultSun(): SunState;
export declare function styleToCode(style: RenderStyle): number;
/** Converts (azimuthDeg clockwise from +Y North, elevationDeg above XY horizon) to a unit vector toward the sun. */
export declare function sunDirection(azimuthDeg: number, elevationDeg: number): [number, number, number];
export declare function computeSceneBounds(positions: Float32Array): SceneBounds;
/**
 * Orthographic directional-light view-projection matrix covering the scene bounding sphere.
 * `zeroToOne` selects WebGPU NDC depth [0, 1] instead of WebGL2 [-1, 1].
 */
export declare function computeLightViewProj(bounds: SceneBounds, sunDir: readonly [number, number, number], zeroToOne: boolean, out: Float32Array): Float32Array;
/** Returns true if any material in the packed 12-float PBR table has transmission > 0.05 or alpha < 0.98. */
export declare function hasTransmissiveMaterial(materials: Float32Array): boolean;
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
/**
 * Extracts 6 normalized inward-pointing clip frustum planes (Gribb-Hartmann) from a column-major
 * OpenGL NDC [-1, 1] view-projection matrix into `out` (24 floats: nx, ny, nz, d per plane).
 */
export declare function extractFrustumPlanes(vp: Float32Array, out: Float32Array): void;
/** Returns false if the axis-aligned bounding box lies completely outside any frustum plane. */
export declare function isAabbInFrustum(planes: Float32Array, minX: number, minY: number, minZ: number, maxX: number, maxY: number, maxZ: number): boolean;
