// Canonical instanced family mesh & spatial-chunk progressive LOD utilities over bim-wasm views.
// Consumes ONLY familyPositions/Normals/Indices/TriangleMaterial/Ranges + instances/Mesh/Entity
// + materials + entityFlags. Zero flat world-space vertex buffers.

import {
  type BimModel,
  ENTITY_FLAG_SITE,
  type SceneBounds,
} from "../types";
import { MATERIAL_STRIDE, isAabbInFrustum } from "./math";

/** Bytes per packed GPU instance record: mat4 (64 B) + id_val (4 B) + inst_flags (4 B) = 72 B. */
export const INSTANCE_STRIDE_BYTES = 72;
export const INSTANCE_STRIDE_WORDS = 18;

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

function isMaterialTransmissive(materials: Float32Array, matId: number): boolean {
  const base = matId * MATERIAL_STRIDE;
  if (base + 6 >= materials.length) return false;
  return (materials[base + 6] ?? 0) > 0.05 || (materials[base + 3] ?? 1) < 0.98;
}

function isValidVisibleMatrix(instances: Float32Array, off: number): boolean {
  // RenderScene zeroes the 4x4 matrix when an entity is hidden via visibility filter.
  return (
    Math.abs(instances[off] ?? 0) +
      Math.abs(instances[off + 1] ?? 0) +
      Math.abs(instances[off + 2] ?? 0) +
      Math.abs(instances[off + 4] ?? 0) +
      Math.abs(instances[off + 5] ?? 0) +
      Math.abs(instances[off + 6] ?? 0) +
      Math.abs(instances[off + 8] ?? 0) +
      Math.abs(instances[off + 9] ?? 0) +
      Math.abs(instances[off + 10] ?? 0) >
    1e-9
  );
}

