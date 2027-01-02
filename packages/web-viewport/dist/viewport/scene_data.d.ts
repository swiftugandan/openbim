import { type BimModel, type SceneBounds } from "../types";
/** Bytes per packed GPU instance record: mat4 (64 B) + id_val (4 B) + inst_flags (4 B) = 72 B. */
export declare const INSTANCE_STRIDE_BYTES = 72;
export declare const INSTANCE_STRIDE_WORDS = 18;
export interface FamilyMeshBatch {
    readonly familyId: number;
    /** Expanded non-indexed local-space vertex positions (3 f32 per vertex) for flat per-triangle mat_id. */
    readonly positions: Float32Array;
    /** Expanded non-indexed local-space unit normals (3 f32 per vertex). */
    readonly normals: Float32Array;
    /** Expanded per-vertex material index (1 u32 per vertex). */
    readonly matIds: Uint32Array;
    readonly vertexCount: number;
    /** Contiguous opaque vertex range [0, opaqueVertexCount). */
    readonly opaqueVertexCount: number;
    /** Contiguous transmissive/alpha vertex range [opaqueVertexCount, vertexCount). */
    readonly transparentVertexCount: number;
    readonly localMinX: number;
    readonly localMinY: number;
    readonly localMinZ: number;
    readonly localMaxX: number;
    readonly localMaxY: number;
    readonly localMaxZ: number;
}
export interface SpatialChunk {
    readonly familyId: number;
    /** Start instance index inside the family's spatially-sorted instance buffer. */
    readonly start: number;
    /** Number of instances in this chunk. */
    readonly count: number;
    readonly minX: number;
    readonly minY: number;
    readonly minZ: number;
    readonly maxX: number;
    readonly maxY: number;
    readonly maxZ: number;
    readonly cx: number;
    readonly cy: number;
    readonly cz: number;
    readonly radius: number;
}
export interface CanonicalFamilyGpuData {
    readonly family: FamilyMeshBatch;
    /** Packed instance records sorted by spatial grid chunk (72 bytes per instance). */
    readonly instanceData: ArrayBuffer;
    readonly instanceCount: number;
    readonly chunks: readonly SpatialChunk[];
}
export interface CanonicalSceneData {
    readonly families: readonly CanonicalFamilyGpuData[];
    readonly bounds: SceneBounds;
    readonly hasSiteTerrain: boolean;
    readonly terrainFade: readonly [number, number, number, number];
    readonly hasTransmissive: boolean;
    readonly totalInstances: number;
    readonly totalChunks: number;
    readonly materials: Float32Array;
    readonly entityFlags: Uint32Array;
}
export interface ChunkBuildEntry {
    readonly instIndex: number;
    readonly minX: number;
    readonly minY: number;
    readonly minZ: number;
    readonly maxX: number;
    readonly maxY: number;
    readonly maxZ: number;
}
/**
 * Spatial-grid partitions instance indices into bounded chunks for progressive LOD streaming
 * and frustum culling across 100k+ element models.
 */
export declare function buildSpatialChunks(familyId: number, entries: readonly ChunkBuildEntry[], chunkSize?: number): {
    ordered: ChunkBuildEntry[];
    chunks: SpatialChunk[];
};
/**
 * Selects frustum-visible spatial chunks ordered by descending screen-space size priority
 * (`radius / distance`), stopping once `maxInstancesPerFrame` is reached (progressive LOD).
 */
export declare function selectVisibleChunks(chunks: readonly SpatialChunk[], frustumPlanes: Float32Array | null, camPos: readonly [number, number, number], maxInstancesPerFrame?: number): SpatialChunk[];
/**
 * Extracts canonical instanced family batches, spatial LOD chunks, world bounds, and horizon
 * terrain-fade parameters directly from `bim-wasm`'s zero-copy family views.
 */
export declare function extractCanonicalScene(model: BimModel, chunkSize?: number): CanonicalSceneData;
