// Extracts translation-invariant instanced mesh prototypes and spatial frustum-culling tiles
// directly from flattened world-space model buffers. Used automatically for large repeated models
// (e.g. 5,000 walls + 5,000 columns -> 2 prototypes, spatial tiles sorted once on upload).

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

interface RawInstance {
  ox: number;
  oy: number;
  oz: number;
  entId: number;
  minX: number;
  minY: number;
  minZ: number;
  maxX: number;
  maxY: number;
  maxZ: number;
}

interface ProtoBuilder {
  positions: Float32Array;
  normals: Float32Array;
  matIds: Uint32Array;
  localMaxX: number;
  localMaxY: number;
  localMaxZ: number;
  vertexCount: number;
  instances: RawInstance[];
}

const MIN_ENTITIES_FOR_INSTANCING = 32;
const MAX_PROTOTYPE_TRIS = 64;
const TILE_GRID_X = 8;
const TILE_GRID_Y = 4;

/**
 * Attempts to deduplicate contiguous per-entity geometry into translation-instanced prototypes.
 * Returns `null` if the model is small, non-contiguous, or does not compress meaningfully.
 */
export function buildInstancedPrototypes(
  positions: Float32Array,
  normals: Float32Array,
  indices: Uint32Array,
  triEntity: Uint32Array,
  triMaterial?: Uint32Array,
): InstancedPrototype[] | null {
  const triCount = triEntity.length;
  if (triCount < MIN_ENTITIES_FOR_INSTANCING || indices.length < triCount * 3) {
    return null;
  }
  const hasMat = triMaterial !== undefined && triMaterial.length >= triCount;

  // Partition contiguous entity runs and ensure entity indices do not repeat non-contiguously.
  const seenEntities = new Set<number>();
  const runs: { ent: number; start: number; count: number }[] = [];
  let curEnt = triEntity[0]!;
  let curStart = 0;
  for (let t = 1; t < triCount; t++) {
    const e = triEntity[t]!;
    if (e !== curEnt) {
      if (seenEntities.has(curEnt)) return null;
      seenEntities.add(curEnt);
      runs.push({ ent: curEnt, start: curStart, count: t - curStart });
      curEnt = e;
      curStart = t;
    }
  }
  if (seenEntities.has(curEnt)) return null;
  runs.push({ ent: curEnt, start: curStart, count: triCount - curStart });

  if (runs.length < MIN_ENTITIES_FOR_INSTANCING) {
    return null;
  }

  const buckets = new Map<string, ProtoBuilder[]>();
  const allProtos: ProtoBuilder[] = [];
  const maxFloatScratch = new Float32Array(MAX_PROTOTYPE_TRIS * 9);
  const normScratch = new Float32Array(MAX_PROTOTYPE_TRIS * 9);
  const matScratch = new Uint32Array(MAX_PROTOTYPE_TRIS * 3);

  for (let r = 0; r < runs.length; r++) {
    const run = runs[r]!;
    const entTris = run.count;
    if (entTris <= 0 || entTris > MAX_PROTOTYPE_TRIS) {
      // Unique or large element: skip prototype compression if many large elements exist.
      if (runs.length < 128) return null;
      // Still emit as its own singleton prototype below.
    }

    let minX = Infinity;
    let minY = Infinity;
    let minZ = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    let maxZ = -Infinity;

    const iStart = run.start * 3;
    const iEnd = iStart + entTris * 3;
    for (let k = iStart; k < iEnd; k++) {
      const vBase = indices[k]! * 3;
      const x = positions[vBase]!;
      const y = positions[vBase + 1]!;
      const z = positions[vBase + 2]!;
      if (x < minX) minX = x;
      if (y < minY) minY = y;
      if (z < minZ) minZ = z;
      if (x > maxX) maxX = x;
      if (y > maxY) maxY = y;
      if (z > maxZ) maxZ = z;
    }

    const inst: RawInstance = {
      ox: minX,
      oy: minY,
      oz: minZ,
      entId: run.ent + 1,
      minX,
      minY,
      minZ,
      maxX,
      maxY,
      maxZ,
    };

    if (entTris > MAX_PROTOTYPE_TRIS) {
      const vc = entTris * 3;
      const pArr = new Float32Array(vc * 3);
      const nArr = new Float32Array(vc * 3);
      const mArr = new Uint32Array(vc);
      for (let c = 0; c < vc; c++) {
        const vBase = indices[iStart + c]! * 3;
        const dst = c * 3;
        pArr[dst] = positions[vBase]! - minX;
        pArr[dst + 1] = positions[vBase + 1]! - minY;
        pArr[dst + 2] = positions[vBase + 2]! - minZ;
        nArr[dst] = normals[vBase]!;
        nArr[dst + 1] = normals[vBase + 1]!;
        nArr[dst + 2] = normals[vBase + 2]!;
        mArr[c] = hasMat ? triMaterial![run.start + Math.floor(c / 3)]! : 0;
      }
      allProtos.push({
        positions: pArr,
        normals: nArr,
        matIds: mArr,
        localMaxX: maxX - minX,
        localMaxY: maxY - minY,
        localMaxZ: maxZ - minZ,
        vertexCount: vc,
        instances: [inst],
      });
      continue;
    }

    const vc = entTris * 3;
    const len = vc * 3;
    // Hash quantized local coordinates, normals, and material IDs.
    let h1 = 2166136261 >>> 0;
    let h2 = 0x9e3779b9 >>> 0;
    for (let c = 0; c < vc; c++) {
      const vBase = indices[iStart + c]! * 3;
      const lx = positions[vBase]! - minX;
      const ly = positions[vBase + 1]! - minY;
      const lz = positions[vBase + 2]! - minZ;
      const nx = normals[vBase]!;
      const ny = normals[vBase + 1]!;
      const nz = normals[vBase + 2]!;
      const mId = hasMat ? triMaterial![run.start + Math.floor(c / 3)]! : 0;
      const dst = c * 3;
      maxFloatScratch[dst] = lx;
      maxFloatScratch[dst + 1] = ly;
      maxFloatScratch[dst + 2] = lz;
      normScratch[dst] = nx;
      normScratch[dst + 1] = ny;
      normScratch[dst + 2] = nz;
      matScratch[c] = mId;

      const qx = Math.round(lx * 10000);
      const qy = Math.round(ly * 10000);
      const qz = Math.round(lz * 10000);
      const qnx = Math.round(nx * 100);
      const qny = Math.round(ny * 100);
      const qnz = Math.round(nz * 100);
      h1 = Math.imul(h1 ^ qx, 16777619) >>> 0;
      h1 = Math.imul(h1 ^ qy, 16777619) >>> 0;
      h1 = Math.imul(h1 ^ qz, 16777619) >>> 0;
      h2 = Math.imul(h2 ^ qnx, 2246822519) >>> 0;
      h2 = Math.imul(h2 ^ qny, 2246822519) >>> 0;
      h2 = Math.imul(h2 ^ qnz, 2246822519) >>> 0;
      h2 = Math.imul(h2 ^ mId, 2246822519) >>> 0;
    }

    const key = `${entTris}:${h1}:${h2}`;
    let list = buckets.get(key);
    let matched: ProtoBuilder | null = null;
    if (list) {
      for (const cand of list) {
        if (cand.vertexCount !== vc) continue;
        let same = true;
        for (let k = 0; k < len; k++) {
          if (Math.abs(cand.positions[k]! - maxFloatScratch[k]!) > 2e-4) {
            same = false;
            break;
          }
          if (Math.abs(cand.normals[k]! - normScratch[k]!) > 2e-2) {
            same = false;
            break;
          }
        }
        if (same) {
          for (let c = 0; c < vc; c++) {
            if (cand.matIds[c] !== matScratch[c]) {
              same = false;
              break;
            }
          }
        }
        if (same) {
          matched = cand;
          break;
        }
      }
    }

    if (matched) {
      matched.instances.push(inst);
    } else {
      const builder: ProtoBuilder = {
        positions: maxFloatScratch.slice(0, len),
        normals: normScratch.slice(0, len),
        matIds: matScratch.slice(0, vc),
        localMaxX: maxX - minX,
        localMaxY: maxY - minY,
        localMaxZ: maxZ - minZ,
        vertexCount: vc,
        instances: [inst],
      };
      allProtos.push(builder);
      if (!list) {
        list = [];
        buckets.set(key, list);
      }
      list.push(builder);
    }

    // Abort early if compression ratio is poor (e.g. every entity has unique skewed geometry).
    if (r === 255 && allProtos.length > 128) {
      return null;
    }
  }

  if (allProtos.length * 4 > runs.length) {
    return null;
  }

  return allProtos.map(finalizePrototype);
}

