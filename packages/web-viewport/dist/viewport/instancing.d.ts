export interface InstancedTile {
    readonly start: number;
    readonly count: number;
    readonly minX: number;
    readonly minY: number;
    readonly minZ: number;
    readonly maxX: number;
    readonly maxY: number;
    readonly maxZ: number;
}
export interface InstancedPrototype {
    /** Local positions (3 floats per vertex) relative to each instance's anchor min corner. */
    readonly positions: Float32Array;
    /** Local normals (3 floats per vertex) matching positions. */
    readonly normals: Float32Array;
    /** Per-vertex material index (1 u32 per vertex) matching positions. */
    readonly matIds: Uint32Array;
    /** Number of vertices (always a multiple of 3). */
    readonly vertexCount: number;
    /** Packed interleaved instance buffer: [ox f32, oy f32, oz f32, entityIdPlus1 u32] per instance (16 bytes). */
    readonly instanceData: ArrayBuffer;
    readonly instanceCount: number;
    readonly tiles: readonly InstancedTile[];
}
/**
 * Attempts to deduplicate contiguous per-entity geometry into translation-instanced prototypes.
 * Returns `null` if the model is small, non-contiguous, or does not compress meaningfully.
 */
export declare function buildInstancedPrototypes(positions: Float32Array, normals: Float32Array, indices: Uint32Array, triEntity: Uint32Array, triMaterial?: Uint32Array): InstancedPrototype[] | null;