function transformLocalAabb(
  m: Float32Array,
  off: number,
  lx0: number,
  ly0: number,
  lz0: number,
  lx1: number,
  ly1: number,
  lz1: number,
): [number, number, number, number, number, number] {
  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  const xs = [lx0, lx1];
  const ys = [ly0, ly1];
  const zs = [lz0, lz1];
  const m0 = m[off]!, m1 = m[off + 1]!, m2 = m[off + 2]!;
  const m4 = m[off + 4]!, m5 = m[off + 5]!, m6 = m[off + 6]!;
  const m8 = m[off + 8]!, m9 = m[off + 9]!, m10 = m[off + 10]!;
  const m12 = m[off + 12]!, m13 = m[off + 13]!, m14 = m[off + 14]!;
  for (let ix = 0; ix < 2; ix++) {
    const x = xs[ix]!;
    for (let iy = 0; iy < 2; iy++) {
      const y = ys[iy]!;
      for (let iz = 0; iz < 2; iz++) {
        const z = zs[iz]!;
        const wx = m0 * x + m4 * y + m8 * z + m12;
        const wy = m1 * x + m5 * y + m9 * z + m13;
        const wz = m2 * x + m6 * y + m10 * z + m14;
        if (wx < minX) minX = wx;
        if (wy < minY) minY = wy;
        if (wz < minZ) minZ = wz;
        if (wx > maxX) maxX = wx;
        if (wy > maxY) maxY = wy;
        if (wz > maxZ) maxZ = wz;
      }
    }
  }
  return [minX, minY, minZ, maxX, maxY, maxZ];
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
export function buildSpatialChunks(
  familyId: number,
  entries: readonly ChunkBuildEntry[],
  chunkSize = 24,
): { ordered: ChunkBuildEntry[]; chunks: SpatialChunk[] } {
  const n = entries.length;
  if (n === 0) {
    return { ordered: [], chunks: [] };
  }
  if (n <= 64) {
    const chunk = makeChunk(familyId, entries, 0, n);
    return { ordered: [...entries], chunks: [chunk] };
  }

  const safeSize = Math.max(1, chunkSize);
  const buckets = new Map<string, ChunkBuildEntry[]>();
  for (let i = 0; i < n; i++) {
    const e = entries[i]!;
    const cx = Math.floor(((e.minX + e.maxX) * 0.5) / safeSize);
    const cy = Math.floor(((e.minY + e.maxY) * 0.5) / safeSize);
    const cz = Math.floor(((e.minZ + e.maxZ) * 0.5) / safeSize);
    const key = `${cx},${cy},${cz}`;
    let list = buckets.get(key);
    if (!list) {
      list = [];
      buckets.set(key, list);
    }
    list.push(e);
  }

  const ordered: ChunkBuildEntry[] = [];
  const chunks: SpatialChunk[] = [];
  for (const list of buckets.values()) {
    const start = ordered.length;
    for (let i = 0; i < list.length; i++) {
      ordered.push(list[i]!);
    }
    chunks.push(makeChunk(familyId, ordered, start, list.length));
  }
  return { ordered, chunks };
}

function makeChunk(
  familyId: number,
  ordered: readonly ChunkBuildEntry[],
  start: number,
  count: number,
): SpatialChunk {
  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  const end = start + count;
  for (let i = start; i < end; i++) {
    const e = ordered[i]!;
    if (e.minX < minX) minX = e.minX;
    if (e.minY < minY) minY = e.minY;
    if (e.minZ < minZ) minZ = e.minZ;
    if (e.maxX > maxX) maxX = e.maxX;
    if (e.maxY > maxY) maxY = e.maxY;
    if (e.maxZ > maxZ) maxZ = e.maxZ;
  }
  const cx = 0.5 * (minX + maxX);
  const cy = 0.5 * (minY + maxY);
  const cz = 0.5 * (minZ + maxZ);
  const radius = Math.max(0.1, 0.5 * Math.hypot(maxX - minX, maxY - minY, maxZ - minZ));
  return { familyId, start, count, minX, minY, minZ, maxX, maxY, maxZ, cx, cy, cz, radius };
}

/**
 * Selects frustum-visible spatial chunks ordered by descending screen-space size priority
 * (`radius / distance`), stopping once `maxInstancesPerFrame` is reached (progressive LOD).
 */
export function selectVisibleChunks(
  chunks: readonly SpatialChunk[],
  frustumPlanes: Float32Array | null,
  camPos: readonly [number, number, number],
  maxInstancesPerFrame = 250_000,
): SpatialChunk[] {
  const candidates: { chunk: SpatialChunk; priority: number }[] = [];
  for (let i = 0; i < chunks.length; i++) {
    const c = chunks[i]!;
    if (
      frustumPlanes &&
      !isAabbInFrustum(frustumPlanes, c.minX, c.minY, c.minZ, c.maxX, c.maxY, c.maxZ)
    ) {
      continue;
    }
    const dist = Math.hypot(c.cx - camPos[0], c.cy - camPos[1], c.cz - camPos[2]);
    const priority = c.radius / Math.max(dist, 0.1);
    candidates.push({ chunk: c, priority });
  }
  candidates.sort((a, b) => b.priority - a.priority);

  const selected: SpatialChunk[] = [];
  let budget = Math.max(1, maxInstancesPerFrame);
  for (let i = 0; i < candidates.length; i++) {
    const c = candidates[i]!.chunk;
    if (selected.length > 0 && c.count > budget) {
      continue;
    }
    selected.push(c);
    budget -= c.count;
    if (budget <= 0) break;
  }
  return selected;
}

/**
 * Extracts canonical instanced family batches, spatial LOD chunks, world bounds, and horizon
 * terrain-fade parameters directly from `bim-wasm`'s zero-copy family views.
 */
export function extractCanonicalScene(
  model: BimModel,
  chunkSize = 24,
): CanonicalSceneData {
  const famPos = model.familyPositions();
  const famNorm = model.familyNormals();
  const famIdx = model.familyIndices();
  const famTriMat = model.familyTriangleMaterial();
  const famRanges = model.familyRanges();
  const instances = model.instances();
  const instMesh = model.instanceMesh();
  const instEntity = model.instanceEntity();
  const materials = model.materials();
  const entityFlags = model.entityFlags();

  const familyCount = Math.floor(famRanges.length / 4);
  const instanceCount = Math.min(
    Math.floor(instances.length / 16),
    instMesh.length,
    instEntity.length,
  );

  // Build local-space family geometry batches once per unique family.
  const batches: FamilyMeshBatch[] = new Array(familyCount);
  let hasTransmissive = false;

  for (let f = 0; f < familyCount; f++) {
    const rBase = f * 4;
    const vOff = famRanges[rBase]!;
    const vCnt = famRanges[rBase + 1]!;
    const iOff = famRanges[rBase + 2]!;
    const iCnt = famRanges[rBase + 3]!;
    const triCnt = Math.floor(iCnt / 3);
    const tOff = Math.floor(iOff / 3);

    const opaqueTris: number[] = [];
    const transTris: number[] = [];
    for (let t = 0; t < triCnt; t++) {
      const mId = famTriMat[tOff + t] ?? 0;
      if (isMaterialTransmissive(materials, mId)) {
        transTris.push(t);
        hasTransmissive = true;
      } else {
        opaqueTris.push(t);
      }
    }

    const totalVerts = (opaqueTris.length + transTris.length) * 3;
    const positions = new Float32Array(totalVerts * 3);
    const normals = new Float32Array(totalVerts * 3);
    const matIds = new Uint32Array(totalVerts);

    let minX = Infinity, minY = Infinity, minZ = Infinity;
    let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
    for (let v = 0; v < vCnt; v++) {
      const pBase = (vOff + v) * 3;
      const x = famPos[pBase]!;
      const y = famPos[pBase + 1]!;
      const z = famPos[pBase + 2]!;
      if (x < minX) minX = x;
      if (y < minY) minY = y;
      if (z < minZ) minZ = z;
      if (x > maxX) maxX = x;
      if (y > maxY) maxY = y;
      if (z > maxZ) maxZ = z;
    }
    if (!Number.isFinite(minX)) {
      minX = minY = minZ = 0;
      maxX = maxY = maxZ = 0;
    }

    let dstV = 0;
    const emitTri = (t: number): void => {
      const mId = famTriMat[tOff + t] ?? 0;
      const iBase = iOff + t * 3;
      for (let k = 0; k < 3; k++) {
        const localV = famIdx[iBase + k]!;
        const src = (vOff + localV) * 3;
        const dst = dstV * 3;
        positions[dst] = famPos[src]!;
        positions[dst + 1] = famPos[src + 1]!;
        positions[dst + 2] = famPos[src + 2]!;
        normals[dst] = famNorm[src]!;
        normals[dst + 1] = famNorm[src + 1]!;
        normals[dst + 2] = famNorm[src + 2]!;
        matIds[dstV] = mId;
        dstV++;
      }
    };
    for (let i = 0; i < opaqueTris.length; i++) emitTri(opaqueTris[i]!);
    for (let i = 0; i < transTris.length; i++) emitTri(transTris[i]!);

    batches[f] = {
      familyId: f,
      positions,
      normals,
      matIds,
      vertexCount: totalVerts,
      opaqueVertexCount: opaqueTris.length * 3,
      transparentVertexCount: transTris.length * 3,
      localMinX: minX,
      localMinY: minY,
      localMinZ: minZ,
      localMaxX: maxX,
      localMaxY: maxY,
      localMaxZ: maxZ,
    };
  }

  // Group visible instances by family mesh ID and compute scene + Site bounds.
  const perFamily: ChunkBuildEntry[][] = Array.from({ length: familyCount }, () => []);
  let sMinX = Infinity, sMinY = Infinity, sMinZ = Infinity;
  let sMaxX = -Infinity, sMaxY = -Infinity, sMaxZ = -Infinity;
  let siteMinX = Infinity, siteMinY = Infinity;
  let siteMaxX = -Infinity, siteMaxY = -Infinity;
  let hasSiteTerrain = false;

  for (let i = 0; i < instanceCount; i++) {
    const f = instMesh[i]!;
    if (f >= familyCount) continue;
    const matOff = i * 16;
    if (!isValidVisibleMatrix(instances, matOff)) continue;
    const batch = batches[f]!;
    if (batch.vertexCount === 0) continue;

    const [minX, minY, minZ, maxX, maxY, maxZ] = transformLocalAabb(
      instances,
      matOff,
      batch.localMinX,
      batch.localMinY,
      batch.localMinZ,
      batch.localMaxX,
      batch.localMaxY,
      batch.localMaxZ,
    );
    perFamily[f]!.push({ instIndex: i, minX, minY, minZ, maxX, maxY, maxZ });

    if (minX < sMinX) sMinX = minX;
    if (minY < sMinY) sMinY = minY;
    if (minZ < sMinZ) sMinZ = minZ;
    if (maxX > sMaxX) sMaxX = maxX;
    if (maxY > sMaxY) sMaxY = maxY;
    if (maxZ > sMaxZ) sMaxZ = maxZ;

    const entIdx = instEntity[i]!;
    const flags = entityFlags[entIdx] ?? 0;
    if ((flags & ENTITY_FLAG_SITE) !== 0) {
      hasSiteTerrain = true;
      if (minX < siteMinX) siteMinX = minX;
      if (minY < siteMinY) siteMinY = minY;
      if (maxX > siteMaxX) siteMaxX = maxX;
      if (maxY > siteMaxY) siteMaxY = maxY;
    }
  }

  const families: CanonicalFamilyGpuData[] = [];
  let totalInstances = 0;
  let totalChunks = 0;

  for (let f = 0; f < familyCount; f++) {
    const entries = perFamily[f]!;
    if (entries.length === 0) continue;
    const { ordered, chunks } = buildSpatialChunks(f, entries, chunkSize);
    const buf = new ArrayBuffer(ordered.length * INSTANCE_STRIDE_BYTES);
    const f32 = new Float32Array(buf);
    const u32 = new Uint32Array(buf);
    for (let k = 0; k < ordered.length; k++) {
      const idx = ordered[k]!.instIndex;
      const srcOff = idx * 16;
      const dstOff = k * INSTANCE_STRIDE_WORDS;
      for (let j = 0; j < 16; j++) {
        f32[dstOff + j] = instances[srcOff + j]!;
      }
      const entIdx = instEntity[idx]!;
      u32[dstOff + 16] = entIdx + 1;
      u32[dstOff + 17] = entityFlags[entIdx] ?? 0;
    }
    families.push({
      family: batches[f]!,
      instanceData: buf,
      instanceCount: ordered.length,
      chunks,
    });
    totalInstances += ordered.length;
    totalChunks += chunks.length;
  }

  const bounds: SceneBounds = Number.isFinite(sMinX)
    ? {
        minX: sMinX,
        minY: sMinY,
        minZ: sMinZ,
        maxX: sMaxX,
        maxY: sMaxY,
        maxZ: sMaxZ,
        cx: 0.5 * (sMinX + sMaxX),
        cy: 0.5 * (sMinY + sMaxY),
        cz: 0.5 * (sMinZ + sMaxZ),
        radius: Math.max(2.0, Math.hypot(sMaxX - sMinX, sMaxY - sMinY, sMaxZ - sMinZ) * 0.55),
      }
    : { minX: -5, minY: -5, minZ: 0, maxX: 5, maxY: 5, maxZ: 5, cx: 0, cy: 0, cz: 2.5, radius: 10 };

  let terrainFade: [number, number, number, number] = [0, 0, 0, 0];
  if (hasSiteTerrain && Number.isFinite(siteMinX)) {
    const cx = 0.5 * (siteMinX + siteMaxX);
    const cy = 0.5 * (siteMinY + siteMaxY);
    const hx = 0.5 * (siteMaxX - siteMinX);
    const hy = 0.5 * (siteMaxY - siteMinY);
    const minHalf = Math.min(hx, hy);
    if (minHalf >= 2.0) {
      terrainFade = [cx, cy, minHalf * 0.62, minHalf * 0.99];
    }
  }

  return {
    families,
    bounds,
    hasSiteTerrain,
    terrainFade,
    hasTransmissive,
    totalInstances,
    totalChunks,
    materials,
    entityFlags,
  };
}