function finalizePrototype(proto: ProtoBuilder): InstancedPrototype {
  const n = proto.instances.length;
  const tiles: InstancedTile[] = [];
  let ordered: RawInstance[];

  if (n <= 64) {
    ordered = proto.instances;
    tiles.push(computeTileBounds(ordered, 0, n));
  } else {
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const inst of proto.instances) {
      if (inst.ox < minX) minX = inst.ox;
      if (inst.oy < minY) minY = inst.oy;
      if (inst.ox > maxX) maxX = inst.ox;
      if (inst.oy > maxY) maxY = inst.oy;
    }
    const spanX = Math.max(1e-6, maxX - minX);
    const spanY = Math.max(1e-6, maxY - minY);
    const gx = spanX > 1 ? TILE_GRID_X : 1;
    const gy = spanY > 1 ? TILE_GRID_Y : 1;
    const cellCount = gx * gy;
    const cells: RawInstance[][] = Array.from({ length: cellCount }, () => []);

    for (const inst of proto.instances) {
      const ix = Math.min(gx - 1, Math.max(0, Math.floor(((inst.ox - minX) / spanX) * gx)));
      const iy = Math.min(gy - 1, Math.max(0, Math.floor(((inst.oy - minY) / spanY) * gy)));
      cells[iy * gx + ix]!.push(inst);
    }

    ordered = [];
    for (const cell of cells) {
      if (cell.length === 0) continue;
      const start = ordered.length;
      for (let i = 0; i < cell.length; i++) {
        ordered.push(cell[i]!);
      }
      tiles.push(computeTileBounds(ordered, start, cell.length));
    }
  }

  const instanceData = new ArrayBuffer(n * 16);
  const f32 = new Float32Array(instanceData);
  const u32 = new Uint32Array(instanceData);
  for (let i = 0; i < n; i++) {
    const inst = ordered[i]!;
    const base = i * 4;
    f32[base] = inst.ox;
    f32[base + 1] = inst.oy;
    f32[base + 2] = inst.oz;
    u32[base + 3] = inst.entId;
  }

  return {
    positions: proto.positions,
    normals: proto.normals,
    matIds: proto.matIds,
    vertexCount: proto.vertexCount,
    instanceData,
    instanceCount: n,
    tiles,
  };
}

function computeTileBounds(ordered: readonly RawInstance[], start: number, count: number): InstancedTile {
  let minX = Infinity;
  let minY = Infinity;
  let minZ = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  let maxZ = -Infinity;
  const end = start + count;
  for (let i = start; i < end; i++) {
    const inst = ordered[i]!;
    if (inst.minX < minX) minX = inst.minX;
    if (inst.minY < minY) minY = inst.minY;
    if (inst.minZ < minZ) minZ = inst.minZ;
    if (inst.maxX > maxX) maxX = inst.maxX;
    if (inst.maxY > maxY) maxY = inst.maxY;
    if (inst.maxZ > maxZ) maxZ = inst.maxZ;
  }
  return { start, count, minX, minY, minZ, maxX, maxY, maxZ };
}
