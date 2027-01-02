// src/viewport/math.ts
var BG_COLOR = [0.92, 0.94, 0.97, 1];
var CAP_COLOR = [0.38, 0.4, 0.43, 1];
var MATERIAL_STRIDE = 12;
var DEFAULT_MATERIAL_DATA = new Float32Array([
  0.65,
  0.68,
  0.72,
  1,
  0.78,
  0.05,
  0,
  0,
  0,
  1,
  0,
  0
]);
function capColorForStyle(style) {
  if (style === "clay") return [0.5, 0.46, 0.42, 1];
  if (style === "technical") return [0.22, 0.25, 0.3, 1];
  return CAP_COLOR;
}
function computeCameraBasis(camera, width, height) {
  const { eye, target, fovY } = camera;
  let fx = target[0] - eye[0];
  let fy = target[1] - eye[1];
  let fz = target[2] - eye[2];
  const dist = Math.hypot(fx, fy, fz);
  if (dist > 1e-12) {
    fx /= dist;
    fy /= dist;
    fz /= dist;
  } else {
    fx = 0;
    fy = 1;
    fz = 0;
  }
  const useYUp = Math.abs(fz) > 0.9999;
  const upx = 0;
  const upy = useYUp ? 1 : 0;
  const upz = useYUp ? 0 : 1;
  let rx = fy * upz - fz * upy;
  let ry = fz * upx - fx * upz;
  let rz = fx * upy - fy * upx;
  const rLen = Math.hypot(rx, ry, rz) || 1;
  rx /= rLen;
  ry /= rLen;
  rz /= rLen;
  const ux = ry * fz - rz * fy;
  const uy = rz * fx - rx * fz;
  const uz = rx * fy - ry * fx;
  const aspect = height > 0 ? width / height : 1;
  const clampedFov = Math.max(1e-4, Math.min(Math.PI - 1e-4, fovY));
  const tanHalfFov = Math.tan(clampedFov * 0.5);
  return {
    fwd: [fx, fy, fz],
    right: [rx, ry, rz],
    up: [ux, uy, uz],
    tanHalfFov,
    aspect
  };
}
function defaultCamera() {
  return {
    eye: [10, -10, 8],
    target: [0, 0, 1.5],
    fovY: 0.8
  };
}
function defaultSun() {
  return { azimuthDeg: 35, elevationDeg: 45 };
}
function styleToCode(style) {
  if (style === "clay") return 1;
  if (style === "technical") return 2;
  return 0;
}
function sunDirection(azimuthDeg, elevationDeg) {
  const az = azimuthDeg * Math.PI / 180;
  const el = Math.max(5, Math.min(89, elevationDeg)) * Math.PI / 180;
  const cosEl = Math.cos(el);
  return [cosEl * Math.sin(az), cosEl * Math.cos(az), Math.sin(el)];
}
function computeLightViewProj(bounds, sunDir, zeroToOne, out) {
  const r = bounds.radius;
  const ex = bounds.cx + sunDir[0] * r * 2.2;
  const ey = bounds.cy + sunDir[1] * r * 2.2;
  const ez = bounds.cz + sunDir[2] * r * 2.2;
  const fx = -sunDir[0];
  const fy = -sunDir[1];
  const fz = -sunDir[2];
  const useYUp = Math.abs(fz) > 0.99;
  const upx = 0;
  const upy = useYUp ? 1 : 0;
  const upz = useYUp ? 0 : 1;
  let rx = fy * upz - fz * upy;
  let ry = fz * upx - fx * upz;
  let rz = fx * upy - fy * upx;
  const rLen = Math.hypot(rx, ry, rz) || 1;
  rx /= rLen;
  ry /= rLen;
  rz /= rLen;
  const ux = ry * fz - rz * fy;
  const uy = rz * fx - rx * fz;
  const uz = rx * fy - ry * fx;
  const near = 0.1;
  const far = r * 4.6;
  const invR = 1 / r;
  const tx = -(rx * ex + ry * ey + rz * ez);
  const ty = -(ux * ex + uy * ey + uz * ez);
  const tz = fx * ex + fy * ey + fz * ez;
  const sz = zeroToOne ? -1 / (far - near) : -2 / (far - near);
  const oz = zeroToOne ? -near / (far - near) : -(far + near) / (far - near);
  out[0] = rx * invR;
  out[1] = ux * invR;
  out[2] = -fx * sz;
  out[3] = 0;
  out[4] = ry * invR;
  out[5] = uy * invR;
  out[6] = -fy * sz;
  out[7] = 0;
  out[8] = rz * invR;
  out[9] = uz * invR;
  out[10] = -fz * sz;
  out[11] = 0;
  out[12] = tx * invR;
  out[13] = ty * invR;
  out[14] = tz * sz + oz;
  out[15] = 1;
  return out;
}
function normalizeSectionBox(min, max) {
  if (max === null) return null;
  return {
    min: [Math.min(min[0], max[0]), Math.min(min[1], max[1]), Math.min(min[2], max[2])],
    max: [Math.max(min[0], max[0]), Math.max(min[1], max[1]), Math.max(min[2], max[2])]
  };
}
function computeViewProj(camera, width, height, zeroToOne, out) {
  const { eye, target, fovY } = camera;
  let fx = target[0] - eye[0];
  let fy = target[1] - eye[1];
  let fz = target[2] - eye[2];
  const dist = Math.hypot(fx, fy, fz);
  if (dist > 1e-12) {
    fx /= dist;
    fy /= dist;
    fz /= dist;
  } else {
    fx = 0;
    fy = 1;
    fz = 0;
  }
  const useYUp = Math.abs(fz) > 0.9999;
  const upx = 0;
  const upy = useYUp ? 1 : 0;
  const upz = useYUp ? 0 : 1;
  let rx = fy * upz - fz * upy;
  let ry = fz * upx - fx * upz;
  let rz = fx * upy - fy * upx;
  const rLen = Math.hypot(rx, ry, rz) || 1;
  rx /= rLen;
  ry /= rLen;
  rz /= rLen;
  const ux = ry * fz - rz * fy;
  const uy = rz * fx - rx * fz;
  const uz = rx * fy - ry * fx;
  const aspect = height > 0 ? width / height : 1;
  const clampedFov = Math.max(1e-4, Math.min(Math.PI - 1e-4, fovY));
  const pY = 1 / Math.tan(clampedFov * 0.5);
  const pX = pY / aspect;
  const near = Math.min(0.5, Math.max(0.05, dist * 0.01));
  const far = Math.max(2e3, dist * 100);
  const tx = -(rx * eye[0] + ry * eye[1] + rz * eye[2]);
  const ty = -(ux * eye[0] + uy * eye[1] + uz * eye[2]);
  const tz = fx * eye[0] + fy * eye[1] + fz * eye[2];
  const a = zeroToOne ? -far / (far - near) : -(far + near) / (far - near);
  const b = zeroToOne ? -(far * near) / (far - near) : -(2 * far * near) / (far - near);
  out[0] = pX * rx;
  out[1] = pY * ux;
  out[2] = -a * fx;
  out[3] = fx;
  out[4] = pX * ry;
  out[5] = pY * uy;
  out[6] = -a * fy;
  out[7] = fy;
  out[8] = pX * rz;
  out[9] = pY * uz;
  out[10] = -a * fz;
  out[11] = fz;
  out[12] = pX * tx;
  out[13] = pY * ty;
  out[14] = a * tz + b;
  out[15] = -tz;
  return out;
}
function cssToCanvasPixel(canvas, cssX, cssY, flipY) {
  const w = canvas.width;
  const h = canvas.height;
  if (w <= 0 || h <= 0) return null;
  const rect = canvas.getBoundingClientRect();
  const cw = rect.width > 0 ? rect.width : w;
  const ch = rect.height > 0 ? rect.height : h;
  const px = Math.floor(cssX / cw * w);
  const pyTop = Math.floor(cssY / ch * h);
  if (px < 0 || px >= w || pyTop < 0 || pyTop >= h) return null;
  return [px, flipY ? h - 1 - pyTop : pyTop];
}
var FrameTimer = class {
  samples;
  scratch;
  count = 0;
  cursor = 0;
  total = 0;
  constructor(capacity = 240) {
    this.samples = new Float64Array(capacity);
    this.scratch = new Float64Array(capacity);
  }
  record(ms) {
    const safe = Number.isFinite(ms) && ms >= 0 ? ms : 0;
    this.samples[this.cursor] = safe;
    this.cursor = (this.cursor + 1) % this.samples.length;
    if (this.count < this.samples.length) this.count++;
    this.total++;
  }
  stats() {
    if (this.count === 0) {
      return { p50: 0, p95: 0, frames: 0 };
    }
    const view = this.scratch.subarray(0, this.count);
    for (let i = 0; i < this.count; i++) {
      view[i] = this.samples[i] ?? 0;
    }
    view.sort();
    const p50 = view[Math.floor(0.5 * (this.count - 1))] ?? 0;
    const p95 = view[Math.floor(0.95 * (this.count - 1))] ?? p50;
    return { p50, p95, frames: this.total };
  }
};
function extractFrustumPlanes(vp, out) {
  const m0 = vp[0], m1 = vp[1], m2 = vp[2], m3 = vp[3];
  const m4 = vp[4], m5 = vp[5], m6 = vp[6], m7 = vp[7];
  const m8 = vp[8], m9 = vp[9], m10 = vp[10], m11 = vp[11];
  const m12 = vp[12], m13 = vp[13], m14 = vp[14], m15 = vp[15];
  writePlane(out, 0, m3 + m0, m7 + m4, m11 + m8, m15 + m12);
  writePlane(out, 4, m3 - m0, m7 - m4, m11 - m8, m15 - m12);
  writePlane(out, 8, m3 + m1, m7 + m5, m11 + m9, m15 + m13);
  writePlane(out, 12, m3 - m1, m7 - m5, m11 - m9, m15 - m13);
  writePlane(out, 16, m3 + m2, m7 + m6, m11 + m10, m15 + m14);
  writePlane(out, 20, m3 - m2, m7 - m6, m11 - m10, m15 - m14);
}
function writePlane(out, off, nx, ny, nz, d) {
  const len = Math.hypot(nx, ny, nz);
  if (len > 1e-12) {
    const inv = 1 / len;
    out[off] = nx * inv;
    out[off + 1] = ny * inv;
    out[off + 2] = nz * inv;
    out[off + 3] = d * inv;
  } else {
    out[off] = 0;
    out[off + 1] = 0;
    out[off + 2] = 0;
    out[off + 3] = 1;
  }
}
function isAabbInFrustum(planes, minX, minY, minZ, maxX, maxY, maxZ) {
  for (let i = 0; i < 24; i += 4) {
    const nx = planes[i];
    const ny = planes[i + 1];
    const nz = planes[i + 2];
    const d = planes[i + 3];
    const px = nx >= 0 ? maxX : minX;
    const py = ny >= 0 ? maxY : minY;
    const pz = nz >= 0 ? maxZ : minZ;
    if (nx * px + ny * py + nz * pz + d < 0) {
      return false;
    }
  }
  return true;
}

// src/types.ts
var ENTITY_FLAG_SITE = 1;
var ENTITY_FLAG_PHASE_DEMOLISHED = 2;
var ENTITY_FLAG_SELECTED = 4;

// src/viewport/scene_data.ts
var INSTANCE_STRIDE_BYTES = 72;
var INSTANCE_STRIDE_WORDS = 18;
function isMaterialTransmissive(materials, matId) {
  const base = matId * MATERIAL_STRIDE;
  if (base + 6 >= materials.length) return false;
  return (materials[base + 6] ?? 0) > 0.05 || (materials[base + 3] ?? 1) < 0.98;
}
function isValidVisibleMatrix(instances, off) {
  return Math.abs(instances[off] ?? 0) + Math.abs(instances[off + 1] ?? 0) + Math.abs(instances[off + 2] ?? 0) + Math.abs(instances[off + 4] ?? 0) + Math.abs(instances[off + 5] ?? 0) + Math.abs(instances[off + 6] ?? 0) + Math.abs(instances[off + 8] ?? 0) + Math.abs(instances[off + 9] ?? 0) + Math.abs(instances[off + 10] ?? 0) > 1e-9;
}
function transformLocalAabb(m, off, lx0, ly0, lz0, lx1, ly1, lz1) {
  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  const xs = [lx0, lx1];
  const ys = [ly0, ly1];
  const zs = [lz0, lz1];
  const m0 = m[off], m1 = m[off + 1], m2 = m[off + 2];
  const m4 = m[off + 4], m5 = m[off + 5], m6 = m[off + 6];
  const m8 = m[off + 8], m9 = m[off + 9], m10 = m[off + 10];
  const m12 = m[off + 12], m13 = m[off + 13], m14 = m[off + 14];
  for (let ix = 0; ix < 2; ix++) {
    const x = xs[ix];
    for (let iy = 0; iy < 2; iy++) {
      const y = ys[iy];
      for (let iz = 0; iz < 2; iz++) {
        const z = zs[iz];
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
function buildSpatialChunks(familyId, entries, chunkSize = 24) {
  const n = entries.length;
  if (n === 0) {
    return { ordered: [], chunks: [] };
  }
  if (n <= 64) {
    const chunk = makeChunk(familyId, entries, 0, n);
    return { ordered: [...entries], chunks: [chunk] };
  }
  const safeSize = Math.max(1, chunkSize);
  const buckets = /* @__PURE__ */ new Map();
  for (let i = 0; i < n; i++) {
    const e = entries[i];
    const cx = Math.floor((e.minX + e.maxX) * 0.5 / safeSize);
    const cy = Math.floor((e.minY + e.maxY) * 0.5 / safeSize);
    const cz = Math.floor((e.minZ + e.maxZ) * 0.5 / safeSize);
    const key = `${cx},${cy},${cz}`;
    let list = buckets.get(key);
    if (!list) {
      list = [];
      buckets.set(key, list);
    }
    list.push(e);
  }
  const ordered = [];
  const chunks = [];
  for (const list of buckets.values()) {
    const start = ordered.length;
    for (let i = 0; i < list.length; i++) {
      ordered.push(list[i]);
    }
    chunks.push(makeChunk(familyId, ordered, start, list.length));
  }
  return { ordered, chunks };
}
function makeChunk(familyId, ordered, start, count) {
  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  const end = start + count;
  for (let i = start; i < end; i++) {
    const e = ordered[i];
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
function selectVisibleChunks(chunks, frustumPlanes, camPos, maxInstancesPerFrame = 25e4) {
  const candidates = [];
  for (let i = 0; i < chunks.length; i++) {
    const c = chunks[i];
    if (frustumPlanes && !isAabbInFrustum(frustumPlanes, c.minX, c.minY, c.minZ, c.maxX, c.maxY, c.maxZ)) {
      continue;
    }
    const dist = Math.hypot(c.cx - camPos[0], c.cy - camPos[1], c.cz - camPos[2]);
    const priority = c.radius / Math.max(dist, 0.1);
    candidates.push({ chunk: c, priority });
  }
  candidates.sort((a, b) => b.priority - a.priority);
  const selected = [];
  let budget = Math.max(1, maxInstancesPerFrame);
  for (let i = 0; i < candidates.length; i++) {
    const c = candidates[i].chunk;
    if (selected.length > 0 && c.count > budget) {
      continue;
    }
    selected.push(c);
    budget -= c.count;
    if (budget <= 0) break;
  }
  return selected;
}
function extractCanonicalScene(model, chunkSize = 24) {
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
    instEntity.length
  );
  const batches = new Array(familyCount);
  let hasTransmissive = false;
  for (let f = 0; f < familyCount; f++) {
    const rBase = f * 4;
    const vOff = famRanges[rBase];
    const vCnt = famRanges[rBase + 1];
    const iOff = famRanges[rBase + 2];
    const iCnt = famRanges[rBase + 3];
    const triCnt = Math.floor(iCnt / 3);
    const tOff = Math.floor(iOff / 3);
    const opaqueTris = [];
    const transTris = [];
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
      const x = famPos[pBase];
      const y = famPos[pBase + 1];
      const z = famPos[pBase + 2];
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
    const emitTri = (t) => {
      const mId = famTriMat[tOff + t] ?? 0;
      const iBase = iOff + t * 3;
      for (let k = 0; k < 3; k++) {
        const localV = famIdx[iBase + k];
        const src = (vOff + localV) * 3;
        const dst = dstV * 3;
        positions[dst] = famPos[src];
        positions[dst + 1] = famPos[src + 1];
        positions[dst + 2] = famPos[src + 2];
        normals[dst] = famNorm[src];
        normals[dst + 1] = famNorm[src + 1];
        normals[dst + 2] = famNorm[src + 2];
        matIds[dstV] = mId;
        dstV++;
      }
    };
    for (let i = 0; i < opaqueTris.length; i++) emitTri(opaqueTris[i]);
    for (let i = 0; i < transTris.length; i++) emitTri(transTris[i]);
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
      localMaxZ: maxZ
    };
  }
  const perFamily = Array.from({ length: familyCount }, () => []);
  let sMinX = Infinity, sMinY = Infinity, sMinZ = Infinity;
  let sMaxX = -Infinity, sMaxY = -Infinity, sMaxZ = -Infinity;
  let siteMinX = Infinity, siteMinY = Infinity;
  let siteMaxX = -Infinity, siteMaxY = -Infinity;
  let hasSiteTerrain = false;
  for (let i = 0; i < instanceCount; i++) {
    const f = instMesh[i];
    if (f >= familyCount) continue;
    const matOff = i * 16;
    if (!isValidVisibleMatrix(instances, matOff)) continue;
    const batch = batches[f];
    if (batch.vertexCount === 0) continue;
    const [minX, minY, minZ, maxX, maxY, maxZ] = transformLocalAabb(
      instances,
      matOff,
      batch.localMinX,
      batch.localMinY,
      batch.localMinZ,
      batch.localMaxX,
      batch.localMaxY,
      batch.localMaxZ
    );
    perFamily[f].push({ instIndex: i, minX, minY, minZ, maxX, maxY, maxZ });
    if (minX < sMinX) sMinX = minX;
    if (minY < sMinY) sMinY = minY;
    if (minZ < sMinZ) sMinZ = minZ;
    if (maxX > sMaxX) sMaxX = maxX;
    if (maxY > sMaxY) sMaxY = maxY;
    if (maxZ > sMaxZ) sMaxZ = maxZ;
    const entIdx = instEntity[i];
    const flags = entityFlags[entIdx] ?? 0;
    if ((flags & ENTITY_FLAG_SITE) !== 0) {
      hasSiteTerrain = true;
      if (minX < siteMinX) siteMinX = minX;
      if (minY < siteMinY) siteMinY = minY;
      if (maxX > siteMaxX) siteMaxX = maxX;
      if (maxY > siteMaxY) siteMaxY = maxY;
    }
  }
  const families = [];
  let totalInstances = 0;
  let totalChunks = 0;
  for (let f = 0; f < familyCount; f++) {
    const entries = perFamily[f];
    if (entries.length === 0) continue;
    const { ordered, chunks } = buildSpatialChunks(f, entries, chunkSize);
    const buf = new ArrayBuffer(ordered.length * INSTANCE_STRIDE_BYTES);
    const f32 = new Float32Array(buf);
    const u32 = new Uint32Array(buf);
    for (let k = 0; k < ordered.length; k++) {
      const idx = ordered[k].instIndex;
      const srcOff = idx * 16;
      const dstOff = k * INSTANCE_STRIDE_WORDS;
      for (let j = 0; j < 16; j++) {
        f32[dstOff + j] = instances[srcOff + j];
      }
      const entIdx = instEntity[idx];
      u32[dstOff + 16] = entIdx + 1;
      u32[dstOff + 17] = entityFlags[entIdx] ?? 0;
    }
    families.push({
      family: batches[f],
      instanceData: buf,
      instanceCount: ordered.length,
      chunks
    });
    totalInstances += ordered.length;
    totalChunks += chunks.length;
  }
  const bounds = Number.isFinite(sMinX) ? {
    minX: sMinX,
    minY: sMinY,
    minZ: sMinZ,
    maxX: sMaxX,
    maxY: sMaxY,
    maxZ: sMaxZ,
    cx: 0.5 * (sMinX + sMaxX),
    cy: 0.5 * (sMinY + sMaxY),
    cz: 0.5 * (sMinZ + sMaxZ),
    radius: Math.max(2, Math.hypot(sMaxX - sMinX, sMaxY - sMinY, sMaxZ - sMinZ) * 0.55)
  } : { minX: -5, minY: -5, minZ: 0, maxX: 5, maxY: 5, maxZ: 5, cx: 0, cy: 0, cz: 2.5, radius: 10 };
  let terrainFade = [0, 0, 0, 0];
  if (hasSiteTerrain && Number.isFinite(siteMinX)) {
    const cx = 0.5 * (siteMinX + siteMaxX);
    const cy = 0.5 * (siteMinY + siteMaxY);
    const hx = 0.5 * (siteMaxX - siteMinX);
    const hy = 0.5 * (siteMaxY - siteMinY);
    const minHalf = Math.min(hx, hy);
    if (minHalf >= 2) {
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
    entityFlags
  };
}

// src/viewport/shaders.generated.js
var BIM_SHADERS = {
  "version": 4,
  "glslVersion": "300 es",
  "modules": {
    "pbr": {
      "wgsl": "// --- sky_math.wgsl ---\nfn sky_color_linear(dir: vec3<f32>, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.72, 0.78, 0.86), vec3<f32>(0.88, 0.56, 0.36), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.24, 0.44, 0.76), vec3<f32>(0.14, 0.24, 0.48), dusk * 0.45);\n    let ground = vec3<f32>(0.28, 0.27, 0.25);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + 0.30 * dusk));\n    if (ndir.z >= 0.0) {\n        return mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow;\n    }\n    return mix(horizon * 0.75, ground, clamp(-ndir.z * 2.5, 0.0, 1.0));\n}\n\nfn sky_color_srgb_dir(dir: vec3<f32>, has_site: f32, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.86, 0.90, 0.95), vec3<f32>(0.94, 0.78, 0.64), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.50, 0.68, 0.88), vec3<f32>(0.36, 0.48, 0.72), dusk * 0.45);\n    let ground = vec3<f32>(0.68, 0.71, 0.75);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.92, 0.78) * (pow(sun_dot, 12.0) * (0.04 + 0.14 * dusk));\n    if (ndir.z >= 0.0) {\n        return clamp(mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.7)) + glow, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    if (has_site > 0.5) {\n        return clamp(horizon * 0.98 + glow * 0.35, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    return clamp(mix(horizon * 0.96, ground, clamp(-ndir.z * 2.2, 0.0, 1.0)), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\nfn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {\n    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));\n    let lo = x * 12.92;\n    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;\n    return select(hi, lo, x <= vec3<f32>(0.0031308));\n}\n\nfn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {\n    let x = max(x_in, vec3<f32>(0.0));\n    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\n// --- uniforms.wgsl ---\nstruct FrameUniforms {\n    view_proj: mat4x4<f32>,\n    view: mat4x4<f32>,\n    shadow_view_proj: mat4x4<f32>,\n    cam_pos: vec4<f32>,\n    sun_dir: vec4<f32>,      // xyz = unit vector toward sun, w = shadow_enabled (0/1)\n    box_min: vec4<f32>,      // w = box_enabled (0/1)\n    box_max: vec4<f32>,\n    clip_plane: vec4<f32>,\n    cap_color: vec4<f32>,\n    bg_color: vec4<f32>,\n    mode: vec4<f32>,         // x = style (0/1/2), y = quality (0/1), z = inv_shadow_size, w = has_site_terrain (0/1)\n    terrain_fade: vec4<f32>, // xy = site center XY, z = fade inner radius, w = fade outer radius\n    light_info: vec4<f32>,   // x = active luminaire point light count\n    point_lights: array<vec4<f32>, 8>,\n};\n\n@group(0) @binding(0)\nvar<uniform> u: FrameUniforms;\n\nconst PI: f32 = 3.14159265359;\nconst ENTITY_FLAG_SITE: u32 = 1u;\nconst ENTITY_FLAG_PHASE_DEMOLISHED: u32 = 2u;\nconst ENTITY_FLAG_SELECTED: u32 = 4u;\n\nfn clip_section_box(wp: vec3<f32>) {\n    if (u.box_min.w > 0.5) {\n        let eps = 1e-5;\n        if (wp.x < u.box_min.x - eps || wp.x > u.box_max.x + eps ||\n            wp.y < u.box_min.y - eps || wp.y > u.box_max.y + eps ||\n            wp.z < u.box_min.z - eps || wp.z > u.box_max.z + eps) {\n            discard;\n        }\n    }\n}\n\nfn clip_site_skirt_unclipped(n_geom: vec3<f32>, inst_flags: u32) {\n    if ((inst_flags & ENTITY_FLAG_SITE) != 0u && u.box_min.w < 0.5 && n_geom.z < 0.05) {\n        discard;\n    }\n}\n\nfn site_horizon_fade_factor(world_pos: vec3<f32>, n_geom: vec3<f32>, inst_flags: u32) -> f32 {\n    if ((inst_flags & ENTITY_FLAG_SITE) == 0u || u.box_min.w >= 0.5 || u.terrain_fade.w <= u.terrain_fade.z || n_geom.z < 0.05) {\n        return 0.0;\n    }\n    let r = length(world_pos.xy - u.terrain_fade.xy);\n    return smoothstep(u.terrain_fade.z, u.terrain_fade.w, r);\n}\n\n// --- pbr.wgsl ---\nstruct MaterialSample {\n    base_color: vec4<f32>,\n    pbr: vec4<f32>, // x = roughness, y = metallic, z = transmission, w = hatch\n    tex: vec4<f32>, // x = texture_id, y = texture_scale, z = 0, w = 0\n};\n\n@group(0) @binding(1)\nvar materials_tex: texture_2d<f32>;\n@group(0) @binding(2)\nvar shadow_tex: texture_depth_2d;\n@group(0) @binding(3)\nvar shadow_sampler: sampler_comparison;\n\nstruct VsIn {\n    @location(0) pos: vec3<f32>,\n    @location(1) norm: vec3<f32>,\n    @location(2) mat_id: u32,\n    @location(3) c0: vec4<f32>,\n    @location(4) c1: vec4<f32>,\n    @location(5) c2: vec4<f32>,\n    @location(6) c3: vec4<f32>,\n    @location(7) id_val: u32,\n    @location(8) inst_flags: u32,\n};\n\nstruct VsOut {\n    @builtin(position) clip_pos: vec4<f32>,\n    @location(0) world_pos: vec3<f32>,\n    @location(1) world_n: vec3<f32>,\n    @location(2) view_n: vec3<f32>,\n    @location(3) @interpolate(flat) id_val: u32,\n    @location(4) @interpolate(flat) mat_id: u32,\n    @location(5) @interpolate(flat) inst_flags: u32,\n};\n\n@vertex\nfn vs_main(in: VsIn) -> VsOut {\n    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);\n    let wp = model * vec4<f32>(in.pos, 1.0);\n    let wn = normalize((model * vec4<f32>(in.norm, 0.0)).xyz);\n    let vn = normalize((u.view * vec4<f32>(wn, 0.0)).xyz);\n    var out: VsOut;\n    out.clip_pos = u.view_proj * wp;\n    out.world_pos = wp.xyz;\n    out.world_n = wn;\n    out.view_n = vn;\n    out.id_val = in.id_val;\n    out.mat_id = in.mat_id;\n    out.inst_flags = in.inst_flags;\n    return out;\n}\n\nfn hash12(p: vec2<f32>) -> f32 {\n    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);\n    p3 = p3 + dot(p3, p3.yzx + 33.33);\n    return fract((p3.x + p3.y) * p3.z);\n}\n\nfn hash22(p: vec2<f32>) -> vec2<f32> {\n    var p3 = fract(vec3<f32>(p.xyx) * vec3<f32>(0.1031, 0.1030, 0.0973));\n    p3 = p3 + dot(p3, p3.yzx + 33.33);\n    return fract((p3.xx + p3.yz) * p3.zy);\n}\n\nfn value_noise(p: vec2<f32>) -> f32 {\n    let i = floor(p);\n    let f = fract(p);\n    let s = f * f * (3.0 - 2.0 * f);\n    let a = hash12(i);\n    let b = hash12(i + vec2<f32>(1.0, 0.0));\n    let c = hash12(i + vec2<f32>(0.0, 1.0));\n    let d = hash12(i + vec2<f32>(1.0, 1.0));\n    return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);\n}\n\nfn aa_fade(fw: vec2<f32>, lo: f32, hi: f32) -> f32 {\n    return 1.0 - smoothstep(lo, hi, max(fw.x, fw.y));\n}\n\nfn aa_seam(d: f32, lo: f32, hi: f32, fw: f32) -> f32 {\n    let hw = 0.5 * max(fw, 0.0);\n    return 1.0 - smoothstep(max(lo - hw, 0.0), hi + hw, d);\n}\n\nfn value_noise_aa(p: vec2<f32>, fw: vec2<f32>) -> f32 {\n    let f = aa_fade(fw, 0.18, 0.58);\n    if (f <= 0.001) {\n        return 0.5;\n    }\n    return mix(0.5, value_noise(p), f);\n}\n\nfn fbm3_aa(p_in: vec2<f32>, fw_in: vec2<f32>) -> f32 {\n    var p = p_in;\n    var fw = fw_in;\n    var v = 0.0;\n    var a = 0.5;\n    for (var i: i32 = 0; i < 3; i = i + 1) {\n        v = v + a * value_noise_aa(p, fw);\n        p = p * 2.03 + vec2<f32>(17.1, 31.7);\n        fw = fw * 2.03;\n        a = a * 0.5;\n    }\n    return v;\n}\n\nstruct ProcSample {\n    albedo: vec3<f32>,\n    roughness: f32,\n    height: f32,\n    bump_aa: f32,\n};\n\nfn eval_procedural_2d(\n    uv: vec2<f32>,\n    fw: vec2<f32>,\n    tex_id: u32,\n    base_col: vec3<f32>,\n    base_rough: f32,\n) -> ProcSample {\n    if (tex_id == 1u) {\n        // 1: Running-bond brick (4 x 11 courses per 0.85m tile) with fwidth AA.\n        let grid = vec2<f32>(4.0, 11.0);\n        let cell_fw = fw * grid;\n        let cell_detail = aa_fade(cell_fw, 0.14, 0.44);\n        let bump_aa = aa_fade(cell_fw, 0.08, 0.28);\n        let row_f = floor(uv.y * grid.y);\n        let stagger = select(0.0, 0.5, fract(row_f * 0.5) > 0.25);\n        let bp = vec2<f32>(uv.x * grid.x + stagger, uv.y * grid.y);\n        let bid = floor(bp);\n        let cell = fract(bp);\n        let rnd = hash22(bid);\n        let jitter = (value_noise_aa(uv * 36.0, fw * 36.0) - 0.5) * 0.012;\n        let edge_u = min(cell.x, 1.0 - cell.x) + jitter * 0.45;\n        let edge_v = min(cell.y, 1.0 - cell.y) + jitter;\n        let mortar_u = aa_seam(edge_u, 0.022, 0.036, cell_fw.x);\n        let mortar_v = aa_seam(edge_v, 0.065, 0.092, cell_fw.y);\n        let avg_mortar = 0.058 + 0.157 - 0.058 * 0.157;\n        let mortar = mix(avg_mortar, clamp(max(mortar_u, mortar_v), 0.0, 1.0), cell_detail);\n        let grain = fbm3_aa(uv * 22.0 + rnd * 5.7, fw * 22.0);\n        let val = 0.78 + 0.38 * rnd.x;\n        let warm = (rnd.y - 0.5) * 0.18;\n        let brick_mul = val * vec3<f32>(1.0 + warm, 1.0 - warm * 0.35, 1.0 - warm * 0.65) * (0.88 + 0.24 * grain);\n        let brick_col = mix(base_col * 0.97, base_col * brick_mul, cell_detail);\n        let mortar_base = vec3<f32>(0.42, 0.40, 0.36);\n        let mortar_col = mix(mortar_base, mortar_base * (0.86 + 0.28 * fbm3_aa(uv * 16.0, fw * 16.0)), cell_detail);\n        let r_brick = mix(clamp(base_rough - 0.04, 0.45, 0.96), clamp(base_rough - 0.04 + (rnd.x - 0.5) * 0.10, 0.45, 0.96), cell_detail);\n        return ProcSample(\n            mix(brick_col, mortar_col, mortar),\n            mix(r_brick, 0.96, mortar),\n            (1.0 - mortar) * (0.82 + 0.18 * grain),\n            bump_aa,\n        );\n    }\n    if (tex_id == 2u) {\n        // 2: Overlapping coursed roof slates with riven cleavage & fwidth AA.\n        let grid = vec2<f32>(3.0, 5.0);\n        let cell_fw = fw * grid;\n        let cell_detail = aa_fade(cell_fw, 0.14, 0.44);\n        let bump_aa = aa_fade(cell_fw, 0.08, 0.28);\n        let row_f = floor(uv.y * grid.y);\n        let stagger = select(0.0, 0.5, fract(row_f * 0.5) > 0.25);\n        let sp = vec2<f32>(uv.x * grid.x + stagger, uv.y * grid.y);\n        let sid = floor(sp);\n        let cell = fract(sp);\n        let rnd = hash22(sid);\n        let seam_u = aa_seam(min(cell.x, 1.0 - cell.x), 0.012, 0.026, cell_fw.x);\n        let seam_v = aa_seam(cell.y, 0.020, 0.055, cell_fw.y);\n        let avg_seam = 0.038 + 0.0375 - 0.038 * 0.0375;\n        let seam = mix(avg_seam, clamp(max(seam_u, seam_v), 0.0, 1.0), cell_detail);\n        let cleave = fbm3_aa(vec2<f32>(uv.x * 9.0, uv.y * 38.0) + rnd * 11.3, vec2<f32>(fw.x * 9.0, fw.y * 38.0));\n        let val = 0.72 + 0.52 * rnd.x;\n        let tint = vec3<f32>(0.96 + rnd.y * 0.08, 0.97 + rnd.y * 0.04, 1.00 + rnd.y * 0.10);\n        let raw_col = base_col * val * tint * (0.84 + 0.30 * cleave);\n        let mean_col = base_col * 0.98 * vec3<f32>(1.00, 0.99, 1.05) * 0.99;\n        let col = mix(mean_col, raw_col, cell_detail) * (1.0 - seam * 0.50);\n        let h = (0.28 + 0.62 * (1.0 - cell.y) + 0.10 * cleave) * (1.0 - seam * 0.85);\n        return ProcSample(\n            col,\n            clamp(base_rough + ((rnd.x - 0.5) * 0.24 + (cleave - 0.5) * 0.12) * cell_detail + seam * 0.22, 0.30, 0.96),\n            h,\n            bump_aa,\n        );\n    }\n    if (tex_id == 3u) {\n        // 3: Timber planks with elongated directional grain & fwidth AA.\n        let planks = 6.0;\n        let cell_fw = vec2<f32>(fw.x * 0.5, fw.y * planks);\n        let cell_detail = aa_fade(cell_fw, 0.14, 0.44);\n        let bump_aa = aa_fade(cell_fw, 0.08, 0.28);\n        let py = uv.y * planks;\n        let row_f = floor(py);\n        let cell_y = fract(py);\n        let butt_shift = hash12(vec2<f32>(row_f, 3.7)) * 3.0;\n        let px = uv.x * 0.5 + butt_shift;\n        let col_f = floor(px);\n        let cell_x = fract(px);\n        let rnd = hash22(vec2<f32>(col_f, row_f));\n        let seam_y = aa_seam(min(cell_y, 1.0 - cell_y), 0.018, 0.042, cell_fw.y);\n        let seam_x = aa_seam(min(cell_x, 1.0 - cell_x), 0.004, 0.010, cell_fw.x);\n        let avg_seam = 0.06 + 0.014 - 0.06 * 0.014;\n        let seam = mix(avg_seam, clamp(max(seam_y, seam_x), 0.0, 1.0), cell_detail);\n        let g = fbm3_aa(vec2<f32>(uv.x * 3.2, uv.y * 44.0) + rnd * 19.3, vec2<f32>(fw.x * 3.2, fw.y * 44.0));\n        let ring_aa = 1.0 - smoothstep(0.18, 0.52, cell_fw.y);\n        let rings = mix(0.5, 0.5 + 0.5 * sin(py * 6.2 + g * 5.2 + rnd.y * 6.28318), ring_aa);\n        let fiber = value_noise_aa(vec2<f32>(uv.x * 6.0, uv.y * 120.0) + rnd * 7.1, vec2<f32>(fw.x * 6.0, fw.y * 120.0));\n        let grain = 0.55 * rings + 0.45 * fiber;\n        let delta = grain - 0.5;\n        let tone = mix(0.94, 0.78 + 0.32 * rnd.x, cell_detail);\n        let warm_shift = vec3<f32>(1.0 + delta * 0.24, 1.0 + delta * 0.07, 1.0 - delta * 0.18);\n        return ProcSample(\n            base_col * tone * warm_shift * (1.0 - seam * 0.52),\n            clamp(base_rough + delta * 0.20 + (rnd.y - 0.5) * 0.10 * cell_detail + seam * 0.24, 0.25, 0.96),\n            (0.76 + 0.24 * grain) * (1.0 - seam * 0.90),\n            bump_aa,\n        );\n    }\n    if (tex_id == 4u) {\n        // 4: Cast concrete with formwork joints, aggregate speckle & fwidth AA.\n        let joint_fw = vec2<f32>(fw.x, fw.y * 2.0);\n        let joint_detail = aa_fade(joint_fw, 0.14, 0.46);\n        let bump_aa = aa_fade(joint_fw, 0.08, 0.30);\n        let macro_n = fbm3_aa(uv * 2.1, fw * 2.1);\n        let speckle = value_noise_aa(uv * 36.0, fw * 36.0) * 0.62 + value_noise_aa(uv * 88.0, fw * 88.0) * 0.38;\n        let form_u = aa_seam(min(fract(uv.x), 1.0 - fract(uv.x)), 0.004, 0.011, joint_fw.x);\n        let form_v = aa_seam(min(fract(uv.y * 2.0), 1.0 - fract(uv.y * 2.0)), 0.005, 0.014, joint_fw.y);\n        let avg_joint = 0.015 + 0.019 - 0.015 * 0.019;\n        let joint = mix(avg_joint, clamp(max(form_u, form_v), 0.0, 1.0), joint_detail);\n        let shade = (0.80 + 0.34 * macro_n) * (0.90 + 0.20 * speckle) * (1.0 - joint * 0.16);\n        return ProcSample(\n            base_col * shade,\n            clamp(base_rough + (macro_n - 0.5) * 0.16 + (speckle - 0.5) * 0.12, 0.55, 0.98),\n            0.55 * macro_n + 0.35 * speckle + 0.10 - joint * 0.30,\n            bump_aa,\n        );\n    }\n    if (tex_id == 5u) {\n        // 5: Subtle stucco/plaster trowel micro-grain with fwidth AA.\n        let trowel = fbm3_aa(uv * 3.0, fw * 3.0);\n        let micro = value_noise_aa(uv * 44.0, fw * 44.0);\n        let bump_aa = aa_fade(fw * 3.0, 0.12, 0.42);\n        let shade = 0.93 + 0.08 * trowel + 0.05 * micro;\n        return ProcSample(\n            base_col * shade,\n            clamp(base_rough + (micro - 0.5) * 0.08, 0.72, 0.98),\n            0.45 * trowel + 0.55 * micro,\n            bump_aa,\n        );\n    }\n    if (tex_id == 6u) {\n        // 6: Organic turf grass dapple and fine blade variation with fwidth AA.\n        let turf_patch = fbm3_aa(uv * 2.4, fw * 2.4);\n        let clump = fbm3_aa(uv * 11.0 + vec2<f32>(5.2, 1.3), fw * 11.0);\n        let blade = value_noise_aa(uv * 56.0, fw * 56.0);\n        let bump_aa = aa_fade(fw * 11.0, 0.12, 0.42);\n        let bot = vec3<f32>(0.76 + turf_patch * 0.46, 0.84 + clump * 0.38, 0.66 + turf_patch * 0.24);\n        let micro = 0.80 + 0.38 * blade;\n        return ProcSample(\n            base_col * bot * micro,\n            clamp(0.86 + (1.0 - clump) * 0.12, 0.80, 0.99),\n            0.35 * clump + 0.65 * blade,\n            bump_aa,\n        );\n    }\n    // 7: Ceramic/terracotta tile grid with crisp grout lines & fwidth AA.\n    let grid = vec2<f32>(2.0, 2.0);\n    let cell_fw = fw * grid;\n    let cell_detail = aa_fade(cell_fw, 0.14, 0.44);\n    let bump_aa = aa_fade(cell_fw, 0.08, 0.28);\n    let tp = uv * grid;\n    let tid = floor(tp);\n    let cell = fract(tp);\n    let rnd = hash22(tid);\n    let edge = min(min(cell.x, 1.0 - cell.x), min(cell.y, 1.0 - cell.y));\n    let grout_raw = aa_seam(edge, 0.022, 0.036, max(cell_fw.x, cell_fw.y));\n    let avg_grout = 0.058 * 2.0 - 0.058 * 0.058;\n    let grout = mix(avg_grout, grout_raw, cell_detail);\n    let pillow = smoothstep(0.022, 0.09, edge);\n    let glz = value_noise_aa(uv * 14.0 + rnd * 9.1, fw * 14.0);\n    let tile_raw = base_col * (0.86 + 0.28 * rnd.x) * (0.93 + 0.14 * glz)\n        * vec3<f32>(1.0 + (rnd.y - 0.5) * 0.07, 1.0, 1.0 - (rnd.y - 0.5) * 0.07);\n    let tile_col = mix(base_col, tile_raw, cell_detail);\n    let grout_base = vec3<f32>(0.44, 0.43, 0.41);\n    let grout_col = mix(grout_base, grout_base * (0.90 + 0.20 * value_noise_aa(uv * 32.0, fw * 32.0)), cell_detail);\n    let r_tile = mix(clamp(base_rough - 0.14, 0.18, 0.90), clamp(base_rough - 0.14 + (rnd.x - 0.5) * 0.08, 0.18, 0.90), cell_detail);\n    return ProcSample(\n        mix(tile_col, grout_col, grout),\n        mix(r_tile, 0.94, grout),\n        (0.75 + 0.25 * pillow) * (1.0 - grout),\n        bump_aa,\n    );\n}\n\nstruct TriplanarSample {\n    albedo: vec3<f32>,\n    roughness: f32,\n    normal: vec3<f32>,\n};\n\nfn sample_triplanar(\n    world_pos: vec3<f32>,\n    fw_wp: vec3<f32>,\n    n: vec3<f32>,\n    tex_id: u32,\n    tex_scale: f32,\n    base_col: vec3<f32>,\n    base_rough: f32,\n    cam_dist: f32,\n) -> TriplanarSample {\n    let scale = max(tex_scale, 0.05);\n    let an = max(abs(n), vec3<f32>(1e-5));\n    let p4 = (an * an) * (an * an);\n    let w = p4 / max(p4.x + p4.y + p4.z, 1e-5);\n    let eps = 0.008;\n    let bump_gain = select(\n        select(\n            select(\n                select(\n                    select(\n                        select(1.10, 0.95, tex_id == 6u),\n                        0.32,\n                        tex_id == 5u,\n                    ),\n                    0.75,\n                    tex_id == 4u,\n                ),\n                0.85,\n                tex_id == 3u,\n            ),\n            1.15,\n            tex_id == 2u,\n        ),\n        1.45,\n        tex_id == 1u,\n    );\n    let detail_fade = 1.0 - smoothstep(18.0, 58.0, cam_dist);\n\n    var acc_col = vec3<f32>(0.0);\n    var acc_rough = 0.0;\n    var acc_pert = vec3<f32>(0.0);\n\n    if (w.x > 0.01) {\n        let uv = vec2<f32>(world_pos.y, world_pos.z) / scale;\n        let fw = max(vec2<f32>(fw_wp.y, fw_wp.z) / scale, vec2<f32>(1e-5));\n        let s0 = eval_procedural_2d(uv, fw, tex_id, base_col, base_rough);\n        let sx = eval_procedural_2d(uv + vec2<f32>(eps, 0.0), fw, tex_id, base_col, base_rough).height - s0.height;\n        let sy = eval_procedural_2d(uv + vec2<f32>(0.0, eps), fw, tex_id, base_col, base_rough).height - s0.height;\n        acc_col = acc_col + s0.albedo * w.x;\n        acc_rough = acc_rough + s0.roughness * w.x;\n        acc_pert = acc_pert + vec3<f32>(0.0, -sx, -sy) * (w.x * s0.bump_aa);\n    }\n    if (w.y > 0.01) {\n        let uv = vec2<f32>(world_pos.x, world_pos.z) / scale;\n        let fw = max(vec2<f32>(fw_wp.x, fw_wp.z) / scale, vec2<f32>(1e-5));\n        let s0 = eval_procedural_2d(uv, fw, tex_id, base_col, base_rough);\n        let sx = eval_procedural_2d(uv + vec2<f32>(eps, 0.0), fw, tex_id, base_col, base_rough).height - s0.height;\n        let sy = eval_procedural_2d(uv + vec2<f32>(0.0, eps), fw, tex_id, base_col, base_rough).height - s0.height;\n        acc_col = acc_col + s0.albedo * w.y;\n        acc_rough = acc_rough + s0.roughness * w.y;\n        acc_pert = acc_pert + vec3<f32>(-sx, 0.0, -sy) * (w.y * s0.bump_aa);\n    }\n    if (w.z > 0.01) {\n        let uv = vec2<f32>(world_pos.x, world_pos.y) / scale;\n        let fw = max(vec2<f32>(fw_wp.x, fw_wp.y) / scale, vec2<f32>(1e-5));\n        let s0 = eval_procedural_2d(uv, fw, tex_id, base_col, base_rough);\n        let sx = eval_procedural_2d(uv + vec2<f32>(eps, 0.0), fw, tex_id, base_col, base_rough).height - s0.height;\n        let sy = eval_procedural_2d(uv + vec2<f32>(0.0, eps), fw, tex_id, base_col, base_rough).height - s0.height;\n        acc_col = acc_col + s0.albedo * w.z;\n        acc_rough = acc_rough + s0.roughness * w.z;\n        acc_pert = acc_pert + vec3<f32>(-sx, -sy, 0.0) * (w.z * s0.bump_aa);\n    }\n\n    let n_pert = normalize(n + acc_pert * (bump_gain * detail_fade));\n    return TriplanarSample(clamp(acc_col, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(acc_rough, 0.05, 1.0), n_pert);\n}\n\nfn distribution_ggx(ndh: f32, roughness: f32) -> f32 {\n    let a = max(roughness * roughness, 0.002);\n    let a2 = a * a;\n    let denom = ndh * ndh * (a2 - 1.0) + 1.0;\n    return a2 / max(PI * denom * denom, 1e-6);\n}\n\nfn geometry_schlick_ggx(ndv: f32, roughness: f32) -> f32 {\n    let r = roughness + 1.0;\n    let k = (r * r) * 0.125;\n    return ndv / max(ndv * (1.0 - k) + k, 1e-5);\n}\n\nfn geometry_smith(ndv: f32, ndl: f32, roughness: f32) -> f32 {\n    return geometry_schlick_ggx(ndv, roughness) * geometry_schlick_ggx(ndl, roughness);\n}\n\nfn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {\n    let t = clamp(1.0 - cos_theta, 0.0, 1.0);\n    let t2 = t * t;\n    return f0 + (vec3<f32>(1.0) - f0) * (t2 * t2 * t);\n}\n\nfn sample_shadow_pcf(world_pos: vec3<f32>, n: vec3<f32>, ndl: f32) -> f32 {\n    if (u.sun_dir.w < 0.5) {\n        return 1.0;\n    }\n    let offset = max(0.025, 0.05 * (1.0 - ndl));\n    let lpos = u.shadow_view_proj * vec4<f32>(world_pos + n * offset, 1.0);\n    if (abs(lpos.w) < 1e-6) {\n        return 1.0;\n    }\n    let lndc = lpos.xyz / lpos.w;\n    let suv = vec2<f32>(lndc.x * 0.5 + 0.5, 0.5 - lndc.y * 0.5);\n    if (suv.x < 0.0 || suv.x > 1.0 || suv.y < 0.0 || suv.y > 1.0 || lndc.z < 0.0 || lndc.z > 1.0) {\n        return 1.0;\n    }\n    let texel = u.mode.z;\n    var vis = 0.0;\n    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {\n        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {\n            let uv = suv + vec2<f32>(f32(dx), f32(dy)) * texel;\n            vis = vis + textureSampleCompareLevel(shadow_tex, shadow_sampler, uv, lndc.z - 0.0012);\n        }\n    }\n    return vis / 9.0;\n}\n\nfn get_material(mat_id: u32) -> MaterialSample {\n    let dims = textureDimensions(materials_tex, 0);\n    let max_row = max(i32(dims.y) - 1, 0);\n    let row = clamp(i32(mat_id), 0, max_row);\n    let base_color = textureLoad(materials_tex, vec2<i32>(0, row), 0);\n    let pbr = textureLoad(materials_tex, vec2<i32>(1, row), 0);\n    let tex = textureLoad(materials_tex, vec2<i32>(2, row), 0);\n    return MaterialSample(base_color, pbr, tex);\n}\n\nfn eval_pbr_rgb(\n    world_pos: vec3<f32>,\n    n_geom: vec3<f32>,\n    fw_wp: vec3<f32>,\n    mat_id: u32,\n    inst_flags: u32,\n    site_fade: f32,\n) -> vec3<f32> {\n    let mat = get_material(mat_id);\n    let style = u.mode.x;\n    let is_presentation = u.mode.y > 0.5;\n    let cam_vec = u.cam_pos.xyz - world_pos;\n    let cam_dist = length(cam_vec);\n    let v = cam_vec / max(cam_dist, 1e-5);\n\n    var albedo = mat.base_color.rgb;\n    var roughness = clamp(mat.pbr.x, 0.05, 1.0);\n    var metallic = clamp(mat.pbr.y, 0.0, 1.0);\n    var n = n_geom;\n    let raw_tex_id = select(0u, u32(max(mat.tex.x + 0.5, 0.0)), style < 0.5);\n\n    if (style > 0.5 && style < 1.5) {\n        albedo = vec3<f32>(0.68, 0.65, 0.61);\n        roughness = 0.90;\n        metallic = 0.0;\n    } else if (style >= 1.5) {\n        albedo = vec3<f32>(0.88, 0.90, 0.93);\n        roughness = 0.95;\n        metallic = 0.0;\n    } else if (raw_tex_id >= 1u && raw_tex_id <= 7u) {\n        let s = sample_triplanar(world_pos, fw_wp, n_geom, raw_tex_id, mat.tex.y, albedo, roughness, cam_dist);\n        albedo = s.albedo;\n        roughness = s.roughness;\n        n = s.normal;\n    }\n\n    if ((inst_flags & ENTITY_FLAG_PHASE_DEMOLISHED) != 0u && style < 1.5) {\n        albedo = mix(albedo, vec3<f32>(0.62, 0.36, 0.32), 0.45);\n    }\n\n    let ndv = max(dot(n, v), 0.001);\n    let sun_dir = normalize(u.sun_dir.xyz);\n    let fill_dir = normalize(vec3<f32>(-sun_dir.x, -sun_dir.y, max(0.35, sun_dir.z * 0.85)));\n    let f0 = mix(vec3<f32>(0.04), albedo, metallic);\n\n    let ndl_sun = max(dot(n, sun_dir), 0.0);\n    let ndl_geom = max(dot(n_geom, sun_dir), 0.0);\n    let h_sun = normalize(sun_dir + v);\n    let d_sun = distribution_ggx(max(dot(n, h_sun), 0.0), roughness);\n    let g_sun = geometry_smith(ndv, ndl_sun, roughness);\n    let f_sun = fresnel_schlick(max(dot(h_sun, v), 0.0), f0);\n    let spec_sun = (d_sun * g_sun * f_sun) / max(4.0 * ndv * max(ndl_sun, 0.001), 1e-4);\n    let kd_sun = (vec3<f32>(1.0) - f_sun) * (1.0 - metallic);\n    let sun_radiance = vec3<f32>(1.28, 1.22, 1.12);\n    let shadow = select(1.0, sample_shadow_pcf(world_pos, n_geom, ndl_geom), ndl_geom > 0.0);\n    let lo_sun = (kd_sun * albedo + spec_sun * 0.35) * sun_radiance * ndl_sun * shadow;\n\n    let ndl_fill = max(dot(n, fill_dir), 0.0);\n    let h_fill = normalize(fill_dir + v);\n    let d_fill = distribution_ggx(max(dot(n, h_fill), 0.0), roughness);\n    let g_fill = geometry_smith(ndv, ndl_fill, roughness);\n    let f_fill = fresnel_schlick(max(dot(h_fill, v), 0.0), f0);\n    let spec_fill = (d_fill * g_fill * f_fill) / max(4.0 * ndv * max(ndl_fill, 0.001), 1e-4);\n    let kd_fill = (vec3<f32>(1.0) - f_fill) * (1.0 - metallic);\n    let fill_radiance = vec3<f32>(0.30, 0.34, 0.42);\n    let lo_fill = (kd_fill * albedo + spec_fill * 0.22) * fill_radiance * ndl_fill;\n\n    var lo_lights = vec3<f32>(0.0);\n    let lcount = u32(max(u.light_info.x, 0.0));\n    if (is_presentation && style < 0.5 && lcount > 0u) {\n        for (var li: u32 = 0u; li < lcount; li = li + 1u) {\n            let lp = u.point_lights[li];\n            let to_l = lp.xyz - world_pos;\n            let dist2 = dot(to_l, to_l);\n            let range = 8.0;\n            if (dist2 < range * range) {\n                let dist = sqrt(max(dist2, 1e-4));\n                let ldir = to_l / dist;\n                let ndl_l = max(dot(n, ldir), 0.0);\n                if (ndl_l > 0.0) {\n                    let dr = dist / range;\n                    let dr2 = dr * dr;\n                    let win = clamp(1.0 - dr2 * dr2, 0.0, 1.0);\n                    let atten = (win * win) / (0.65 + 0.35 * dist2);\n                    let h_l = normalize(ldir + v);\n                    let d_l = distribution_ggx(max(dot(n, h_l), 0.0), roughness);\n                    let g_l = geometry_smith(ndv, ndl_l, roughness);\n                    let f_l = fresnel_schlick(max(dot(h_l, v), 0.0), f0);\n                    let spec_l = (d_l * g_l * f_l) / max(4.0 * ndv * max(ndl_l, 0.001), 1e-4);\n                    let kd_l = (vec3<f32>(1.0) - f_l) * (1.0 - metallic);\n                    let lum_rad = vec3<f32>(1.0, 0.84, 0.64) * (1.15 * lp.w * atten);\n                    lo_lights = lo_lights + (kd_l * albedo + spec_l * 0.20) * lum_rad * ndl_l;\n                }\n            }\n        }\n    }\n\n    let hemi_t = clamp(0.5 * n.z + 0.5, 0.0, 1.0);\n    let hemi_light = mix(vec3<f32>(0.26, 0.24, 0.20), vec3<f32>(0.44, 0.49, 0.58), hemi_t);\n    let f_env = fresnel_schlick(ndv, f0);\n    let kd_env = (vec3<f32>(1.0) - f_env) * (1.0 - metallic);\n    let refl_dir = reflect(-v, n);\n    let env_col = sky_color_linear(refl_dir, sun_dir);\n    let refl_weight = 1.0 - roughness * 0.65;\n    let ambient = kd_env * albedo * hemi_light + f_env * mix(env_col, albedo * 0.95, metallic * 0.55) * refl_weight * 0.65;\n\n    let color = ambient + lo_sun + lo_fill + lo_lights;\n    var srgb = linear_to_srgb(aces_filmic(color));\n    if (style >= 1.5) {\n        let flat_l = clamp(0.76 + 0.14 * ndl_sun + 0.08 * hemi_t, 0.72, 1.0);\n        srgb = linear_to_srgb(aces_filmic(vec3<f32>(0.88, 0.90, 0.93) * flat_l));\n    }\n\n    if ((inst_flags & ENTITY_FLAG_SELECTED) != 0u && style < 1.5) {\n        srgb = mix(srgb, vec3<f32>(0.20, 0.55, 0.95), 0.18);\n    }\n\n    if (site_fade > 0.0 && style < 1.5) {\n        let sky_srgb = sky_color_srgb_dir(-v, u.mode.w, sun_dir);\n        srgb = mix(srgb, sky_srgb, site_fade);\n    } else if (site_fade > 0.0) {\n        let tech_bg = mix(vec3<f32>(0.94, 0.95, 0.97), vec3<f32>(0.88, 0.91, 0.95), clamp((-v.z) * 0.5 + 0.5, 0.0, 1.0));\n        srgb = mix(srgb, tech_bg, site_fade);\n    }\n    return srgb;\n}\n\nstruct MrtOut {\n    @location(0) color: vec4<f32>,\n    @location(1) normal: vec4<f32>,\n    @location(2) id: vec4<u32>,\n};\n\n@fragment\nfn fs_geom_mrt(in: VsOut) -> MrtOut {\n    let fw_wp = fwidth(in.world_pos);\n    clip_section_box(in.world_pos);\n    let wn_g = normalize(in.world_n);\n    clip_site_skirt_unclipped(wn_g, in.inst_flags);\n    let site_fade = site_horizon_fade_factor(in.world_pos, wn_g, in.inst_flags);\n    if (site_fade >= 0.999) {\n        discard;\n    }\n    let rgb = eval_pbr_rgb(in.world_pos, wn_g, fw_wp, in.mat_id, in.inst_flags, site_fade);\n    let id = select(in.id_val, 0u, site_fade > 0.65);\n    var out: MrtOut;\n    out.color = vec4<f32>(rgb, 1.0);\n    out.normal = vec4<f32>(normalize(in.view_n) * 0.5 + 0.5, 1.0);\n    out.id = vec4<u32>(id & 255u, (id >> 8u) & 255u, (id >> 16u) & 255u, 255u);\n    return out;\n}\n\n@fragment\nfn fs_color_only(in: VsOut) -> @location(0) vec4<f32> {\n    let fw_wp = fwidth(in.world_pos);\n    clip_section_box(in.world_pos);\n    let wn_g = normalize(in.world_n);\n    clip_site_skirt_unclipped(wn_g, in.inst_flags);\n    let site_fade = site_horizon_fade_factor(in.world_pos, wn_g, in.inst_flags);\n    if (site_fade >= 0.999) {\n        discard;\n    }\n    let rgb = eval_pbr_rgb(in.world_pos, wn_g, fw_wp, in.mat_id, in.inst_flags, site_fade);\n    return vec4<f32>(rgb, 1.0);\n}\n\nstruct GbufOut {\n    @location(0) normal: vec4<f32>,\n    @location(1) id: vec4<u32>,\n};\n\n@fragment\nfn fs_gbuffer(in: VsOut) -> GbufOut {\n    clip_section_box(in.world_pos);\n    let wn_g = normalize(in.world_n);\n    clip_site_skirt_unclipped(wn_g, in.inst_flags);\n    let site_fade = site_horizon_fade_factor(in.world_pos, wn_g, in.inst_flags);\n    if (site_fade >= 0.999) {\n        discard;\n    }\n    let id = select(in.id_val, 0u, site_fade > 0.65);\n    var out: GbufOut;\n    out.normal = vec4<f32>(normalize(in.view_n) * 0.5 + 0.5, 1.0);\n    out.id = vec4<u32>(id & 255u, (id >> 8u) & 255u, (id >> 16u) & 255u, 255u);\n    return out;\n}\n\n@fragment\nfn fs_glass(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {\n    clip_section_box(in.world_pos);\n    let mat = get_material(in.mat_id);\n    let n = select(-normalize(in.world_n), normalize(in.world_n), front);\n    let v = normalize(u.cam_pos.xyz - in.world_pos);\n    let ndv = max(dot(n, v), 0.001);\n    let sun_dir = normalize(u.sun_dir.xyz);\n    let h = normalize(sun_dir + v);\n    let roughness = clamp(mat.pbr.x, 0.04, 0.6);\n    let transmission = clamp(mat.pbr.z, 0.0, 1.0);\n    let f = 0.04 + 0.96 * pow(1.0 - ndv, 5.0);\n    let refl_sky = sky_color_linear(reflect(-v, n), sun_dir);\n    let spec = distribution_ggx(max(dot(n, h), 0.0), roughness) * 0.25;\n    let tint = mat.base_color.rgb;\n    var col = mix(tint * 0.85, refl_sky, 0.35 + f * 0.55) + vec3<f32>(1.0, 0.98, 0.94) * spec;\n    var alpha = clamp((1.0 - transmission * 0.82) * mat.base_color.a + f * 0.18, 0.10, 0.92);\n    if (u.mode.x > 0.5 && u.mode.x < 1.5) {\n        col = vec3<f32>(0.72, 0.74, 0.76);\n        alpha = 0.30;\n    } else if (u.mode.x >= 1.5) {\n        col = vec3<f32>(0.68, 0.82, 0.92);\n        alpha = 0.24;\n    }\n    return vec4<f32>(linear_to_srgb(aces_filmic(col)), alpha);\n}\n",
      "glsl": {
        "vs_main": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct MaterialSample {\n    vec4 base_color;\n    vec4 pbr;\n    vec4 tex;\n};\nstruct VsIn {\n    vec3 pos;\n    vec3 norm;\n    uint mat_id;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n    uint id_val;\n    uint inst_flags;\n};\nstruct VsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n    vec3 world_n;\n    vec3 view_n;\n    uint id_val;\n    uint mat_id;\n    uint inst_flags;\n};\nstruct ProcSample {\n    vec3 albedo;\n    float roughness;\n    float height;\n    float bump_aa;\n};\nstruct TriplanarSample {\n    vec3 albedo;\n    float roughness;\n    vec3 normal;\n};\nstruct MrtOut {\n    vec4 color;\n    vec4 normal;\n    uvec4 id;\n};\nstruct GbufOut {\n    vec4 normal;\n    uvec4 id;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Vertex { FrameUniforms _group_0_binding_0_vs; };\n\nlayout(location = 0) in vec3 _p2vs_location0;\nlayout(location = 1) in vec3 _p2vs_location1;\nlayout(location = 2) in uint _p2vs_location2;\nlayout(location = 3) in vec4 _p2vs_location3;\nlayout(location = 4) in vec4 _p2vs_location4;\nlayout(location = 5) in vec4 _p2vs_location5;\nlayout(location = 6) in vec4 _p2vs_location6;\nlayout(location = 7) in uint _p2vs_location7;\nlayout(location = 8) in uint _p2vs_location8;\nsmooth out vec3 _vs2fs_location0;\nsmooth out vec3 _vs2fs_location1;\nsmooth out vec3 _vs2fs_location2;\nflat out uint _vs2fs_location3;\nflat out uint _vs2fs_location4;\nflat out uint _vs2fs_location5;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo_2 = (x * 12.92);\n    vec3 hi_2 = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi_2, lo_2, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_8 = false;\n    bool local_9 = false;\n    bool local_10 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_vs.box_min.w;\n        local_8 = (_e13 >= 0.5);\n    } else {\n        local_8 = true;\n    }\n    bool _e17 = local_8;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_vs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_vs.terrain_fade.z;\n        local_9 = (_e24 <= _e28);\n    } else {\n        local_9 = true;\n    }\n    bool _e31 = local_9;\n    if (!(_e31)) {\n        local_10 = (n_geom_1.z < 0.05);\n    } else {\n        local_10 = true;\n    }\n    bool _e39 = local_10;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_vs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_vs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_vs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nfloat hash12_(vec2 p) {\n    vec3 p3_ = vec3(0.0);\n    p3_ = fract((vec3(p.xyx) * 0.1031));\n    vec3 _e7 = p3_;\n    vec3 _e8 = p3_;\n    vec3 _e9 = p3_;\n    p3_ = (_e7 + vec3(dot(_e8, (_e9.yzx + vec3(33.33)))));\n    float _e18 = p3_.x;\n    float _e20 = p3_.y;\n    float _e23 = p3_.z;\n    return fract(((_e18 + _e20) * _e23));\n}\n\nvec2 hash22_(vec2 p_1) {\n    vec3 p3_1 = vec3(0.0);\n    p3_1 = fract((vec3(p_1.xyx) * vec3(0.1031, 0.103, 0.0973)));\n    vec3 _e10 = p3_1;\n    vec3 _e11 = p3_1;\n    vec3 _e12 = p3_1;\n    p3_1 = (_e10 + vec3(dot(_e11, (_e12.yzx + vec3(33.33)))));\n    vec3 _e20 = p3_1;\n    vec3 _e22 = p3_1;\n    vec3 _e25 = p3_1;\n    return fract(((_e20.xx + _e22.yz) * _e25.zy));\n}\n\nfloat value_noise(vec2 p_2) {\n    vec2 i_1 = floor(p_2);\n    vec2 f = fract(p_2);\n    vec2 s = ((f * f) * (vec2(3.0) - (2.0 * f)));\n    float _e10 = hash12_(i_1);\n    float _e15 = hash12_((i_1 + vec2(1.0, 0.0)));\n    float _e20 = hash12_((i_1 + vec2(0.0, 1.0)));\n    float _e25 = hash12_((i_1 + vec2(1.0, 1.0)));\n    return mix(mix(_e10, _e15, s.x), mix(_e20, _e25, s.x), s.y);\n}\n\nfloat aa_fade(vec2 fw, float lo, float hi) {\n    return (1.0 - smoothstep(lo, hi, max(fw.x, fw.y)));\n}\n\nfloat aa_seam(float d, float lo_1, float hi_1, float fw_1) {\n    float hw = (0.5 * max(fw_1, 0.0));\n    return (1.0 - smoothstep(max((lo_1 - hw), 0.0), (hi_1 + hw), d));\n}\n\nfloat value_noise_aa(vec2 p_3, vec2 fw_2) {\n    float _e4 = aa_fade(fw_2, 0.18, 0.58);\n    if ((_e4 <= 0.001)) {\n        return 0.5;\n    }\n    float _e8 = value_noise(p_3);\n    return mix(0.5, _e8, _e4);\n}\n\nfloat fbm3_aa(vec2 p_in, vec2 fw_in) {\n    vec2 p_4 = vec2(0.0);\n    vec2 fw_3 = vec2(0.0);\n    float v = 0.0;\n    float a = 0.5;\n    int i = 0;\n    p_4 = p_in;\n    fw_3 = fw_in;\n    bool loop_init = true;\n    while(true) {\n        if (!loop_init) {\n            int _e33 = i;\n            i = (_e33 + 1);\n        }\n        loop_init = false;\n        int _e10 = i;\n        if ((_e10 < 3)) {\n        } else {\n            break;\n        }\n        {\n            float _e13 = v;\n            float _e14 = a;\n            vec2 _e15 = p_4;\n            vec2 _e16 = fw_3;\n            float _e17 = value_noise_aa(_e15, _e16);\n            v = (_e13 + (_e14 * _e17));\n            vec2 _e20 = p_4;\n            p_4 = ((_e20 * 2.03) + vec2(17.1, 31.7));\n            vec2 _e27 = fw_3;\n            fw_3 = (_e27 * 2.03);\n            float _e30 = a;\n            a = (_e30 * 0.5);\n        }\n    }\n    float _e36 = v;\n    return _e36;\n}\n\nProcSample eval_procedural_2d(vec2 uv, vec2 fw_4, uint tex_id, vec3 base_col, float base_rough) {\n    if ((tex_id == 1u)) {\n        vec2 grid = vec2(4.0, 11.0);\n        vec2 cell_fw = (fw_4 * grid);\n        float _e13 = aa_fade(cell_fw, 0.14, 0.44);\n        float _e16 = aa_fade(cell_fw, 0.08, 0.28);\n        float row_f = floor((uv.y * grid.y));\n        float stagger = ((fract((row_f * 0.5)) > 0.25) ? 0.5 : 0.0);\n        vec2 bp = vec2(((uv.x * grid.x) + stagger), (uv.y * grid.y));\n        vec2 bid = floor(bp);\n        vec2 cell = fract(bp);\n        vec2 _e39 = hash22_(bid);\n        float _e44 = value_noise_aa((uv * 36.0), (fw_4 * 36.0));\n        float jitter = ((_e44 - 0.5) * 0.012);\n        float edge_u = (min(cell.x, (1.0 - cell.x)) + (jitter * 0.45));\n        float edge_v = (min(cell.y, (1.0 - cell.y)) + jitter);\n        float _e66 = aa_seam(edge_u, 0.022, 0.036, cell_fw.x);\n        float _e70 = aa_seam(edge_v, 0.065, 0.092, cell_fw.y);\n        float mortar = mix(0.205894, clamp(max(_e66, _e70), 0.0, 1.0), _e13);\n        float _e84 = fbm3_aa(((uv * 22.0) + (_e39 * 5.7)), (fw_4 * 22.0));\n        float val = (0.78 + (0.38 * _e39.x));\n        float warm = ((_e39.y - 0.5) * 0.18);\n        vec3 brick_mul = ((val * vec3((1.0 + warm), (1.0 - (warm * 0.35)), (1.0 - (warm * 0.65)))) * (0.88 + (0.24 * _e84)));\n        vec3 brick_col = mix((base_col * 0.97), (base_col * brick_mul), _e13);\n        vec3 mortar_base = vec3(0.42, 0.4, 0.36);\n        float _e124 = fbm3_aa((uv * 16.0), (fw_4 * 16.0));\n        vec3 mortar_col = mix(mortar_base, (mortar_base * (0.86 + (0.28 * _e124))), _e13);\n        float r_brick = mix(clamp((base_rough - 0.04), 0.45, 0.96), clamp(((base_rough - 0.04) + ((_e39.x - 0.5) * 0.1)), 0.45, 0.96), _e13);\n        return ProcSample(mix(brick_col, mortar_col, mortar), mix(r_brick, 0.96, mortar), ((1.0 - mortar) * (0.82 + (0.18 * _e84))), _e16);\n    }\n    if ((tex_id == 2u)) {\n        vec2 grid_1 = vec2(3.0, 5.0);\n        vec2 cell_fw_1 = (fw_4 * grid_1);\n        float _e167 = aa_fade(cell_fw_1, 0.14, 0.44);\n        float _e170 = aa_fade(cell_fw_1, 0.08, 0.28);\n        float row_f_1 = floor((uv.y * grid_1.y));\n        float stagger_1 = ((fract((row_f_1 * 0.5)) > 0.25) ? 0.5 : 0.0);\n        vec2 sp = vec2(((uv.x * grid_1.x) + stagger_1), (uv.y * grid_1.y));\n        vec2 sid = floor(sp);\n        vec2 cell_1 = fract(sp);\n        vec2 _e193 = hash22_(sid);\n        float _e202 = aa_seam(min(cell_1.x, (1.0 - cell_1.x)), 0.012, 0.026, cell_fw_1.x);\n        float _e207 = aa_seam(cell_1.y, 0.02, 0.055, cell_fw_1.y);\n        float seam = mix(0.074075, clamp(max(_e202, _e207), 0.0, 1.0), _e167);\n        float _e231 = fbm3_aa((vec2((uv.x * 9.0), (uv.y * 38.0)) + (_e193 * 11.3)), vec2((fw_4.x * 9.0), (fw_4.y * 38.0)));\n        float val_1 = (0.72 + (0.52 * _e193.x));\n        vec3 tint = vec3((0.96 + (_e193.y * 0.08)), (0.97 + (_e193.y * 0.04)), (1.0 + (_e193.y * 0.1)));\n        vec3 raw_col = (((base_col * val_1) * tint) * (0.84 + (0.3 * _e231)));\n        vec3 mean_col = (((base_col * 0.98) * vec3(1.0, 0.99, 1.05)) * 0.99);\n        vec3 col_1 = (mix(mean_col, raw_col, _e167) * (1.0 - (seam * 0.5)));\n        float h = (((0.28 + (0.62 * (1.0 - cell_1.y))) + (0.1 * _e231)) * (1.0 - (seam * 0.85)));\n        return ProcSample(col_1, clamp(((base_rough + ((((_e193.x - 0.5) * 0.24) + ((_e231 - 0.5) * 0.12)) * _e167)) + (seam * 0.22)), 0.3, 0.96), h, _e170);\n    }\n    if ((tex_id == 3u)) {\n        vec2 cell_fw_2 = vec2((fw_4.x * 0.5), (fw_4.y * 6.0));\n        float _e320 = aa_fade(cell_fw_2, 0.14, 0.44);\n        float _e323 = aa_fade(cell_fw_2, 0.08, 0.28);\n        float py = (uv.y * 6.0);\n        float row_f_2 = floor(py);\n        float cell_y = fract(py);\n        float _e330 = hash12_(vec2(row_f_2, 3.7));\n        float butt_shift = (_e330 * 3.0);\n        float px = ((uv.x * 0.5) + butt_shift);\n        float col_f = floor(px);\n        float cell_x = fract(px);\n        vec2 _e340 = hash22_(vec2(col_f, row_f_2));\n        float _e347 = aa_seam(min(cell_y, (1.0 - cell_y)), 0.018, 0.042, cell_fw_2.y);\n        float _e354 = aa_seam(min(cell_x, (1.0 - cell_x)), 0.004, 0.01, cell_fw_2.x);\n        float seam_1 = mix(0.07316, clamp(max(_e347, _e354), 0.0, 1.0), _e320);\n        float _e378 = fbm3_aa((vec2((uv.x * 3.2), (uv.y * 44.0)) + (_e340 * 19.3)), vec2((fw_4.x * 3.2), (fw_4.y * 44.0)));\n        float ring_aa = (1.0 - smoothstep(0.18, 0.52, cell_fw_2.y));\n        float rings = mix(0.5, (0.5 + (0.5 * sin((((py * 6.2) + (_e378 * 5.2)) + (_e340.y * 6.28318))))), ring_aa);\n        float _e418 = value_noise_aa((vec2((uv.x * 6.0), (uv.y * 120.0)) + (_e340 * 7.1)), vec2((fw_4.x * 6.0), (fw_4.y * 120.0)));\n        float grain = ((0.55 * rings) + (0.45 * _e418));\n        float delta = (grain - 0.5);\n        float tone = mix(0.94, (0.78 + (0.32 * _e340.x)), _e320);\n        vec3 warm_shift = vec3((1.0 + (delta * 0.24)), (1.0 + (delta * 0.07)), (1.0 - (delta * 0.18)));\n        return ProcSample((((base_col * tone) * warm_shift) * (1.0 - (seam_1 * 0.52))), clamp((((base_rough + (delta * 0.2)) + (((_e340.y - 0.5) * 0.1) * _e320)) + (seam_1 * 0.24)), 0.25, 0.96), ((0.76 + (0.24 * grain)) * (1.0 - (seam_1 * 0.9))), _e323);\n    }\n    if ((tex_id == 4u)) {\n        vec2 joint_fw = vec2(fw_4.x, (fw_4.y * 2.0));\n        float _e488 = aa_fade(joint_fw, 0.14, 0.46);\n        float _e491 = aa_fade(joint_fw, 0.08, 0.3);\n        float _e496 = fbm3_aa((uv * 2.1), (fw_4 * 2.1));\n        float _e501 = value_noise_aa((uv * 36.0), (fw_4 * 36.0));\n        float _e508 = value_noise_aa((uv * 88.0), (fw_4 * 88.0));\n        float speckle = ((_e501 * 0.62) + (_e508 * 0.38));\n        float _e522 = aa_seam(min(fract(uv.x), (1.0 - fract(uv.x))), 0.004, 0.011, joint_fw.x);\n        float _e537 = aa_seam(min(fract((uv.y * 2.0)), (1.0 - fract((uv.y * 2.0)))), 0.005, 0.014, joint_fw.y);\n        float joint = mix(0.033715, clamp(max(_e522, _e537), 0.0, 1.0), _e488);\n        float shade = (((0.8 + (0.34 * _e496)) * (0.9 + (0.2 * speckle))) * (1.0 - (joint * 0.16)));\n        return ProcSample((base_col * shade), clamp(((base_rough + ((_e496 - 0.5) * 0.16)) + ((speckle - 0.5) * 0.12)), 0.55, 0.98), ((((0.55 * _e496) + (0.35 * speckle)) + 0.1) - (joint * 0.3)), _e491);\n    }\n    if ((tex_id == 5u)) {\n        float _e589 = fbm3_aa((uv * 3.0), (fw_4 * 3.0));\n        float _e594 = value_noise_aa((uv * 44.0), (fw_4 * 44.0));\n        float _e599 = aa_fade((fw_4 * 3.0), 0.12, 0.42);\n        float shade_1 = ((0.93 + (0.08 * _e589)) + (0.05 * _e594));\n        return ProcSample((base_col * shade_1), clamp((base_rough + ((_e594 - 0.5) * 0.08)), 0.72, 0.98), ((0.45 * _e589) + (0.55 * _e594)), _e599);\n    }\n    if ((tex_id == 6u)) {\n        float _e628 = fbm3_aa((uv * 2.4), (fw_4 * 2.4));\n        float _e637 = fbm3_aa(((uv * 11.0) + vec2(5.2, 1.3)), (fw_4 * 11.0));\n        float _e642 = value_noise_aa((uv * 56.0), (fw_4 * 56.0));\n        float _e647 = aa_fade((fw_4 * 11.0), 0.12, 0.42);\n        vec3 bot = vec3((0.76 + (_e628 * 0.46)), (0.84 + (_e637 * 0.38)), (0.66 + (_e628 * 0.24)));\n        float micro = (0.8 + (0.38 * _e642));\n        return ProcSample(((base_col * bot) * micro), clamp((0.86 + ((1.0 - _e637) * 0.12)), 0.8, 0.99), ((0.35 * _e637) + (0.65 * _e642)), _e647);\n    }\n    vec2 grid_2 = vec2(2.0, 2.0);\n    vec2 cell_fw_3 = (fw_4 * grid_2);\n    float _e688 = aa_fade(cell_fw_3, 0.14, 0.44);\n    float _e691 = aa_fade(cell_fw_3, 0.08, 0.28);\n    vec2 tp = (uv * grid_2);\n    vec2 tid = floor(tp);\n    vec2 cell_2 = fract(tp);\n    vec2 _e695 = hash22_(tid);\n    float edge = min(min(cell_2.x, (1.0 - cell_2.x)), min(cell_2.y, (1.0 - cell_2.y)));\n    float _e712 = aa_seam(edge, 0.022, 0.036, max(cell_fw_3.x, cell_fw_3.y));\n    float grout = mix(0.112636, _e712, _e688);\n    float pillow = smoothstep(0.022, 0.09, edge);\n    float _e725 = value_noise_aa(((uv * 14.0) + (_e695 * 9.1)), (fw_4 * 14.0));\n    vec3 tile_raw = (((base_col * (0.86 + (0.28 * _e695.x))) * (0.93 + (0.14 * _e725))) * vec3((1.0 + ((_e695.y - 0.5) * 0.07)), 1.0, (1.0 - ((_e695.y - 0.5) * 0.07))));\n    vec3 tile_col = mix(base_col, tile_raw, _e688);\n    vec3 grout_base = vec3(0.44, 0.43, 0.41);\n    float _e763 = value_noise_aa((uv * 32.0), (fw_4 * 32.0));\n    vec3 grout_col = mix(grout_base, (grout_base * (0.9 + (0.2 * _e763))), _e688);\n    float r_tile = mix(clamp((base_rough - 0.14), 0.18, 0.9), clamp(((base_rough - 0.14) + ((_e695.x - 0.5) * 0.08)), 0.18, 0.9), _e688);\n    return ProcSample(mix(tile_col, grout_col, grout), mix(r_tile, 0.94, grout), ((0.75 + (0.25 * pillow)) * (1.0 - grout)), _e691);\n}\n\nTriplanarSample sample_triplanar(vec3 world_pos_1, vec3 fw_wp, vec3 n, uint tex_id_1, float tex_scale, vec3 base_col_1, float base_rough_1, float cam_dist) {\n    vec3 acc_col = vec3(0.0);\n    float acc_rough = 0.0;\n    vec3 acc_pert = vec3(0.0);\n    float scale = max(tex_scale, 0.05);\n    vec3 an = max(abs(n), vec3(1e-5));\n    vec3 p4_ = ((an * an) * (an * an));\n    vec3 w = (p4_ / vec3(max(((p4_.x + p4_.y) + p4_.z), 1e-5)));\n    float bump_gain = ((tex_id_1 == 1u) ? 1.45 : ((tex_id_1 == 2u) ? 1.15 : ((tex_id_1 == 3u) ? 0.85 : ((tex_id_1 == 4u) ? 0.75 : ((tex_id_1 == 5u) ? 0.32 : ((tex_id_1 == 6u) ? 0.95 : 1.1))))));\n    float detail_fade = (1.0 - smoothstep(18.0, 58.0, cam_dist));\n    if ((w.x > 0.01)) {\n        vec2 uv_1 = (vec2(world_pos_1.y, world_pos_1.z) / vec2(scale));\n        vec2 fw_5 = max((vec2(fw_wp.y, fw_wp.z) / vec2(scale)), vec2(1e-5));\n        ProcSample _e81 = eval_procedural_2d(uv_1, fw_5, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e85 = eval_procedural_2d((uv_1 + vec2(0.008, 0.0)), fw_5, tex_id_1, base_col_1, base_rough_1);\n        float sx = (_e85.height - _e81.height);\n        ProcSample _e92 = eval_procedural_2d((uv_1 + vec2(0.0, 0.008)), fw_5, tex_id_1, base_col_1, base_rough_1);\n        float sy = (_e92.height - _e81.height);\n        vec3 _e96 = acc_col;\n        acc_col = (_e96 + (_e81.albedo * w.x));\n        float _e101 = acc_rough;\n        acc_rough = (_e101 + (_e81.roughness * w.x));\n        vec3 _e106 = acc_pert;\n        acc_pert = (_e106 + (vec3(0.0, -(sx), -(sy)) * (w.x * _e81.bump_aa)));\n    }\n    if ((w.y > 0.01)) {\n        vec2 uv_2 = (vec2(world_pos_1.x, world_pos_1.z) / vec2(scale));\n        vec2 fw_6 = max((vec2(fw_wp.x, fw_wp.z) / vec2(scale)), vec2(1e-5));\n        ProcSample _e132 = eval_procedural_2d(uv_2, fw_6, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e136 = eval_procedural_2d((uv_2 + vec2(0.008, 0.0)), fw_6, tex_id_1, base_col_1, base_rough_1);\n        float sx_1 = (_e136.height - _e132.height);\n        ProcSample _e143 = eval_procedural_2d((uv_2 + vec2(0.0, 0.008)), fw_6, tex_id_1, base_col_1, base_rough_1);\n        float sy_1 = (_e143.height - _e132.height);\n        vec3 _e147 = acc_col;\n        acc_col = (_e147 + (_e132.albedo * w.y));\n        float _e152 = acc_rough;\n        acc_rough = (_e152 + (_e132.roughness * w.y));\n        vec3 _e157 = acc_pert;\n        acc_pert = (_e157 + (vec3(-(sx_1), 0.0, -(sy_1)) * (w.y * _e132.bump_aa)));\n    }\n    if ((w.z > 0.01)) {\n        vec2 uv_3 = (vec2(world_pos_1.x, world_pos_1.y) / vec2(scale));\n        vec2 fw_7 = max((vec2(fw_wp.x, fw_wp.y) / vec2(scale)), vec2(1e-5));\n        ProcSample _e183 = eval_procedural_2d(uv_3, fw_7, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e187 = eval_procedural_2d((uv_3 + vec2(0.008, 0.0)), fw_7, tex_id_1, base_col_1, base_rough_1);\n        float sx_2 = (_e187.height - _e183.height);\n        ProcSample _e194 = eval_procedural_2d((uv_3 + vec2(0.0, 0.008)), fw_7, tex_id_1, base_col_1, base_rough_1);\n        float sy_2 = (_e194.height - _e183.height);\n        vec3 _e198 = acc_col;\n        acc_col = (_e198 + (_e183.albedo * w.z));\n        float _e203 = acc_rough;\n        acc_rough = (_e203 + (_e183.roughness * w.z));\n        vec3 _e208 = acc_pert;\n        acc_pert = (_e208 + (vec3(-(sx_2), -(sy_2), 0.0) * (w.z * _e183.bump_aa)));\n    }\n    vec3 _e218 = acc_pert;\n    vec3 n_pert = normalize((n + (_e218 * (bump_gain * detail_fade))));\n    vec3 _e223 = acc_col;\n    float _e229 = acc_rough;\n    return TriplanarSample(clamp(_e223, vec3(0.0), vec3(1.0)), clamp(_e229, 0.05, 1.0), n_pert);\n}\n\nfloat distribution_ggx(float ndh, float roughness) {\n    float a_1 = max((roughness * roughness), 0.002);\n    float a2_ = (a_1 * a_1);\n    float denom = (((ndh * ndh) * (a2_ - 1.0)) + 1.0);\n    return (a2_ / max(((PI * denom) * denom), 1e-6));\n}\n\nfloat geometry_schlick_ggx(float ndv, float roughness_1) {\n    float r_1 = (roughness_1 + 1.0);\n    float k = ((r_1 * r_1) * 0.125);\n    return (ndv / max(((ndv * (1.0 - k)) + k), 1e-5));\n}\n\nfloat geometry_smith(float ndv_1, float ndl, float roughness_2) {\n    float _e3 = geometry_schlick_ggx(ndv_1, roughness_2);\n    float _e4 = geometry_schlick_ggx(ndl, roughness_2);\n    return (_e3 * _e4);\n}\n\nvec3 fresnel_schlick(float cos_theta, vec3 f0_) {\n    float t = clamp((1.0 - cos_theta), 0.0, 1.0);\n    float t2_ = (t * t);\n    return (f0_ + ((vec3(1.0) - f0_) * ((t2_ * t2_) * t)));\n}\n\nvoid main() {\n    VsIn in_ = VsIn(_p2vs_location0, _p2vs_location1, _p2vs_location2, _p2vs_location3, _p2vs_location4, _p2vs_location5, _p2vs_location6, _p2vs_location7, _p2vs_location8);\n    VsOut out_ = VsOut(vec4(0.0), vec3(0.0), vec3(0.0), vec3(0.0), 0u, 0u, 0u);\n    mat4x4 model = mat4x4(in_.c0_, in_.c1_, in_.c2_, in_.c3_);\n    vec4 wp_1 = (model * vec4(in_.pos, 1.0));\n    vec3 wn = normalize((model * vec4(in_.norm, 0.0)).xyz);\n    mat4x4 _e18 = _group_0_binding_0_vs.view;\n    vec3 vn = normalize((_e18 * vec4(wn, 0.0)).xyz);\n    mat4x4 _e28 = _group_0_binding_0_vs.view_proj;\n    out_.clip_pos = (_e28 * wp_1);\n    out_.world_pos = wp_1.xyz;\n    out_.world_n = wn;\n    out_.view_n = vn;\n    out_.id_val = in_.id_val;\n    out_.mat_id = in_.mat_id;\n    out_.inst_flags = in_.inst_flags;\n    VsOut _e40 = out_;\n    gl_Position = _e40.clip_pos;\n    _vs2fs_location0 = _e40.world_pos;\n    _vs2fs_location1 = _e40.world_n;\n    _vs2fs_location2 = _e40.view_n;\n    _vs2fs_location3 = _e40.id_val;\n    _vs2fs_location4 = _e40.mat_id;\n    _vs2fs_location5 = _e40.inst_flags;\n    return;\n}\n\n",
        "fs_geom_mrt": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct MaterialSample {\n    vec4 base_color;\n    vec4 pbr;\n    vec4 tex;\n};\nstruct VsIn {\n    vec3 pos;\n    vec3 norm;\n    uint mat_id;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n    uint id_val;\n    uint inst_flags;\n};\nstruct VsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n    vec3 world_n;\n    vec3 view_n;\n    uint id_val;\n    uint mat_id;\n    uint inst_flags;\n};\nstruct ProcSample {\n    vec3 albedo;\n    float roughness;\n    float height;\n    float bump_aa;\n};\nstruct TriplanarSample {\n    vec3 albedo;\n    float roughness;\n    vec3 normal;\n};\nstruct MrtOut {\n    vec4 color;\n    vec4 normal;\n    uvec4 id;\n};\nstruct GbufOut {\n    vec4 normal;\n    uvec4 id;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Fragment { FrameUniforms _group_0_binding_0_fs; };\n\nuniform highp sampler2D _group_0_binding_1_fs;\n\nuniform highp sampler2DShadow _group_0_binding_2_fs;\n\nsmooth in vec3 _vs2fs_location0;\nsmooth in vec3 _vs2fs_location1;\nsmooth in vec3 _vs2fs_location2;\nflat in uint _vs2fs_location3;\nflat in uint _vs2fs_location4;\nflat in uint _vs2fs_location5;\nlayout(location = 0) out vec4 _fs2p_location0;\nlayout(location = 1) out vec4 _fs2p_location1;\nlayout(location = 2) out uvec4 _fs2p_location2;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo_2 = (x * 12.92);\n    vec3 hi_2 = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi_2, lo_2, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvoid clip_section_box(vec3 wp) {\n    bool local_1 = false;\n    bool local_2 = false;\n    bool local_3 = false;\n    bool local_4 = false;\n    bool local_5 = false;\n    float _e4 = _group_0_binding_0_fs.box_min.w;\n    if ((_e4 > 0.5)) {\n        float _e12 = _group_0_binding_0_fs.box_min.x;\n        if (!((wp.x < (_e12 - 1e-5)))) {\n            float _e22 = _group_0_binding_0_fs.box_max.x;\n            local_1 = (wp.x > (_e22 + 1e-5));\n        } else {\n            local_1 = true;\n        }\n        bool _e26 = local_1;\n        if (!(_e26)) {\n            float _e34 = _group_0_binding_0_fs.box_min.y;\n            local_2 = (wp.y < (_e34 - 1e-5));\n        } else {\n            local_2 = true;\n        }\n        bool _e38 = local_2;\n        if (!(_e38)) {\n            float _e46 = _group_0_binding_0_fs.box_max.y;\n            local_3 = (wp.y > (_e46 + 1e-5));\n        } else {\n            local_3 = true;\n        }\n        bool _e50 = local_3;\n        if (!(_e50)) {\n            float _e58 = _group_0_binding_0_fs.box_min.z;\n            local_4 = (wp.z < (_e58 - 1e-5));\n        } else {\n            local_4 = true;\n        }\n        bool _e62 = local_4;\n        if (!(_e62)) {\n            float _e70 = _group_0_binding_0_fs.box_max.z;\n            local_5 = (wp.z > (_e70 + 1e-5));\n        } else {\n            local_5 = true;\n        }\n        bool _e74 = local_5;\n        if (_e74) {\n            discard;\n        } else {\n            return;\n        }\n    } else {\n        return;\n    }\n}\n\nvoid clip_site_skirt_unclipped(vec3 n_geom, uint inst_flags) {\n    bool local_6 = false;\n    bool local_7 = false;\n    if (((inst_flags & ENTITY_FLAG_SITE) != 0u)) {\n        float _e11 = _group_0_binding_0_fs.box_min.w;\n        local_6 = (_e11 < 0.5);\n    } else {\n        local_6 = false;\n    }\n    bool _e15 = local_6;\n    if (_e15) {\n        local_7 = (n_geom.z < 0.05);\n    } else {\n        local_7 = false;\n    }\n    bool _e22 = local_7;\n    if (_e22) {\n        discard;\n    } else {\n        return;\n    }\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_8 = false;\n    bool local_9 = false;\n    bool local_10 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_fs.box_min.w;\n        local_8 = (_e13 >= 0.5);\n    } else {\n        local_8 = true;\n    }\n    bool _e17 = local_8;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_fs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_fs.terrain_fade.z;\n        local_9 = (_e24 <= _e28);\n    } else {\n        local_9 = true;\n    }\n    bool _e31 = local_9;\n    if (!(_e31)) {\n        local_10 = (n_geom_1.z < 0.05);\n    } else {\n        local_10 = true;\n    }\n    bool _e39 = local_10;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_fs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_fs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_fs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nfloat hash12_(vec2 p) {\n    vec3 p3_ = vec3(0.0);\n    p3_ = fract((vec3(p.xyx) * 0.1031));\n    vec3 _e7 = p3_;\n    vec3 _e8 = p3_;\n    vec3 _e9 = p3_;\n    p3_ = (_e7 + vec3(dot(_e8, (_e9.yzx + vec3(33.33)))));\n    float _e18 = p3_.x;\n    float _e20 = p3_.y;\n    float _e23 = p3_.z;\n    return fract(((_e18 + _e20) * _e23));\n}\n\nvec2 hash22_(vec2 p_1) {\n    vec3 p3_1 = vec3(0.0);\n    p3_1 = fract((vec3(p_1.xyx) * vec3(0.1031, 0.103, 0.0973)));\n    vec3 _e10 = p3_1;\n    vec3 _e11 = p3_1;\n    vec3 _e12 = p3_1;\n    p3_1 = (_e10 + vec3(dot(_e11, (_e12.yzx + vec3(33.33)))));\n    vec3 _e20 = p3_1;\n    vec3 _e22 = p3_1;\n    vec3 _e25 = p3_1;\n    return fract(((_e20.xx + _e22.yz) * _e25.zy));\n}\n\nfloat value_noise(vec2 p_2) {\n    vec2 i_1 = floor(p_2);\n    vec2 f = fract(p_2);\n    vec2 s = ((f * f) * (vec2(3.0) - (2.0 * f)));\n    float _e10 = hash12_(i_1);\n    float _e15 = hash12_((i_1 + vec2(1.0, 0.0)));\n    float _e20 = hash12_((i_1 + vec2(0.0, 1.0)));\n    float _e25 = hash12_((i_1 + vec2(1.0, 1.0)));\n    return mix(mix(_e10, _e15, s.x), mix(_e20, _e25, s.x), s.y);\n}\n\nfloat aa_fade(vec2 fw, float lo, float hi) {\n    return (1.0 - smoothstep(lo, hi, max(fw.x, fw.y)));\n}\n\nfloat aa_seam(float d, float lo_1, float hi_1, float fw_1) {\n    float hw = (0.5 * max(fw_1, 0.0));\n    return (1.0 - smoothstep(max((lo_1 - hw), 0.0), (hi_1 + hw), d));\n}\n\nfloat value_noise_aa(vec2 p_3, vec2 fw_2) {\n    float _e4 = aa_fade(fw_2, 0.18, 0.58);\n    if ((_e4 <= 0.001)) {\n        return 0.5;\n    }\n    float _e8 = value_noise(p_3);\n    return mix(0.5, _e8, _e4);\n}\n\nfloat fbm3_aa(vec2 p_in, vec2 fw_in) {\n    vec2 p_4 = vec2(0.0);\n    vec2 fw_3 = vec2(0.0);\n    float v = 0.0;\n    float a = 0.5;\n    int i = 0;\n    p_4 = p_in;\n    fw_3 = fw_in;\n    bool loop_init = true;\n    while(true) {\n        if (!loop_init) {\n            int _e33 = i;\n            i = (_e33 + 1);\n        }\n        loop_init = false;\n        int _e10 = i;\n        if ((_e10 < 3)) {\n        } else {\n            break;\n        }\n        {\n            float _e13 = v;\n            float _e14 = a;\n            vec2 _e15 = p_4;\n            vec2 _e16 = fw_3;\n            float _e17 = value_noise_aa(_e15, _e16);\n            v = (_e13 + (_e14 * _e17));\n            vec2 _e20 = p_4;\n            p_4 = ((_e20 * 2.03) + vec2(17.1, 31.7));\n            vec2 _e27 = fw_3;\n            fw_3 = (_e27 * 2.03);\n            float _e30 = a;\n            a = (_e30 * 0.5);\n        }\n    }\n    float _e36 = v;\n    return _e36;\n}\n\nProcSample eval_procedural_2d(vec2 uv, vec2 fw_4, uint tex_id, vec3 base_col, float base_rough) {\n    if ((tex_id == 1u)) {\n        vec2 grid = vec2(4.0, 11.0);\n        vec2 cell_fw = (fw_4 * grid);\n        float _e13 = aa_fade(cell_fw, 0.14, 0.44);\n        float _e16 = aa_fade(cell_fw, 0.08, 0.28);\n        float row_f = floor((uv.y * grid.y));\n        float stagger = ((fract((row_f * 0.5)) > 0.25) ? 0.5 : 0.0);\n        vec2 bp = vec2(((uv.x * grid.x) + stagger), (uv.y * grid.y));\n        vec2 bid = floor(bp);\n        vec2 cell = fract(bp);\n        vec2 _e39 = hash22_(bid);\n        float _e44 = value_noise_aa((uv * 36.0), (fw_4 * 36.0));\n        float jitter = ((_e44 - 0.5) * 0.012);\n        float edge_u = (min(cell.x, (1.0 - cell.x)) + (jitter * 0.45));\n        float edge_v = (min(cell.y, (1.0 - cell.y)) + jitter);\n        float _e66 = aa_seam(edge_u, 0.022, 0.036, cell_fw.x);\n        float _e70 = aa_seam(edge_v, 0.065, 0.092, cell_fw.y);\n        float mortar = mix(0.205894, clamp(max(_e66, _e70), 0.0, 1.0), _e13);\n        float _e84 = fbm3_aa(((uv * 22.0) + (_e39 * 5.7)), (fw_4 * 22.0));\n        float val = (0.78 + (0.38 * _e39.x));\n        float warm = ((_e39.y - 0.5) * 0.18);\n        vec3 brick_mul = ((val * vec3((1.0 + warm), (1.0 - (warm * 0.35)), (1.0 - (warm * 0.65)))) * (0.88 + (0.24 * _e84)));\n        vec3 brick_col = mix((base_col * 0.97), (base_col * brick_mul), _e13);\n        vec3 mortar_base = vec3(0.42, 0.4, 0.36);\n        float _e124 = fbm3_aa((uv * 16.0), (fw_4 * 16.0));\n        vec3 mortar_col = mix(mortar_base, (mortar_base * (0.86 + (0.28 * _e124))), _e13);\n        float r_brick = mix(clamp((base_rough - 0.04), 0.45, 0.96), clamp(((base_rough - 0.04) + ((_e39.x - 0.5) * 0.1)), 0.45, 0.96), _e13);\n        return ProcSample(mix(brick_col, mortar_col, mortar), mix(r_brick, 0.96, mortar), ((1.0 - mortar) * (0.82 + (0.18 * _e84))), _e16);\n    }\n    if ((tex_id == 2u)) {\n        vec2 grid_1 = vec2(3.0, 5.0);\n        vec2 cell_fw_1 = (fw_4 * grid_1);\n        float _e167 = aa_fade(cell_fw_1, 0.14, 0.44);\n        float _e170 = aa_fade(cell_fw_1, 0.08, 0.28);\n        float row_f_1 = floor((uv.y * grid_1.y));\n        float stagger_1 = ((fract((row_f_1 * 0.5)) > 0.25) ? 0.5 : 0.0);\n        vec2 sp = vec2(((uv.x * grid_1.x) + stagger_1), (uv.y * grid_1.y));\n        vec2 sid = floor(sp);\n        vec2 cell_1 = fract(sp);\n        vec2 _e193 = hash22_(sid);\n        float _e202 = aa_seam(min(cell_1.x, (1.0 - cell_1.x)), 0.012, 0.026, cell_fw_1.x);\n        float _e207 = aa_seam(cell_1.y, 0.02, 0.055, cell_fw_1.y);\n        float seam = mix(0.074075, clamp(max(_e202, _e207), 0.0, 1.0), _e167);\n        float _e231 = fbm3_aa((vec2((uv.x * 9.0), (uv.y * 38.0)) + (_e193 * 11.3)), vec2((fw_4.x * 9.0), (fw_4.y * 38.0)));\n        float val_1 = (0.72 + (0.52 * _e193.x));\n        vec3 tint = vec3((0.96 + (_e193.y * 0.08)), (0.97 + (_e193.y * 0.04)), (1.0 + (_e193.y * 0.1)));\n        vec3 raw_col = (((base_col * val_1) * tint) * (0.84 + (0.3 * _e231)));\n        vec3 mean_col = (((base_col * 0.98) * vec3(1.0, 0.99, 1.05)) * 0.99);\n        vec3 col_1 = (mix(mean_col, raw_col, _e167) * (1.0 - (seam * 0.5)));\n        float h = (((0.28 + (0.62 * (1.0 - cell_1.y))) + (0.1 * _e231)) * (1.0 - (seam * 0.85)));\n        return ProcSample(col_1, clamp(((base_rough + ((((_e193.x - 0.5) * 0.24) + ((_e231 - 0.5) * 0.12)) * _e167)) + (seam * 0.22)), 0.3, 0.96), h, _e170);\n    }\n    if ((tex_id == 3u)) {\n        vec2 cell_fw_2 = vec2((fw_4.x * 0.5), (fw_4.y * 6.0));\n        float _e320 = aa_fade(cell_fw_2, 0.14, 0.44);\n        float _e323 = aa_fade(cell_fw_2, 0.08, 0.28);\n        float py = (uv.y * 6.0);\n        float row_f_2 = floor(py);\n        float cell_y = fract(py);\n        float _e330 = hash12_(vec2(row_f_2, 3.7));\n        float butt_shift = (_e330 * 3.0);\n        float px = ((uv.x * 0.5) + butt_shift);\n        float col_f = floor(px);\n        float cell_x = fract(px);\n        vec2 _e340 = hash22_(vec2(col_f, row_f_2));\n        float _e347 = aa_seam(min(cell_y, (1.0 - cell_y)), 0.018, 0.042, cell_fw_2.y);\n        float _e354 = aa_seam(min(cell_x, (1.0 - cell_x)), 0.004, 0.01, cell_fw_2.x);\n        float seam_1 = mix(0.07316, clamp(max(_e347, _e354), 0.0, 1.0), _e320);\n        float _e378 = fbm3_aa((vec2((uv.x * 3.2), (uv.y * 44.0)) + (_e340 * 19.3)), vec2((fw_4.x * 3.2), (fw_4.y * 44.0)));\n        float ring_aa = (1.0 - smoothstep(0.18, 0.52, cell_fw_2.y));\n        float rings = mix(0.5, (0.5 + (0.5 * sin((((py * 6.2) + (_e378 * 5.2)) + (_e340.y * 6.28318))))), ring_aa);\n        float _e418 = value_noise_aa((vec2((uv.x * 6.0), (uv.y * 120.0)) + (_e340 * 7.1)), vec2((fw_4.x * 6.0), (fw_4.y * 120.0)));\n        float grain = ((0.55 * rings) + (0.45 * _e418));\n        float delta = (grain - 0.5);\n        float tone = mix(0.94, (0.78 + (0.32 * _e340.x)), _e320);\n        vec3 warm_shift = vec3((1.0 + (delta * 0.24)), (1.0 + (delta * 0.07)), (1.0 - (delta * 0.18)));\n        return ProcSample((((base_col * tone) * warm_shift) * (1.0 - (seam_1 * 0.52))), clamp((((base_rough + (delta * 0.2)) + (((_e340.y - 0.5) * 0.1) * _e320)) + (seam_1 * 0.24)), 0.25, 0.96), ((0.76 + (0.24 * grain)) * (1.0 - (seam_1 * 0.9))), _e323);\n    }\n    if ((tex_id == 4u)) {\n        vec2 joint_fw = vec2(fw_4.x, (fw_4.y * 2.0));\n        float _e488 = aa_fade(joint_fw, 0.14, 0.46);\n        float _e491 = aa_fade(joint_fw, 0.08, 0.3);\n        float _e496 = fbm3_aa((uv * 2.1), (fw_4 * 2.1));\n        float _e501 = value_noise_aa((uv * 36.0), (fw_4 * 36.0));\n        float _e508 = value_noise_aa((uv * 88.0), (fw_4 * 88.0));\n        float speckle = ((_e501 * 0.62) + (_e508 * 0.38));\n        float _e522 = aa_seam(min(fract(uv.x), (1.0 - fract(uv.x))), 0.004, 0.011, joint_fw.x);\n        float _e537 = aa_seam(min(fract((uv.y * 2.0)), (1.0 - fract((uv.y * 2.0)))), 0.005, 0.014, joint_fw.y);\n        float joint = mix(0.033715, clamp(max(_e522, _e537), 0.0, 1.0), _e488);\n        float shade = (((0.8 + (0.34 * _e496)) * (0.9 + (0.2 * speckle))) * (1.0 - (joint * 0.16)));\n        return ProcSample((base_col * shade), clamp(((base_rough + ((_e496 - 0.5) * 0.16)) + ((speckle - 0.5) * 0.12)), 0.55, 0.98), ((((0.55 * _e496) + (0.35 * speckle)) + 0.1) - (joint * 0.3)), _e491);\n    }\n    if ((tex_id == 5u)) {\n        float _e589 = fbm3_aa((uv * 3.0), (fw_4 * 3.0));\n        float _e594 = value_noise_aa((uv * 44.0), (fw_4 * 44.0));\n        float _e599 = aa_fade((fw_4 * 3.0), 0.12, 0.42);\n        float shade_1 = ((0.93 + (0.08 * _e589)) + (0.05 * _e594));\n        return ProcSample((base_col * shade_1), clamp((base_rough + ((_e594 - 0.5) * 0.08)), 0.72, 0.98), ((0.45 * _e589) + (0.55 * _e594)), _e599);\n    }\n    if ((tex_id == 6u)) {\n        float _e628 = fbm3_aa((uv * 2.4), (fw_4 * 2.4));\n        float _e637 = fbm3_aa(((uv * 11.0) + vec2(5.2, 1.3)), (fw_4 * 11.0));\n        float _e642 = value_noise_aa((uv * 56.0), (fw_4 * 56.0));\n        float _e647 = aa_fade((fw_4 * 11.0), 0.12, 0.42);\n        vec3 bot = vec3((0.76 + (_e628 * 0.46)), (0.84 + (_e637 * 0.38)), (0.66 + (_e628 * 0.24)));\n        float micro = (0.8 + (0.38 * _e642));\n        return ProcSample(((base_col * bot) * micro), clamp((0.86 + ((1.0 - _e637) * 0.12)), 0.8, 0.99), ((0.35 * _e637) + (0.65 * _e642)), _e647);\n    }\n    vec2 grid_2 = vec2(2.0, 2.0);\n    vec2 cell_fw_3 = (fw_4 * grid_2);\n    float _e688 = aa_fade(cell_fw_3, 0.14, 0.44);\n    float _e691 = aa_fade(cell_fw_3, 0.08, 0.28);\n    vec2 tp = (uv * grid_2);\n    vec2 tid = floor(tp);\n    vec2 cell_2 = fract(tp);\n    vec2 _e695 = hash22_(tid);\n    float edge = min(min(cell_2.x, (1.0 - cell_2.x)), min(cell_2.y, (1.0 - cell_2.y)));\n    float _e712 = aa_seam(edge, 0.022, 0.036, max(cell_fw_3.x, cell_fw_3.y));\n    float grout = mix(0.112636, _e712, _e688);\n    float pillow = smoothstep(0.022, 0.09, edge);\n    float _e725 = value_noise_aa(((uv * 14.0) + (_e695 * 9.1)), (fw_4 * 14.0));\n    vec3 tile_raw = (((base_col * (0.86 + (0.28 * _e695.x))) * (0.93 + (0.14 * _e725))) * vec3((1.0 + ((_e695.y - 0.5) * 0.07)), 1.0, (1.0 - ((_e695.y - 0.5) * 0.07))));\n    vec3 tile_col = mix(base_col, tile_raw, _e688);\n    vec3 grout_base = vec3(0.44, 0.43, 0.41);\n    float _e763 = value_noise_aa((uv * 32.0), (fw_4 * 32.0));\n    vec3 grout_col = mix(grout_base, (grout_base * (0.9 + (0.2 * _e763))), _e688);\n    float r_tile = mix(clamp((base_rough - 0.14), 0.18, 0.9), clamp(((base_rough - 0.14) + ((_e695.x - 0.5) * 0.08)), 0.18, 0.9), _e688);\n    return ProcSample(mix(tile_col, grout_col, grout), mix(r_tile, 0.94, grout), ((0.75 + (0.25 * pillow)) * (1.0 - grout)), _e691);\n}\n\nTriplanarSample sample_triplanar(vec3 world_pos_1, vec3 fw_wp, vec3 n, uint tex_id_1, float tex_scale, vec3 base_col_1, float base_rough_1, float cam_dist) {\n    vec3 acc_col = vec3(0.0);\n    float acc_rough = 0.0;\n    vec3 acc_pert = vec3(0.0);\n    float scale = max(tex_scale, 0.05);\n    vec3 an = max(abs(n), vec3(1e-5));\n    vec3 p4_ = ((an * an) * (an * an));\n    vec3 w = (p4_ / vec3(max(((p4_.x + p4_.y) + p4_.z), 1e-5)));\n    float bump_gain = ((tex_id_1 == 1u) ? 1.45 : ((tex_id_1 == 2u) ? 1.15 : ((tex_id_1 == 3u) ? 0.85 : ((tex_id_1 == 4u) ? 0.75 : ((tex_id_1 == 5u) ? 0.32 : ((tex_id_1 == 6u) ? 0.95 : 1.1))))));\n    float detail_fade = (1.0 - smoothstep(18.0, 58.0, cam_dist));\n    if ((w.x > 0.01)) {\n        vec2 uv_1 = (vec2(world_pos_1.y, world_pos_1.z) / vec2(scale));\n        vec2 fw_5 = max((vec2(fw_wp.y, fw_wp.z) / vec2(scale)), vec2(1e-5));\n        ProcSample _e81 = eval_procedural_2d(uv_1, fw_5, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e85 = eval_procedural_2d((uv_1 + vec2(0.008, 0.0)), fw_5, tex_id_1, base_col_1, base_rough_1);\n        float sx = (_e85.height - _e81.height);\n        ProcSample _e92 = eval_procedural_2d((uv_1 + vec2(0.0, 0.008)), fw_5, tex_id_1, base_col_1, base_rough_1);\n        float sy = (_e92.height - _e81.height);\n        vec3 _e96 = acc_col;\n        acc_col = (_e96 + (_e81.albedo * w.x));\n        float _e101 = acc_rough;\n        acc_rough = (_e101 + (_e81.roughness * w.x));\n        vec3 _e106 = acc_pert;\n        acc_pert = (_e106 + (vec3(0.0, -(sx), -(sy)) * (w.x * _e81.bump_aa)));\n    }\n    if ((w.y > 0.01)) {\n        vec2 uv_2 = (vec2(world_pos_1.x, world_pos_1.z) / vec2(scale));\n        vec2 fw_6 = max((vec2(fw_wp.x, fw_wp.z) / vec2(scale)), vec2(1e-5));\n        ProcSample _e132 = eval_procedural_2d(uv_2, fw_6, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e136 = eval_procedural_2d((uv_2 + vec2(0.008, 0.0)), fw_6, tex_id_1, base_col_1, base_rough_1);\n        float sx_1 = (_e136.height - _e132.height);\n        ProcSample _e143 = eval_procedural_2d((uv_2 + vec2(0.0, 0.008)), fw_6, tex_id_1, base_col_1, base_rough_1);\n        float sy_1 = (_e143.height - _e132.height);\n        vec3 _e147 = acc_col;\n        acc_col = (_e147 + (_e132.albedo * w.y));\n        float _e152 = acc_rough;\n        acc_rough = (_e152 + (_e132.roughness * w.y));\n        vec3 _e157 = acc_pert;\n        acc_pert = (_e157 + (vec3(-(sx_1), 0.0, -(sy_1)) * (w.y * _e132.bump_aa)));\n    }\n    if ((w.z > 0.01)) {\n        vec2 uv_3 = (vec2(world_pos_1.x, world_pos_1.y) / vec2(scale));\n        vec2 fw_7 = max((vec2(fw_wp.x, fw_wp.y) / vec2(scale)), vec2(1e-5));\n        ProcSample _e183 = eval_procedural_2d(uv_3, fw_7, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e187 = eval_procedural_2d((uv_3 + vec2(0.008, 0.0)), fw_7, tex_id_1, base_col_1, base_rough_1);\n        float sx_2 = (_e187.height - _e183.height);\n        ProcSample _e194 = eval_procedural_2d((uv_3 + vec2(0.0, 0.008)), fw_7, tex_id_1, base_col_1, base_rough_1);\n        float sy_2 = (_e194.height - _e183.height);\n        vec3 _e198 = acc_col;\n        acc_col = (_e198 + (_e183.albedo * w.z));\n        float _e203 = acc_rough;\n        acc_rough = (_e203 + (_e183.roughness * w.z));\n        vec3 _e208 = acc_pert;\n        acc_pert = (_e208 + (vec3(-(sx_2), -(sy_2), 0.0) * (w.z * _e183.bump_aa)));\n    }\n    vec3 _e218 = acc_pert;\n    vec3 n_pert = normalize((n + (_e218 * (bump_gain * detail_fade))));\n    vec3 _e223 = acc_col;\n    float _e229 = acc_rough;\n    return TriplanarSample(clamp(_e223, vec3(0.0), vec3(1.0)), clamp(_e229, 0.05, 1.0), n_pert);\n}\n\nfloat distribution_ggx(float ndh, float roughness) {\n    float a_1 = max((roughness * roughness), 0.002);\n    float a2_ = (a_1 * a_1);\n    float denom = (((ndh * ndh) * (a2_ - 1.0)) + 1.0);\n    return (a2_ / max(((PI * denom) * denom), 1e-6));\n}\n\nfloat geometry_schlick_ggx(float ndv, float roughness_1) {\n    float r_1 = (roughness_1 + 1.0);\n    float k = ((r_1 * r_1) * 0.125);\n    return (ndv / max(((ndv * (1.0 - k)) + k), 1e-5));\n}\n\nfloat geometry_smith(float ndv_1, float ndl, float roughness_2) {\n    float _e3 = geometry_schlick_ggx(ndv_1, roughness_2);\n    float _e4 = geometry_schlick_ggx(ndl, roughness_2);\n    return (_e3 * _e4);\n}\n\nvec3 fresnel_schlick(float cos_theta, vec3 f0_) {\n    float t = clamp((1.0 - cos_theta), 0.0, 1.0);\n    float t2_ = (t * t);\n    return (f0_ + ((vec3(1.0) - f0_) * ((t2_ * t2_) * t)));\n}\n\nfloat sample_shadow_pcf(vec3 world_pos_2, vec3 n_1, float ndl_1) {\n    bool local_11 = false;\n    bool local_12 = false;\n    bool local_13 = false;\n    bool local_14 = false;\n    bool local_15 = false;\n    float vis = 0.0;\n    int dy = -1;\n    int dx = 0;\n    float _e6 = _group_0_binding_0_fs.sun_dir.w;\n    if ((_e6 < 0.5)) {\n        return 1.0;\n    }\n    float offset = max(0.025, (0.05 * (1.0 - ndl_1)));\n    mat4x4 _e18 = _group_0_binding_0_fs.shadow_view_proj;\n    vec4 lpos = (_e18 * vec4((world_pos_2 + (n_1 * offset)), 1.0));\n    if ((abs(lpos.w) < 1e-6)) {\n        return 1.0;\n    }\n    vec3 lndc = (lpos.xyz / vec3(lpos.w));\n    vec2 suv = vec2(((lndc.x * 0.5) + 0.5), (0.5 - (lndc.y * 0.5)));\n    if (!((suv.x < 0.0))) {\n        local_11 = (suv.x > 1.0);\n    } else {\n        local_11 = true;\n    }\n    bool _e54 = local_11;\n    if (!(_e54)) {\n        local_12 = (suv.y < 0.0);\n    } else {\n        local_12 = true;\n    }\n    bool _e62 = local_12;\n    if (!(_e62)) {\n        local_13 = (suv.y > 1.0);\n    } else {\n        local_13 = true;\n    }\n    bool _e70 = local_13;\n    if (!(_e70)) {\n        local_14 = (lndc.z < 0.0);\n    } else {\n        local_14 = true;\n    }\n    bool _e78 = local_14;\n    if (!(_e78)) {\n        local_15 = (lndc.z > 1.0);\n    } else {\n        local_15 = true;\n    }\n    bool _e86 = local_15;\n    if (_e86) {\n        return 1.0;\n    }\n    float texel = _group_0_binding_0_fs.mode.z;\n    bool loop_init_1 = true;\n    while(true) {\n        if (!loop_init_1) {\n            int _e122 = dy;\n            dy = (_e122 + 1);\n        }\n        loop_init_1 = false;\n        int _e96 = dy;\n        if ((_e96 <= 1)) {\n        } else {\n            break;\n        }\n        {\n            dx = -1;\n            bool loop_init_2 = true;\n            while(true) {\n                if (!loop_init_2) {\n                    int _e119 = dx;\n                    dx = (_e119 + 1);\n                }\n                loop_init_2 = false;\n                int _e101 = dx;\n                if ((_e101 <= 1)) {\n                } else {\n                    break;\n                }\n                {\n                    int _e104 = dx;\n                    int _e106 = dy;\n                    vec2 uv_4 = (suv + (vec2(float(_e104), float(_e106)) * texel));\n                    float _e111 = vis;\n                    float _e117 = textureLod(_group_0_binding_2_fs, vec3(uv_4, (lndc.z - 0.0012)), 0.0);\n                    vis = (_e111 + _e117);\n                }\n            }\n        }\n    }\n    float _e125 = vis;\n    return (_e125 / 9.0);\n}\n\nMaterialSample get_material(uint mat_id) {\n    uvec2 dims = uvec2(textureSize(_group_0_binding_1_fs, 0).xy);\n    int max_row = max((int(dims.y) - 1), 0);\n    int row = min(max(int(mat_id), 0), max_row);\n    vec4 base_color = texelFetch(_group_0_binding_1_fs, ivec2(0, row), 0);\n    vec4 pbr = texelFetch(_group_0_binding_1_fs, ivec2(1, row), 0);\n    vec4 tex = texelFetch(_group_0_binding_1_fs, ivec2(2, row), 0);\n    return MaterialSample(base_color, pbr, tex);\n}\n\nvec3 eval_pbr_rgb(vec3 world_pos_3, vec3 n_geom_2, vec3 fw_wp_1, uint mat_id_1, uint inst_flags_2, float site_fade) {\n    vec3 albedo = vec3(0.0);\n    float roughness_3 = 0.0;\n    float metallic = 0.0;\n    vec3 n_2 = vec3(0.0);\n    bool local_16 = false;\n    bool local_17 = false;\n    bool local_18 = false;\n    vec3 lo_lights = vec3(0.0);\n    bool local_19 = false;\n    bool local_20 = false;\n    uint li = 0u;\n    vec3 srgb = vec3(0.0);\n    bool local_21 = false;\n    bool local_22 = false;\n    MaterialSample _e6 = get_material(mat_id_1);\n    float style = _group_0_binding_0_fs.mode.x;\n    float _e14 = _group_0_binding_0_fs.mode.y;\n    bool is_presentation = (_e14 > 0.5);\n    vec4 _e19 = _group_0_binding_0_fs.cam_pos;\n    vec3 cam_vec = (_e19.xyz - world_pos_3);\n    float cam_dist_1 = length(cam_vec);\n    vec3 v_1 = (cam_vec / vec3(max(cam_dist_1, 1e-5)));\n    albedo = _e6.base_color.xyz;\n    roughness_3 = clamp(_e6.pbr.x, 0.05, 1.0);\n    metallic = clamp(_e6.pbr.y, 0.0, 1.0);\n    n_2 = n_geom_2;\n    uint raw_tex_id = ((style < 0.5) ? uint(max((_e6.tex.x + 0.5), 0.0)) : 0u);\n    if ((style > 0.5)) {\n        local_16 = (style < 1.5);\n    } else {\n        local_16 = false;\n    }\n    bool _e61 = local_16;\n    if (_e61) {\n        albedo = vec3(0.68, 0.65, 0.61);\n        roughness_3 = 0.9;\n        metallic = 0.0;\n    } else {\n        if ((style >= 1.5)) {\n            albedo = vec3(0.88, 0.9, 0.93);\n            roughness_3 = 0.95;\n            metallic = 0.0;\n        } else {\n            if ((raw_tex_id >= 1u)) {\n                local_17 = (raw_tex_id <= 7u);\n            } else {\n                local_17 = false;\n            }\n            bool _e83 = local_17;\n            if (_e83) {\n                vec3 _e86 = albedo;\n                float _e87 = roughness_3;\n                TriplanarSample _e88 = sample_triplanar(world_pos_3, fw_wp_1, n_geom_2, raw_tex_id, _e6.tex.y, _e86, _e87, cam_dist_1);\n                albedo = _e88.albedo;\n                roughness_3 = _e88.roughness;\n                n_2 = _e88.normal;\n            }\n        }\n    }\n    if (((inst_flags_2 & ENTITY_FLAG_PHASE_DEMOLISHED) != 0u)) {\n        local_18 = (style < 1.5);\n    } else {\n        local_18 = false;\n    }\n    bool _e101 = local_18;\n    if (_e101) {\n        vec3 _e102 = albedo;\n        albedo = mix(_e102, vec3(0.62, 0.36, 0.32), 0.45);\n    }\n    vec3 _e109 = n_2;\n    float ndv_2 = max(dot(_e109, v_1), 0.001);\n    vec4 _e115 = _group_0_binding_0_fs.sun_dir;\n    vec3 sun_dir_2 = normalize(_e115.xyz);\n    vec3 fill_dir = normalize(vec3(-(sun_dir_2.x), -(sun_dir_2.y), max(0.35, (sun_dir_2.z * 0.85))));\n    vec3 _e131 = albedo;\n    float _e132 = metallic;\n    vec3 f0_1 = mix(vec3(0.04), _e131, _e132);\n    vec3 _e134 = n_2;\n    float ndl_sun = max(dot(_e134, sun_dir_2), 0.0);\n    float ndl_geom = max(dot(n_geom_2, sun_dir_2), 0.0);\n    vec3 h_sun = normalize((sun_dir_2 + v_1));\n    vec3 _e143 = n_2;\n    float _e147 = roughness_3;\n    float _e148 = distribution_ggx(max(dot(_e143, h_sun), 0.0), _e147);\n    float _e149 = roughness_3;\n    float _e150 = geometry_smith(ndv_2, ndl_sun, _e149);\n    vec3 _e154 = fresnel_schlick(max(dot(h_sun, v_1), 0.0), f0_1);\n    vec3 spec_sun = (((_e148 * _e150) * _e154) / vec3(max(((4.0 * ndv_2) * max(ndl_sun, 0.001)), 0.0001)));\n    float _e169 = metallic;\n    vec3 kd_sun = ((vec3(1.0) - _e154) * (1.0 - _e169));\n    vec3 sun_radiance = vec3(1.28, 1.22, 1.12);\n    float _e177 = sample_shadow_pcf(world_pos_3, n_geom_2, ndl_geom);\n    float shadow = ((ndl_geom > 0.0) ? _e177 : 1.0);\n    vec3 _e182 = albedo;\n    vec3 lo_sun = (((((kd_sun * _e182) + (spec_sun * 0.35)) * sun_radiance) * ndl_sun) * shadow);\n    vec3 _e190 = n_2;\n    float ndl_fill = max(dot(_e190, fill_dir), 0.0);\n    vec3 h_fill = normalize((fill_dir + v_1));\n    vec3 _e196 = n_2;\n    float _e200 = roughness_3;\n    float _e201 = distribution_ggx(max(dot(_e196, h_fill), 0.0), _e200);\n    float _e202 = roughness_3;\n    float _e203 = geometry_smith(ndv_2, ndl_fill, _e202);\n    vec3 _e207 = fresnel_schlick(max(dot(h_fill, v_1), 0.0), f0_1);\n    vec3 spec_fill = (((_e201 * _e203) * _e207) / vec3(max(((4.0 * ndv_2) * max(ndl_fill, 0.001)), 0.0001)));\n    float _e222 = metallic;\n    vec3 kd_fill = ((vec3(1.0) - _e207) * (1.0 - _e222));\n    vec3 fill_radiance = vec3(0.3, 0.34, 0.42);\n    vec3 _e230 = albedo;\n    vec3 lo_fill = ((((kd_fill * _e230) + (spec_fill * 0.22)) * fill_radiance) * ndl_fill);\n    float _e243 = _group_0_binding_0_fs.light_info.x;\n    uint lcount = uint(max(_e243, 0.0));\n    if (is_presentation) {\n        local_19 = (style < 0.5);\n    } else {\n        local_19 = false;\n    }\n    bool _e252 = local_19;\n    if (_e252) {\n        local_20 = (lcount > 0u);\n    } else {\n        local_20 = false;\n    }\n    bool _e258 = local_20;\n    if (_e258) {\n        bool loop_init_3 = true;\n        while(true) {\n            if (!loop_init_3) {\n                uint _e349 = li;\n                li = (_e349 + 1u);\n            }\n            loop_init_3 = false;\n            uint _e261 = li;\n            if ((_e261 < lcount)) {\n            } else {\n                break;\n            }\n            {\n                uint _e265 = li;\n                vec4 lp = _group_0_binding_0_fs.point_lights[_e265];\n                vec3 to_l = (lp.xyz - world_pos_3);\n                float dist2_ = dot(to_l, to_l);\n                if ((dist2_ < (8.0 * 8.0))) {\n                    float dist = sqrt(max(dist2_, 0.0001));\n                    vec3 ldir = (to_l / vec3(dist));\n                    vec3 _e279 = n_2;\n                    float ndl_l = max(dot(_e279, ldir), 0.0);\n                    if ((ndl_l > 0.0)) {\n                        float dr = (dist / 8.0);\n                        float dr2_ = (dr * dr);\n                        float win = clamp((1.0 - (dr2_ * dr2_)), 0.0, 1.0);\n                        float atten = ((win * win) / (0.65 + (0.35 * dist2_)));\n                        vec3 h_l = normalize((ldir + v_1));\n                        vec3 _e301 = n_2;\n                        float _e305 = roughness_3;\n                        float _e306 = distribution_ggx(max(dot(_e301, h_l), 0.0), _e305);\n                        float _e307 = roughness_3;\n                        float _e308 = geometry_smith(ndv_2, ndl_l, _e307);\n                        vec3 _e312 = fresnel_schlick(max(dot(h_l, v_1), 0.0), f0_1);\n                        vec3 spec_l = (((_e306 * _e308) * _e312) / vec3(max(((4.0 * ndv_2) * max(ndl_l, 0.001)), 0.0001)));\n                        float _e327 = metallic;\n                        vec3 kd_l = ((vec3(1.0) - _e312) * (1.0 - _e327));\n                        vec3 lum_rad = (vec3(1.0, 0.84, 0.64) * ((1.15 * lp.w) * atten));\n                        vec3 _e340 = lo_lights;\n                        vec3 _e341 = albedo;\n                        lo_lights = (_e340 + ((((kd_l * _e341) + (spec_l * 0.2)) * lum_rad) * ndl_l));\n                    }\n                }\n            }\n        }\n    }\n    float _e353 = n_2.z;\n    float hemi_t = clamp(((0.5 * _e353) + 0.5), 0.0, 1.0);\n    vec3 hemi_light = mix(vec3(0.26, 0.24, 0.2), vec3(0.44, 0.49, 0.58), hemi_t);\n    vec3 _e370 = fresnel_schlick(ndv_2, f0_1);\n    float _e374 = metallic;\n    vec3 kd_env = ((vec3(1.0) - _e370) * (1.0 - _e374));\n    vec3 _e379 = n_2;\n    vec3 refl_dir = reflect(-(v_1), _e379);\n    vec3 _e381 = sky_color_linear(refl_dir, sun_dir_2);\n    float _e382 = roughness_3;\n    float refl_weight = (1.0 - (_e382 * 0.65));\n    vec3 _e387 = albedo;\n    vec3 _e390 = albedo;\n    float _e393 = metallic;\n    vec3 ambient = (((kd_env * _e387) * hemi_light) + (((_e370 * mix(_e381, (_e390 * 0.95), (_e393 * 0.55))) * refl_weight) * 0.65));\n    vec3 _e404 = lo_lights;\n    vec3 color = (((ambient + lo_sun) + lo_fill) + _e404);\n    vec3 _e406 = aces_filmic(color);\n    vec3 _e407 = linear_to_srgb(_e406);\n    srgb = _e407;\n    if ((style >= 1.5)) {\n        float flat_l = clamp(((0.76 + (0.14 * ndl_sun)) + (0.08 * hemi_t)), 0.72, 1.0);\n        vec3 _e426 = aces_filmic((vec3(0.88, 0.9, 0.93) * flat_l));\n        vec3 _e427 = linear_to_srgb(_e426);\n        srgb = _e427;\n    }\n    if (((inst_flags_2 & ENTITY_FLAG_SELECTED) != 0u)) {\n        local_21 = (style < 1.5);\n    } else {\n        local_21 = false;\n    }\n    bool _e437 = local_21;\n    if (_e437) {\n        vec3 _e438 = srgb;\n        srgb = mix(_e438, vec3(0.2, 0.55, 0.95), 0.18);\n    }\n    if ((site_fade > 0.0)) {\n        local_22 = (style < 1.5);\n    } else {\n        local_22 = false;\n    }\n    bool _e452 = local_22;\n    if (_e452) {\n        float _e457 = _group_0_binding_0_fs.mode.w;\n        vec3 _e458 = sky_color_srgb_dir(-(v_1), _e457, sun_dir_2);\n        vec3 _e459 = srgb;\n        srgb = mix(_e459, _e458, site_fade);\n    } else {\n        if ((site_fade > 0.0)) {\n            vec3 tech_bg = mix(vec3(0.94, 0.95, 0.97), vec3(0.88, 0.91, 0.95), clamp(((-(v_1.z) * 0.5) + 0.5), 0.0, 1.0));\n            vec3 _e481 = srgb;\n            srgb = mix(_e481, tech_bg, site_fade);\n        }\n    }\n    vec3 _e483 = srgb;\n    return _e483;\n}\n\nvoid main() {\n    VsOut in_1 = VsOut(gl_FragCoord, _vs2fs_location0, _vs2fs_location1, _vs2fs_location2, _vs2fs_location3, _vs2fs_location4, _vs2fs_location5);\n    MrtOut out_1 = MrtOut(vec4(0.0), vec4(0.0), uvec4(0u));\n    vec3 fw_wp_2 = fwidth(in_1.world_pos);\n    clip_section_box(in_1.world_pos);\n    vec3 wn_g = normalize(in_1.world_n);\n    clip_site_skirt_unclipped(wn_g, in_1.inst_flags);\n    float _e9 = site_horizon_fade_factor(in_1.world_pos, wn_g, in_1.inst_flags);\n    if ((_e9 >= 0.999)) {\n        discard;\n    }\n    vec3 _e15 = eval_pbr_rgb(in_1.world_pos, wn_g, fw_wp_2, in_1.mat_id, in_1.inst_flags, _e9);\n    uint id = ((_e9 > 0.65) ? 0u : in_1.id_val);\n    out_1.color = vec4(_e15, 1.0);\n    out_1.normal = vec4(((normalize(in_1.view_n) * 0.5) + vec3(0.5)), 1.0);\n    out_1.id = uvec4((id & 255u), ((id >> 8u) & 255u), ((id >> 16u) & 255u), 255u);\n    MrtOut _e48 = out_1;\n    _fs2p_location0 = _e48.color;\n    _fs2p_location1 = _e48.normal;\n    _fs2p_location2 = _e48.id;\n    return;\n}\n\n",
        "fs_color_only": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct MaterialSample {\n    vec4 base_color;\n    vec4 pbr;\n    vec4 tex;\n};\nstruct VsIn {\n    vec3 pos;\n    vec3 norm;\n    uint mat_id;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n    uint id_val;\n    uint inst_flags;\n};\nstruct VsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n    vec3 world_n;\n    vec3 view_n;\n    uint id_val;\n    uint mat_id;\n    uint inst_flags;\n};\nstruct ProcSample {\n    vec3 albedo;\n    float roughness;\n    float height;\n    float bump_aa;\n};\nstruct TriplanarSample {\n    vec3 albedo;\n    float roughness;\n    vec3 normal;\n};\nstruct MrtOut {\n    vec4 color;\n    vec4 normal;\n    uvec4 id;\n};\nstruct GbufOut {\n    vec4 normal;\n    uvec4 id;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Fragment { FrameUniforms _group_0_binding_0_fs; };\n\nuniform highp sampler2D _group_0_binding_1_fs;\n\nuniform highp sampler2DShadow _group_0_binding_2_fs;\n\nsmooth in vec3 _vs2fs_location0;\nsmooth in vec3 _vs2fs_location1;\nsmooth in vec3 _vs2fs_location2;\nflat in uint _vs2fs_location3;\nflat in uint _vs2fs_location4;\nflat in uint _vs2fs_location5;\nlayout(location = 0) out vec4 _fs2p_location0;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo_2 = (x * 12.92);\n    vec3 hi_2 = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi_2, lo_2, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvoid clip_section_box(vec3 wp) {\n    bool local_1 = false;\n    bool local_2 = false;\n    bool local_3 = false;\n    bool local_4 = false;\n    bool local_5 = false;\n    float _e4 = _group_0_binding_0_fs.box_min.w;\n    if ((_e4 > 0.5)) {\n        float _e12 = _group_0_binding_0_fs.box_min.x;\n        if (!((wp.x < (_e12 - 1e-5)))) {\n            float _e22 = _group_0_binding_0_fs.box_max.x;\n            local_1 = (wp.x > (_e22 + 1e-5));\n        } else {\n            local_1 = true;\n        }\n        bool _e26 = local_1;\n        if (!(_e26)) {\n            float _e34 = _group_0_binding_0_fs.box_min.y;\n            local_2 = (wp.y < (_e34 - 1e-5));\n        } else {\n            local_2 = true;\n        }\n        bool _e38 = local_2;\n        if (!(_e38)) {\n            float _e46 = _group_0_binding_0_fs.box_max.y;\n            local_3 = (wp.y > (_e46 + 1e-5));\n        } else {\n            local_3 = true;\n        }\n        bool _e50 = local_3;\n        if (!(_e50)) {\n            float _e58 = _group_0_binding_0_fs.box_min.z;\n            local_4 = (wp.z < (_e58 - 1e-5));\n        } else {\n            local_4 = true;\n        }\n        bool _e62 = local_4;\n        if (!(_e62)) {\n            float _e70 = _group_0_binding_0_fs.box_max.z;\n            local_5 = (wp.z > (_e70 + 1e-5));\n        } else {\n            local_5 = true;\n        }\n        bool _e74 = local_5;\n        if (_e74) {\n            discard;\n        } else {\n            return;\n        }\n    } else {\n        return;\n    }\n}\n\nvoid clip_site_skirt_unclipped(vec3 n_geom, uint inst_flags) {\n    bool local_6 = false;\n    bool local_7 = false;\n    if (((inst_flags & ENTITY_FLAG_SITE) != 0u)) {\n        float _e11 = _group_0_binding_0_fs.box_min.w;\n        local_6 = (_e11 < 0.5);\n    } else {\n        local_6 = false;\n    }\n    bool _e15 = local_6;\n    if (_e15) {\n        local_7 = (n_geom.z < 0.05);\n    } else {\n        local_7 = false;\n    }\n    bool _e22 = local_7;\n    if (_e22) {\n        discard;\n    } else {\n        return;\n    }\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_8 = false;\n    bool local_9 = false;\n    bool local_10 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_fs.box_min.w;\n        local_8 = (_e13 >= 0.5);\n    } else {\n        local_8 = true;\n    }\n    bool _e17 = local_8;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_fs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_fs.terrain_fade.z;\n        local_9 = (_e24 <= _e28);\n    } else {\n        local_9 = true;\n    }\n    bool _e31 = local_9;\n    if (!(_e31)) {\n        local_10 = (n_geom_1.z < 0.05);\n    } else {\n        local_10 = true;\n    }\n    bool _e39 = local_10;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_fs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_fs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_fs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nfloat hash12_(vec2 p) {\n    vec3 p3_ = vec3(0.0);\n    p3_ = fract((vec3(p.xyx) * 0.1031));\n    vec3 _e7 = p3_;\n    vec3 _e8 = p3_;\n    vec3 _e9 = p3_;\n    p3_ = (_e7 + vec3(dot(_e8, (_e9.yzx + vec3(33.33)))));\n    float _e18 = p3_.x;\n    float _e20 = p3_.y;\n    float _e23 = p3_.z;\n    return fract(((_e18 + _e20) * _e23));\n}\n\nvec2 hash22_(vec2 p_1) {\n    vec3 p3_1 = vec3(0.0);\n    p3_1 = fract((vec3(p_1.xyx) * vec3(0.1031, 0.103, 0.0973)));\n    vec3 _e10 = p3_1;\n    vec3 _e11 = p3_1;\n    vec3 _e12 = p3_1;\n    p3_1 = (_e10 + vec3(dot(_e11, (_e12.yzx + vec3(33.33)))));\n    vec3 _e20 = p3_1;\n    vec3 _e22 = p3_1;\n    vec3 _e25 = p3_1;\n    return fract(((_e20.xx + _e22.yz) * _e25.zy));\n}\n\nfloat value_noise(vec2 p_2) {\n    vec2 i_1 = floor(p_2);\n    vec2 f = fract(p_2);\n    vec2 s = ((f * f) * (vec2(3.0) - (2.0 * f)));\n    float _e10 = hash12_(i_1);\n    float _e15 = hash12_((i_1 + vec2(1.0, 0.0)));\n    float _e20 = hash12_((i_1 + vec2(0.0, 1.0)));\n    float _e25 = hash12_((i_1 + vec2(1.0, 1.0)));\n    return mix(mix(_e10, _e15, s.x), mix(_e20, _e25, s.x), s.y);\n}\n\nfloat aa_fade(vec2 fw, float lo, float hi) {\n    return (1.0 - smoothstep(lo, hi, max(fw.x, fw.y)));\n}\n\nfloat aa_seam(float d, float lo_1, float hi_1, float fw_1) {\n    float hw = (0.5 * max(fw_1, 0.0));\n    return (1.0 - smoothstep(max((lo_1 - hw), 0.0), (hi_1 + hw), d));\n}\n\nfloat value_noise_aa(vec2 p_3, vec2 fw_2) {\n    float _e4 = aa_fade(fw_2, 0.18, 0.58);\n    if ((_e4 <= 0.001)) {\n        return 0.5;\n    }\n    float _e8 = value_noise(p_3);\n    return mix(0.5, _e8, _e4);\n}\n\nfloat fbm3_aa(vec2 p_in, vec2 fw_in) {\n    vec2 p_4 = vec2(0.0);\n    vec2 fw_3 = vec2(0.0);\n    float v = 0.0;\n    float a = 0.5;\n    int i = 0;\n    p_4 = p_in;\n    fw_3 = fw_in;\n    bool loop_init = true;\n    while(true) {\n        if (!loop_init) {\n            int _e33 = i;\n            i = (_e33 + 1);\n        }\n        loop_init = false;\n        int _e10 = i;\n        if ((_e10 < 3)) {\n        } else {\n            break;\n        }\n        {\n            float _e13 = v;\n            float _e14 = a;\n            vec2 _e15 = p_4;\n            vec2 _e16 = fw_3;\n            float _e17 = value_noise_aa(_e15, _e16);\n            v = (_e13 + (_e14 * _e17));\n            vec2 _e20 = p_4;\n            p_4 = ((_e20 * 2.03) + vec2(17.1, 31.7));\n            vec2 _e27 = fw_3;\n            fw_3 = (_e27 * 2.03);\n            float _e30 = a;\n            a = (_e30 * 0.5);\n        }\n    }\n    float _e36 = v;\n    return _e36;\n}\n\nProcSample eval_procedural_2d(vec2 uv, vec2 fw_4, uint tex_id, vec3 base_col, float base_rough) {\n    if ((tex_id == 1u)) {\n        vec2 grid = vec2(4.0, 11.0);\n        vec2 cell_fw = (fw_4 * grid);\n        float _e13 = aa_fade(cell_fw, 0.14, 0.44);\n        float _e16 = aa_fade(cell_fw, 0.08, 0.28);\n        float row_f = floor((uv.y * grid.y));\n        float stagger = ((fract((row_f * 0.5)) > 0.25) ? 0.5 : 0.0);\n        vec2 bp = vec2(((uv.x * grid.x) + stagger), (uv.y * grid.y));\n        vec2 bid = floor(bp);\n        vec2 cell = fract(bp);\n        vec2 _e39 = hash22_(bid);\n        float _e44 = value_noise_aa((uv * 36.0), (fw_4 * 36.0));\n        float jitter = ((_e44 - 0.5) * 0.012);\n        float edge_u = (min(cell.x, (1.0 - cell.x)) + (jitter * 0.45));\n        float edge_v = (min(cell.y, (1.0 - cell.y)) + jitter);\n        float _e66 = aa_seam(edge_u, 0.022, 0.036, cell_fw.x);\n        float _e70 = aa_seam(edge_v, 0.065, 0.092, cell_fw.y);\n        float mortar = mix(0.205894, clamp(max(_e66, _e70), 0.0, 1.0), _e13);\n        float _e84 = fbm3_aa(((uv * 22.0) + (_e39 * 5.7)), (fw_4 * 22.0));\n        float val = (0.78 + (0.38 * _e39.x));\n        float warm = ((_e39.y - 0.5) * 0.18);\n        vec3 brick_mul = ((val * vec3((1.0 + warm), (1.0 - (warm * 0.35)), (1.0 - (warm * 0.65)))) * (0.88 + (0.24 * _e84)));\n        vec3 brick_col = mix((base_col * 0.97), (base_col * brick_mul), _e13);\n        vec3 mortar_base = vec3(0.42, 0.4, 0.36);\n        float _e124 = fbm3_aa((uv * 16.0), (fw_4 * 16.0));\n        vec3 mortar_col = mix(mortar_base, (mortar_base * (0.86 + (0.28 * _e124))), _e13);\n        float r_brick = mix(clamp((base_rough - 0.04), 0.45, 0.96), clamp(((base_rough - 0.04) + ((_e39.x - 0.5) * 0.1)), 0.45, 0.96), _e13);\n        return ProcSample(mix(brick_col, mortar_col, mortar), mix(r_brick, 0.96, mortar), ((1.0 - mortar) * (0.82 + (0.18 * _e84))), _e16);\n    }\n    if ((tex_id == 2u)) {\n        vec2 grid_1 = vec2(3.0, 5.0);\n        vec2 cell_fw_1 = (fw_4 * grid_1);\n        float _e167 = aa_fade(cell_fw_1, 0.14, 0.44);\n        float _e170 = aa_fade(cell_fw_1, 0.08, 0.28);\n        float row_f_1 = floor((uv.y * grid_1.y));\n        float stagger_1 = ((fract((row_f_1 * 0.5)) > 0.25) ? 0.5 : 0.0);\n        vec2 sp = vec2(((uv.x * grid_1.x) + stagger_1), (uv.y * grid_1.y));\n        vec2 sid = floor(sp);\n        vec2 cell_1 = fract(sp);\n        vec2 _e193 = hash22_(sid);\n        float _e202 = aa_seam(min(cell_1.x, (1.0 - cell_1.x)), 0.012, 0.026, cell_fw_1.x);\n        float _e207 = aa_seam(cell_1.y, 0.02, 0.055, cell_fw_1.y);\n        float seam = mix(0.074075, clamp(max(_e202, _e207), 0.0, 1.0), _e167);\n        float _e231 = fbm3_aa((vec2((uv.x * 9.0), (uv.y * 38.0)) + (_e193 * 11.3)), vec2((fw_4.x * 9.0), (fw_4.y * 38.0)));\n        float val_1 = (0.72 + (0.52 * _e193.x));\n        vec3 tint = vec3((0.96 + (_e193.y * 0.08)), (0.97 + (_e193.y * 0.04)), (1.0 + (_e193.y * 0.1)));\n        vec3 raw_col = (((base_col * val_1) * tint) * (0.84 + (0.3 * _e231)));\n        vec3 mean_col = (((base_col * 0.98) * vec3(1.0, 0.99, 1.05)) * 0.99);\n        vec3 col_1 = (mix(mean_col, raw_col, _e167) * (1.0 - (seam * 0.5)));\n        float h = (((0.28 + (0.62 * (1.0 - cell_1.y))) + (0.1 * _e231)) * (1.0 - (seam * 0.85)));\n        return ProcSample(col_1, clamp(((base_rough + ((((_e193.x - 0.5) * 0.24) + ((_e231 - 0.5) * 0.12)) * _e167)) + (seam * 0.22)), 0.3, 0.96), h, _e170);\n    }\n    if ((tex_id == 3u)) {\n        vec2 cell_fw_2 = vec2((fw_4.x * 0.5), (fw_4.y * 6.0));\n        float _e320 = aa_fade(cell_fw_2, 0.14, 0.44);\n        float _e323 = aa_fade(cell_fw_2, 0.08, 0.28);\n        float py = (uv.y * 6.0);\n        float row_f_2 = floor(py);\n        float cell_y = fract(py);\n        float _e330 = hash12_(vec2(row_f_2, 3.7));\n        float butt_shift = (_e330 * 3.0);\n        float px = ((uv.x * 0.5) + butt_shift);\n        float col_f = floor(px);\n        float cell_x = fract(px);\n        vec2 _e340 = hash22_(vec2(col_f, row_f_2));\n        float _e347 = aa_seam(min(cell_y, (1.0 - cell_y)), 0.018, 0.042, cell_fw_2.y);\n        float _e354 = aa_seam(min(cell_x, (1.0 - cell_x)), 0.004, 0.01, cell_fw_2.x);\n        float seam_1 = mix(0.07316, clamp(max(_e347, _e354), 0.0, 1.0), _e320);\n        float _e378 = fbm3_aa((vec2((uv.x * 3.2), (uv.y * 44.0)) + (_e340 * 19.3)), vec2((fw_4.x * 3.2), (fw_4.y * 44.0)));\n        float ring_aa = (1.0 - smoothstep(0.18, 0.52, cell_fw_2.y));\n        float rings = mix(0.5, (0.5 + (0.5 * sin((((py * 6.2) + (_e378 * 5.2)) + (_e340.y * 6.28318))))), ring_aa);\n        float _e418 = value_noise_aa((vec2((uv.x * 6.0), (uv.y * 120.0)) + (_e340 * 7.1)), vec2((fw_4.x * 6.0), (fw_4.y * 120.0)));\n        float grain = ((0.55 * rings) + (0.45 * _e418));\n        float delta = (grain - 0.5);\n        float tone = mix(0.94, (0.78 + (0.32 * _e340.x)), _e320);\n        vec3 warm_shift = vec3((1.0 + (delta * 0.24)), (1.0 + (delta * 0.07)), (1.0 - (delta * 0.18)));\n        return ProcSample((((base_col * tone) * warm_shift) * (1.0 - (seam_1 * 0.52))), clamp((((base_rough + (delta * 0.2)) + (((_e340.y - 0.5) * 0.1) * _e320)) + (seam_1 * 0.24)), 0.25, 0.96), ((0.76 + (0.24 * grain)) * (1.0 - (seam_1 * 0.9))), _e323);\n    }\n    if ((tex_id == 4u)) {\n        vec2 joint_fw = vec2(fw_4.x, (fw_4.y * 2.0));\n        float _e488 = aa_fade(joint_fw, 0.14, 0.46);\n        float _e491 = aa_fade(joint_fw, 0.08, 0.3);\n        float _e496 = fbm3_aa((uv * 2.1), (fw_4 * 2.1));\n        float _e501 = value_noise_aa((uv * 36.0), (fw_4 * 36.0));\n        float _e508 = value_noise_aa((uv * 88.0), (fw_4 * 88.0));\n        float speckle = ((_e501 * 0.62) + (_e508 * 0.38));\n        float _e522 = aa_seam(min(fract(uv.x), (1.0 - fract(uv.x))), 0.004, 0.011, joint_fw.x);\n        float _e537 = aa_seam(min(fract((uv.y * 2.0)), (1.0 - fract((uv.y * 2.0)))), 0.005, 0.014, joint_fw.y);\n        float joint = mix(0.033715, clamp(max(_e522, _e537), 0.0, 1.0), _e488);\n        float shade = (((0.8 + (0.34 * _e496)) * (0.9 + (0.2 * speckle))) * (1.0 - (joint * 0.16)));\n        return ProcSample((base_col * shade), clamp(((base_rough + ((_e496 - 0.5) * 0.16)) + ((speckle - 0.5) * 0.12)), 0.55, 0.98), ((((0.55 * _e496) + (0.35 * speckle)) + 0.1) - (joint * 0.3)), _e491);\n    }\n    if ((tex_id == 5u)) {\n        float _e589 = fbm3_aa((uv * 3.0), (fw_4 * 3.0));\n        float _e594 = value_noise_aa((uv * 44.0), (fw_4 * 44.0));\n        float _e599 = aa_fade((fw_4 * 3.0), 0.12, 0.42);\n        float shade_1 = ((0.93 + (0.08 * _e589)) + (0.05 * _e594));\n        return ProcSample((base_col * shade_1), clamp((base_rough + ((_e594 - 0.5) * 0.08)), 0.72, 0.98), ((0.45 * _e589) + (0.55 * _e594)), _e599);\n    }\n    if ((tex_id == 6u)) {\n        float _e628 = fbm3_aa((uv * 2.4), (fw_4 * 2.4));\n        float _e637 = fbm3_aa(((uv * 11.0) + vec2(5.2, 1.3)), (fw_4 * 11.0));\n        float _e642 = value_noise_aa((uv * 56.0), (fw_4 * 56.0));\n        float _e647 = aa_fade((fw_4 * 11.0), 0.12, 0.42);\n        vec3 bot = vec3((0.76 + (_e628 * 0.46)), (0.84 + (_e637 * 0.38)), (0.66 + (_e628 * 0.24)));\n        float micro = (0.8 + (0.38 * _e642));\n        return ProcSample(((base_col * bot) * micro), clamp((0.86 + ((1.0 - _e637) * 0.12)), 0.8, 0.99), ((0.35 * _e637) + (0.65 * _e642)), _e647);\n    }\n    vec2 grid_2 = vec2(2.0, 2.0);\n    vec2 cell_fw_3 = (fw_4 * grid_2);\n    float _e688 = aa_fade(cell_fw_3, 0.14, 0.44);\n    float _e691 = aa_fade(cell_fw_3, 0.08, 0.28);\n    vec2 tp = (uv * grid_2);\n    vec2 tid = floor(tp);\n    vec2 cell_2 = fract(tp);\n    vec2 _e695 = hash22_(tid);\n    float edge = min(min(cell_2.x, (1.0 - cell_2.x)), min(cell_2.y, (1.0 - cell_2.y)));\n    float _e712 = aa_seam(edge, 0.022, 0.036, max(cell_fw_3.x, cell_fw_3.y));\n    float grout = mix(0.112636, _e712, _e688);\n    float pillow = smoothstep(0.022, 0.09, edge);\n    float _e725 = value_noise_aa(((uv * 14.0) + (_e695 * 9.1)), (fw_4 * 14.0));\n    vec3 tile_raw = (((base_col * (0.86 + (0.28 * _e695.x))) * (0.93 + (0.14 * _e725))) * vec3((1.0 + ((_e695.y - 0.5) * 0.07)), 1.0, (1.0 - ((_e695.y - 0.5) * 0.07))));\n    vec3 tile_col = mix(base_col, tile_raw, _e688);\n    vec3 grout_base = vec3(0.44, 0.43, 0.41);\n    float _e763 = value_noise_aa((uv * 32.0), (fw_4 * 32.0));\n    vec3 grout_col = mix(grout_base, (grout_base * (0.9 + (0.2 * _e763))), _e688);\n    float r_tile = mix(clamp((base_rough - 0.14), 0.18, 0.9), clamp(((base_rough - 0.14) + ((_e695.x - 0.5) * 0.08)), 0.18, 0.9), _e688);\n    return ProcSample(mix(tile_col, grout_col, grout), mix(r_tile, 0.94, grout), ((0.75 + (0.25 * pillow)) * (1.0 - grout)), _e691);\n}\n\nTriplanarSample sample_triplanar(vec3 world_pos_1, vec3 fw_wp, vec3 n, uint tex_id_1, float tex_scale, vec3 base_col_1, float base_rough_1, float cam_dist) {\n    vec3 acc_col = vec3(0.0);\n    float acc_rough = 0.0;\n    vec3 acc_pert = vec3(0.0);\n    float scale = max(tex_scale, 0.05);\n    vec3 an = max(abs(n), vec3(1e-5));\n    vec3 p4_ = ((an * an) * (an * an));\n    vec3 w = (p4_ / vec3(max(((p4_.x + p4_.y) + p4_.z), 1e-5)));\n    float bump_gain = ((tex_id_1 == 1u) ? 1.45 : ((tex_id_1 == 2u) ? 1.15 : ((tex_id_1 == 3u) ? 0.85 : ((tex_id_1 == 4u) ? 0.75 : ((tex_id_1 == 5u) ? 0.32 : ((tex_id_1 == 6u) ? 0.95 : 1.1))))));\n    float detail_fade = (1.0 - smoothstep(18.0, 58.0, cam_dist));\n    if ((w.x > 0.01)) {\n        vec2 uv_1 = (vec2(world_pos_1.y, world_pos_1.z) / vec2(scale));\n        vec2 fw_5 = max((vec2(fw_wp.y, fw_wp.z) / vec2(scale)), vec2(1e-5));\n        ProcSample _e81 = eval_procedural_2d(uv_1, fw_5, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e85 = eval_procedural_2d((uv_1 + vec2(0.008, 0.0)), fw_5, tex_id_1, base_col_1, base_rough_1);\n        float sx = (_e85.height - _e81.height);\n        ProcSample _e92 = eval_procedural_2d((uv_1 + vec2(0.0, 0.008)), fw_5, tex_id_1, base_col_1, base_rough_1);\n        float sy = (_e92.height - _e81.height);\n        vec3 _e96 = acc_col;\n        acc_col = (_e96 + (_e81.albedo * w.x));\n        float _e101 = acc_rough;\n        acc_rough = (_e101 + (_e81.roughness * w.x));\n        vec3 _e106 = acc_pert;\n        acc_pert = (_e106 + (vec3(0.0, -(sx), -(sy)) * (w.x * _e81.bump_aa)));\n    }\n    if ((w.y > 0.01)) {\n        vec2 uv_2 = (vec2(world_pos_1.x, world_pos_1.z) / vec2(scale));\n        vec2 fw_6 = max((vec2(fw_wp.x, fw_wp.z) / vec2(scale)), vec2(1e-5));\n        ProcSample _e132 = eval_procedural_2d(uv_2, fw_6, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e136 = eval_procedural_2d((uv_2 + vec2(0.008, 0.0)), fw_6, tex_id_1, base_col_1, base_rough_1);\n        float sx_1 = (_e136.height - _e132.height);\n        ProcSample _e143 = eval_procedural_2d((uv_2 + vec2(0.0, 0.008)), fw_6, tex_id_1, base_col_1, base_rough_1);\n        float sy_1 = (_e143.height - _e132.height);\n        vec3 _e147 = acc_col;\n        acc_col = (_e147 + (_e132.albedo * w.y));\n        float _e152 = acc_rough;\n        acc_rough = (_e152 + (_e132.roughness * w.y));\n        vec3 _e157 = acc_pert;\n        acc_pert = (_e157 + (vec3(-(sx_1), 0.0, -(sy_1)) * (w.y * _e132.bump_aa)));\n    }\n    if ((w.z > 0.01)) {\n        vec2 uv_3 = (vec2(world_pos_1.x, world_pos_1.y) / vec2(scale));\n        vec2 fw_7 = max((vec2(fw_wp.x, fw_wp.y) / vec2(scale)), vec2(1e-5));\n        ProcSample _e183 = eval_procedural_2d(uv_3, fw_7, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e187 = eval_procedural_2d((uv_3 + vec2(0.008, 0.0)), fw_7, tex_id_1, base_col_1, base_rough_1);\n        float sx_2 = (_e187.height - _e183.height);\n        ProcSample _e194 = eval_procedural_2d((uv_3 + vec2(0.0, 0.008)), fw_7, tex_id_1, base_col_1, base_rough_1);\n        float sy_2 = (_e194.height - _e183.height);\n        vec3 _e198 = acc_col;\n        acc_col = (_e198 + (_e183.albedo * w.z));\n        float _e203 = acc_rough;\n        acc_rough = (_e203 + (_e183.roughness * w.z));\n        vec3 _e208 = acc_pert;\n        acc_pert = (_e208 + (vec3(-(sx_2), -(sy_2), 0.0) * (w.z * _e183.bump_aa)));\n    }\n    vec3 _e218 = acc_pert;\n    vec3 n_pert = normalize((n + (_e218 * (bump_gain * detail_fade))));\n    vec3 _e223 = acc_col;\n    float _e229 = acc_rough;\n    return TriplanarSample(clamp(_e223, vec3(0.0), vec3(1.0)), clamp(_e229, 0.05, 1.0), n_pert);\n}\n\nfloat distribution_ggx(float ndh, float roughness) {\n    float a_1 = max((roughness * roughness), 0.002);\n    float a2_ = (a_1 * a_1);\n    float denom = (((ndh * ndh) * (a2_ - 1.0)) + 1.0);\n    return (a2_ / max(((PI * denom) * denom), 1e-6));\n}\n\nfloat geometry_schlick_ggx(float ndv, float roughness_1) {\n    float r_1 = (roughness_1 + 1.0);\n    float k = ((r_1 * r_1) * 0.125);\n    return (ndv / max(((ndv * (1.0 - k)) + k), 1e-5));\n}\n\nfloat geometry_smith(float ndv_1, float ndl, float roughness_2) {\n    float _e3 = geometry_schlick_ggx(ndv_1, roughness_2);\n    float _e4 = geometry_schlick_ggx(ndl, roughness_2);\n    return (_e3 * _e4);\n}\n\nvec3 fresnel_schlick(float cos_theta, vec3 f0_) {\n    float t = clamp((1.0 - cos_theta), 0.0, 1.0);\n    float t2_ = (t * t);\n    return (f0_ + ((vec3(1.0) - f0_) * ((t2_ * t2_) * t)));\n}\n\nfloat sample_shadow_pcf(vec3 world_pos_2, vec3 n_1, float ndl_1) {\n    bool local_11 = false;\n    bool local_12 = false;\n    bool local_13 = false;\n    bool local_14 = false;\n    bool local_15 = false;\n    float vis = 0.0;\n    int dy = -1;\n    int dx = 0;\n    float _e6 = _group_0_binding_0_fs.sun_dir.w;\n    if ((_e6 < 0.5)) {\n        return 1.0;\n    }\n    float offset = max(0.025, (0.05 * (1.0 - ndl_1)));\n    mat4x4 _e18 = _group_0_binding_0_fs.shadow_view_proj;\n    vec4 lpos = (_e18 * vec4((world_pos_2 + (n_1 * offset)), 1.0));\n    if ((abs(lpos.w) < 1e-6)) {\n        return 1.0;\n    }\n    vec3 lndc = (lpos.xyz / vec3(lpos.w));\n    vec2 suv = vec2(((lndc.x * 0.5) + 0.5), (0.5 - (lndc.y * 0.5)));\n    if (!((suv.x < 0.0))) {\n        local_11 = (suv.x > 1.0);\n    } else {\n        local_11 = true;\n    }\n    bool _e54 = local_11;\n    if (!(_e54)) {\n        local_12 = (suv.y < 0.0);\n    } else {\n        local_12 = true;\n    }\n    bool _e62 = local_12;\n    if (!(_e62)) {\n        local_13 = (suv.y > 1.0);\n    } else {\n        local_13 = true;\n    }\n    bool _e70 = local_13;\n    if (!(_e70)) {\n        local_14 = (lndc.z < 0.0);\n    } else {\n        local_14 = true;\n    }\n    bool _e78 = local_14;\n    if (!(_e78)) {\n        local_15 = (lndc.z > 1.0);\n    } else {\n        local_15 = true;\n    }\n    bool _e86 = local_15;\n    if (_e86) {\n        return 1.0;\n    }\n    float texel = _group_0_binding_0_fs.mode.z;\n    bool loop_init_1 = true;\n    while(true) {\n        if (!loop_init_1) {\n            int _e122 = dy;\n            dy = (_e122 + 1);\n        }\n        loop_init_1 = false;\n        int _e96 = dy;\n        if ((_e96 <= 1)) {\n        } else {\n            break;\n        }\n        {\n            dx = -1;\n            bool loop_init_2 = true;\n            while(true) {\n                if (!loop_init_2) {\n                    int _e119 = dx;\n                    dx = (_e119 + 1);\n                }\n                loop_init_2 = false;\n                int _e101 = dx;\n                if ((_e101 <= 1)) {\n                } else {\n                    break;\n                }\n                {\n                    int _e104 = dx;\n                    int _e106 = dy;\n                    vec2 uv_4 = (suv + (vec2(float(_e104), float(_e106)) * texel));\n                    float _e111 = vis;\n                    float _e117 = textureLod(_group_0_binding_2_fs, vec3(uv_4, (lndc.z - 0.0012)), 0.0);\n                    vis = (_e111 + _e117);\n                }\n            }\n        }\n    }\n    float _e125 = vis;\n    return (_e125 / 9.0);\n}\n\nMaterialSample get_material(uint mat_id) {\n    uvec2 dims = uvec2(textureSize(_group_0_binding_1_fs, 0).xy);\n    int max_row = max((int(dims.y) - 1), 0);\n    int row = min(max(int(mat_id), 0), max_row);\n    vec4 base_color = texelFetch(_group_0_binding_1_fs, ivec2(0, row), 0);\n    vec4 pbr = texelFetch(_group_0_binding_1_fs, ivec2(1, row), 0);\n    vec4 tex = texelFetch(_group_0_binding_1_fs, ivec2(2, row), 0);\n    return MaterialSample(base_color, pbr, tex);\n}\n\nvec3 eval_pbr_rgb(vec3 world_pos_3, vec3 n_geom_2, vec3 fw_wp_1, uint mat_id_1, uint inst_flags_2, float site_fade) {\n    vec3 albedo = vec3(0.0);\n    float roughness_3 = 0.0;\n    float metallic = 0.0;\n    vec3 n_2 = vec3(0.0);\n    bool local_16 = false;\n    bool local_17 = false;\n    bool local_18 = false;\n    vec3 lo_lights = vec3(0.0);\n    bool local_19 = false;\n    bool local_20 = false;\n    uint li = 0u;\n    vec3 srgb = vec3(0.0);\n    bool local_21 = false;\n    bool local_22 = false;\n    MaterialSample _e6 = get_material(mat_id_1);\n    float style = _group_0_binding_0_fs.mode.x;\n    float _e14 = _group_0_binding_0_fs.mode.y;\n    bool is_presentation = (_e14 > 0.5);\n    vec4 _e19 = _group_0_binding_0_fs.cam_pos;\n    vec3 cam_vec = (_e19.xyz - world_pos_3);\n    float cam_dist_1 = length(cam_vec);\n    vec3 v_1 = (cam_vec / vec3(max(cam_dist_1, 1e-5)));\n    albedo = _e6.base_color.xyz;\n    roughness_3 = clamp(_e6.pbr.x, 0.05, 1.0);\n    metallic = clamp(_e6.pbr.y, 0.0, 1.0);\n    n_2 = n_geom_2;\n    uint raw_tex_id = ((style < 0.5) ? uint(max((_e6.tex.x + 0.5), 0.0)) : 0u);\n    if ((style > 0.5)) {\n        local_16 = (style < 1.5);\n    } else {\n        local_16 = false;\n    }\n    bool _e61 = local_16;\n    if (_e61) {\n        albedo = vec3(0.68, 0.65, 0.61);\n        roughness_3 = 0.9;\n        metallic = 0.0;\n    } else {\n        if ((style >= 1.5)) {\n            albedo = vec3(0.88, 0.9, 0.93);\n            roughness_3 = 0.95;\n            metallic = 0.0;\n        } else {\n            if ((raw_tex_id >= 1u)) {\n                local_17 = (raw_tex_id <= 7u);\n            } else {\n                local_17 = false;\n            }\n            bool _e83 = local_17;\n            if (_e83) {\n                vec3 _e86 = albedo;\n                float _e87 = roughness_3;\n                TriplanarSample _e88 = sample_triplanar(world_pos_3, fw_wp_1, n_geom_2, raw_tex_id, _e6.tex.y, _e86, _e87, cam_dist_1);\n                albedo = _e88.albedo;\n                roughness_3 = _e88.roughness;\n                n_2 = _e88.normal;\n            }\n        }\n    }\n    if (((inst_flags_2 & ENTITY_FLAG_PHASE_DEMOLISHED) != 0u)) {\n        local_18 = (style < 1.5);\n    } else {\n        local_18 = false;\n    }\n    bool _e101 = local_18;\n    if (_e101) {\n        vec3 _e102 = albedo;\n        albedo = mix(_e102, vec3(0.62, 0.36, 0.32), 0.45);\n    }\n    vec3 _e109 = n_2;\n    float ndv_2 = max(dot(_e109, v_1), 0.001);\n    vec4 _e115 = _group_0_binding_0_fs.sun_dir;\n    vec3 sun_dir_2 = normalize(_e115.xyz);\n    vec3 fill_dir = normalize(vec3(-(sun_dir_2.x), -(sun_dir_2.y), max(0.35, (sun_dir_2.z * 0.85))));\n    vec3 _e131 = albedo;\n    float _e132 = metallic;\n    vec3 f0_1 = mix(vec3(0.04), _e131, _e132);\n    vec3 _e134 = n_2;\n    float ndl_sun = max(dot(_e134, sun_dir_2), 0.0);\n    float ndl_geom = max(dot(n_geom_2, sun_dir_2), 0.0);\n    vec3 h_sun = normalize((sun_dir_2 + v_1));\n    vec3 _e143 = n_2;\n    float _e147 = roughness_3;\n    float _e148 = distribution_ggx(max(dot(_e143, h_sun), 0.0), _e147);\n    float _e149 = roughness_3;\n    float _e150 = geometry_smith(ndv_2, ndl_sun, _e149);\n    vec3 _e154 = fresnel_schlick(max(dot(h_sun, v_1), 0.0), f0_1);\n    vec3 spec_sun = (((_e148 * _e150) * _e154) / vec3(max(((4.0 * ndv_2) * max(ndl_sun, 0.001)), 0.0001)));\n    float _e169 = metallic;\n    vec3 kd_sun = ((vec3(1.0) - _e154) * (1.0 - _e169));\n    vec3 sun_radiance = vec3(1.28, 1.22, 1.12);\n    float _e177 = sample_shadow_pcf(world_pos_3, n_geom_2, ndl_geom);\n    float shadow = ((ndl_geom > 0.0) ? _e177 : 1.0);\n    vec3 _e182 = albedo;\n    vec3 lo_sun = (((((kd_sun * _e182) + (spec_sun * 0.35)) * sun_radiance) * ndl_sun) * shadow);\n    vec3 _e190 = n_2;\n    float ndl_fill = max(dot(_e190, fill_dir), 0.0);\n    vec3 h_fill = normalize((fill_dir + v_1));\n    vec3 _e196 = n_2;\n    float _e200 = roughness_3;\n    float _e201 = distribution_ggx(max(dot(_e196, h_fill), 0.0), _e200);\n    float _e202 = roughness_3;\n    float _e203 = geometry_smith(ndv_2, ndl_fill, _e202);\n    vec3 _e207 = fresnel_schlick(max(dot(h_fill, v_1), 0.0), f0_1);\n    vec3 spec_fill = (((_e201 * _e203) * _e207) / vec3(max(((4.0 * ndv_2) * max(ndl_fill, 0.001)), 0.0001)));\n    float _e222 = metallic;\n    vec3 kd_fill = ((vec3(1.0) - _e207) * (1.0 - _e222));\n    vec3 fill_radiance = vec3(0.3, 0.34, 0.42);\n    vec3 _e230 = albedo;\n    vec3 lo_fill = ((((kd_fill * _e230) + (spec_fill * 0.22)) * fill_radiance) * ndl_fill);\n    float _e243 = _group_0_binding_0_fs.light_info.x;\n    uint lcount = uint(max(_e243, 0.0));\n    if (is_presentation) {\n        local_19 = (style < 0.5);\n    } else {\n        local_19 = false;\n    }\n    bool _e252 = local_19;\n    if (_e252) {\n        local_20 = (lcount > 0u);\n    } else {\n        local_20 = false;\n    }\n    bool _e258 = local_20;\n    if (_e258) {\n        bool loop_init_3 = true;\n        while(true) {\n            if (!loop_init_3) {\n                uint _e349 = li;\n                li = (_e349 + 1u);\n            }\n            loop_init_3 = false;\n            uint _e261 = li;\n            if ((_e261 < lcount)) {\n            } else {\n                break;\n            }\n            {\n                uint _e265 = li;\n                vec4 lp = _group_0_binding_0_fs.point_lights[_e265];\n                vec3 to_l = (lp.xyz - world_pos_3);\n                float dist2_ = dot(to_l, to_l);\n                if ((dist2_ < (8.0 * 8.0))) {\n                    float dist = sqrt(max(dist2_, 0.0001));\n                    vec3 ldir = (to_l / vec3(dist));\n                    vec3 _e279 = n_2;\n                    float ndl_l = max(dot(_e279, ldir), 0.0);\n                    if ((ndl_l > 0.0)) {\n                        float dr = (dist / 8.0);\n                        float dr2_ = (dr * dr);\n                        float win = clamp((1.0 - (dr2_ * dr2_)), 0.0, 1.0);\n                        float atten = ((win * win) / (0.65 + (0.35 * dist2_)));\n                        vec3 h_l = normalize((ldir + v_1));\n                        vec3 _e301 = n_2;\n                        float _e305 = roughness_3;\n                        float _e306 = distribution_ggx(max(dot(_e301, h_l), 0.0), _e305);\n                        float _e307 = roughness_3;\n                        float _e308 = geometry_smith(ndv_2, ndl_l, _e307);\n                        vec3 _e312 = fresnel_schlick(max(dot(h_l, v_1), 0.0), f0_1);\n                        vec3 spec_l = (((_e306 * _e308) * _e312) / vec3(max(((4.0 * ndv_2) * max(ndl_l, 0.001)), 0.0001)));\n                        float _e327 = metallic;\n                        vec3 kd_l = ((vec3(1.0) - _e312) * (1.0 - _e327));\n                        vec3 lum_rad = (vec3(1.0, 0.84, 0.64) * ((1.15 * lp.w) * atten));\n                        vec3 _e340 = lo_lights;\n                        vec3 _e341 = albedo;\n                        lo_lights = (_e340 + ((((kd_l * _e341) + (spec_l * 0.2)) * lum_rad) * ndl_l));\n                    }\n                }\n            }\n        }\n    }\n    float _e353 = n_2.z;\n    float hemi_t = clamp(((0.5 * _e353) + 0.5), 0.0, 1.0);\n    vec3 hemi_light = mix(vec3(0.26, 0.24, 0.2), vec3(0.44, 0.49, 0.58), hemi_t);\n    vec3 _e370 = fresnel_schlick(ndv_2, f0_1);\n    float _e374 = metallic;\n    vec3 kd_env = ((vec3(1.0) - _e370) * (1.0 - _e374));\n    vec3 _e379 = n_2;\n    vec3 refl_dir = reflect(-(v_1), _e379);\n    vec3 _e381 = sky_color_linear(refl_dir, sun_dir_2);\n    float _e382 = roughness_3;\n    float refl_weight = (1.0 - (_e382 * 0.65));\n    vec3 _e387 = albedo;\n    vec3 _e390 = albedo;\n    float _e393 = metallic;\n    vec3 ambient = (((kd_env * _e387) * hemi_light) + (((_e370 * mix(_e381, (_e390 * 0.95), (_e393 * 0.55))) * refl_weight) * 0.65));\n    vec3 _e404 = lo_lights;\n    vec3 color = (((ambient + lo_sun) + lo_fill) + _e404);\n    vec3 _e406 = aces_filmic(color);\n    vec3 _e407 = linear_to_srgb(_e406);\n    srgb = _e407;\n    if ((style >= 1.5)) {\n        float flat_l = clamp(((0.76 + (0.14 * ndl_sun)) + (0.08 * hemi_t)), 0.72, 1.0);\n        vec3 _e426 = aces_filmic((vec3(0.88, 0.9, 0.93) * flat_l));\n        vec3 _e427 = linear_to_srgb(_e426);\n        srgb = _e427;\n    }\n    if (((inst_flags_2 & ENTITY_FLAG_SELECTED) != 0u)) {\n        local_21 = (style < 1.5);\n    } else {\n        local_21 = false;\n    }\n    bool _e437 = local_21;\n    if (_e437) {\n        vec3 _e438 = srgb;\n        srgb = mix(_e438, vec3(0.2, 0.55, 0.95), 0.18);\n    }\n    if ((site_fade > 0.0)) {\n        local_22 = (style < 1.5);\n    } else {\n        local_22 = false;\n    }\n    bool _e452 = local_22;\n    if (_e452) {\n        float _e457 = _group_0_binding_0_fs.mode.w;\n        vec3 _e458 = sky_color_srgb_dir(-(v_1), _e457, sun_dir_2);\n        vec3 _e459 = srgb;\n        srgb = mix(_e459, _e458, site_fade);\n    } else {\n        if ((site_fade > 0.0)) {\n            vec3 tech_bg = mix(vec3(0.94, 0.95, 0.97), vec3(0.88, 0.91, 0.95), clamp(((-(v_1.z) * 0.5) + 0.5), 0.0, 1.0));\n            vec3 _e481 = srgb;\n            srgb = mix(_e481, tech_bg, site_fade);\n        }\n    }\n    vec3 _e483 = srgb;\n    return _e483;\n}\n\nvoid main() {\n    VsOut in_2 = VsOut(gl_FragCoord, _vs2fs_location0, _vs2fs_location1, _vs2fs_location2, _vs2fs_location3, _vs2fs_location4, _vs2fs_location5);\n    vec3 fw_wp_2 = fwidth(in_2.world_pos);\n    clip_section_box(in_2.world_pos);\n    vec3 wn_g = normalize(in_2.world_n);\n    clip_site_skirt_unclipped(wn_g, in_2.inst_flags);\n    float _e9 = site_horizon_fade_factor(in_2.world_pos, wn_g, in_2.inst_flags);\n    if ((_e9 >= 0.999)) {\n        discard;\n    }\n    vec3 _e15 = eval_pbr_rgb(in_2.world_pos, wn_g, fw_wp_2, in_2.mat_id, in_2.inst_flags, _e9);\n    _fs2p_location0 = vec4(_e15, 1.0);\n    return;\n}\n\n",
        "fs_gbuffer": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct MaterialSample {\n    vec4 base_color;\n    vec4 pbr;\n    vec4 tex;\n};\nstruct VsIn {\n    vec3 pos;\n    vec3 norm;\n    uint mat_id;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n    uint id_val;\n    uint inst_flags;\n};\nstruct VsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n    vec3 world_n;\n    vec3 view_n;\n    uint id_val;\n    uint mat_id;\n    uint inst_flags;\n};\nstruct ProcSample {\n    vec3 albedo;\n    float roughness;\n    float height;\n    float bump_aa;\n};\nstruct TriplanarSample {\n    vec3 albedo;\n    float roughness;\n    vec3 normal;\n};\nstruct MrtOut {\n    vec4 color;\n    vec4 normal;\n    uvec4 id;\n};\nstruct GbufOut {\n    vec4 normal;\n    uvec4 id;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Fragment { FrameUniforms _group_0_binding_0_fs; };\n\nsmooth in vec3 _vs2fs_location0;\nsmooth in vec3 _vs2fs_location1;\nsmooth in vec3 _vs2fs_location2;\nflat in uint _vs2fs_location3;\nflat in uint _vs2fs_location4;\nflat in uint _vs2fs_location5;\nlayout(location = 0) out vec4 _fs2p_location0;\nlayout(location = 1) out uvec4 _fs2p_location1;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo_2 = (x * 12.92);\n    vec3 hi_2 = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi_2, lo_2, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvoid clip_section_box(vec3 wp) {\n    bool local_1 = false;\n    bool local_2 = false;\n    bool local_3 = false;\n    bool local_4 = false;\n    bool local_5 = false;\n    float _e4 = _group_0_binding_0_fs.box_min.w;\n    if ((_e4 > 0.5)) {\n        float _e12 = _group_0_binding_0_fs.box_min.x;\n        if (!((wp.x < (_e12 - 1e-5)))) {\n            float _e22 = _group_0_binding_0_fs.box_max.x;\n            local_1 = (wp.x > (_e22 + 1e-5));\n        } else {\n            local_1 = true;\n        }\n        bool _e26 = local_1;\n        if (!(_e26)) {\n            float _e34 = _group_0_binding_0_fs.box_min.y;\n            local_2 = (wp.y < (_e34 - 1e-5));\n        } else {\n            local_2 = true;\n        }\n        bool _e38 = local_2;\n        if (!(_e38)) {\n            float _e46 = _group_0_binding_0_fs.box_max.y;\n            local_3 = (wp.y > (_e46 + 1e-5));\n        } else {\n            local_3 = true;\n        }\n        bool _e50 = local_3;\n        if (!(_e50)) {\n            float _e58 = _group_0_binding_0_fs.box_min.z;\n            local_4 = (wp.z < (_e58 - 1e-5));\n        } else {\n            local_4 = true;\n        }\n        bool _e62 = local_4;\n        if (!(_e62)) {\n            float _e70 = _group_0_binding_0_fs.box_max.z;\n            local_5 = (wp.z > (_e70 + 1e-5));\n        } else {\n            local_5 = true;\n        }\n        bool _e74 = local_5;\n        if (_e74) {\n            discard;\n        } else {\n            return;\n        }\n    } else {\n        return;\n    }\n}\n\nvoid clip_site_skirt_unclipped(vec3 n_geom, uint inst_flags) {\n    bool local_6 = false;\n    bool local_7 = false;\n    if (((inst_flags & ENTITY_FLAG_SITE) != 0u)) {\n        float _e11 = _group_0_binding_0_fs.box_min.w;\n        local_6 = (_e11 < 0.5);\n    } else {\n        local_6 = false;\n    }\n    bool _e15 = local_6;\n    if (_e15) {\n        local_7 = (n_geom.z < 0.05);\n    } else {\n        local_7 = false;\n    }\n    bool _e22 = local_7;\n    if (_e22) {\n        discard;\n    } else {\n        return;\n    }\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_8 = false;\n    bool local_9 = false;\n    bool local_10 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_fs.box_min.w;\n        local_8 = (_e13 >= 0.5);\n    } else {\n        local_8 = true;\n    }\n    bool _e17 = local_8;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_fs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_fs.terrain_fade.z;\n        local_9 = (_e24 <= _e28);\n    } else {\n        local_9 = true;\n    }\n    bool _e31 = local_9;\n    if (!(_e31)) {\n        local_10 = (n_geom_1.z < 0.05);\n    } else {\n        local_10 = true;\n    }\n    bool _e39 = local_10;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_fs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_fs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_fs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nfloat hash12_(vec2 p) {\n    vec3 p3_ = vec3(0.0);\n    p3_ = fract((vec3(p.xyx) * 0.1031));\n    vec3 _e7 = p3_;\n    vec3 _e8 = p3_;\n    vec3 _e9 = p3_;\n    p3_ = (_e7 + vec3(dot(_e8, (_e9.yzx + vec3(33.33)))));\n    float _e18 = p3_.x;\n    float _e20 = p3_.y;\n    float _e23 = p3_.z;\n    return fract(((_e18 + _e20) * _e23));\n}\n\nvec2 hash22_(vec2 p_1) {\n    vec3 p3_1 = vec3(0.0);\n    p3_1 = fract((vec3(p_1.xyx) * vec3(0.1031, 0.103, 0.0973)));\n    vec3 _e10 = p3_1;\n    vec3 _e11 = p3_1;\n    vec3 _e12 = p3_1;\n    p3_1 = (_e10 + vec3(dot(_e11, (_e12.yzx + vec3(33.33)))));\n    vec3 _e20 = p3_1;\n    vec3 _e22 = p3_1;\n    vec3 _e25 = p3_1;\n    return fract(((_e20.xx + _e22.yz) * _e25.zy));\n}\n\nfloat value_noise(vec2 p_2) {\n    vec2 i_1 = floor(p_2);\n    vec2 f = fract(p_2);\n    vec2 s = ((f * f) * (vec2(3.0) - (2.0 * f)));\n    float _e10 = hash12_(i_1);\n    float _e15 = hash12_((i_1 + vec2(1.0, 0.0)));\n    float _e20 = hash12_((i_1 + vec2(0.0, 1.0)));\n    float _e25 = hash12_((i_1 + vec2(1.0, 1.0)));\n    return mix(mix(_e10, _e15, s.x), mix(_e20, _e25, s.x), s.y);\n}\n\nfloat aa_fade(vec2 fw, float lo, float hi) {\n    return (1.0 - smoothstep(lo, hi, max(fw.x, fw.y)));\n}\n\nfloat aa_seam(float d, float lo_1, float hi_1, float fw_1) {\n    float hw = (0.5 * max(fw_1, 0.0));\n    return (1.0 - smoothstep(max((lo_1 - hw), 0.0), (hi_1 + hw), d));\n}\n\nfloat value_noise_aa(vec2 p_3, vec2 fw_2) {\n    float _e4 = aa_fade(fw_2, 0.18, 0.58);\n    if ((_e4 <= 0.001)) {\n        return 0.5;\n    }\n    float _e8 = value_noise(p_3);\n    return mix(0.5, _e8, _e4);\n}\n\nfloat fbm3_aa(vec2 p_in, vec2 fw_in) {\n    vec2 p_4 = vec2(0.0);\n    vec2 fw_3 = vec2(0.0);\n    float v = 0.0;\n    float a = 0.5;\n    int i = 0;\n    p_4 = p_in;\n    fw_3 = fw_in;\n    bool loop_init = true;\n    while(true) {\n        if (!loop_init) {\n            int _e33 = i;\n            i = (_e33 + 1);\n        }\n        loop_init = false;\n        int _e10 = i;\n        if ((_e10 < 3)) {\n        } else {\n            break;\n        }\n        {\n            float _e13 = v;\n            float _e14 = a;\n            vec2 _e15 = p_4;\n            vec2 _e16 = fw_3;\n            float _e17 = value_noise_aa(_e15, _e16);\n            v = (_e13 + (_e14 * _e17));\n            vec2 _e20 = p_4;\n            p_4 = ((_e20 * 2.03) + vec2(17.1, 31.7));\n            vec2 _e27 = fw_3;\n            fw_3 = (_e27 * 2.03);\n            float _e30 = a;\n            a = (_e30 * 0.5);\n        }\n    }\n    float _e36 = v;\n    return _e36;\n}\n\nProcSample eval_procedural_2d(vec2 uv, vec2 fw_4, uint tex_id, vec3 base_col, float base_rough) {\n    if ((tex_id == 1u)) {\n        vec2 grid = vec2(4.0, 11.0);\n        vec2 cell_fw = (fw_4 * grid);\n        float _e13 = aa_fade(cell_fw, 0.14, 0.44);\n        float _e16 = aa_fade(cell_fw, 0.08, 0.28);\n        float row_f = floor((uv.y * grid.y));\n        float stagger = ((fract((row_f * 0.5)) > 0.25) ? 0.5 : 0.0);\n        vec2 bp = vec2(((uv.x * grid.x) + stagger), (uv.y * grid.y));\n        vec2 bid = floor(bp);\n        vec2 cell = fract(bp);\n        vec2 _e39 = hash22_(bid);\n        float _e44 = value_noise_aa((uv * 36.0), (fw_4 * 36.0));\n        float jitter = ((_e44 - 0.5) * 0.012);\n        float edge_u = (min(cell.x, (1.0 - cell.x)) + (jitter * 0.45));\n        float edge_v = (min(cell.y, (1.0 - cell.y)) + jitter);\n        float _e66 = aa_seam(edge_u, 0.022, 0.036, cell_fw.x);\n        float _e70 = aa_seam(edge_v, 0.065, 0.092, cell_fw.y);\n        float mortar = mix(0.205894, clamp(max(_e66, _e70), 0.0, 1.0), _e13);\n        float _e84 = fbm3_aa(((uv * 22.0) + (_e39 * 5.7)), (fw_4 * 22.0));\n        float val = (0.78 + (0.38 * _e39.x));\n        float warm = ((_e39.y - 0.5) * 0.18);\n        vec3 brick_mul = ((val * vec3((1.0 + warm), (1.0 - (warm * 0.35)), (1.0 - (warm * 0.65)))) * (0.88 + (0.24 * _e84)));\n        vec3 brick_col = mix((base_col * 0.97), (base_col * brick_mul), _e13);\n        vec3 mortar_base = vec3(0.42, 0.4, 0.36);\n        float _e124 = fbm3_aa((uv * 16.0), (fw_4 * 16.0));\n        vec3 mortar_col = mix(mortar_base, (mortar_base * (0.86 + (0.28 * _e124))), _e13);\n        float r_brick = mix(clamp((base_rough - 0.04), 0.45, 0.96), clamp(((base_rough - 0.04) + ((_e39.x - 0.5) * 0.1)), 0.45, 0.96), _e13);\n        return ProcSample(mix(brick_col, mortar_col, mortar), mix(r_brick, 0.96, mortar), ((1.0 - mortar) * (0.82 + (0.18 * _e84))), _e16);\n    }\n    if ((tex_id == 2u)) {\n        vec2 grid_1 = vec2(3.0, 5.0);\n        vec2 cell_fw_1 = (fw_4 * grid_1);\n        float _e167 = aa_fade(cell_fw_1, 0.14, 0.44);\n        float _e170 = aa_fade(cell_fw_1, 0.08, 0.28);\n        float row_f_1 = floor((uv.y * grid_1.y));\n        float stagger_1 = ((fract((row_f_1 * 0.5)) > 0.25) ? 0.5 : 0.0);\n        vec2 sp = vec2(((uv.x * grid_1.x) + stagger_1), (uv.y * grid_1.y));\n        vec2 sid = floor(sp);\n        vec2 cell_1 = fract(sp);\n        vec2 _e193 = hash22_(sid);\n        float _e202 = aa_seam(min(cell_1.x, (1.0 - cell_1.x)), 0.012, 0.026, cell_fw_1.x);\n        float _e207 = aa_seam(cell_1.y, 0.02, 0.055, cell_fw_1.y);\n        float seam = mix(0.074075, clamp(max(_e202, _e207), 0.0, 1.0), _e167);\n        float _e231 = fbm3_aa((vec2((uv.x * 9.0), (uv.y * 38.0)) + (_e193 * 11.3)), vec2((fw_4.x * 9.0), (fw_4.y * 38.0)));\n        float val_1 = (0.72 + (0.52 * _e193.x));\n        vec3 tint = vec3((0.96 + (_e193.y * 0.08)), (0.97 + (_e193.y * 0.04)), (1.0 + (_e193.y * 0.1)));\n        vec3 raw_col = (((base_col * val_1) * tint) * (0.84 + (0.3 * _e231)));\n        vec3 mean_col = (((base_col * 0.98) * vec3(1.0, 0.99, 1.05)) * 0.99);\n        vec3 col_1 = (mix(mean_col, raw_col, _e167) * (1.0 - (seam * 0.5)));\n        float h = (((0.28 + (0.62 * (1.0 - cell_1.y))) + (0.1 * _e231)) * (1.0 - (seam * 0.85)));\n        return ProcSample(col_1, clamp(((base_rough + ((((_e193.x - 0.5) * 0.24) + ((_e231 - 0.5) * 0.12)) * _e167)) + (seam * 0.22)), 0.3, 0.96), h, _e170);\n    }\n    if ((tex_id == 3u)) {\n        vec2 cell_fw_2 = vec2((fw_4.x * 0.5), (fw_4.y * 6.0));\n        float _e320 = aa_fade(cell_fw_2, 0.14, 0.44);\n        float _e323 = aa_fade(cell_fw_2, 0.08, 0.28);\n        float py = (uv.y * 6.0);\n        float row_f_2 = floor(py);\n        float cell_y = fract(py);\n        float _e330 = hash12_(vec2(row_f_2, 3.7));\n        float butt_shift = (_e330 * 3.0);\n        float px = ((uv.x * 0.5) + butt_shift);\n        float col_f = floor(px);\n        float cell_x = fract(px);\n        vec2 _e340 = hash22_(vec2(col_f, row_f_2));\n        float _e347 = aa_seam(min(cell_y, (1.0 - cell_y)), 0.018, 0.042, cell_fw_2.y);\n        float _e354 = aa_seam(min(cell_x, (1.0 - cell_x)), 0.004, 0.01, cell_fw_2.x);\n        float seam_1 = mix(0.07316, clamp(max(_e347, _e354), 0.0, 1.0), _e320);\n        float _e378 = fbm3_aa((vec2((uv.x * 3.2), (uv.y * 44.0)) + (_e340 * 19.3)), vec2((fw_4.x * 3.2), (fw_4.y * 44.0)));\n        float ring_aa = (1.0 - smoothstep(0.18, 0.52, cell_fw_2.y));\n        float rings = mix(0.5, (0.5 + (0.5 * sin((((py * 6.2) + (_e378 * 5.2)) + (_e340.y * 6.28318))))), ring_aa);\n        float _e418 = value_noise_aa((vec2((uv.x * 6.0), (uv.y * 120.0)) + (_e340 * 7.1)), vec2((fw_4.x * 6.0), (fw_4.y * 120.0)));\n        float grain = ((0.55 * rings) + (0.45 * _e418));\n        float delta = (grain - 0.5);\n        float tone = mix(0.94, (0.78 + (0.32 * _e340.x)), _e320);\n        vec3 warm_shift = vec3((1.0 + (delta * 0.24)), (1.0 + (delta * 0.07)), (1.0 - (delta * 0.18)));\n        return ProcSample((((base_col * tone) * warm_shift) * (1.0 - (seam_1 * 0.52))), clamp((((base_rough + (delta * 0.2)) + (((_e340.y - 0.5) * 0.1) * _e320)) + (seam_1 * 0.24)), 0.25, 0.96), ((0.76 + (0.24 * grain)) * (1.0 - (seam_1 * 0.9))), _e323);\n    }\n    if ((tex_id == 4u)) {\n        vec2 joint_fw = vec2(fw_4.x, (fw_4.y * 2.0));\n        float _e488 = aa_fade(joint_fw, 0.14, 0.46);\n        float _e491 = aa_fade(joint_fw, 0.08, 0.3);\n        float _e496 = fbm3_aa((uv * 2.1), (fw_4 * 2.1));\n        float _e501 = value_noise_aa((uv * 36.0), (fw_4 * 36.0));\n        float _e508 = value_noise_aa((uv * 88.0), (fw_4 * 88.0));\n        float speckle = ((_e501 * 0.62) + (_e508 * 0.38));\n        float _e522 = aa_seam(min(fract(uv.x), (1.0 - fract(uv.x))), 0.004, 0.011, joint_fw.x);\n        float _e537 = aa_seam(min(fract((uv.y * 2.0)), (1.0 - fract((uv.y * 2.0)))), 0.005, 0.014, joint_fw.y);\n        float joint = mix(0.033715, clamp(max(_e522, _e537), 0.0, 1.0), _e488);\n        float shade = (((0.8 + (0.34 * _e496)) * (0.9 + (0.2 * speckle))) * (1.0 - (joint * 0.16)));\n        return ProcSample((base_col * shade), clamp(((base_rough + ((_e496 - 0.5) * 0.16)) + ((speckle - 0.5) * 0.12)), 0.55, 0.98), ((((0.55 * _e496) + (0.35 * speckle)) + 0.1) - (joint * 0.3)), _e491);\n    }\n    if ((tex_id == 5u)) {\n        float _e589 = fbm3_aa((uv * 3.0), (fw_4 * 3.0));\n        float _e594 = value_noise_aa((uv * 44.0), (fw_4 * 44.0));\n        float _e599 = aa_fade((fw_4 * 3.0), 0.12, 0.42);\n        float shade_1 = ((0.93 + (0.08 * _e589)) + (0.05 * _e594));\n        return ProcSample((base_col * shade_1), clamp((base_rough + ((_e594 - 0.5) * 0.08)), 0.72, 0.98), ((0.45 * _e589) + (0.55 * _e594)), _e599);\n    }\n    if ((tex_id == 6u)) {\n        float _e628 = fbm3_aa((uv * 2.4), (fw_4 * 2.4));\n        float _e637 = fbm3_aa(((uv * 11.0) + vec2(5.2, 1.3)), (fw_4 * 11.0));\n        float _e642 = value_noise_aa((uv * 56.0), (fw_4 * 56.0));\n        float _e647 = aa_fade((fw_4 * 11.0), 0.12, 0.42);\n        vec3 bot = vec3((0.76 + (_e628 * 0.46)), (0.84 + (_e637 * 0.38)), (0.66 + (_e628 * 0.24)));\n        float micro = (0.8 + (0.38 * _e642));\n        return ProcSample(((base_col * bot) * micro), clamp((0.86 + ((1.0 - _e637) * 0.12)), 0.8, 0.99), ((0.35 * _e637) + (0.65 * _e642)), _e647);\n    }\n    vec2 grid_2 = vec2(2.0, 2.0);\n    vec2 cell_fw_3 = (fw_4 * grid_2);\n    float _e688 = aa_fade(cell_fw_3, 0.14, 0.44);\n    float _e691 = aa_fade(cell_fw_3, 0.08, 0.28);\n    vec2 tp = (uv * grid_2);\n    vec2 tid = floor(tp);\n    vec2 cell_2 = fract(tp);\n    vec2 _e695 = hash22_(tid);\n    float edge = min(min(cell_2.x, (1.0 - cell_2.x)), min(cell_2.y, (1.0 - cell_2.y)));\n    float _e712 = aa_seam(edge, 0.022, 0.036, max(cell_fw_3.x, cell_fw_3.y));\n    float grout = mix(0.112636, _e712, _e688);\n    float pillow = smoothstep(0.022, 0.09, edge);\n    float _e725 = value_noise_aa(((uv * 14.0) + (_e695 * 9.1)), (fw_4 * 14.0));\n    vec3 tile_raw = (((base_col * (0.86 + (0.28 * _e695.x))) * (0.93 + (0.14 * _e725))) * vec3((1.0 + ((_e695.y - 0.5) * 0.07)), 1.0, (1.0 - ((_e695.y - 0.5) * 0.07))));\n    vec3 tile_col = mix(base_col, tile_raw, _e688);\n    vec3 grout_base = vec3(0.44, 0.43, 0.41);\n    float _e763 = value_noise_aa((uv * 32.0), (fw_4 * 32.0));\n    vec3 grout_col = mix(grout_base, (grout_base * (0.9 + (0.2 * _e763))), _e688);\n    float r_tile = mix(clamp((base_rough - 0.14), 0.18, 0.9), clamp(((base_rough - 0.14) + ((_e695.x - 0.5) * 0.08)), 0.18, 0.9), _e688);\n    return ProcSample(mix(tile_col, grout_col, grout), mix(r_tile, 0.94, grout), ((0.75 + (0.25 * pillow)) * (1.0 - grout)), _e691);\n}\n\nTriplanarSample sample_triplanar(vec3 world_pos_1, vec3 fw_wp, vec3 n, uint tex_id_1, float tex_scale, vec3 base_col_1, float base_rough_1, float cam_dist) {\n    vec3 acc_col = vec3(0.0);\n    float acc_rough = 0.0;\n    vec3 acc_pert = vec3(0.0);\n    float scale = max(tex_scale, 0.05);\n    vec3 an = max(abs(n), vec3(1e-5));\n    vec3 p4_ = ((an * an) * (an * an));\n    vec3 w = (p4_ / vec3(max(((p4_.x + p4_.y) + p4_.z), 1e-5)));\n    float bump_gain = ((tex_id_1 == 1u) ? 1.45 : ((tex_id_1 == 2u) ? 1.15 : ((tex_id_1 == 3u) ? 0.85 : ((tex_id_1 == 4u) ? 0.75 : ((tex_id_1 == 5u) ? 0.32 : ((tex_id_1 == 6u) ? 0.95 : 1.1))))));\n    float detail_fade = (1.0 - smoothstep(18.0, 58.0, cam_dist));\n    if ((w.x > 0.01)) {\n        vec2 uv_1 = (vec2(world_pos_1.y, world_pos_1.z) / vec2(scale));\n        vec2 fw_5 = max((vec2(fw_wp.y, fw_wp.z) / vec2(scale)), vec2(1e-5));\n        ProcSample _e81 = eval_procedural_2d(uv_1, fw_5, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e85 = eval_procedural_2d((uv_1 + vec2(0.008, 0.0)), fw_5, tex_id_1, base_col_1, base_rough_1);\n        float sx = (_e85.height - _e81.height);\n        ProcSample _e92 = eval_procedural_2d((uv_1 + vec2(0.0, 0.008)), fw_5, tex_id_1, base_col_1, base_rough_1);\n        float sy = (_e92.height - _e81.height);\n        vec3 _e96 = acc_col;\n        acc_col = (_e96 + (_e81.albedo * w.x));\n        float _e101 = acc_rough;\n        acc_rough = (_e101 + (_e81.roughness * w.x));\n        vec3 _e106 = acc_pert;\n        acc_pert = (_e106 + (vec3(0.0, -(sx), -(sy)) * (w.x * _e81.bump_aa)));\n    }\n    if ((w.y > 0.01)) {\n        vec2 uv_2 = (vec2(world_pos_1.x, world_pos_1.z) / vec2(scale));\n        vec2 fw_6 = max((vec2(fw_wp.x, fw_wp.z) / vec2(scale)), vec2(1e-5));\n        ProcSample _e132 = eval_procedural_2d(uv_2, fw_6, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e136 = eval_procedural_2d((uv_2 + vec2(0.008, 0.0)), fw_6, tex_id_1, base_col_1, base_rough_1);\n        float sx_1 = (_e136.height - _e132.height);\n        ProcSample _e143 = eval_procedural_2d((uv_2 + vec2(0.0, 0.008)), fw_6, tex_id_1, base_col_1, base_rough_1);\n        float sy_1 = (_e143.height - _e132.height);\n        vec3 _e147 = acc_col;\n        acc_col = (_e147 + (_e132.albedo * w.y));\n        float _e152 = acc_rough;\n        acc_rough = (_e152 + (_e132.roughness * w.y));\n        vec3 _e157 = acc_pert;\n        acc_pert = (_e157 + (vec3(-(sx_1), 0.0, -(sy_1)) * (w.y * _e132.bump_aa)));\n    }\n    if ((w.z > 0.01)) {\n        vec2 uv_3 = (vec2(world_pos_1.x, world_pos_1.y) / vec2(scale));\n        vec2 fw_7 = max((vec2(fw_wp.x, fw_wp.y) / vec2(scale)), vec2(1e-5));\n        ProcSample _e183 = eval_procedural_2d(uv_3, fw_7, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e187 = eval_procedural_2d((uv_3 + vec2(0.008, 0.0)), fw_7, tex_id_1, base_col_1, base_rough_1);\n        float sx_2 = (_e187.height - _e183.height);\n        ProcSample _e194 = eval_procedural_2d((uv_3 + vec2(0.0, 0.008)), fw_7, tex_id_1, base_col_1, base_rough_1);\n        float sy_2 = (_e194.height - _e183.height);\n        vec3 _e198 = acc_col;\n        acc_col = (_e198 + (_e183.albedo * w.z));\n        float _e203 = acc_rough;\n        acc_rough = (_e203 + (_e183.roughness * w.z));\n        vec3 _e208 = acc_pert;\n        acc_pert = (_e208 + (vec3(-(sx_2), -(sy_2), 0.0) * (w.z * _e183.bump_aa)));\n    }\n    vec3 _e218 = acc_pert;\n    vec3 n_pert = normalize((n + (_e218 * (bump_gain * detail_fade))));\n    vec3 _e223 = acc_col;\n    float _e229 = acc_rough;\n    return TriplanarSample(clamp(_e223, vec3(0.0), vec3(1.0)), clamp(_e229, 0.05, 1.0), n_pert);\n}\n\nfloat distribution_ggx(float ndh, float roughness) {\n    float a_1 = max((roughness * roughness), 0.002);\n    float a2_ = (a_1 * a_1);\n    float denom = (((ndh * ndh) * (a2_ - 1.0)) + 1.0);\n    return (a2_ / max(((PI * denom) * denom), 1e-6));\n}\n\nfloat geometry_schlick_ggx(float ndv, float roughness_1) {\n    float r_1 = (roughness_1 + 1.0);\n    float k = ((r_1 * r_1) * 0.125);\n    return (ndv / max(((ndv * (1.0 - k)) + k), 1e-5));\n}\n\nfloat geometry_smith(float ndv_1, float ndl, float roughness_2) {\n    float _e3 = geometry_schlick_ggx(ndv_1, roughness_2);\n    float _e4 = geometry_schlick_ggx(ndl, roughness_2);\n    return (_e3 * _e4);\n}\n\nvec3 fresnel_schlick(float cos_theta, vec3 f0_) {\n    float t = clamp((1.0 - cos_theta), 0.0, 1.0);\n    float t2_ = (t * t);\n    return (f0_ + ((vec3(1.0) - f0_) * ((t2_ * t2_) * t)));\n}\n\nvoid main() {\n    VsOut in_3 = VsOut(gl_FragCoord, _vs2fs_location0, _vs2fs_location1, _vs2fs_location2, _vs2fs_location3, _vs2fs_location4, _vs2fs_location5);\n    GbufOut out_2 = GbufOut(vec4(0.0), uvec4(0u));\n    clip_section_box(in_3.world_pos);\n    vec3 wn_g = normalize(in_3.world_n);\n    clip_site_skirt_unclipped(wn_g, in_3.inst_flags);\n    float _e7 = site_horizon_fade_factor(in_3.world_pos, wn_g, in_3.inst_flags);\n    if ((_e7 >= 0.999)) {\n        discard;\n    }\n    uint id = ((_e7 > 0.65) ? 0u : in_3.id_val);\n    out_2.normal = vec4(((normalize(in_3.view_n) * 0.5) + vec3(0.5)), 1.0);\n    out_2.id = uvec4((id & 255u), ((id >> 8u) & 255u), ((id >> 16u) & 255u), 255u);\n    GbufOut _e39 = out_2;\n    _fs2p_location0 = _e39.normal;\n    _fs2p_location1 = _e39.id;\n    return;\n}\n\n",
        "fs_glass": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct MaterialSample {\n    vec4 base_color;\n    vec4 pbr;\n    vec4 tex;\n};\nstruct VsIn {\n    vec3 pos;\n    vec3 norm;\n    uint mat_id;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n    uint id_val;\n    uint inst_flags;\n};\nstruct VsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n    vec3 world_n;\n    vec3 view_n;\n    uint id_val;\n    uint mat_id;\n    uint inst_flags;\n};\nstruct ProcSample {\n    vec3 albedo;\n    float roughness;\n    float height;\n    float bump_aa;\n};\nstruct TriplanarSample {\n    vec3 albedo;\n    float roughness;\n    vec3 normal;\n};\nstruct MrtOut {\n    vec4 color;\n    vec4 normal;\n    uvec4 id;\n};\nstruct GbufOut {\n    vec4 normal;\n    uvec4 id;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Fragment { FrameUniforms _group_0_binding_0_fs; };\n\nuniform highp sampler2D _group_0_binding_1_fs;\n\nsmooth in vec3 _vs2fs_location0;\nsmooth in vec3 _vs2fs_location1;\nsmooth in vec3 _vs2fs_location2;\nflat in uint _vs2fs_location3;\nflat in uint _vs2fs_location4;\nflat in uint _vs2fs_location5;\nlayout(location = 0) out vec4 _fs2p_location0;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo_2 = (x * 12.92);\n    vec3 hi_2 = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi_2, lo_2, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvoid clip_section_box(vec3 wp) {\n    bool local_1 = false;\n    bool local_2 = false;\n    bool local_3 = false;\n    bool local_4 = false;\n    bool local_5 = false;\n    float _e4 = _group_0_binding_0_fs.box_min.w;\n    if ((_e4 > 0.5)) {\n        float _e12 = _group_0_binding_0_fs.box_min.x;\n        if (!((wp.x < (_e12 - 1e-5)))) {\n            float _e22 = _group_0_binding_0_fs.box_max.x;\n            local_1 = (wp.x > (_e22 + 1e-5));\n        } else {\n            local_1 = true;\n        }\n        bool _e26 = local_1;\n        if (!(_e26)) {\n            float _e34 = _group_0_binding_0_fs.box_min.y;\n            local_2 = (wp.y < (_e34 - 1e-5));\n        } else {\n            local_2 = true;\n        }\n        bool _e38 = local_2;\n        if (!(_e38)) {\n            float _e46 = _group_0_binding_0_fs.box_max.y;\n            local_3 = (wp.y > (_e46 + 1e-5));\n        } else {\n            local_3 = true;\n        }\n        bool _e50 = local_3;\n        if (!(_e50)) {\n            float _e58 = _group_0_binding_0_fs.box_min.z;\n            local_4 = (wp.z < (_e58 - 1e-5));\n        } else {\n            local_4 = true;\n        }\n        bool _e62 = local_4;\n        if (!(_e62)) {\n            float _e70 = _group_0_binding_0_fs.box_max.z;\n            local_5 = (wp.z > (_e70 + 1e-5));\n        } else {\n            local_5 = true;\n        }\n        bool _e74 = local_5;\n        if (_e74) {\n            discard;\n        } else {\n            return;\n        }\n    } else {\n        return;\n    }\n}\n\nvoid clip_site_skirt_unclipped(vec3 n_geom, uint inst_flags) {\n    bool local_6 = false;\n    bool local_7 = false;\n    if (((inst_flags & ENTITY_FLAG_SITE) != 0u)) {\n        float _e11 = _group_0_binding_0_fs.box_min.w;\n        local_6 = (_e11 < 0.5);\n    } else {\n        local_6 = false;\n    }\n    bool _e15 = local_6;\n    if (_e15) {\n        local_7 = (n_geom.z < 0.05);\n    } else {\n        local_7 = false;\n    }\n    bool _e22 = local_7;\n    if (_e22) {\n        discard;\n    } else {\n        return;\n    }\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_8 = false;\n    bool local_9 = false;\n    bool local_10 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_fs.box_min.w;\n        local_8 = (_e13 >= 0.5);\n    } else {\n        local_8 = true;\n    }\n    bool _e17 = local_8;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_fs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_fs.terrain_fade.z;\n        local_9 = (_e24 <= _e28);\n    } else {\n        local_9 = true;\n    }\n    bool _e31 = local_9;\n    if (!(_e31)) {\n        local_10 = (n_geom_1.z < 0.05);\n    } else {\n        local_10 = true;\n    }\n    bool _e39 = local_10;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_fs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_fs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_fs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nfloat hash12_(vec2 p) {\n    vec3 p3_ = vec3(0.0);\n    p3_ = fract((vec3(p.xyx) * 0.1031));\n    vec3 _e7 = p3_;\n    vec3 _e8 = p3_;\n    vec3 _e9 = p3_;\n    p3_ = (_e7 + vec3(dot(_e8, (_e9.yzx + vec3(33.33)))));\n    float _e18 = p3_.x;\n    float _e20 = p3_.y;\n    float _e23 = p3_.z;\n    return fract(((_e18 + _e20) * _e23));\n}\n\nvec2 hash22_(vec2 p_1) {\n    vec3 p3_1 = vec3(0.0);\n    p3_1 = fract((vec3(p_1.xyx) * vec3(0.1031, 0.103, 0.0973)));\n    vec3 _e10 = p3_1;\n    vec3 _e11 = p3_1;\n    vec3 _e12 = p3_1;\n    p3_1 = (_e10 + vec3(dot(_e11, (_e12.yzx + vec3(33.33)))));\n    vec3 _e20 = p3_1;\n    vec3 _e22 = p3_1;\n    vec3 _e25 = p3_1;\n    return fract(((_e20.xx + _e22.yz) * _e25.zy));\n}\n\nfloat value_noise(vec2 p_2) {\n    vec2 i_1 = floor(p_2);\n    vec2 f = fract(p_2);\n    vec2 s = ((f * f) * (vec2(3.0) - (2.0 * f)));\n    float _e10 = hash12_(i_1);\n    float _e15 = hash12_((i_1 + vec2(1.0, 0.0)));\n    float _e20 = hash12_((i_1 + vec2(0.0, 1.0)));\n    float _e25 = hash12_((i_1 + vec2(1.0, 1.0)));\n    return mix(mix(_e10, _e15, s.x), mix(_e20, _e25, s.x), s.y);\n}\n\nfloat aa_fade(vec2 fw, float lo, float hi) {\n    return (1.0 - smoothstep(lo, hi, max(fw.x, fw.y)));\n}\n\nfloat aa_seam(float d, float lo_1, float hi_1, float fw_1) {\n    float hw = (0.5 * max(fw_1, 0.0));\n    return (1.0 - smoothstep(max((lo_1 - hw), 0.0), (hi_1 + hw), d));\n}\n\nfloat value_noise_aa(vec2 p_3, vec2 fw_2) {\n    float _e4 = aa_fade(fw_2, 0.18, 0.58);\n    if ((_e4 <= 0.001)) {\n        return 0.5;\n    }\n    float _e8 = value_noise(p_3);\n    return mix(0.5, _e8, _e4);\n}\n\nfloat fbm3_aa(vec2 p_in, vec2 fw_in) {\n    vec2 p_4 = vec2(0.0);\n    vec2 fw_3 = vec2(0.0);\n    float v = 0.0;\n    float a = 0.5;\n    int i = 0;\n    p_4 = p_in;\n    fw_3 = fw_in;\n    bool loop_init = true;\n    while(true) {\n        if (!loop_init) {\n            int _e33 = i;\n            i = (_e33 + 1);\n        }\n        loop_init = false;\n        int _e10 = i;\n        if ((_e10 < 3)) {\n        } else {\n            break;\n        }\n        {\n            float _e13 = v;\n            float _e14 = a;\n            vec2 _e15 = p_4;\n            vec2 _e16 = fw_3;\n            float _e17 = value_noise_aa(_e15, _e16);\n            v = (_e13 + (_e14 * _e17));\n            vec2 _e20 = p_4;\n            p_4 = ((_e20 * 2.03) + vec2(17.1, 31.7));\n            vec2 _e27 = fw_3;\n            fw_3 = (_e27 * 2.03);\n            float _e30 = a;\n            a = (_e30 * 0.5);\n        }\n    }\n    float _e36 = v;\n    return _e36;\n}\n\nProcSample eval_procedural_2d(vec2 uv, vec2 fw_4, uint tex_id, vec3 base_col, float base_rough) {\n    if ((tex_id == 1u)) {\n        vec2 grid = vec2(4.0, 11.0);\n        vec2 cell_fw = (fw_4 * grid);\n        float _e13 = aa_fade(cell_fw, 0.14, 0.44);\n        float _e16 = aa_fade(cell_fw, 0.08, 0.28);\n        float row_f = floor((uv.y * grid.y));\n        float stagger = ((fract((row_f * 0.5)) > 0.25) ? 0.5 : 0.0);\n        vec2 bp = vec2(((uv.x * grid.x) + stagger), (uv.y * grid.y));\n        vec2 bid = floor(bp);\n        vec2 cell = fract(bp);\n        vec2 _e39 = hash22_(bid);\n        float _e44 = value_noise_aa((uv * 36.0), (fw_4 * 36.0));\n        float jitter = ((_e44 - 0.5) * 0.012);\n        float edge_u = (min(cell.x, (1.0 - cell.x)) + (jitter * 0.45));\n        float edge_v = (min(cell.y, (1.0 - cell.y)) + jitter);\n        float _e66 = aa_seam(edge_u, 0.022, 0.036, cell_fw.x);\n        float _e70 = aa_seam(edge_v, 0.065, 0.092, cell_fw.y);\n        float mortar = mix(0.205894, clamp(max(_e66, _e70), 0.0, 1.0), _e13);\n        float _e84 = fbm3_aa(((uv * 22.0) + (_e39 * 5.7)), (fw_4 * 22.0));\n        float val = (0.78 + (0.38 * _e39.x));\n        float warm = ((_e39.y - 0.5) * 0.18);\n        vec3 brick_mul = ((val * vec3((1.0 + warm), (1.0 - (warm * 0.35)), (1.0 - (warm * 0.65)))) * (0.88 + (0.24 * _e84)));\n        vec3 brick_col = mix((base_col * 0.97), (base_col * brick_mul), _e13);\n        vec3 mortar_base = vec3(0.42, 0.4, 0.36);\n        float _e124 = fbm3_aa((uv * 16.0), (fw_4 * 16.0));\n        vec3 mortar_col = mix(mortar_base, (mortar_base * (0.86 + (0.28 * _e124))), _e13);\n        float r_brick = mix(clamp((base_rough - 0.04), 0.45, 0.96), clamp(((base_rough - 0.04) + ((_e39.x - 0.5) * 0.1)), 0.45, 0.96), _e13);\n        return ProcSample(mix(brick_col, mortar_col, mortar), mix(r_brick, 0.96, mortar), ((1.0 - mortar) * (0.82 + (0.18 * _e84))), _e16);\n    }\n    if ((tex_id == 2u)) {\n        vec2 grid_1 = vec2(3.0, 5.0);\n        vec2 cell_fw_1 = (fw_4 * grid_1);\n        float _e167 = aa_fade(cell_fw_1, 0.14, 0.44);\n        float _e170 = aa_fade(cell_fw_1, 0.08, 0.28);\n        float row_f_1 = floor((uv.y * grid_1.y));\n        float stagger_1 = ((fract((row_f_1 * 0.5)) > 0.25) ? 0.5 : 0.0);\n        vec2 sp = vec2(((uv.x * grid_1.x) + stagger_1), (uv.y * grid_1.y));\n        vec2 sid = floor(sp);\n        vec2 cell_1 = fract(sp);\n        vec2 _e193 = hash22_(sid);\n        float _e202 = aa_seam(min(cell_1.x, (1.0 - cell_1.x)), 0.012, 0.026, cell_fw_1.x);\n        float _e207 = aa_seam(cell_1.y, 0.02, 0.055, cell_fw_1.y);\n        float seam = mix(0.074075, clamp(max(_e202, _e207), 0.0, 1.0), _e167);\n        float _e231 = fbm3_aa((vec2((uv.x * 9.0), (uv.y * 38.0)) + (_e193 * 11.3)), vec2((fw_4.x * 9.0), (fw_4.y * 38.0)));\n        float val_1 = (0.72 + (0.52 * _e193.x));\n        vec3 tint = vec3((0.96 + (_e193.y * 0.08)), (0.97 + (_e193.y * 0.04)), (1.0 + (_e193.y * 0.1)));\n        vec3 raw_col = (((base_col * val_1) * tint) * (0.84 + (0.3 * _e231)));\n        vec3 mean_col = (((base_col * 0.98) * vec3(1.0, 0.99, 1.05)) * 0.99);\n        vec3 col_1 = (mix(mean_col, raw_col, _e167) * (1.0 - (seam * 0.5)));\n        float h = (((0.28 + (0.62 * (1.0 - cell_1.y))) + (0.1 * _e231)) * (1.0 - (seam * 0.85)));\n        return ProcSample(col_1, clamp(((base_rough + ((((_e193.x - 0.5) * 0.24) + ((_e231 - 0.5) * 0.12)) * _e167)) + (seam * 0.22)), 0.3, 0.96), h, _e170);\n    }\n    if ((tex_id == 3u)) {\n        vec2 cell_fw_2 = vec2((fw_4.x * 0.5), (fw_4.y * 6.0));\n        float _e320 = aa_fade(cell_fw_2, 0.14, 0.44);\n        float _e323 = aa_fade(cell_fw_2, 0.08, 0.28);\n        float py = (uv.y * 6.0);\n        float row_f_2 = floor(py);\n        float cell_y = fract(py);\n        float _e330 = hash12_(vec2(row_f_2, 3.7));\n        float butt_shift = (_e330 * 3.0);\n        float px = ((uv.x * 0.5) + butt_shift);\n        float col_f = floor(px);\n        float cell_x = fract(px);\n        vec2 _e340 = hash22_(vec2(col_f, row_f_2));\n        float _e347 = aa_seam(min(cell_y, (1.0 - cell_y)), 0.018, 0.042, cell_fw_2.y);\n        float _e354 = aa_seam(min(cell_x, (1.0 - cell_x)), 0.004, 0.01, cell_fw_2.x);\n        float seam_1 = mix(0.07316, clamp(max(_e347, _e354), 0.0, 1.0), _e320);\n        float _e378 = fbm3_aa((vec2((uv.x * 3.2), (uv.y * 44.0)) + (_e340 * 19.3)), vec2((fw_4.x * 3.2), (fw_4.y * 44.0)));\n        float ring_aa = (1.0 - smoothstep(0.18, 0.52, cell_fw_2.y));\n        float rings = mix(0.5, (0.5 + (0.5 * sin((((py * 6.2) + (_e378 * 5.2)) + (_e340.y * 6.28318))))), ring_aa);\n        float _e418 = value_noise_aa((vec2((uv.x * 6.0), (uv.y * 120.0)) + (_e340 * 7.1)), vec2((fw_4.x * 6.0), (fw_4.y * 120.0)));\n        float grain = ((0.55 * rings) + (0.45 * _e418));\n        float delta = (grain - 0.5);\n        float tone = mix(0.94, (0.78 + (0.32 * _e340.x)), _e320);\n        vec3 warm_shift = vec3((1.0 + (delta * 0.24)), (1.0 + (delta * 0.07)), (1.0 - (delta * 0.18)));\n        return ProcSample((((base_col * tone) * warm_shift) * (1.0 - (seam_1 * 0.52))), clamp((((base_rough + (delta * 0.2)) + (((_e340.y - 0.5) * 0.1) * _e320)) + (seam_1 * 0.24)), 0.25, 0.96), ((0.76 + (0.24 * grain)) * (1.0 - (seam_1 * 0.9))), _e323);\n    }\n    if ((tex_id == 4u)) {\n        vec2 joint_fw = vec2(fw_4.x, (fw_4.y * 2.0));\n        float _e488 = aa_fade(joint_fw, 0.14, 0.46);\n        float _e491 = aa_fade(joint_fw, 0.08, 0.3);\n        float _e496 = fbm3_aa((uv * 2.1), (fw_4 * 2.1));\n        float _e501 = value_noise_aa((uv * 36.0), (fw_4 * 36.0));\n        float _e508 = value_noise_aa((uv * 88.0), (fw_4 * 88.0));\n        float speckle = ((_e501 * 0.62) + (_e508 * 0.38));\n        float _e522 = aa_seam(min(fract(uv.x), (1.0 - fract(uv.x))), 0.004, 0.011, joint_fw.x);\n        float _e537 = aa_seam(min(fract((uv.y * 2.0)), (1.0 - fract((uv.y * 2.0)))), 0.005, 0.014, joint_fw.y);\n        float joint = mix(0.033715, clamp(max(_e522, _e537), 0.0, 1.0), _e488);\n        float shade = (((0.8 + (0.34 * _e496)) * (0.9 + (0.2 * speckle))) * (1.0 - (joint * 0.16)));\n        return ProcSample((base_col * shade), clamp(((base_rough + ((_e496 - 0.5) * 0.16)) + ((speckle - 0.5) * 0.12)), 0.55, 0.98), ((((0.55 * _e496) + (0.35 * speckle)) + 0.1) - (joint * 0.3)), _e491);\n    }\n    if ((tex_id == 5u)) {\n        float _e589 = fbm3_aa((uv * 3.0), (fw_4 * 3.0));\n        float _e594 = value_noise_aa((uv * 44.0), (fw_4 * 44.0));\n        float _e599 = aa_fade((fw_4 * 3.0), 0.12, 0.42);\n        float shade_1 = ((0.93 + (0.08 * _e589)) + (0.05 * _e594));\n        return ProcSample((base_col * shade_1), clamp((base_rough + ((_e594 - 0.5) * 0.08)), 0.72, 0.98), ((0.45 * _e589) + (0.55 * _e594)), _e599);\n    }\n    if ((tex_id == 6u)) {\n        float _e628 = fbm3_aa((uv * 2.4), (fw_4 * 2.4));\n        float _e637 = fbm3_aa(((uv * 11.0) + vec2(5.2, 1.3)), (fw_4 * 11.0));\n        float _e642 = value_noise_aa((uv * 56.0), (fw_4 * 56.0));\n        float _e647 = aa_fade((fw_4 * 11.0), 0.12, 0.42);\n        vec3 bot = vec3((0.76 + (_e628 * 0.46)), (0.84 + (_e637 * 0.38)), (0.66 + (_e628 * 0.24)));\n        float micro = (0.8 + (0.38 * _e642));\n        return ProcSample(((base_col * bot) * micro), clamp((0.86 + ((1.0 - _e637) * 0.12)), 0.8, 0.99), ((0.35 * _e637) + (0.65 * _e642)), _e647);\n    }\n    vec2 grid_2 = vec2(2.0, 2.0);\n    vec2 cell_fw_3 = (fw_4 * grid_2);\n    float _e688 = aa_fade(cell_fw_3, 0.14, 0.44);\n    float _e691 = aa_fade(cell_fw_3, 0.08, 0.28);\n    vec2 tp = (uv * grid_2);\n    vec2 tid = floor(tp);\n    vec2 cell_2 = fract(tp);\n    vec2 _e695 = hash22_(tid);\n    float edge = min(min(cell_2.x, (1.0 - cell_2.x)), min(cell_2.y, (1.0 - cell_2.y)));\n    float _e712 = aa_seam(edge, 0.022, 0.036, max(cell_fw_3.x, cell_fw_3.y));\n    float grout = mix(0.112636, _e712, _e688);\n    float pillow = smoothstep(0.022, 0.09, edge);\n    float _e725 = value_noise_aa(((uv * 14.0) + (_e695 * 9.1)), (fw_4 * 14.0));\n    vec3 tile_raw = (((base_col * (0.86 + (0.28 * _e695.x))) * (0.93 + (0.14 * _e725))) * vec3((1.0 + ((_e695.y - 0.5) * 0.07)), 1.0, (1.0 - ((_e695.y - 0.5) * 0.07))));\n    vec3 tile_col = mix(base_col, tile_raw, _e688);\n    vec3 grout_base = vec3(0.44, 0.43, 0.41);\n    float _e763 = value_noise_aa((uv * 32.0), (fw_4 * 32.0));\n    vec3 grout_col = mix(grout_base, (grout_base * (0.9 + (0.2 * _e763))), _e688);\n    float r_tile = mix(clamp((base_rough - 0.14), 0.18, 0.9), clamp(((base_rough - 0.14) + ((_e695.x - 0.5) * 0.08)), 0.18, 0.9), _e688);\n    return ProcSample(mix(tile_col, grout_col, grout), mix(r_tile, 0.94, grout), ((0.75 + (0.25 * pillow)) * (1.0 - grout)), _e691);\n}\n\nTriplanarSample sample_triplanar(vec3 world_pos_1, vec3 fw_wp, vec3 n, uint tex_id_1, float tex_scale, vec3 base_col_1, float base_rough_1, float cam_dist) {\n    vec3 acc_col = vec3(0.0);\n    float acc_rough = 0.0;\n    vec3 acc_pert = vec3(0.0);\n    float scale = max(tex_scale, 0.05);\n    vec3 an = max(abs(n), vec3(1e-5));\n    vec3 p4_ = ((an * an) * (an * an));\n    vec3 w = (p4_ / vec3(max(((p4_.x + p4_.y) + p4_.z), 1e-5)));\n    float bump_gain = ((tex_id_1 == 1u) ? 1.45 : ((tex_id_1 == 2u) ? 1.15 : ((tex_id_1 == 3u) ? 0.85 : ((tex_id_1 == 4u) ? 0.75 : ((tex_id_1 == 5u) ? 0.32 : ((tex_id_1 == 6u) ? 0.95 : 1.1))))));\n    float detail_fade = (1.0 - smoothstep(18.0, 58.0, cam_dist));\n    if ((w.x > 0.01)) {\n        vec2 uv_1 = (vec2(world_pos_1.y, world_pos_1.z) / vec2(scale));\n        vec2 fw_5 = max((vec2(fw_wp.y, fw_wp.z) / vec2(scale)), vec2(1e-5));\n        ProcSample _e81 = eval_procedural_2d(uv_1, fw_5, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e85 = eval_procedural_2d((uv_1 + vec2(0.008, 0.0)), fw_5, tex_id_1, base_col_1, base_rough_1);\n        float sx = (_e85.height - _e81.height);\n        ProcSample _e92 = eval_procedural_2d((uv_1 + vec2(0.0, 0.008)), fw_5, tex_id_1, base_col_1, base_rough_1);\n        float sy = (_e92.height - _e81.height);\n        vec3 _e96 = acc_col;\n        acc_col = (_e96 + (_e81.albedo * w.x));\n        float _e101 = acc_rough;\n        acc_rough = (_e101 + (_e81.roughness * w.x));\n        vec3 _e106 = acc_pert;\n        acc_pert = (_e106 + (vec3(0.0, -(sx), -(sy)) * (w.x * _e81.bump_aa)));\n    }\n    if ((w.y > 0.01)) {\n        vec2 uv_2 = (vec2(world_pos_1.x, world_pos_1.z) / vec2(scale));\n        vec2 fw_6 = max((vec2(fw_wp.x, fw_wp.z) / vec2(scale)), vec2(1e-5));\n        ProcSample _e132 = eval_procedural_2d(uv_2, fw_6, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e136 = eval_procedural_2d((uv_2 + vec2(0.008, 0.0)), fw_6, tex_id_1, base_col_1, base_rough_1);\n        float sx_1 = (_e136.height - _e132.height);\n        ProcSample _e143 = eval_procedural_2d((uv_2 + vec2(0.0, 0.008)), fw_6, tex_id_1, base_col_1, base_rough_1);\n        float sy_1 = (_e143.height - _e132.height);\n        vec3 _e147 = acc_col;\n        acc_col = (_e147 + (_e132.albedo * w.y));\n        float _e152 = acc_rough;\n        acc_rough = (_e152 + (_e132.roughness * w.y));\n        vec3 _e157 = acc_pert;\n        acc_pert = (_e157 + (vec3(-(sx_1), 0.0, -(sy_1)) * (w.y * _e132.bump_aa)));\n    }\n    if ((w.z > 0.01)) {\n        vec2 uv_3 = (vec2(world_pos_1.x, world_pos_1.y) / vec2(scale));\n        vec2 fw_7 = max((vec2(fw_wp.x, fw_wp.y) / vec2(scale)), vec2(1e-5));\n        ProcSample _e183 = eval_procedural_2d(uv_3, fw_7, tex_id_1, base_col_1, base_rough_1);\n        ProcSample _e187 = eval_procedural_2d((uv_3 + vec2(0.008, 0.0)), fw_7, tex_id_1, base_col_1, base_rough_1);\n        float sx_2 = (_e187.height - _e183.height);\n        ProcSample _e194 = eval_procedural_2d((uv_3 + vec2(0.0, 0.008)), fw_7, tex_id_1, base_col_1, base_rough_1);\n        float sy_2 = (_e194.height - _e183.height);\n        vec3 _e198 = acc_col;\n        acc_col = (_e198 + (_e183.albedo * w.z));\n        float _e203 = acc_rough;\n        acc_rough = (_e203 + (_e183.roughness * w.z));\n        vec3 _e208 = acc_pert;\n        acc_pert = (_e208 + (vec3(-(sx_2), -(sy_2), 0.0) * (w.z * _e183.bump_aa)));\n    }\n    vec3 _e218 = acc_pert;\n    vec3 n_pert = normalize((n + (_e218 * (bump_gain * detail_fade))));\n    vec3 _e223 = acc_col;\n    float _e229 = acc_rough;\n    return TriplanarSample(clamp(_e223, vec3(0.0), vec3(1.0)), clamp(_e229, 0.05, 1.0), n_pert);\n}\n\nfloat distribution_ggx(float ndh, float roughness) {\n    float a_1 = max((roughness * roughness), 0.002);\n    float a2_ = (a_1 * a_1);\n    float denom = (((ndh * ndh) * (a2_ - 1.0)) + 1.0);\n    return (a2_ / max(((PI * denom) * denom), 1e-6));\n}\n\nfloat geometry_schlick_ggx(float ndv, float roughness_1) {\n    float r_1 = (roughness_1 + 1.0);\n    float k = ((r_1 * r_1) * 0.125);\n    return (ndv / max(((ndv * (1.0 - k)) + k), 1e-5));\n}\n\nfloat geometry_smith(float ndv_1, float ndl, float roughness_2) {\n    float _e3 = geometry_schlick_ggx(ndv_1, roughness_2);\n    float _e4 = geometry_schlick_ggx(ndl, roughness_2);\n    return (_e3 * _e4);\n}\n\nvec3 fresnel_schlick(float cos_theta, vec3 f0_) {\n    float t = clamp((1.0 - cos_theta), 0.0, 1.0);\n    float t2_ = (t * t);\n    return (f0_ + ((vec3(1.0) - f0_) * ((t2_ * t2_) * t)));\n}\n\nMaterialSample get_material(uint mat_id) {\n    uvec2 dims = uvec2(textureSize(_group_0_binding_1_fs, 0).xy);\n    int max_row = max((int(dims.y) - 1), 0);\n    int row = min(max(int(mat_id), 0), max_row);\n    vec4 base_color = texelFetch(_group_0_binding_1_fs, ivec2(0, row), 0);\n    vec4 pbr = texelFetch(_group_0_binding_1_fs, ivec2(1, row), 0);\n    vec4 tex = texelFetch(_group_0_binding_1_fs, ivec2(2, row), 0);\n    return MaterialSample(base_color, pbr, tex);\n}\n\nvoid main() {\n    VsOut in_4 = VsOut(gl_FragCoord, _vs2fs_location0, _vs2fs_location1, _vs2fs_location2, _vs2fs_location3, _vs2fs_location4, _vs2fs_location5);\n    bool front = gl_FrontFacing;\n    vec3 col = vec3(0.0);\n    float alpha = 0.0;\n    bool local = false;\n    clip_section_box(in_4.world_pos);\n    MaterialSample _e4 = get_material(in_4.mat_id);\n    vec3 n_3 = (front ? normalize(in_4.world_n) : -(normalize(in_4.world_n)));\n    vec4 _e13 = _group_0_binding_0_fs.cam_pos;\n    vec3 v_1 = normalize((_e13.xyz - in_4.world_pos));\n    float ndv_2 = max(dot(n_3, v_1), 0.001);\n    vec4 _e23 = _group_0_binding_0_fs.sun_dir;\n    vec3 sun_dir_2 = normalize(_e23.xyz);\n    vec3 h_1 = normalize((sun_dir_2 + v_1));\n    float roughness_4 = clamp(_e4.pbr.x, 0.04, 0.6);\n    float transmission = clamp(_e4.pbr.z, 0.0, 1.0);\n    float f_1 = (0.04 + (0.96 * pow((1.0 - ndv_2), 5.0)));\n    vec3 _e48 = sky_color_linear(reflect(-(v_1), n_3), sun_dir_2);\n    float _e52 = distribution_ggx(max(dot(n_3, h_1), 0.0), roughness_4);\n    float spec = (_e52 * 0.25);\n    vec3 tint_1 = _e4.base_color.xyz;\n    col = (mix((tint_1 * 0.85), _e48, (0.35 + (f_1 * 0.55))) + (vec3(1.0, 0.98, 0.94) * spec));\n    alpha = clamp((((1.0 - (transmission * 0.82)) * _e4.base_color.w) + (f_1 * 0.18)), 0.1, 0.92);\n    float _e88 = _group_0_binding_0_fs.mode.x;\n    if ((_e88 > 0.5)) {\n        float _e96 = _group_0_binding_0_fs.mode.x;\n        local = (_e96 < 1.5);\n    } else {\n        local = false;\n    }\n    bool _e100 = local;\n    if (_e100) {\n        col = vec3(0.72, 0.74, 0.76);\n        alpha = 0.3;\n    } else {\n        float _e109 = _group_0_binding_0_fs.mode.x;\n        if ((_e109 >= 1.5)) {\n            col = vec3(0.68, 0.82, 0.92);\n            alpha = 0.24;\n        }\n    }\n    vec3 _e117 = col;\n    vec3 _e118 = aces_filmic(_e117);\n    vec3 _e119 = linear_to_srgb(_e118);\n    float _e120 = alpha;\n    _fs2p_location0 = vec4(_e119, _e120);\n    return;\n}\n\n"
      }
    },
    "shadow": {
      "wgsl": "// --- sky_math.wgsl ---\nfn sky_color_linear(dir: vec3<f32>, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.72, 0.78, 0.86), vec3<f32>(0.88, 0.56, 0.36), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.24, 0.44, 0.76), vec3<f32>(0.14, 0.24, 0.48), dusk * 0.45);\n    let ground = vec3<f32>(0.28, 0.27, 0.25);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + 0.30 * dusk));\n    if (ndir.z >= 0.0) {\n        return mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow;\n    }\n    return mix(horizon * 0.75, ground, clamp(-ndir.z * 2.5, 0.0, 1.0));\n}\n\nfn sky_color_srgb_dir(dir: vec3<f32>, has_site: f32, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.86, 0.90, 0.95), vec3<f32>(0.94, 0.78, 0.64), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.50, 0.68, 0.88), vec3<f32>(0.36, 0.48, 0.72), dusk * 0.45);\n    let ground = vec3<f32>(0.68, 0.71, 0.75);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.92, 0.78) * (pow(sun_dot, 12.0) * (0.04 + 0.14 * dusk));\n    if (ndir.z >= 0.0) {\n        return clamp(mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.7)) + glow, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    if (has_site > 0.5) {\n        return clamp(horizon * 0.98 + glow * 0.35, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    return clamp(mix(horizon * 0.96, ground, clamp(-ndir.z * 2.2, 0.0, 1.0)), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\nfn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {\n    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));\n    let lo = x * 12.92;\n    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;\n    return select(hi, lo, x <= vec3<f32>(0.0031308));\n}\n\nfn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {\n    let x = max(x_in, vec3<f32>(0.0));\n    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\n// --- uniforms.wgsl ---\nstruct FrameUniforms {\n    view_proj: mat4x4<f32>,\n    view: mat4x4<f32>,\n    shadow_view_proj: mat4x4<f32>,\n    cam_pos: vec4<f32>,\n    sun_dir: vec4<f32>,      // xyz = unit vector toward sun, w = shadow_enabled (0/1)\n    box_min: vec4<f32>,      // w = box_enabled (0/1)\n    box_max: vec4<f32>,\n    clip_plane: vec4<f32>,\n    cap_color: vec4<f32>,\n    bg_color: vec4<f32>,\n    mode: vec4<f32>,         // x = style (0/1/2), y = quality (0/1), z = inv_shadow_size, w = has_site_terrain (0/1)\n    terrain_fade: vec4<f32>, // xy = site center XY, z = fade inner radius, w = fade outer radius\n    light_info: vec4<f32>,   // x = active luminaire point light count\n    point_lights: array<vec4<f32>, 8>,\n};\n\n@group(0) @binding(0)\nvar<uniform> u: FrameUniforms;\n\nconst PI: f32 = 3.14159265359;\nconst ENTITY_FLAG_SITE: u32 = 1u;\nconst ENTITY_FLAG_PHASE_DEMOLISHED: u32 = 2u;\nconst ENTITY_FLAG_SELECTED: u32 = 4u;\n\nfn clip_section_box(wp: vec3<f32>) {\n    if (u.box_min.w > 0.5) {\n        let eps = 1e-5;\n        if (wp.x < u.box_min.x - eps || wp.x > u.box_max.x + eps ||\n            wp.y < u.box_min.y - eps || wp.y > u.box_max.y + eps ||\n            wp.z < u.box_min.z - eps || wp.z > u.box_max.z + eps) {\n            discard;\n        }\n    }\n}\n\nfn clip_site_skirt_unclipped(n_geom: vec3<f32>, inst_flags: u32) {\n    if ((inst_flags & ENTITY_FLAG_SITE) != 0u && u.box_min.w < 0.5 && n_geom.z < 0.05) {\n        discard;\n    }\n}\n\nfn site_horizon_fade_factor(world_pos: vec3<f32>, n_geom: vec3<f32>, inst_flags: u32) -> f32 {\n    if ((inst_flags & ENTITY_FLAG_SITE) == 0u || u.box_min.w >= 0.5 || u.terrain_fade.w <= u.terrain_fade.z || n_geom.z < 0.05) {\n        return 0.0;\n    }\n    let r = length(world_pos.xy - u.terrain_fade.xy);\n    return smoothstep(u.terrain_fade.z, u.terrain_fade.w, r);\n}\n\n// --- shadow.wgsl ---\nstruct ShadowVsIn {\n    @location(0) pos: vec3<f32>,\n    @location(1) norm: vec3<f32>,\n    @location(3) c0: vec4<f32>,\n    @location(4) c1: vec4<f32>,\n    @location(5) c2: vec4<f32>,\n    @location(6) c3: vec4<f32>,\n    @location(8) inst_flags: u32,\n};\n\nstruct ShadowVsOut {\n    @builtin(position) clip_pos: vec4<f32>,\n    @location(0) world_pos: vec3<f32>,\n    @location(1) world_n: vec3<f32>,\n    @location(2) @interpolate(flat) inst_flags: u32,\n};\n\n@vertex\nfn vs_shadow(in: ShadowVsIn) -> ShadowVsOut {\n    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);\n    let wp = model * vec4<f32>(in.pos, 1.0);\n    let wn = normalize((model * vec4<f32>(in.norm, 0.0)).xyz);\n    var out: ShadowVsOut;\n    out.clip_pos = u.shadow_view_proj * wp;\n    out.world_pos = wp.xyz;\n    out.world_n = wn;\n    out.inst_flags = in.inst_flags;\n    return out;\n}\n\n@fragment\nfn fs_shadow(in: ShadowVsOut) {\n    clip_section_box(in.world_pos);\n    clip_site_skirt_unclipped(normalize(in.world_n), in.inst_flags);\n}\n",
      "glsl": {
        "vs_shadow": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct ShadowVsIn {\n    vec3 pos;\n    vec3 norm;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n    uint inst_flags;\n};\nstruct ShadowVsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n    vec3 world_n;\n    uint inst_flags;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Vertex { FrameUniforms _group_0_binding_0_vs; };\n\nlayout(location = 0) in vec3 _p2vs_location0;\nlayout(location = 1) in vec3 _p2vs_location1;\nlayout(location = 3) in vec4 _p2vs_location3;\nlayout(location = 4) in vec4 _p2vs_location4;\nlayout(location = 5) in vec4 _p2vs_location5;\nlayout(location = 6) in vec4 _p2vs_location6;\nlayout(location = 8) in uint _p2vs_location8;\nsmooth out vec3 _vs2fs_location0;\nsmooth out vec3 _vs2fs_location1;\nflat out uint _vs2fs_location2;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_7 = false;\n    bool local_8 = false;\n    bool local_9 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_vs.box_min.w;\n        local_7 = (_e13 >= 0.5);\n    } else {\n        local_7 = true;\n    }\n    bool _e17 = local_7;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_vs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_vs.terrain_fade.z;\n        local_8 = (_e24 <= _e28);\n    } else {\n        local_8 = true;\n    }\n    bool _e31 = local_8;\n    if (!(_e31)) {\n        local_9 = (n_geom_1.z < 0.05);\n    } else {\n        local_9 = true;\n    }\n    bool _e39 = local_9;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_vs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_vs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_vs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nvoid main() {\n    ShadowVsIn in_ = ShadowVsIn(_p2vs_location0, _p2vs_location1, _p2vs_location3, _p2vs_location4, _p2vs_location5, _p2vs_location6, _p2vs_location8);\n    ShadowVsOut out_ = ShadowVsOut(vec4(0.0), vec3(0.0), vec3(0.0), 0u);\n    mat4x4 model = mat4x4(in_.c0_, in_.c1_, in_.c2_, in_.c3_);\n    vec4 wp_1 = (model * vec4(in_.pos, 1.0));\n    vec3 wn = normalize((model * vec4(in_.norm, 0.0)).xyz);\n    mat4x4 _e20 = _group_0_binding_0_vs.shadow_view_proj;\n    out_.clip_pos = (_e20 * wp_1);\n    out_.world_pos = wp_1.xyz;\n    out_.world_n = wn;\n    out_.inst_flags = in_.inst_flags;\n    ShadowVsOut _e27 = out_;\n    gl_Position = _e27.clip_pos;\n    _vs2fs_location0 = _e27.world_pos;\n    _vs2fs_location1 = _e27.world_n;\n    _vs2fs_location2 = _e27.inst_flags;\n    return;\n}\n\n",
        "fs_shadow": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct ShadowVsIn {\n    vec3 pos;\n    vec3 norm;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n    uint inst_flags;\n};\nstruct ShadowVsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n    vec3 world_n;\n    uint inst_flags;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Fragment { FrameUniforms _group_0_binding_0_fs; };\n\nsmooth in vec3 _vs2fs_location0;\nsmooth in vec3 _vs2fs_location1;\nflat in uint _vs2fs_location2;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvoid clip_section_box(vec3 wp) {\n    bool local = false;\n    bool local_1 = false;\n    bool local_2 = false;\n    bool local_3 = false;\n    bool local_4 = false;\n    float _e4 = _group_0_binding_0_fs.box_min.w;\n    if ((_e4 > 0.5)) {\n        float _e12 = _group_0_binding_0_fs.box_min.x;\n        if (!((wp.x < (_e12 - 1e-5)))) {\n            float _e22 = _group_0_binding_0_fs.box_max.x;\n            local = (wp.x > (_e22 + 1e-5));\n        } else {\n            local = true;\n        }\n        bool _e26 = local;\n        if (!(_e26)) {\n            float _e34 = _group_0_binding_0_fs.box_min.y;\n            local_1 = (wp.y < (_e34 - 1e-5));\n        } else {\n            local_1 = true;\n        }\n        bool _e38 = local_1;\n        if (!(_e38)) {\n            float _e46 = _group_0_binding_0_fs.box_max.y;\n            local_2 = (wp.y > (_e46 + 1e-5));\n        } else {\n            local_2 = true;\n        }\n        bool _e50 = local_2;\n        if (!(_e50)) {\n            float _e58 = _group_0_binding_0_fs.box_min.z;\n            local_3 = (wp.z < (_e58 - 1e-5));\n        } else {\n            local_3 = true;\n        }\n        bool _e62 = local_3;\n        if (!(_e62)) {\n            float _e70 = _group_0_binding_0_fs.box_max.z;\n            local_4 = (wp.z > (_e70 + 1e-5));\n        } else {\n            local_4 = true;\n        }\n        bool _e74 = local_4;\n        if (_e74) {\n            discard;\n        } else {\n            return;\n        }\n    } else {\n        return;\n    }\n}\n\nvoid clip_site_skirt_unclipped(vec3 n_geom, uint inst_flags) {\n    bool local_5 = false;\n    bool local_6 = false;\n    if (((inst_flags & ENTITY_FLAG_SITE) != 0u)) {\n        float _e11 = _group_0_binding_0_fs.box_min.w;\n        local_5 = (_e11 < 0.5);\n    } else {\n        local_5 = false;\n    }\n    bool _e15 = local_5;\n    if (_e15) {\n        local_6 = (n_geom.z < 0.05);\n    } else {\n        local_6 = false;\n    }\n    bool _e22 = local_6;\n    if (_e22) {\n        discard;\n    } else {\n        return;\n    }\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_7 = false;\n    bool local_8 = false;\n    bool local_9 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_fs.box_min.w;\n        local_7 = (_e13 >= 0.5);\n    } else {\n        local_7 = true;\n    }\n    bool _e17 = local_7;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_fs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_fs.terrain_fade.z;\n        local_8 = (_e24 <= _e28);\n    } else {\n        local_8 = true;\n    }\n    bool _e31 = local_8;\n    if (!(_e31)) {\n        local_9 = (n_geom_1.z < 0.05);\n    } else {\n        local_9 = true;\n    }\n    bool _e39 = local_9;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_fs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_fs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_fs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nvoid main() {\n    ShadowVsOut in_1 = ShadowVsOut(gl_FragCoord, _vs2fs_location0, _vs2fs_location1, _vs2fs_location2);\n    clip_section_box(in_1.world_pos);\n    clip_site_skirt_unclipped(normalize(in_1.world_n), in_1.inst_flags);\n    return;\n}\n\n"
      }
    },
    "pick": {
      "wgsl": "// --- sky_math.wgsl ---\nfn sky_color_linear(dir: vec3<f32>, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.72, 0.78, 0.86), vec3<f32>(0.88, 0.56, 0.36), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.24, 0.44, 0.76), vec3<f32>(0.14, 0.24, 0.48), dusk * 0.45);\n    let ground = vec3<f32>(0.28, 0.27, 0.25);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + 0.30 * dusk));\n    if (ndir.z >= 0.0) {\n        return mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow;\n    }\n    return mix(horizon * 0.75, ground, clamp(-ndir.z * 2.5, 0.0, 1.0));\n}\n\nfn sky_color_srgb_dir(dir: vec3<f32>, has_site: f32, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.86, 0.90, 0.95), vec3<f32>(0.94, 0.78, 0.64), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.50, 0.68, 0.88), vec3<f32>(0.36, 0.48, 0.72), dusk * 0.45);\n    let ground = vec3<f32>(0.68, 0.71, 0.75);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.92, 0.78) * (pow(sun_dot, 12.0) * (0.04 + 0.14 * dusk));\n    if (ndir.z >= 0.0) {\n        return clamp(mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.7)) + glow, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    if (has_site > 0.5) {\n        return clamp(horizon * 0.98 + glow * 0.35, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    return clamp(mix(horizon * 0.96, ground, clamp(-ndir.z * 2.2, 0.0, 1.0)), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\nfn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {\n    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));\n    let lo = x * 12.92;\n    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;\n    return select(hi, lo, x <= vec3<f32>(0.0031308));\n}\n\nfn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {\n    let x = max(x_in, vec3<f32>(0.0));\n    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\n// --- uniforms.wgsl ---\nstruct FrameUniforms {\n    view_proj: mat4x4<f32>,\n    view: mat4x4<f32>,\n    shadow_view_proj: mat4x4<f32>,\n    cam_pos: vec4<f32>,\n    sun_dir: vec4<f32>,      // xyz = unit vector toward sun, w = shadow_enabled (0/1)\n    box_min: vec4<f32>,      // w = box_enabled (0/1)\n    box_max: vec4<f32>,\n    clip_plane: vec4<f32>,\n    cap_color: vec4<f32>,\n    bg_color: vec4<f32>,\n    mode: vec4<f32>,         // x = style (0/1/2), y = quality (0/1), z = inv_shadow_size, w = has_site_terrain (0/1)\n    terrain_fade: vec4<f32>, // xy = site center XY, z = fade inner radius, w = fade outer radius\n    light_info: vec4<f32>,   // x = active luminaire point light count\n    point_lights: array<vec4<f32>, 8>,\n};\n\n@group(0) @binding(0)\nvar<uniform> u: FrameUniforms;\n\nconst PI: f32 = 3.14159265359;\nconst ENTITY_FLAG_SITE: u32 = 1u;\nconst ENTITY_FLAG_PHASE_DEMOLISHED: u32 = 2u;\nconst ENTITY_FLAG_SELECTED: u32 = 4u;\n\nfn clip_section_box(wp: vec3<f32>) {\n    if (u.box_min.w > 0.5) {\n        let eps = 1e-5;\n        if (wp.x < u.box_min.x - eps || wp.x > u.box_max.x + eps ||\n            wp.y < u.box_min.y - eps || wp.y > u.box_max.y + eps ||\n            wp.z < u.box_min.z - eps || wp.z > u.box_max.z + eps) {\n            discard;\n        }\n    }\n}\n\nfn clip_site_skirt_unclipped(n_geom: vec3<f32>, inst_flags: u32) {\n    if ((inst_flags & ENTITY_FLAG_SITE) != 0u && u.box_min.w < 0.5 && n_geom.z < 0.05) {\n        discard;\n    }\n}\n\nfn site_horizon_fade_factor(world_pos: vec3<f32>, n_geom: vec3<f32>, inst_flags: u32) -> f32 {\n    if ((inst_flags & ENTITY_FLAG_SITE) == 0u || u.box_min.w >= 0.5 || u.terrain_fade.w <= u.terrain_fade.z || n_geom.z < 0.05) {\n        return 0.0;\n    }\n    let r = length(world_pos.xy - u.terrain_fade.xy);\n    return smoothstep(u.terrain_fade.z, u.terrain_fade.w, r);\n}\n\n// --- pick.wgsl ---\nstruct PickVsIn {\n    @location(0) pos: vec3<f32>,\n    @location(1) norm: vec3<f32>,\n    @location(3) c0: vec4<f32>,\n    @location(4) c1: vec4<f32>,\n    @location(5) c2: vec4<f32>,\n    @location(6) c3: vec4<f32>,\n    @location(7) id_val: u32,\n    @location(8) inst_flags: u32,\n};\n\nstruct PickVsOut {\n    @builtin(position) clip_pos: vec4<f32>,\n    @location(0) world_pos: vec3<f32>,\n    @location(1) world_n: vec3<f32>,\n    @location(2) @interpolate(flat) id_val: u32,\n    @location(3) @interpolate(flat) inst_flags: u32,\n};\n\n@vertex\nfn vs_pick(in: PickVsIn) -> PickVsOut {\n    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);\n    let wp = model * vec4<f32>(in.pos, 1.0);\n    let wn = normalize((model * vec4<f32>(in.norm, 0.0)).xyz);\n    var out: PickVsOut;\n    out.clip_pos = u.view_proj * wp;\n    out.world_pos = wp.xyz;\n    out.world_n = wn;\n    out.id_val = in.id_val;\n    out.inst_flags = in.inst_flags;\n    return out;\n}\n\n@fragment\nfn fs_pick(in: PickVsOut) -> @location(0) vec4<u32> {\n    clip_section_box(in.world_pos);\n    let wn_g = normalize(in.world_n);\n    clip_site_skirt_unclipped(wn_g, in.inst_flags);\n    let site_fade = site_horizon_fade_factor(in.world_pos, wn_g, in.inst_flags);\n    if (site_fade > 0.65) {\n        discard;\n    }\n    let id = in.id_val;\n    return vec4<u32>(id & 255u, (id >> 8u) & 255u, (id >> 16u) & 255u, 255u);\n}\n",
      "glsl": {
        "vs_pick": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct PickVsIn {\n    vec3 pos;\n    vec3 norm;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n    uint id_val;\n    uint inst_flags;\n};\nstruct PickVsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n    vec3 world_n;\n    uint id_val;\n    uint inst_flags;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Vertex { FrameUniforms _group_0_binding_0_vs; };\n\nlayout(location = 0) in vec3 _p2vs_location0;\nlayout(location = 1) in vec3 _p2vs_location1;\nlayout(location = 3) in vec4 _p2vs_location3;\nlayout(location = 4) in vec4 _p2vs_location4;\nlayout(location = 5) in vec4 _p2vs_location5;\nlayout(location = 6) in vec4 _p2vs_location6;\nlayout(location = 7) in uint _p2vs_location7;\nlayout(location = 8) in uint _p2vs_location8;\nsmooth out vec3 _vs2fs_location0;\nsmooth out vec3 _vs2fs_location1;\nflat out uint _vs2fs_location2;\nflat out uint _vs2fs_location3;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_7 = false;\n    bool local_8 = false;\n    bool local_9 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_vs.box_min.w;\n        local_7 = (_e13 >= 0.5);\n    } else {\n        local_7 = true;\n    }\n    bool _e17 = local_7;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_vs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_vs.terrain_fade.z;\n        local_8 = (_e24 <= _e28);\n    } else {\n        local_8 = true;\n    }\n    bool _e31 = local_8;\n    if (!(_e31)) {\n        local_9 = (n_geom_1.z < 0.05);\n    } else {\n        local_9 = true;\n    }\n    bool _e39 = local_9;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_vs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_vs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_vs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nvoid main() {\n    PickVsIn in_ = PickVsIn(_p2vs_location0, _p2vs_location1, _p2vs_location3, _p2vs_location4, _p2vs_location5, _p2vs_location6, _p2vs_location7, _p2vs_location8);\n    PickVsOut out_ = PickVsOut(vec4(0.0), vec3(0.0), vec3(0.0), 0u, 0u);\n    mat4x4 model = mat4x4(in_.c0_, in_.c1_, in_.c2_, in_.c3_);\n    vec4 wp_1 = (model * vec4(in_.pos, 1.0));\n    vec3 wn = normalize((model * vec4(in_.norm, 0.0)).xyz);\n    mat4x4 _e20 = _group_0_binding_0_vs.view_proj;\n    out_.clip_pos = (_e20 * wp_1);\n    out_.world_pos = wp_1.xyz;\n    out_.world_n = wn;\n    out_.id_val = in_.id_val;\n    out_.inst_flags = in_.inst_flags;\n    PickVsOut _e29 = out_;\n    gl_Position = _e29.clip_pos;\n    _vs2fs_location0 = _e29.world_pos;\n    _vs2fs_location1 = _e29.world_n;\n    _vs2fs_location2 = _e29.id_val;\n    _vs2fs_location3 = _e29.inst_flags;\n    return;\n}\n\n",
        "fs_pick": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct PickVsIn {\n    vec3 pos;\n    vec3 norm;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n    uint id_val;\n    uint inst_flags;\n};\nstruct PickVsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n    vec3 world_n;\n    uint id_val;\n    uint inst_flags;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Fragment { FrameUniforms _group_0_binding_0_fs; };\n\nsmooth in vec3 _vs2fs_location0;\nsmooth in vec3 _vs2fs_location1;\nflat in uint _vs2fs_location2;\nflat in uint _vs2fs_location3;\nlayout(location = 0) out uvec4 _fs2p_location0;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvoid clip_section_box(vec3 wp) {\n    bool local = false;\n    bool local_1 = false;\n    bool local_2 = false;\n    bool local_3 = false;\n    bool local_4 = false;\n    float _e4 = _group_0_binding_0_fs.box_min.w;\n    if ((_e4 > 0.5)) {\n        float _e12 = _group_0_binding_0_fs.box_min.x;\n        if (!((wp.x < (_e12 - 1e-5)))) {\n            float _e22 = _group_0_binding_0_fs.box_max.x;\n            local = (wp.x > (_e22 + 1e-5));\n        } else {\n            local = true;\n        }\n        bool _e26 = local;\n        if (!(_e26)) {\n            float _e34 = _group_0_binding_0_fs.box_min.y;\n            local_1 = (wp.y < (_e34 - 1e-5));\n        } else {\n            local_1 = true;\n        }\n        bool _e38 = local_1;\n        if (!(_e38)) {\n            float _e46 = _group_0_binding_0_fs.box_max.y;\n            local_2 = (wp.y > (_e46 + 1e-5));\n        } else {\n            local_2 = true;\n        }\n        bool _e50 = local_2;\n        if (!(_e50)) {\n            float _e58 = _group_0_binding_0_fs.box_min.z;\n            local_3 = (wp.z < (_e58 - 1e-5));\n        } else {\n            local_3 = true;\n        }\n        bool _e62 = local_3;\n        if (!(_e62)) {\n            float _e70 = _group_0_binding_0_fs.box_max.z;\n            local_4 = (wp.z > (_e70 + 1e-5));\n        } else {\n            local_4 = true;\n        }\n        bool _e74 = local_4;\n        if (_e74) {\n            discard;\n        } else {\n            return;\n        }\n    } else {\n        return;\n    }\n}\n\nvoid clip_site_skirt_unclipped(vec3 n_geom, uint inst_flags) {\n    bool local_5 = false;\n    bool local_6 = false;\n    if (((inst_flags & ENTITY_FLAG_SITE) != 0u)) {\n        float _e11 = _group_0_binding_0_fs.box_min.w;\n        local_5 = (_e11 < 0.5);\n    } else {\n        local_5 = false;\n    }\n    bool _e15 = local_5;\n    if (_e15) {\n        local_6 = (n_geom.z < 0.05);\n    } else {\n        local_6 = false;\n    }\n    bool _e22 = local_6;\n    if (_e22) {\n        discard;\n    } else {\n        return;\n    }\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_7 = false;\n    bool local_8 = false;\n    bool local_9 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_fs.box_min.w;\n        local_7 = (_e13 >= 0.5);\n    } else {\n        local_7 = true;\n    }\n    bool _e17 = local_7;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_fs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_fs.terrain_fade.z;\n        local_8 = (_e24 <= _e28);\n    } else {\n        local_8 = true;\n    }\n    bool _e31 = local_8;\n    if (!(_e31)) {\n        local_9 = (n_geom_1.z < 0.05);\n    } else {\n        local_9 = true;\n    }\n    bool _e39 = local_9;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_fs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_fs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_fs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nvoid main() {\n    PickVsOut in_1 = PickVsOut(gl_FragCoord, _vs2fs_location0, _vs2fs_location1, _vs2fs_location2, _vs2fs_location3);\n    clip_section_box(in_1.world_pos);\n    vec3 wn_g = normalize(in_1.world_n);\n    clip_site_skirt_unclipped(wn_g, in_1.inst_flags);\n    float _e7 = site_horizon_fade_factor(in_1.world_pos, wn_g, in_1.inst_flags);\n    if ((_e7 > 0.65)) {\n        discard;\n    }\n    uint id = in_1.id_val;\n    _fs2p_location0 = uvec4((id & 255u), ((id >> 8u) & 255u), ((id >> 16u) & 255u), 255u);\n    return;\n}\n\n"
      }
    },
    "cap": {
      "wgsl": "// --- sky_math.wgsl ---\nfn sky_color_linear(dir: vec3<f32>, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.72, 0.78, 0.86), vec3<f32>(0.88, 0.56, 0.36), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.24, 0.44, 0.76), vec3<f32>(0.14, 0.24, 0.48), dusk * 0.45);\n    let ground = vec3<f32>(0.28, 0.27, 0.25);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + 0.30 * dusk));\n    if (ndir.z >= 0.0) {\n        return mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow;\n    }\n    return mix(horizon * 0.75, ground, clamp(-ndir.z * 2.5, 0.0, 1.0));\n}\n\nfn sky_color_srgb_dir(dir: vec3<f32>, has_site: f32, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.86, 0.90, 0.95), vec3<f32>(0.94, 0.78, 0.64), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.50, 0.68, 0.88), vec3<f32>(0.36, 0.48, 0.72), dusk * 0.45);\n    let ground = vec3<f32>(0.68, 0.71, 0.75);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.92, 0.78) * (pow(sun_dot, 12.0) * (0.04 + 0.14 * dusk));\n    if (ndir.z >= 0.0) {\n        return clamp(mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.7)) + glow, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    if (has_site > 0.5) {\n        return clamp(horizon * 0.98 + glow * 0.35, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    return clamp(mix(horizon * 0.96, ground, clamp(-ndir.z * 2.2, 0.0, 1.0)), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\nfn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {\n    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));\n    let lo = x * 12.92;\n    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;\n    return select(hi, lo, x <= vec3<f32>(0.0031308));\n}\n\nfn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {\n    let x = max(x_in, vec3<f32>(0.0));\n    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\n// --- uniforms.wgsl ---\nstruct FrameUniforms {\n    view_proj: mat4x4<f32>,\n    view: mat4x4<f32>,\n    shadow_view_proj: mat4x4<f32>,\n    cam_pos: vec4<f32>,\n    sun_dir: vec4<f32>,      // xyz = unit vector toward sun, w = shadow_enabled (0/1)\n    box_min: vec4<f32>,      // w = box_enabled (0/1)\n    box_max: vec4<f32>,\n    clip_plane: vec4<f32>,\n    cap_color: vec4<f32>,\n    bg_color: vec4<f32>,\n    mode: vec4<f32>,         // x = style (0/1/2), y = quality (0/1), z = inv_shadow_size, w = has_site_terrain (0/1)\n    terrain_fade: vec4<f32>, // xy = site center XY, z = fade inner radius, w = fade outer radius\n    light_info: vec4<f32>,   // x = active luminaire point light count\n    point_lights: array<vec4<f32>, 8>,\n};\n\n@group(0) @binding(0)\nvar<uniform> u: FrameUniforms;\n\nconst PI: f32 = 3.14159265359;\nconst ENTITY_FLAG_SITE: u32 = 1u;\nconst ENTITY_FLAG_PHASE_DEMOLISHED: u32 = 2u;\nconst ENTITY_FLAG_SELECTED: u32 = 4u;\n\nfn clip_section_box(wp: vec3<f32>) {\n    if (u.box_min.w > 0.5) {\n        let eps = 1e-5;\n        if (wp.x < u.box_min.x - eps || wp.x > u.box_max.x + eps ||\n            wp.y < u.box_min.y - eps || wp.y > u.box_max.y + eps ||\n            wp.z < u.box_min.z - eps || wp.z > u.box_max.z + eps) {\n            discard;\n        }\n    }\n}\n\nfn clip_site_skirt_unclipped(n_geom: vec3<f32>, inst_flags: u32) {\n    if ((inst_flags & ENTITY_FLAG_SITE) != 0u && u.box_min.w < 0.5 && n_geom.z < 0.05) {\n        discard;\n    }\n}\n\nfn site_horizon_fade_factor(world_pos: vec3<f32>, n_geom: vec3<f32>, inst_flags: u32) -> f32 {\n    if ((inst_flags & ENTITY_FLAG_SITE) == 0u || u.box_min.w >= 0.5 || u.terrain_fade.w <= u.terrain_fade.z || n_geom.z < 0.05) {\n        return 0.0;\n    }\n    let r = length(world_pos.xy - u.terrain_fade.xy);\n    return smoothstep(u.terrain_fade.z, u.terrain_fade.w, r);\n}\n\n// --- cap.wgsl ---\nstruct StencilVsIn {\n    @location(0) pos: vec3<f32>,\n    @location(3) c0: vec4<f32>,\n    @location(4) c1: vec4<f32>,\n    @location(5) c2: vec4<f32>,\n    @location(6) c3: vec4<f32>,\n};\n\nstruct StencilVsOut {\n    @builtin(position) clip_pos: vec4<f32>,\n    @location(0) world_pos: vec3<f32>,\n};\n\n@vertex\nfn vs_stencil(in: StencilVsIn) -> StencilVsOut {\n    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);\n    let wp = model * vec4<f32>(in.pos, 1.0);\n    var out: StencilVsOut;\n    out.clip_pos = u.view_proj * wp;\n    out.world_pos = wp.xyz;\n    return out;\n}\n\n@fragment\nfn fs_stencil(in: StencilVsOut) {\n    let dist = dot(in.world_pos, u.clip_plane.xyz) - u.clip_plane.w;\n    if (dist > 1e-5) {\n        discard;\n    }\n}\n\nstruct CapVsOut {\n    @builtin(position) clip_pos: vec4<f32>,\n};\n\n@vertex\nfn vs_cap(@location(0) pos: vec3<f32>) -> CapVsOut {\n    var out: CapVsOut;\n    out.clip_pos = u.view_proj * vec4<f32>(pos, 1.0);\n    return out;\n}\n\nstruct Cap1xOut {\n    @location(0) color: vec4<f32>,\n    @location(1) id: vec4<u32>,\n};\n\n@fragment\nfn fs_cap() -> @location(0) vec4<f32> {\n    return vec4<f32>(u.cap_color.rgb, 128.0 / 255.0);\n}\n\n@fragment\nfn fs_cap_1x() -> Cap1xOut {\n    var out: Cap1xOut;\n    out.color = vec4<f32>(u.cap_color.rgb, 128.0 / 255.0);\n    out.id = vec4<u32>(0u, 0u, 0u, 0u);\n    return out;\n}\n\n@fragment\nfn fs_cap_depth_id() -> @location(0) vec4<u32> {\n    return vec4<u32>(0u, 0u, 0u, 0u);\n}\n",
      "glsl": {
        "vs_stencil": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct StencilVsIn {\n    vec3 pos;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n};\nstruct StencilVsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n};\nstruct CapVsOut {\n    vec4 clip_pos;\n};\nstruct Cap1xOut {\n    vec4 color;\n    uvec4 id;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Vertex { FrameUniforms _group_0_binding_0_vs; };\n\nlayout(location = 0) in vec3 _p2vs_location0;\nlayout(location = 3) in vec4 _p2vs_location3;\nlayout(location = 4) in vec4 _p2vs_location4;\nlayout(location = 5) in vec4 _p2vs_location5;\nlayout(location = 6) in vec4 _p2vs_location6;\nsmooth out vec3 _vs2fs_location0;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_7 = false;\n    bool local_8 = false;\n    bool local_9 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_vs.box_min.w;\n        local_7 = (_e13 >= 0.5);\n    } else {\n        local_7 = true;\n    }\n    bool _e17 = local_7;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_vs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_vs.terrain_fade.z;\n        local_8 = (_e24 <= _e28);\n    } else {\n        local_8 = true;\n    }\n    bool _e31 = local_8;\n    if (!(_e31)) {\n        local_9 = (n_geom_1.z < 0.05);\n    } else {\n        local_9 = true;\n    }\n    bool _e39 = local_9;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_vs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_vs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_vs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nvoid main() {\n    StencilVsIn in_ = StencilVsIn(_p2vs_location0, _p2vs_location3, _p2vs_location4, _p2vs_location5, _p2vs_location6);\n    StencilVsOut out_ = StencilVsOut(vec4(0.0), vec3(0.0));\n    mat4x4 model = mat4x4(in_.c0_, in_.c1_, in_.c2_, in_.c3_);\n    vec4 wp_1 = (model * vec4(in_.pos, 1.0));\n    mat4x4 _e14 = _group_0_binding_0_vs.view_proj;\n    out_.clip_pos = (_e14 * wp_1);\n    out_.world_pos = wp_1.xyz;\n    StencilVsOut _e18 = out_;\n    gl_Position = _e18.clip_pos;\n    _vs2fs_location0 = _e18.world_pos;\n    return;\n}\n\n",
        "fs_stencil": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct StencilVsIn {\n    vec3 pos;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n};\nstruct StencilVsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n};\nstruct CapVsOut {\n    vec4 clip_pos;\n};\nstruct Cap1xOut {\n    vec4 color;\n    uvec4 id;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Fragment { FrameUniforms _group_0_binding_0_fs; };\n\nsmooth in vec3 _vs2fs_location0;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvoid clip_section_box(vec3 wp) {\n    bool local = false;\n    bool local_1 = false;\n    bool local_2 = false;\n    bool local_3 = false;\n    bool local_4 = false;\n    float _e4 = _group_0_binding_0_fs.box_min.w;\n    if ((_e4 > 0.5)) {\n        float _e12 = _group_0_binding_0_fs.box_min.x;\n        if (!((wp.x < (_e12 - 1e-5)))) {\n            float _e22 = _group_0_binding_0_fs.box_max.x;\n            local = (wp.x > (_e22 + 1e-5));\n        } else {\n            local = true;\n        }\n        bool _e26 = local;\n        if (!(_e26)) {\n            float _e34 = _group_0_binding_0_fs.box_min.y;\n            local_1 = (wp.y < (_e34 - 1e-5));\n        } else {\n            local_1 = true;\n        }\n        bool _e38 = local_1;\n        if (!(_e38)) {\n            float _e46 = _group_0_binding_0_fs.box_max.y;\n            local_2 = (wp.y > (_e46 + 1e-5));\n        } else {\n            local_2 = true;\n        }\n        bool _e50 = local_2;\n        if (!(_e50)) {\n            float _e58 = _group_0_binding_0_fs.box_min.z;\n            local_3 = (wp.z < (_e58 - 1e-5));\n        } else {\n            local_3 = true;\n        }\n        bool _e62 = local_3;\n        if (!(_e62)) {\n            float _e70 = _group_0_binding_0_fs.box_max.z;\n            local_4 = (wp.z > (_e70 + 1e-5));\n        } else {\n            local_4 = true;\n        }\n        bool _e74 = local_4;\n        if (_e74) {\n            discard;\n        } else {\n            return;\n        }\n    } else {\n        return;\n    }\n}\n\nvoid clip_site_skirt_unclipped(vec3 n_geom, uint inst_flags) {\n    bool local_5 = false;\n    bool local_6 = false;\n    if (((inst_flags & ENTITY_FLAG_SITE) != 0u)) {\n        float _e11 = _group_0_binding_0_fs.box_min.w;\n        local_5 = (_e11 < 0.5);\n    } else {\n        local_5 = false;\n    }\n    bool _e15 = local_5;\n    if (_e15) {\n        local_6 = (n_geom.z < 0.05);\n    } else {\n        local_6 = false;\n    }\n    bool _e22 = local_6;\n    if (_e22) {\n        discard;\n    } else {\n        return;\n    }\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_7 = false;\n    bool local_8 = false;\n    bool local_9 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_fs.box_min.w;\n        local_7 = (_e13 >= 0.5);\n    } else {\n        local_7 = true;\n    }\n    bool _e17 = local_7;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_fs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_fs.terrain_fade.z;\n        local_8 = (_e24 <= _e28);\n    } else {\n        local_8 = true;\n    }\n    bool _e31 = local_8;\n    if (!(_e31)) {\n        local_9 = (n_geom_1.z < 0.05);\n    } else {\n        local_9 = true;\n    }\n    bool _e39 = local_9;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_fs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_fs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_fs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nvoid main() {\n    StencilVsOut in_1 = StencilVsOut(gl_FragCoord, _vs2fs_location0);\n    vec4 _e4 = _group_0_binding_0_fs.clip_plane;\n    float _e10 = _group_0_binding_0_fs.clip_plane.w;\n    float dist = (dot(in_1.world_pos, _e4.xyz) - _e10);\n    if ((dist > 1e-5)) {\n        discard;\n    } else {\n        return;\n    }\n}\n\n",
        "vs_cap": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct StencilVsIn {\n    vec3 pos;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n};\nstruct StencilVsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n};\nstruct CapVsOut {\n    vec4 clip_pos;\n};\nstruct Cap1xOut {\n    vec4 color;\n    uvec4 id;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Vertex { FrameUniforms _group_0_binding_0_vs; };\n\nlayout(location = 0) in vec3 _p2vs_location0;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_7 = false;\n    bool local_8 = false;\n    bool local_9 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_vs.box_min.w;\n        local_7 = (_e13 >= 0.5);\n    } else {\n        local_7 = true;\n    }\n    bool _e17 = local_7;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_vs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_vs.terrain_fade.z;\n        local_8 = (_e24 <= _e28);\n    } else {\n        local_8 = true;\n    }\n    bool _e31 = local_8;\n    if (!(_e31)) {\n        local_9 = (n_geom_1.z < 0.05);\n    } else {\n        local_9 = true;\n    }\n    bool _e39 = local_9;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_vs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_vs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_vs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nvoid main() {\n    vec3 pos = _p2vs_location0;\n    CapVsOut out_1 = CapVsOut(vec4(0.0));\n    mat4x4 _e5 = _group_0_binding_0_vs.view_proj;\n    out_1.clip_pos = (_e5 * vec4(pos, 1.0));\n    CapVsOut _e9 = out_1;\n    gl_Position = _e9.clip_pos;\n    return;\n}\n\n",
        "fs_cap": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct StencilVsIn {\n    vec3 pos;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n};\nstruct StencilVsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n};\nstruct CapVsOut {\n    vec4 clip_pos;\n};\nstruct Cap1xOut {\n    vec4 color;\n    uvec4 id;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Fragment { FrameUniforms _group_0_binding_0_fs; };\n\nlayout(location = 0) out vec4 _fs2p_location0;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_7 = false;\n    bool local_8 = false;\n    bool local_9 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_fs.box_min.w;\n        local_7 = (_e13 >= 0.5);\n    } else {\n        local_7 = true;\n    }\n    bool _e17 = local_7;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_fs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_fs.terrain_fade.z;\n        local_8 = (_e24 <= _e28);\n    } else {\n        local_8 = true;\n    }\n    bool _e31 = local_8;\n    if (!(_e31)) {\n        local_9 = (n_geom_1.z < 0.05);\n    } else {\n        local_9 = true;\n    }\n    bool _e39 = local_9;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_fs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_fs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_fs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nvoid main() {\n    vec4 _e2 = _group_0_binding_0_fs.cap_color;\n    _fs2p_location0 = vec4(_e2.xyz, 0.5019608);\n    return;\n}\n\n",
        "fs_cap_1x": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct StencilVsIn {\n    vec3 pos;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n};\nstruct StencilVsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n};\nstruct CapVsOut {\n    vec4 clip_pos;\n};\nstruct Cap1xOut {\n    vec4 color;\n    uvec4 id;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(std140) uniform FrameUniforms_block_0Fragment { FrameUniforms _group_0_binding_0_fs; };\n\nlayout(location = 0) out vec4 _fs2p_location0;\nlayout(location = 1) out uvec4 _fs2p_location1;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nfloat site_horizon_fade_factor(vec3 world_pos, vec3 n_geom_1, uint inst_flags_1) {\n    bool local_7 = false;\n    bool local_8 = false;\n    bool local_9 = false;\n    if (!(((inst_flags_1 & ENTITY_FLAG_SITE) == 0u))) {\n        float _e13 = _group_0_binding_0_fs.box_min.w;\n        local_7 = (_e13 >= 0.5);\n    } else {\n        local_7 = true;\n    }\n    bool _e17 = local_7;\n    if (!(_e17)) {\n        float _e24 = _group_0_binding_0_fs.terrain_fade.w;\n        float _e28 = _group_0_binding_0_fs.terrain_fade.z;\n        local_8 = (_e24 <= _e28);\n    } else {\n        local_8 = true;\n    }\n    bool _e31 = local_8;\n    if (!(_e31)) {\n        local_9 = (n_geom_1.z < 0.05);\n    } else {\n        local_9 = true;\n    }\n    bool _e39 = local_9;\n    if (_e39) {\n        return 0.0;\n    }\n    vec4 _e44 = _group_0_binding_0_fs.terrain_fade;\n    float r = length((world_pos.xy - _e44.xy));\n    float _e51 = _group_0_binding_0_fs.terrain_fade.z;\n    float _e55 = _group_0_binding_0_fs.terrain_fade.w;\n    return smoothstep(_e51, _e55, r);\n}\n\nvoid main() {\n    Cap1xOut out_2 = Cap1xOut(vec4(0.0), uvec4(0u));\n    vec4 _e4 = _group_0_binding_0_fs.cap_color;\n    out_2.color = vec4(_e4.xyz, 0.5019608);\n    out_2.id = uvec4(0u, 0u, 0u, 0u);\n    Cap1xOut _e14 = out_2;\n    _fs2p_location0 = _e14.color;\n    _fs2p_location1 = _e14.id;\n    return;\n}\n\n",
        "fs_cap_depth_id": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct FrameUniforms {\n    mat4x4 view_proj;\n    mat4x4 view;\n    mat4x4 shadow_view_proj;\n    vec4 cam_pos;\n    vec4 sun_dir;\n    vec4 box_min;\n    vec4 box_max;\n    vec4 clip_plane;\n    vec4 cap_color;\n    vec4 bg_color;\n    vec4 mode;\n    vec4 terrain_fade;\n    vec4 light_info;\n    vec4 point_lights[8];\n};\nstruct StencilVsIn {\n    vec3 pos;\n    vec4 c0_;\n    vec4 c1_;\n    vec4 c2_;\n    vec4 c3_;\n};\nstruct StencilVsOut {\n    vec4 clip_pos;\n    vec3 world_pos;\n};\nstruct CapVsOut {\n    vec4 clip_pos;\n};\nstruct Cap1xOut {\n    vec4 color;\n    uvec4 id;\n};\nconst float PI = 3.1415927;\nconst uint ENTITY_FLAG_SITE = 1u;\nconst uint ENTITY_FLAG_PHASE_DEMOLISHED = 2u;\nconst uint ENTITY_FLAG_SELECTED = 4u;\n\nlayout(location = 0) out uvec4 _fs2p_location0;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvoid main() {\n    _fs2p_location0 = uvec4(0u, 0u, 0u, 0u);\n    return;\n}\n\n"
      }
    },
    "sky": {
      "wgsl": "// --- sky_math.wgsl ---\nfn sky_color_linear(dir: vec3<f32>, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.72, 0.78, 0.86), vec3<f32>(0.88, 0.56, 0.36), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.24, 0.44, 0.76), vec3<f32>(0.14, 0.24, 0.48), dusk * 0.45);\n    let ground = vec3<f32>(0.28, 0.27, 0.25);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + 0.30 * dusk));\n    if (ndir.z >= 0.0) {\n        return mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow;\n    }\n    return mix(horizon * 0.75, ground, clamp(-ndir.z * 2.5, 0.0, 1.0));\n}\n\nfn sky_color_srgb_dir(dir: vec3<f32>, has_site: f32, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.86, 0.90, 0.95), vec3<f32>(0.94, 0.78, 0.64), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.50, 0.68, 0.88), vec3<f32>(0.36, 0.48, 0.72), dusk * 0.45);\n    let ground = vec3<f32>(0.68, 0.71, 0.75);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.92, 0.78) * (pow(sun_dot, 12.0) * (0.04 + 0.14 * dusk));\n    if (ndir.z >= 0.0) {\n        return clamp(mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.7)) + glow, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    if (has_site > 0.5) {\n        return clamp(horizon * 0.98 + glow * 0.35, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    return clamp(mix(horizon * 0.96, ground, clamp(-ndir.z * 2.2, 0.0, 1.0)), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\nfn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {\n    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));\n    let lo = x * 12.92;\n    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;\n    return select(hi, lo, x <= vec3<f32>(0.0031308));\n}\n\nfn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {\n    let x = max(x_in, vec3<f32>(0.0));\n    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\n// --- composite_common.wgsl ---\nstruct CompositeUniforms {\n    proj: mat4x4<f32>,\n    inv_proj: mat4x4<f32>,\n    cam_fwd: vec4<f32>,     // w = tan(fovy/2) for perspective, 0 for ortho\n    cam_right: vec4<f32>,   // w = aspect\n    cam_up: vec4<f32>,\n    bg_color: vec4<f32>,\n    ssao_params: vec4<f32>, // x = radius, y = bias, z = strength, w = ssao_enabled\n    flags: vec4<f32>,       // x = is_ortho, y = style (0/1/2), z = quality (0/1), w = has_site_terrain\n    sun_dir: vec4<f32>,     // xyz = unit vector toward sun, w = 0\n};\n\n@group(0) @binding(0)\nvar<uniform> u: CompositeUniforms;\n\n@vertex\nfn vs_full(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {\n    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;\n    let y = f32(vi & 2u) * 2.0 - 1.0;\n    return vec4<f32>(x, y, 0.0, 1.0);\n}\n\nfn compute_sky_ray(uv: vec2<f32>) -> vec3<f32> {\n    let ndc_x = uv.x * 2.0 - 1.0;\n    let ndc_y = 1.0 - uv.y * 2.0;\n    if (u.flags.x > 0.5) {\n        return normalize(u.cam_fwd.xyz + u.cam_up.xyz * (ndc_y * 0.25));\n    }\n    let t = u.cam_fwd.w;\n    let aspect = u.cam_right.w;\n    return normalize(u.cam_fwd.xyz + u.cam_right.xyz * (ndc_x * aspect * t) + u.cam_up.xyz * (ndc_y * t));\n}\n\nfn sky_color_srgb(uv: vec2<f32>) -> vec3<f32> {\n    let dir = compute_sky_ray(uv);\n    if (u.flags.y >= 1.5) {\n        return mix(vec3<f32>(0.94, 0.95, 0.97), vec3<f32>(0.88, 0.91, 0.95), clamp(dir.z * 0.5 + 0.5, 0.0, 1.0));\n    }\n    return sky_color_srgb_dir(dir, u.flags.w, u.sun_dir.xyz);\n}\n\n// --- sky.wgsl ---\n@group(0) @binding(1)\nvar color_tex: texture_2d<f32>;\n\n@fragment\nfn fs_sky(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {\n    let dims_f = max(vec2<f32>(textureDimensions(color_tex, 0)), vec2<f32>(1.0));\n    let uv = clamp(frag_coord.xy / dims_f, vec2<f32>(0.0), vec2<f32>(1.0));\n    return vec4<f32>(sky_color_srgb(uv), 1.0);\n}\n",
      "glsl": {
        "vs_full": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct CompositeUniforms {\n    mat4x4 proj;\n    mat4x4 inv_proj;\n    vec4 cam_fwd;\n    vec4 cam_right;\n    vec4 cam_up;\n    vec4 bg_color;\n    vec4 ssao_params;\n    vec4 flags;\n    vec4 sun_dir;\n};\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvoid main() {\n    uint vi = uint(gl_VertexID);\n    float x_2 = ((float(((vi << 1u) & 2u)) * 2.0) - 1.0);\n    float y = ((float((vi & 2u)) * 2.0) - 1.0);\n    gl_Position = vec4(x_2, y, 0.0, 1.0);\n    return;\n}\n\n",
        "fs_sky": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct CompositeUniforms {\n    mat4x4 proj;\n    mat4x4 inv_proj;\n    vec4 cam_fwd;\n    vec4 cam_right;\n    vec4 cam_up;\n    vec4 bg_color;\n    vec4 ssao_params;\n    vec4 flags;\n    vec4 sun_dir;\n};\nlayout(std140) uniform CompositeUniforms_block_0Fragment { CompositeUniforms _group_0_binding_0_fs; };\n\nuniform highp sampler2D _group_0_binding_1_fs;\n\nlayout(location = 0) out vec4 _fs2p_location0;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvec3 compute_sky_ray(vec2 uv) {\n    float ndc_x = ((uv.x * 2.0) - 1.0);\n    float ndc_y = (1.0 - (uv.y * 2.0));\n    float _e14 = _group_0_binding_0_fs.flags.x;\n    if ((_e14 > 0.5)) {\n        vec4 _e19 = _group_0_binding_0_fs.cam_fwd;\n        vec4 _e23 = _group_0_binding_0_fs.cam_up;\n        return normalize((_e19.xyz + (_e23.xyz * (ndc_y * 0.25))));\n    }\n    float t = _group_0_binding_0_fs.cam_fwd.w;\n    float aspect = _group_0_binding_0_fs.cam_right.w;\n    vec4 _e40 = _group_0_binding_0_fs.cam_fwd;\n    vec4 _e44 = _group_0_binding_0_fs.cam_right;\n    vec4 _e52 = _group_0_binding_0_fs.cam_up;\n    return normalize(((_e40.xyz + (_e44.xyz * ((ndc_x * aspect) * t))) + (_e52.xyz * (ndc_y * t))));\n}\n\nvec3 sky_color_srgb(vec2 uv_1) {\n    vec3 _e1 = compute_sky_ray(uv_1);\n    float _e5 = _group_0_binding_0_fs.flags.y;\n    if ((_e5 >= 1.5)) {\n        return mix(vec3(0.94, 0.95, 0.97), vec3(0.88, 0.91, 0.95), clamp(((_e1.z * 0.5) + 0.5), 0.0, 1.0));\n    }\n    float _e28 = _group_0_binding_0_fs.flags.w;\n    vec4 _e31 = _group_0_binding_0_fs.sun_dir;\n    vec3 _e33 = sky_color_srgb_dir(_e1, _e28, _e31.xyz);\n    return _e33;\n}\n\nvoid main() {\n    vec4 frag_coord = gl_FragCoord;\n    vec2 dims_f = max(vec2(uvec2(textureSize(_group_0_binding_1_fs, 0).xy)), vec2(1.0));\n    vec2 uv_2 = clamp((frag_coord.xy / dims_f), vec2(0.0), vec2(1.0));\n    vec3 _e15 = sky_color_srgb(uv_2);\n    _fs2p_location0 = vec4(_e15, 1.0);\n    return;\n}\n\n"
      }
    },
    "outline": {
      "wgsl": "// --- sky_math.wgsl ---\nfn sky_color_linear(dir: vec3<f32>, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.72, 0.78, 0.86), vec3<f32>(0.88, 0.56, 0.36), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.24, 0.44, 0.76), vec3<f32>(0.14, 0.24, 0.48), dusk * 0.45);\n    let ground = vec3<f32>(0.28, 0.27, 0.25);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + 0.30 * dusk));\n    if (ndir.z >= 0.0) {\n        return mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow;\n    }\n    return mix(horizon * 0.75, ground, clamp(-ndir.z * 2.5, 0.0, 1.0));\n}\n\nfn sky_color_srgb_dir(dir: vec3<f32>, has_site: f32, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.86, 0.90, 0.95), vec3<f32>(0.94, 0.78, 0.64), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.50, 0.68, 0.88), vec3<f32>(0.36, 0.48, 0.72), dusk * 0.45);\n    let ground = vec3<f32>(0.68, 0.71, 0.75);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.92, 0.78) * (pow(sun_dot, 12.0) * (0.04 + 0.14 * dusk));\n    if (ndir.z >= 0.0) {\n        return clamp(mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.7)) + glow, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    if (has_site > 0.5) {\n        return clamp(horizon * 0.98 + glow * 0.35, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    return clamp(mix(horizon * 0.96, ground, clamp(-ndir.z * 2.2, 0.0, 1.0)), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\nfn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {\n    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));\n    let lo = x * 12.92;\n    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;\n    return select(hi, lo, x <= vec3<f32>(0.0031308));\n}\n\nfn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {\n    let x = max(x_in, vec3<f32>(0.0));\n    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\n// --- composite_common.wgsl ---\nstruct CompositeUniforms {\n    proj: mat4x4<f32>,\n    inv_proj: mat4x4<f32>,\n    cam_fwd: vec4<f32>,     // w = tan(fovy/2) for perspective, 0 for ortho\n    cam_right: vec4<f32>,   // w = aspect\n    cam_up: vec4<f32>,\n    bg_color: vec4<f32>,\n    ssao_params: vec4<f32>, // x = radius, y = bias, z = strength, w = ssao_enabled\n    flags: vec4<f32>,       // x = is_ortho, y = style (0/1/2), z = quality (0/1), w = has_site_terrain\n    sun_dir: vec4<f32>,     // xyz = unit vector toward sun, w = 0\n};\n\n@group(0) @binding(0)\nvar<uniform> u: CompositeUniforms;\n\n@vertex\nfn vs_full(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {\n    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;\n    let y = f32(vi & 2u) * 2.0 - 1.0;\n    return vec4<f32>(x, y, 0.0, 1.0);\n}\n\nfn compute_sky_ray(uv: vec2<f32>) -> vec3<f32> {\n    let ndc_x = uv.x * 2.0 - 1.0;\n    let ndc_y = 1.0 - uv.y * 2.0;\n    if (u.flags.x > 0.5) {\n        return normalize(u.cam_fwd.xyz + u.cam_up.xyz * (ndc_y * 0.25));\n    }\n    let t = u.cam_fwd.w;\n    let aspect = u.cam_right.w;\n    return normalize(u.cam_fwd.xyz + u.cam_right.xyz * (ndc_x * aspect * t) + u.cam_up.xyz * (ndc_y * t));\n}\n\nfn sky_color_srgb(uv: vec2<f32>) -> vec3<f32> {\n    let dir = compute_sky_ray(uv);\n    if (u.flags.y >= 1.5) {\n        return mix(vec3<f32>(0.94, 0.95, 0.97), vec3<f32>(0.88, 0.91, 0.95), clamp(dir.z * 0.5 + 0.5, 0.0, 1.0));\n    }\n    return sky_color_srgb_dir(dir, u.flags.w, u.sun_dir.xyz);\n}\n\n// --- outline.wgsl ---\n@group(0) @binding(1)\nvar normal_tex: texture_2d<f32>;\n@group(0) @binding(2)\nvar depth_tex: texture_2d<f32>;\n@group(0) @binding(3)\nvar id_tex: texture_2d<u32>;\n\nfn outline_view_pos(uv: vec2<f32>, depth: f32) -> vec3<f32> {\n    let ndc_x = uv.x * 2.0 - 1.0;\n    let ndc_y = 1.0 - uv.y * 2.0;\n    if (u.flags.x > 0.5) {\n        let z_v = u.inv_proj[2][2] * depth + u.inv_proj[3][2];\n        return vec3<f32>(ndc_x * u.inv_proj[0][0], ndc_y * u.inv_proj[1][1], z_v);\n    }\n    let inv_w = 1.0 / (u.inv_proj[2][3] * depth + u.inv_proj[3][3]);\n    return vec3<f32>(\n        u.inv_proj[0][0] * ndc_x * inv_w,\n        u.inv_proj[1][1] * ndc_y * inv_w,\n        -inv_w,\n    );\n}\n\nfn outline_id_at(px: vec2<i32>, dims_i: vec2<i32>) -> u32 {\n    let p = clamp(px, vec2<i32>(0), dims_i - vec2<i32>(1));\n    let v = textureLoad(id_tex, p, 0);\n    return v.x | (v.y << 8u) | (v.z << 16u);\n}\n\n@fragment\nfn fs_outline(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {\n    let dims_u = textureDimensions(normal_tex, 0);\n    let dims_i = vec2<i32>(dims_u);\n    let dims_f = vec2<f32>(dims_u);\n    let px = clamp(vec2<i32>(frag_coord.xy), vec2<i32>(0), dims_i - vec2<i32>(1));\n    let id_c = outline_id_at(px, dims_i);\n    let depth = textureLoad(depth_tex, px, 0).x;\n    if (depth >= 0.99999 || id_c == 0u) {\n        return vec4<f32>(0.0, 0.0, 0.0, 0.0);\n    }\n    let uv = (vec2<f32>(px) + 0.5) / dims_f;\n    let n_v = normalize(textureLoad(normal_tex, px, 0).xyz * 2.0 - 1.0);\n    let pos_v = outline_view_pos(uv, depth);\n    let lin_c = max(-pos_v.z, 0.1);\n    let offsets = array<vec2<i32>, 4>(\n        vec2<i32>(-1, 0),\n        vec2<i32>(1, 0),\n        vec2<i32>(0, -1),\n        vec2<i32>(0, 1),\n    );\n    var max_n = 0.0;\n    var max_d = 0.0;\n    var id_edge = false;\n    for (var k: i32 = 0; k < 4; k = k + 1) {\n        let np = clamp(px + offsets[k], vec2<i32>(0), dims_i - vec2<i32>(1));\n        let nd = textureLoad(depth_tex, np, 0).x;\n        let nid = outline_id_at(np, dims_i);\n        if (nid != id_c) {\n            id_edge = true;\n        }\n        if (nd < 0.99999) {\n            let nuv = (vec2<f32>(np) + 0.5) / dims_f;\n            let nn = normalize(textureLoad(normal_tex, np, 0).xyz * 2.0 - 1.0);\n            let np_v = outline_view_pos(nuv, nd);\n            max_n = max(max_n, 1.0 - dot(n_v, nn));\n            max_d = max(max_d, abs(lin_c - max(-np_v.z, 0.1)) / lin_c);\n        } else {\n            max_d = 1.0;\n        }\n    }\n    if (u.flags.y >= 1.5) {\n        let ink = id_edge || max_n > 0.16 || max_d > 0.025;\n        return select(vec4<f32>(0.0), vec4<f32>(0.09, 0.11, 0.15, 1.0), ink);\n    }\n    let crease = clamp(smoothstep(0.22, 0.45, max_n) * 0.16 + smoothstep(0.03, 0.08, max_d) * 0.14, 0.0, 0.22);\n    return vec4<f32>(0.0, 0.0, 0.0, crease);\n}\n",
      "glsl": {
        "vs_full": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct CompositeUniforms {\n    mat4x4 proj;\n    mat4x4 inv_proj;\n    vec4 cam_fwd;\n    vec4 cam_right;\n    vec4 cam_up;\n    vec4 bg_color;\n    vec4 ssao_params;\n    vec4 flags;\n    vec4 sun_dir;\n};\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvoid main() {\n    uint vi = uint(gl_VertexID);\n    float x_2 = ((float(((vi << 1u) & 2u)) * 2.0) - 1.0);\n    float y = ((float((vi & 2u)) * 2.0) - 1.0);\n    gl_Position = vec4(x_2, y, 0.0, 1.0);\n    return;\n}\n\n",
        "fs_outline": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct CompositeUniforms {\n    mat4x4 proj;\n    mat4x4 inv_proj;\n    vec4 cam_fwd;\n    vec4 cam_right;\n    vec4 cam_up;\n    vec4 bg_color;\n    vec4 ssao_params;\n    vec4 flags;\n    vec4 sun_dir;\n};\nlayout(std140) uniform CompositeUniforms_block_0Fragment { CompositeUniforms _group_0_binding_0_fs; };\n\nuniform highp sampler2D _group_0_binding_1_fs;\n\nuniform highp sampler2D _group_0_binding_2_fs;\n\nuniform highp usampler2D _group_0_binding_3_fs;\n\nlayout(location = 0) out vec4 _fs2p_location0;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvec3 compute_sky_ray(vec2 uv) {\n    float ndc_x = ((uv.x * 2.0) - 1.0);\n    float ndc_y = (1.0 - (uv.y * 2.0));\n    float _e14 = _group_0_binding_0_fs.flags.x;\n    if ((_e14 > 0.5)) {\n        vec4 _e19 = _group_0_binding_0_fs.cam_fwd;\n        vec4 _e23 = _group_0_binding_0_fs.cam_up;\n        return normalize((_e19.xyz + (_e23.xyz * (ndc_y * 0.25))));\n    }\n    float t = _group_0_binding_0_fs.cam_fwd.w;\n    float aspect = _group_0_binding_0_fs.cam_right.w;\n    vec4 _e40 = _group_0_binding_0_fs.cam_fwd;\n    vec4 _e44 = _group_0_binding_0_fs.cam_right;\n    vec4 _e52 = _group_0_binding_0_fs.cam_up;\n    return normalize(((_e40.xyz + (_e44.xyz * ((ndc_x * aspect) * t))) + (_e52.xyz * (ndc_y * t))));\n}\n\nvec3 sky_color_srgb(vec2 uv_1) {\n    vec3 _e1 = compute_sky_ray(uv_1);\n    float _e5 = _group_0_binding_0_fs.flags.y;\n    if ((_e5 >= 1.5)) {\n        return mix(vec3(0.94, 0.95, 0.97), vec3(0.88, 0.91, 0.95), clamp(((_e1.z * 0.5) + 0.5), 0.0, 1.0));\n    }\n    float _e28 = _group_0_binding_0_fs.flags.w;\n    vec4 _e31 = _group_0_binding_0_fs.sun_dir;\n    vec3 _e33 = sky_color_srgb_dir(_e1, _e28, _e31.xyz);\n    return _e33;\n}\n\nvec3 outline_view_pos(vec2 uv_2, float depth) {\n    float ndc_x_1 = ((uv_2.x * 2.0) - 1.0);\n    float ndc_y_1 = (1.0 - (uv_2.y * 2.0));\n    float _e15 = _group_0_binding_0_fs.flags.x;\n    if ((_e15 > 0.5)) {\n        float _e22 = _group_0_binding_0_fs.inv_proj[2][2];\n        float _e28 = _group_0_binding_0_fs.inv_proj[3][2];\n        float z_v = ((_e22 * depth) + _e28);\n        float _e34 = _group_0_binding_0_fs.inv_proj[0][0];\n        float _e40 = _group_0_binding_0_fs.inv_proj[1][1];\n        return vec3((ndc_x_1 * _e34), (ndc_y_1 * _e40), z_v);\n    }\n    float _e47 = _group_0_binding_0_fs.inv_proj[2][3];\n    float _e53 = _group_0_binding_0_fs.inv_proj[3][3];\n    float inv_w = (1.0 / ((_e47 * depth) + _e53));\n    float _e61 = _group_0_binding_0_fs.inv_proj[0][0];\n    float _e68 = _group_0_binding_0_fs.inv_proj[1][1];\n    return vec3(((_e61 * ndc_x_1) * inv_w), ((_e68 * ndc_y_1) * inv_w), -(inv_w));\n}\n\nuint outline_id_at(ivec2 px, ivec2 dims_i) {\n    ivec2 p = min(max(px, ivec2(0)), (dims_i - ivec2(1)));\n    uvec4 v = texelFetch(_group_0_binding_3_fs, p, 0);\n    return ((v.x | (v.y << 8u)) | (v.z << 16u));\n}\n\nvoid main() {\n    vec4 frag_coord = gl_FragCoord;\n    bool local = false;\n    float max_n = 0.0;\n    float max_d = 0.0;\n    bool id_edge = false;\n    int k = 0;\n    bool local_1 = false;\n    bool local_2 = false;\n    uvec2 dims_u = uvec2(textureSize(_group_0_binding_1_fs, 0).xy);\n    ivec2 dims_i_1 = ivec2(dims_u);\n    vec2 dims_f = vec2(dims_u);\n    ivec2 px_1 = min(max(ivec2(frag_coord.xy), ivec2(0)), (dims_i_1 - ivec2(1)));\n    uint _e14 = outline_id_at(px_1, dims_i_1);\n    vec4 _e17 = texelFetch(_group_0_binding_2_fs, px_1, 0);\n    float depth_1 = _e17.x;\n    if (!((depth_1 >= 0.99999))) {\n        local = (_e14 == 0u);\n    } else {\n        local = true;\n    }\n    bool _e27 = local;\n    if (_e27) {\n        _fs2p_location0 = vec4(0.0, 0.0, 0.0, 0.0);\n        return;\n    }\n    vec2 uv_3 = ((vec2(px_1) + vec2(0.5)) / dims_f);\n    vec4 _e40 = texelFetch(_group_0_binding_1_fs, px_1, 0);\n    vec3 n_v = normalize(((_e40.xyz * 2.0) - vec3(1.0)));\n    vec3 _e48 = outline_view_pos(uv_3, depth_1);\n    float lin_c = max(-(_e48.z), 0.1);\n    ivec2 offsets[4] = ivec2[4](ivec2(-1, 0), ivec2(1, 0), ivec2(0, -1), ivec2(0, 1));\n    bool loop_init = true;\n    while(true) {\n        if (!loop_init) {\n            int _e126 = k;\n            k = (_e126 + 1);\n        }\n        loop_init = false;\n        int _e74 = k;\n        if ((_e74 < 4)) {\n        } else {\n            break;\n        }\n        {\n            int _e77 = k;\n            ivec2 np = min(max((px_1 + offsets[_e77]), ivec2(0)), (dims_i_1 - ivec2(1)));\n            vec4 _e88 = texelFetch(_group_0_binding_2_fs, np, 0);\n            float nd = _e88.x;\n            uint _e90 = outline_id_at(np, dims_i_1);\n            if ((_e90 != _e14)) {\n                id_edge = true;\n            }\n            if ((nd < 0.99999)) {\n                vec2 nuv = ((vec2(np) + vec2(0.5)) / dims_f);\n                vec4 _e102 = texelFetch(_group_0_binding_1_fs, np, 0);\n                vec3 nn = normalize(((_e102.xyz * 2.0) - vec3(1.0)));\n                vec3 _e110 = outline_view_pos(nuv, nd);\n                float _e111 = max_n;\n                max_n = max(_e111, (1.0 - dot(n_v, nn)));\n                float _e116 = max_d;\n                max_d = max(_e116, (abs((lin_c - max(-(_e110.z), 0.1))) / lin_c));\n            } else {\n                max_d = 1.0;\n            }\n        }\n    }\n    float _e132 = _group_0_binding_0_fs.flags.y;\n    if ((_e132 >= 1.5)) {\n        bool _e135 = id_edge;\n        if (!(_e135)) {\n            float _e139 = max_n;\n            local_1 = (_e139 > 0.16);\n        } else {\n            local_1 = true;\n        }\n        bool _e143 = local_1;\n        if (!(_e143)) {\n            float _e147 = max_d;\n            local_2 = (_e147 > 0.025);\n        } else {\n            local_2 = true;\n        }\n        bool ink = local_2;\n        _fs2p_location0 = (ink ? vec4(0.09, 0.11, 0.15, 1.0) : vec4(0.0));\n        return;\n    }\n    float _e160 = max_n;\n    float _e166 = max_d;\n    float crease = clamp(((smoothstep(0.22, 0.45, _e160) * 0.16) + (smoothstep(0.03, 0.08, _e166) * 0.14)), 0.0, 0.22);\n    _fs2p_location0 = vec4(0.0, 0.0, 0.0, crease);\n    return;\n}\n\n"
      }
    },
    "composite": {
      "wgsl": "// --- sky_math.wgsl ---\nfn sky_color_linear(dir: vec3<f32>, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.72, 0.78, 0.86), vec3<f32>(0.88, 0.56, 0.36), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.24, 0.44, 0.76), vec3<f32>(0.14, 0.24, 0.48), dusk * 0.45);\n    let ground = vec3<f32>(0.28, 0.27, 0.25);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + 0.30 * dusk));\n    if (ndir.z >= 0.0) {\n        return mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow;\n    }\n    return mix(horizon * 0.75, ground, clamp(-ndir.z * 2.5, 0.0, 1.0));\n}\n\nfn sky_color_srgb_dir(dir: vec3<f32>, has_site: f32, sun_dir: vec3<f32>) -> vec3<f32> {\n    let ndir = normalize(dir);\n    let sdir = normalize(sun_dir);\n    let elev = clamp(sdir.z, 0.0, 1.0);\n    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);\n    let horizon = mix(vec3<f32>(0.86, 0.90, 0.95), vec3<f32>(0.94, 0.78, 0.64), dusk * 0.55);\n    let zenith = mix(vec3<f32>(0.50, 0.68, 0.88), vec3<f32>(0.36, 0.48, 0.72), dusk * 0.45);\n    let ground = vec3<f32>(0.68, 0.71, 0.75);\n    let sun_dot = max(dot(ndir, sdir), 0.0);\n    let glow = vec3<f32>(1.0, 0.92, 0.78) * (pow(sun_dot, 12.0) * (0.04 + 0.14 * dusk));\n    if (ndir.z >= 0.0) {\n        return clamp(mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.7)) + glow, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    if (has_site > 0.5) {\n        return clamp(horizon * 0.98 + glow * 0.35, vec3<f32>(0.0), vec3<f32>(1.0));\n    }\n    return clamp(mix(horizon * 0.96, ground, clamp(-ndir.z * 2.2, 0.0, 1.0)), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\nfn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {\n    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));\n    let lo = x * 12.92;\n    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;\n    return select(hi, lo, x <= vec3<f32>(0.0031308));\n}\n\nfn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {\n    let x = max(x_in, vec3<f32>(0.0));\n    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));\n}\n\n// --- composite_common.wgsl ---\nstruct CompositeUniforms {\n    proj: mat4x4<f32>,\n    inv_proj: mat4x4<f32>,\n    cam_fwd: vec4<f32>,     // w = tan(fovy/2) for perspective, 0 for ortho\n    cam_right: vec4<f32>,   // w = aspect\n    cam_up: vec4<f32>,\n    bg_color: vec4<f32>,\n    ssao_params: vec4<f32>, // x = radius, y = bias, z = strength, w = ssao_enabled\n    flags: vec4<f32>,       // x = is_ortho, y = style (0/1/2), z = quality (0/1), w = has_site_terrain\n    sun_dir: vec4<f32>,     // xyz = unit vector toward sun, w = 0\n};\n\n@group(0) @binding(0)\nvar<uniform> u: CompositeUniforms;\n\n@vertex\nfn vs_full(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {\n    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;\n    let y = f32(vi & 2u) * 2.0 - 1.0;\n    return vec4<f32>(x, y, 0.0, 1.0);\n}\n\nfn compute_sky_ray(uv: vec2<f32>) -> vec3<f32> {\n    let ndc_x = uv.x * 2.0 - 1.0;\n    let ndc_y = 1.0 - uv.y * 2.0;\n    if (u.flags.x > 0.5) {\n        return normalize(u.cam_fwd.xyz + u.cam_up.xyz * (ndc_y * 0.25));\n    }\n    let t = u.cam_fwd.w;\n    let aspect = u.cam_right.w;\n    return normalize(u.cam_fwd.xyz + u.cam_right.xyz * (ndc_x * aspect * t) + u.cam_up.xyz * (ndc_y * t));\n}\n\nfn sky_color_srgb(uv: vec2<f32>) -> vec3<f32> {\n    let dir = compute_sky_ray(uv);\n    if (u.flags.y >= 1.5) {\n        return mix(vec3<f32>(0.94, 0.95, 0.97), vec3<f32>(0.88, 0.91, 0.95), clamp(dir.z * 0.5 + 0.5, 0.0, 1.0));\n    }\n    return sky_color_srgb_dir(dir, u.flags.w, u.sun_dir.xyz);\n}\n\n// --- composite.wgsl ---\n@group(0) @binding(1)\nvar color_tex: texture_2d<f32>;\n@group(0) @binding(2)\nvar normal_tex: texture_2d<f32>;\n@group(0) @binding(3)\nvar depth_tex: texture_2d<f32>;\n@group(0) @binding(4)\nvar id_tex: texture_2d<u32>;\n\nfn view_pos_from_depth(uv: vec2<f32>, depth: f32) -> vec3<f32> {\n    let ndc_x = uv.x * 2.0 - 1.0;\n    let ndc_y = 1.0 - uv.y * 2.0;\n    if (u.flags.x > 0.5) {\n        let z_v = u.inv_proj[2][2] * depth + u.inv_proj[3][2];\n        return vec3<f32>(ndc_x * u.inv_proj[0][0], ndc_y * u.inv_proj[1][1], z_v);\n    }\n    let inv_w = 1.0 / (u.inv_proj[2][3] * depth + u.inv_proj[3][3]);\n    return vec3<f32>(\n        u.inv_proj[0][0] * ndc_x * inv_w,\n        u.inv_proj[1][1] * ndc_y * inv_w,\n        -inv_w,\n    );\n}\n\nfn id_at(px: vec2<i32>, dims_i: vec2<i32>) -> u32 {\n    let p = clamp(px, vec2<i32>(0), dims_i - vec2<i32>(1));\n    let v = textureLoad(id_tex, p, 0);\n    return v.x | (v.y << 8u) | (v.z << 16u);\n}\n\nconst SAMPLE_COUNT: u32 = 24u;\nconst GOLDEN_ANGLE: f32 = 2.39996323;\n\n@fragment\nfn fs_composite(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {\n    let dims_u = textureDimensions(color_tex, 0);\n    let dims_i = vec2<i32>(dims_u);\n    let dims_f = vec2<f32>(dims_u);\n    let px = clamp(vec2<i32>(frag_coord.xy), vec2<i32>(0), dims_i - vec2<i32>(1));\n    let uv = (vec2<f32>(px) + 0.5) / dims_f;\n    let base = textureLoad(color_tex, px, 0);\n    let depth = textureLoad(depth_tex, px, 0).x;\n    let id_c = id_at(px, dims_i);\n    let sky = sky_color_srgb(uv);\n\n    if (depth >= 0.99999 && base.a < 0.01) {\n        return vec4<f32>(sky, 1.0);\n    }\n\n    if (depth < 0.99999 && base.a >= 0.25 && base.a < 0.75 && id_c == 0u) {\n        return vec4<f32>(base.rgb, 1.0);\n    }\n\n    if (depth >= 0.99999) {\n        return vec4<f32>(mix(sky, base.rgb, base.a), 1.0);\n    }\n    if (id_c == 0u) {\n        return vec4<f32>(base.rgb, 1.0);\n    }\n\n    var rgb = base.rgb;\n    let style = u.flags.y;\n    let is_presentation = u.flags.z > 0.5;\n    let n_sample = textureLoad(normal_tex, px, 0);\n    let n_v = normalize(n_sample.xyz * 2.0 - 1.0);\n    let pos_v = view_pos_from_depth(uv, depth);\n\n    if (u.ssao_params.w > 0.5) {\n        let ref_vec = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n_v.z) > 0.9);\n        let t0 = normalize(cross(ref_vec, n_v));\n        let b0 = cross(n_v, t0);\n\n        let rot_hash = fract(sin(dot(vec2<f32>(px), vec2<f32>(12.9898, 78.233))) * 43758.5453);\n        let angle = rot_hash * 6.2831853;\n        let ca = cos(angle);\n        let sa = sin(angle);\n        let tangent = t0 * ca + b0 * sa;\n        let bitangent = -t0 * sa + b0 * ca;\n\n        let radius = u.ssao_params.x;\n        let bias = u.ssao_params.y + max(-pos_v.z, 0.1) * 0.006;\n        let strength = u.ssao_params.z;\n        let max_dist = radius * 1.25;\n        let p00 = u.proj[0][0];\n        let p11 = u.proj[1][1];\n        let pos_clip_x = p00 * pos_v.x;\n        let pos_clip_y = p11 * pos_v.y;\n\n        var occlusion = 0.0;\n        for (var i: u32 = 0u; i < SAMPLE_COUNT; i = i + 1u) {\n            let fi = f32(i);\n            let z_t = 0.08 + 0.92 * ((fi + 0.5) / f32(SAMPLE_COUNT));\n            let r_xy = sqrt(max(1.0 - z_t * z_t, 0.0));\n            let phi = fi * GOLDEN_ANGLE;\n            let dir_t = vec3<f32>(cos(phi) * r_xy, sin(phi) * r_xy, z_t);\n\n            let r_idx = f32((i * 7u + 3u) % SAMPLE_COUNT) / f32(SAMPLE_COUNT - 1u);\n            let dist_r = radius * (0.12 + 0.88 * (r_idx * r_idx));\n            let sample_dir = tangent * dir_t.x + bitangent * dir_t.y + n_v * dir_t.z;\n            let sample_pos = pos_v + sample_dir * dist_r;\n\n            var s_uv = vec2<f32>(-1.0);\n            if (u.flags.x > 0.5) {\n                s_uv = vec2<f32>(\n                    sample_pos.x * p00 * 0.5 + 0.5,\n                    0.5 - sample_pos.y * p11 * 0.5,\n                );\n            } else {\n                let s_w = -sample_pos.z;\n                if (s_w <= 1e-5) {\n                    continue;\n                }\n                let inv_sw = 1.0 / s_w;\n                s_uv = vec2<f32>(\n                    (pos_clip_x + p00 * sample_dir.x * dist_r) * inv_sw * 0.5 + 0.5,\n                    0.5 - (pos_clip_y + p11 * sample_dir.y * dist_r) * inv_sw * 0.5,\n                );\n            }\n            if (s_uv.x < 0.0 || s_uv.x >= 1.0 || s_uv.y < 0.0 || s_uv.y >= 1.0) {\n                continue;\n            }\n            let s_px = clamp(vec2<i32>(s_uv * dims_f), vec2<i32>(0), dims_i - vec2<i32>(1));\n            let s_depth = textureLoad(depth_tex, s_px, 0).x;\n            if (s_depth >= 0.99999) {\n                continue;\n            }\n            let occ_pos = view_pos_from_depth((vec2<f32>(s_px) + 0.5) / dims_f, s_depth);\n            if (occ_pos.z >= sample_pos.z + bias) {\n                let dvec = occ_pos - pos_v;\n                let dist2 = dot(dvec, dvec);\n                if (dist2 <= max_dist * max_dist) {\n                    let weight = 1.0 - smoothstep(0.0, max_dist, sqrt(dist2));\n                    occlusion = occlusion + (0.35 + 0.65 * weight);\n                }\n            }\n        }\n        let ao = clamp(1.0 - (occlusion / f32(SAMPLE_COUNT)) * strength, 0.25, 1.0);\n        rgb = rgb * ao;\n    }\n\n    let do_edges = (style >= 1.5) || (is_presentation && u.ssao_params.w > 0.5);\n    if (do_edges) {\n        let lin_c = max(-pos_v.z, 0.1);\n        let offsets = array<vec2<i32>, 4>(\n            vec2<i32>(-1, 0),\n            vec2<i32>(1, 0),\n            vec2<i32>(0, -1),\n            vec2<i32>(0, 1),\n        );\n        var max_n = 0.0;\n        var max_d = 0.0;\n        var id_edge = false;\n        for (var k: i32 = 0; k < 4; k = k + 1) {\n            let np = clamp(px + offsets[k], vec2<i32>(0), dims_i - vec2<i32>(1));\n            let nd = textureLoad(depth_tex, np, 0).x;\n            let nid = id_at(np, dims_i);\n            if (nid != id_c) {\n                id_edge = true;\n            }\n            if (nd < 0.99999) {\n                let nuv = (vec2<f32>(np) + 0.5) / dims_f;\n                let nn = normalize(textureLoad(normal_tex, np, 0).xyz * 2.0 - 1.0);\n                let np_v = view_pos_from_depth(nuv, nd);\n                max_n = max(max_n, 1.0 - dot(n_v, nn));\n                max_d = max(max_d, abs(lin_c - max(-np_v.z, 0.1)) / lin_c);\n            } else {\n                max_d = 1.0;\n            }\n        }\n        if (style >= 1.5) {\n            let ink = id_edge || max_n > 0.16 || max_d > 0.025;\n            if (ink) {\n                rgb = vec3<f32>(0.09, 0.11, 0.15);\n            }\n        } else {\n            let crease = smoothstep(0.22, 0.45, max_n) * 0.16 + smoothstep(0.03, 0.08, max_d) * 0.14;\n            rgb = rgb * (1.0 - clamp(crease, 0.0, 0.22));\n        }\n    }\n\n    return vec4<f32>(rgb, 1.0);\n}\n",
      "glsl": {
        "vs_full": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct CompositeUniforms {\n    mat4x4 proj;\n    mat4x4 inv_proj;\n    vec4 cam_fwd;\n    vec4 cam_right;\n    vec4 cam_up;\n    vec4 bg_color;\n    vec4 ssao_params;\n    vec4 flags;\n    vec4 sun_dir;\n};\nconst uint SAMPLE_COUNT = 24u;\nconst float GOLDEN_ANGLE = 2.3999631;\n\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvoid main() {\n    uint vi = uint(gl_VertexID);\n    float x_2 = ((float(((vi << 1u) & 2u)) * 2.0) - 1.0);\n    float y = ((float((vi & 2u)) * 2.0) - 1.0);\n    gl_Position = vec4(x_2, y, 0.0, 1.0);\n    return;\n}\n\n",
        "fs_composite": "#version 300 es\n\nprecision highp float;\nprecision highp int;\n\nstruct CompositeUniforms {\n    mat4x4 proj;\n    mat4x4 inv_proj;\n    vec4 cam_fwd;\n    vec4 cam_right;\n    vec4 cam_up;\n    vec4 bg_color;\n    vec4 ssao_params;\n    vec4 flags;\n    vec4 sun_dir;\n};\nconst uint SAMPLE_COUNT = 24u;\nconst float GOLDEN_ANGLE = 2.3999631;\n\nlayout(std140) uniform CompositeUniforms_block_0Fragment { CompositeUniforms _group_0_binding_0_fs; };\n\nuniform highp sampler2D _group_0_binding_1_fs;\n\nuniform highp sampler2D _group_0_binding_2_fs;\n\nuniform highp sampler2D _group_0_binding_3_fs;\n\nuniform highp usampler2D _group_0_binding_4_fs;\n\nlayout(location = 0) out vec4 _fs2p_location0;\n\nvec3 sky_color_linear(vec3 dir, vec3 sun_dir) {\n    vec3 ndir = normalize(dir);\n    vec3 sdir = normalize(sun_dir);\n    float elev = clamp(sdir.z, 0.0, 1.0);\n    float dusk = (1.0 - smoothstep(0.05, 0.38, elev));\n    vec3 horizon = mix(vec3(0.72, 0.78, 0.86), vec3(0.88, 0.56, 0.36), (dusk * 0.55));\n    vec3 zenith = mix(vec3(0.24, 0.44, 0.76), vec3(0.14, 0.24, 0.48), (dusk * 0.45));\n    vec3 ground = vec3(0.28, 0.27, 0.25);\n    float sun_dot = max(dot(ndir, sdir), 0.0);\n    vec3 glow = (vec3(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + (0.3 * dusk))));\n    if ((ndir.z >= 0.0)) {\n        return (mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow);\n    }\n    return mix((horizon * 0.75), ground, clamp((-(ndir.z) * 2.5), 0.0, 1.0));\n}\n\nvec3 sky_color_srgb_dir(vec3 dir_1, float has_site, vec3 sun_dir_1) {\n    vec3 ndir_1 = normalize(dir_1);\n    vec3 sdir_1 = normalize(sun_dir_1);\n    float elev_1 = clamp(sdir_1.z, 0.0, 1.0);\n    float dusk_1 = (1.0 - smoothstep(0.05, 0.38, elev_1));\n    vec3 horizon_1 = mix(vec3(0.86, 0.9, 0.95), vec3(0.94, 0.78, 0.64), (dusk_1 * 0.55));\n    vec3 zenith_1 = mix(vec3(0.5, 0.68, 0.88), vec3(0.36, 0.48, 0.72), (dusk_1 * 0.45));\n    vec3 ground_1 = vec3(0.68, 0.71, 0.75);\n    float sun_dot_1 = max(dot(ndir_1, sdir_1), 0.0);\n    vec3 glow_1 = (vec3(1.0, 0.92, 0.78) * (pow(sun_dot_1, 12.0) * (0.04 + (0.14 * dusk_1))));\n    if ((ndir_1.z >= 0.0)) {\n        return clamp((mix(horizon_1, zenith_1, pow(clamp(ndir_1.z, 0.0, 1.0), 0.7)) + glow_1), vec3(0.0), vec3(1.0));\n    }\n    if ((has_site > 0.5)) {\n        return clamp(((horizon_1 * 0.98) + (glow_1 * 0.35)), vec3(0.0), vec3(1.0));\n    }\n    return clamp(mix((horizon_1 * 0.96), ground_1, clamp((-(ndir_1.z) * 2.2), 0.0, 1.0)), vec3(0.0), vec3(1.0));\n}\n\nvec3 linear_to_srgb(vec3 c) {\n    vec3 x = clamp(c, vec3(0.0), vec3(1.0));\n    vec3 lo = (x * 12.92);\n    vec3 hi = ((1.055 * pow(x, vec3(0.41666666))) - vec3(0.055));\n    return mix(hi, lo, lessThanEqual(x, vec3(0.0031308)));\n}\n\nvec3 aces_filmic(vec3 x_in) {\n    vec3 x_1 = max(x_in, vec3(0.0));\n    return clamp(((x_1 * ((2.51 * x_1) + vec3(0.03))) / ((x_1 * ((2.43 * x_1) + vec3(0.59))) + vec3(0.14))), vec3(0.0), vec3(1.0));\n}\n\nvec3 compute_sky_ray(vec2 uv) {\n    float ndc_x = ((uv.x * 2.0) - 1.0);\n    float ndc_y = (1.0 - (uv.y * 2.0));\n    float _e14 = _group_0_binding_0_fs.flags.x;\n    if ((_e14 > 0.5)) {\n        vec4 _e19 = _group_0_binding_0_fs.cam_fwd;\n        vec4 _e23 = _group_0_binding_0_fs.cam_up;\n        return normalize((_e19.xyz + (_e23.xyz * (ndc_y * 0.25))));\n    }\n    float t = _group_0_binding_0_fs.cam_fwd.w;\n    float aspect = _group_0_binding_0_fs.cam_right.w;\n    vec4 _e40 = _group_0_binding_0_fs.cam_fwd;\n    vec4 _e44 = _group_0_binding_0_fs.cam_right;\n    vec4 _e52 = _group_0_binding_0_fs.cam_up;\n    return normalize(((_e40.xyz + (_e44.xyz * ((ndc_x * aspect) * t))) + (_e52.xyz * (ndc_y * t))));\n}\n\nvec3 sky_color_srgb(vec2 uv_1) {\n    vec3 _e1 = compute_sky_ray(uv_1);\n    float _e5 = _group_0_binding_0_fs.flags.y;\n    if ((_e5 >= 1.5)) {\n        return mix(vec3(0.94, 0.95, 0.97), vec3(0.88, 0.91, 0.95), clamp(((_e1.z * 0.5) + 0.5), 0.0, 1.0));\n    }\n    float _e28 = _group_0_binding_0_fs.flags.w;\n    vec4 _e31 = _group_0_binding_0_fs.sun_dir;\n    vec3 _e33 = sky_color_srgb_dir(_e1, _e28, _e31.xyz);\n    return _e33;\n}\n\nvec3 view_pos_from_depth(vec2 uv_2, float depth) {\n    float ndc_x_1 = ((uv_2.x * 2.0) - 1.0);\n    float ndc_y_1 = (1.0 - (uv_2.y * 2.0));\n    float _e15 = _group_0_binding_0_fs.flags.x;\n    if ((_e15 > 0.5)) {\n        float _e22 = _group_0_binding_0_fs.inv_proj[2][2];\n        float _e28 = _group_0_binding_0_fs.inv_proj[3][2];\n        float z_v = ((_e22 * depth) + _e28);\n        float _e34 = _group_0_binding_0_fs.inv_proj[0][0];\n        float _e40 = _group_0_binding_0_fs.inv_proj[1][1];\n        return vec3((ndc_x_1 * _e34), (ndc_y_1 * _e40), z_v);\n    }\n    float _e47 = _group_0_binding_0_fs.inv_proj[2][3];\n    float _e53 = _group_0_binding_0_fs.inv_proj[3][3];\n    float inv_w = (1.0 / ((_e47 * depth) + _e53));\n    float _e61 = _group_0_binding_0_fs.inv_proj[0][0];\n    float _e68 = _group_0_binding_0_fs.inv_proj[1][1];\n    return vec3(((_e61 * ndc_x_1) * inv_w), ((_e68 * ndc_y_1) * inv_w), -(inv_w));\n}\n\nuint id_at(ivec2 px, ivec2 dims_i) {\n    ivec2 p = min(max(px, ivec2(0)), (dims_i - ivec2(1)));\n    uvec4 v = texelFetch(_group_0_binding_4_fs, p, 0);\n    return ((v.x | (v.y << 8u)) | (v.z << 16u));\n}\n\nvoid main() {\n    vec4 frag_coord = gl_FragCoord;\n    bool local = false;\n    bool local_1 = false;\n    bool local_2 = false;\n    bool local_3 = false;\n    vec3 rgb = vec3(0.0);\n    float occlusion = 0.0;\n    uint i = 0u;\n    vec2 s_uv = vec2(0.0);\n    bool local_4 = false;\n    bool local_5 = false;\n    bool local_6 = false;\n    bool local_7 = false;\n    bool local_8 = false;\n    float max_n = 0.0;\n    float max_d = 0.0;\n    bool id_edge = false;\n    int k = 0;\n    bool local_9 = false;\n    bool local_10 = false;\n    uvec2 dims_u = uvec2(textureSize(_group_0_binding_1_fs, 0).xy);\n    ivec2 dims_i_1 = ivec2(dims_u);\n    vec2 dims_f = vec2(dims_u);\n    ivec2 px_1 = min(max(ivec2(frag_coord.xy), ivec2(0)), (dims_i_1 - ivec2(1)));\n    vec2 uv_3 = ((vec2(px_1) + vec2(0.5)) / dims_f);\n    vec4 base = texelFetch(_group_0_binding_1_fs, px_1, 0);\n    vec4 _e24 = texelFetch(_group_0_binding_3_fs, px_1, 0);\n    float depth_1 = _e24.x;\n    uint _e26 = id_at(px_1, dims_i_1);\n    vec3 _e27 = sky_color_srgb(uv_3);\n    if ((depth_1 >= 0.99999)) {\n        local = (base.w < 0.01);\n    } else {\n        local = false;\n    }\n    bool _e36 = local;\n    if (_e36) {\n        _fs2p_location0 = vec4(_e27, 1.0);\n        return;\n    }\n    if ((depth_1 < 0.99999)) {\n        local_1 = (base.w >= 0.25);\n    } else {\n        local_1 = false;\n    }\n    bool _e47 = local_1;\n    if (_e47) {\n        local_2 = (base.w < 0.75);\n    } else {\n        local_2 = false;\n    }\n    bool _e54 = local_2;\n    if (_e54) {\n        local_3 = (_e26 == 0u);\n    } else {\n        local_3 = false;\n    }\n    bool _e60 = local_3;\n    if (_e60) {\n        _fs2p_location0 = vec4(base.xyz, 1.0);\n        return;\n    }\n    if ((depth_1 >= 0.99999)) {\n        _fs2p_location0 = vec4(mix(_e27, base.xyz, base.w), 1.0);\n        return;\n    }\n    if ((_e26 == 0u)) {\n        _fs2p_location0 = vec4(base.xyz, 1.0);\n        return;\n    }\n    rgb = base.xyz;\n    float style = _group_0_binding_0_fs.flags.y;\n    float _e85 = _group_0_binding_0_fs.flags.z;\n    bool is_presentation = (_e85 > 0.5);\n    vec4 n_sample = texelFetch(_group_0_binding_2_fs, px_1, 0);\n    vec3 n_v = normalize(((n_sample.xyz * 2.0) - vec3(1.0)));\n    vec3 _e98 = view_pos_from_depth(uv_3, depth_1);\n    float _e102 = _group_0_binding_0_fs.ssao_params.w;\n    if ((_e102 > 0.5)) {\n        vec3 ref_vec = ((abs(n_v.z) > 0.9) ? vec3(1.0, 0.0, 0.0) : vec3(0.0, 0.0, 1.0));\n        vec3 t0_ = normalize(cross(ref_vec, n_v));\n        vec3 b0_ = cross(n_v, t0_);\n        float rot_hash = fract((sin(dot(vec2(px_1), vec2(12.9898, 78.233))) * 43758.547));\n        float angle = (rot_hash * 6.2831855);\n        float ca = cos(angle);\n        float sa = sin(angle);\n        vec3 tangent = ((t0_ * ca) + (b0_ * sa));\n        vec3 bitangent = ((-(t0_) * sa) + (b0_ * ca));\n        float radius = _group_0_binding_0_fs.ssao_params.x;\n        float _e148 = _group_0_binding_0_fs.ssao_params.y;\n        float bias = (_e148 + (max(-(_e98.z), 0.1) * 0.006));\n        float strength = _group_0_binding_0_fs.ssao_params.z;\n        float max_dist = (radius * 1.25);\n        float p00_ = _group_0_binding_0_fs.proj[0][0];\n        float p11_ = _group_0_binding_0_fs.proj[1][1];\n        float pos_clip_x = (p00_ * _e98.x);\n        float pos_clip_y = (p11_ * _e98.y);\n        bool loop_init = true;\n        while(true) {\n            if (!loop_init) {\n                uint _e350 = i;\n                i = (_e350 + 1u);\n            }\n            loop_init = false;\n            uint _e180 = i;\n            if ((_e180 < SAMPLE_COUNT)) {\n            } else {\n                break;\n            }\n            {\n                uint _e183 = i;\n                float fi = float(_e183);\n                float z_t = (0.08 + (0.92 * ((fi + 0.5) / 24.0)));\n                float r_xy = sqrt(max((1.0 - (z_t * z_t)), 0.0));\n                float phi = (fi * GOLDEN_ANGLE);\n                vec3 dir_t = vec3((cos(phi) * r_xy), (sin(phi) * r_xy), z_t);\n                uint _e206 = i;\n                uint _e210 = ((_e206 * 7u) + 3u);\n                float r_idx = (float((_e210 - SAMPLE_COUNT * (_e210 / SAMPLE_COUNT))) / 23.0);\n                float dist_r = (radius * (0.12 + (0.88 * (r_idx * r_idx))));\n                vec3 sample_dir = (((tangent * dir_t.x) + (bitangent * dir_t.y)) + (n_v * dir_t.z));\n                vec3 sample_pos = (_e98 + (sample_dir * dist_r));\n                s_uv = vec2(-1.0);\n                float _e238 = _group_0_binding_0_fs.flags.x;\n                if ((_e238 > 0.5)) {\n                    s_uv = vec2((((sample_pos.x * p00_) * 0.5) + 0.5), (0.5 - ((sample_pos.y * p11_) * 0.5)));\n                } else {\n                    float s_w = -(sample_pos.z);\n                    if ((s_w <= 1e-5)) {\n                        continue;\n                    }\n                    float inv_sw = (1.0 / s_w);\n                    s_uv = vec2(((((pos_clip_x + ((p00_ * sample_dir.x) * dist_r)) * inv_sw) * 0.5) + 0.5), (0.5 - (((pos_clip_y + ((p11_ * sample_dir.y) * dist_r)) * inv_sw) * 0.5)));\n                }\n                float _e280 = s_uv.x;\n                if (!((_e280 < 0.0))) {\n                    float _e287 = s_uv.x;\n                    local_4 = (_e287 >= 1.0);\n                } else {\n                    local_4 = true;\n                }\n                bool _e291 = local_4;\n                if (!(_e291)) {\n                    float _e296 = s_uv.y;\n                    local_5 = (_e296 < 0.0);\n                } else {\n                    local_5 = true;\n                }\n                bool _e300 = local_5;\n                if (!(_e300)) {\n                    float _e305 = s_uv.y;\n                    local_6 = (_e305 >= 1.0);\n                } else {\n                    local_6 = true;\n                }\n                bool _e309 = local_6;\n                if (_e309) {\n                    continue;\n                }\n                vec2 _e310 = s_uv;\n                ivec2 s_px = min(max(ivec2((_e310 * dims_f)), ivec2(0)), (dims_i_1 - ivec2(1)));\n                vec4 _e321 = texelFetch(_group_0_binding_3_fs, s_px, 0);\n                float s_depth = _e321.x;\n                if ((s_depth >= 0.99999)) {\n                    continue;\n                }\n                vec3 _e330 = view_pos_from_depth(((vec2(s_px) + vec2(0.5)) / dims_f), s_depth);\n                if ((_e330.z >= (sample_pos.z + bias))) {\n                    vec3 dvec = (_e330 - _e98);\n                    float dist2_ = dot(dvec, dvec);\n                    if ((dist2_ <= (max_dist * max_dist))) {\n                        float weight = (1.0 - smoothstep(0.0, max_dist, sqrt(dist2_)));\n                        float _e344 = occlusion;\n                        occlusion = (_e344 + (0.35 + (0.65 * weight)));\n                    }\n                }\n            }\n        }\n        float _e353 = occlusion;\n        float ao = clamp((1.0 - ((_e353 / 24.0) * strength)), 0.25, 1.0);\n        vec3 _e362 = rgb;\n        rgb = (_e362 * ao);\n    }\n    if (!((style >= 1.5))) {\n        if (is_presentation) {\n            float _e374 = _group_0_binding_0_fs.ssao_params.w;\n            local_8 = (_e374 > 0.5);\n        } else {\n            local_8 = false;\n        }\n        bool _e378 = local_8;\n        local_7 = _e378;\n    } else {\n        local_7 = true;\n    }\n    bool do_edges = local_7;\n    if (do_edges) {\n        float lin_c = max(-(_e98.z), 0.1);\n        ivec2 offsets[4] = ivec2[4](ivec2(-1, 0), ivec2(1, 0), ivec2(0, -1), ivec2(0, 1));\n        bool loop_init_1 = true;\n        while(true) {\n            if (!loop_init_1) {\n                int _e458 = k;\n                k = (_e458 + 1);\n            }\n            loop_init_1 = false;\n            int _e406 = k;\n            if ((_e406 < 4)) {\n            } else {\n                break;\n            }\n            {\n                int _e409 = k;\n                ivec2 np = min(max((px_1 + offsets[_e409]), ivec2(0)), (dims_i_1 - ivec2(1)));\n                vec4 _e420 = texelFetch(_group_0_binding_3_fs, np, 0);\n                float nd = _e420.x;\n                uint _e422 = id_at(np, dims_i_1);\n                if ((_e422 != _e26)) {\n                    id_edge = true;\n                }\n                if ((nd < 0.99999)) {\n                    vec2 nuv = ((vec2(np) + vec2(0.5)) / dims_f);\n                    vec4 _e434 = texelFetch(_group_0_binding_2_fs, np, 0);\n                    vec3 nn = normalize(((_e434.xyz * 2.0) - vec3(1.0)));\n                    vec3 _e442 = view_pos_from_depth(nuv, nd);\n                    float _e443 = max_n;\n                    max_n = max(_e443, (1.0 - dot(n_v, nn)));\n                    float _e448 = max_d;\n                    max_d = max(_e448, (abs((lin_c - max(-(_e442.z), 0.1))) / lin_c));\n                } else {\n                    max_d = 1.0;\n                }\n            }\n        }\n        if ((style >= 1.5)) {\n            bool _e463 = id_edge;\n            if (!(_e463)) {\n                float _e467 = max_n;\n                local_9 = (_e467 > 0.16);\n            } else {\n                local_9 = true;\n            }\n            bool _e471 = local_9;\n            if (!(_e471)) {\n                float _e475 = max_d;\n                local_10 = (_e475 > 0.025);\n            } else {\n                local_10 = true;\n            }\n            bool ink = local_10;\n            if (ink) {\n                rgb = vec3(0.09, 0.11, 0.15);\n            }\n        } else {\n            float _e484 = max_n;\n            float _e490 = max_d;\n            float crease = ((smoothstep(0.22, 0.45, _e484) * 0.16) + (smoothstep(0.03, 0.08, _e490) * 0.14));\n            vec3 _e497 = rgb;\n            rgb = (_e497 * (1.0 - clamp(crease, 0.0, 0.22)));\n        }\n    }\n    vec3 _e504 = rgb;\n    _fs2p_location0 = vec4(_e504, 1.0);\n    return;\n}\n\n"
      }
    }
  }
};

// src/viewport/shaders.ts
var BIM_SHADERS2 = BIM_SHADERS;

// src/viewport/solar.ts
function isLeapYear(year) {
  return year % 4 === 0 && year % 100 !== 0 || year % 400 === 0;
}
function daysInMonth(year, month) {
  switch (month) {
    case 1:
    case 3:
    case 5:
    case 7:
    case 8:
    case 10:
    case 12:
      return 31;
    case 4:
    case 6:
    case 9:
    case 11:
      return 30;
    case 2:
      return isLeapYear(year) ? 29 : 28;
    default:
      return 0;
  }
}
function daysFromCivil(y, m, d) {
  const yy = y - (m <= 2 ? 1 : 0);
  const era = Math.floor((yy >= 0 ? yy : yy - 399) / 400);
  const yoe = yy - era * 400;
  const doy = Math.floor((153 * (m + (m > 2 ? -3 : 9)) + 2) / 5) + d - 1;
  const doe = yoe * 365 + Math.floor(yoe / 4) - Math.floor(yoe / 100) + doy;
  return era * 146097 + doe - 719468;
}
function modPos(x, m) {
  return (x % m + m) % m;
}
function deg2rad(deg) {
  return deg * Math.PI / 180;
}
function rad2deg(rad) {
  return rad * 180 / Math.PI;
}
function parseIso8601UnixSecs(input) {
  const s = input.trim();
  const match = /^(\d{4})-(\d{2})-(\d{2})[Tt ](\d{2}):(\d{2})(?::(\d{2}(?:\.\d+)?))?([Zz]|[+-]\d{2}(?::?\d{2})?)$/.exec(
    s
  );
  if (!match) {
    throw new Error(`invalid ISO-8601 timestamp "${input}" (must include Z or \xB1HH:MM offset)`);
  }
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  const hour = Number(match[4]);
  const minute = Number(match[5]);
  const second = match[6] ? Number(match[6]) : 0;
  const tz = match[7];
  if (year < 1900 || year > 2200) {
    throw new Error(`year ${year} out of supported range 1900..=2200`);
  }
  const dim = daysInMonth(year, month);
  if (dim === 0 || day < 1 || day > dim || hour > 23 || minute > 59 || second >= 60) {
    throw new Error(`invalid calendar date/time in "${input}"`);
  }
  let offsetSecs = 0;
  if (tz !== "Z" && tz !== "z") {
    const sign = tz[0] === "+" ? 1 : -1;
    const tail = tz.slice(1).replace(":", "");
    const oh = Number(tail.slice(0, 2));
    const om = tail.length === 4 ? Number(tail.slice(2, 4)) : 0;
    if (oh > 14 || om > 59 || oh === 14 && om > 0) {
      throw new Error(`timezone offset out of range in "${input}"`);
    }
    offsetSecs = sign * (oh * 3600 + om * 60);
  }
  const localSecs = daysFromCivil(year, month, day) * 86400 + hour * 3600 + minute * 60 + second;
  return localSecs - offsetSecs;
}
function atmosphericRefractionDeg(elevDeg) {
  if (elevDeg > 85) return 0;
  if (elevDeg > 5) {
    const te = Math.tan(deg2rad(elevDeg));
    return (58.1 / te - 0.07 / te ** 3 + 86e-6 / te ** 5) / 3600;
  }
  if (elevDeg > -0.575) {
    return (1735 + elevDeg * (-518.2 + elevDeg * (103.4 + elevDeg * (-12.79 + elevDeg * 0.711)))) / 3600;
  }
  return -20.772 / Math.tan(deg2rad(elevDeg)) / 3600;
}
function solarPositionIso(iso, latitudeDeg = 0, longitudeDeg = 0, trueNorthAngleRad = 0) {
  const unixSecs = parseIso8601UnixSecs(iso);
  const jd = 24405875e-1 + unixSecs / 86400;
  const t = (jd - 2451545) / 36525;
  const l0Deg = modPos(280.46646 + t * (36000.76983 + t * 3032e-7), 360);
  const mDeg = 357.52911 + t * (35999.05029 - 1537e-7 * t);
  const mRad = deg2rad(mDeg);
  const e = 0.016708634 - t * (42037e-9 + 1267e-10 * t);
  const cDeg = Math.sin(mRad) * (1.914602 - t * (4817e-6 + 14e-6 * t)) + Math.sin(2 * mRad) * (0.019993 - 101e-6 * t) + Math.sin(3 * mRad) * 289e-6;
  const trueLonDeg = l0Deg + cDeg;
  const omegaRad = deg2rad(125.04 - 1934.136 * t);
  const lambdaRad = deg2rad(trueLonDeg - 569e-5 - 478e-5 * Math.sin(omegaRad));
  const eps0Deg = 23 + (26 + (21.448 - t * (46.815 + t * (59e-5 - t * 1813e-6))) / 60) / 60;
  const epsRad = deg2rad(eps0Deg + 256e-5 * Math.cos(omegaRad));
  const decRad = Math.asin(Math.max(-1, Math.min(1, Math.sin(epsRad) * Math.sin(lambdaRad))));
  const l0Rad = deg2rad(l0Deg);
  const y = Math.tan(epsRad * 0.5) ** 2;
  const eotMin = 4 * rad2deg(
    y * Math.sin(2 * l0Rad) - 2 * e * Math.sin(mRad) + 4 * e * y * Math.sin(mRad) * Math.cos(2 * l0Rad) - 0.5 * y * y * Math.sin(4 * l0Rad) - 1.25 * e * e * Math.sin(2 * mRad)
  );
  const utcMinutes = modPos(unixSecs, 86400) / 60;
  const tstMin = modPos(utcMinutes + eotMin + 4 * longitudeDeg, 1440);
  const haDeg = tstMin * 0.25 < 0 ? tstMin * 0.25 + 180 : tstMin * 0.25 - 180;
  const haRad = deg2rad(haDeg);
  const latRad = deg2rad(Math.max(-90, Math.min(90, latitudeDeg)));
  const east = -Math.cos(decRad) * Math.sin(haRad);
  const north = Math.sin(decRad) * Math.cos(latRad) - Math.cos(decRad) * Math.sin(latRad) * Math.cos(haRad);
  const up = Math.max(
    -1,
    Math.min(
      1,
      Math.sin(decRad) * Math.sin(latRad) + Math.cos(decRad) * Math.cos(latRad) * Math.cos(haRad)
    )
  );
  const elevationDeg = rad2deg(Math.asin(up));
  const apparentElevationDeg = elevationDeg + atmosphericRefractionDeg(elevationDeg);
  const azimuthTrueDeg = modPos(rad2deg(Math.atan2(east, north)), 360);
  const azimuthModelDeg = modPos(azimuthTrueDeg - rad2deg(trueNorthAngleRad), 360);
  return {
    azimuthTrueDeg,
    azimuthModelDeg,
    elevationDeg,
    apparentElevationDeg,
    declinationDeg: rad2deg(decRad),
    equationOfTimeMin: eotMin
  };
}

// src/viewport/gizmos.ts
var SECTION_FACES = [
  { id: "minX", label: "Section -X face handle", axis: 0, isMax: false, sign: -1 },
  { id: "maxX", label: "Section +X face handle", axis: 0, isMax: true, sign: 1 },
  { id: "minY", label: "Section -Y face handle", axis: 1, isMax: false, sign: -1 },
  { id: "maxY", label: "Section +Y face handle", axis: 1, isMax: true, sign: 1 },
  { id: "minZ", label: "Section -Z face handle", axis: 2, isMax: false, sign: -1 },
  { id: "maxZ", label: "Section +Z face handle", axis: 2, isMax: true, sign: 1 }
];
var VIEW_PRESETS = [
  { id: "top", label: "Top", dir: [1e-3, -1e-3, 1] },
  { id: "front", label: "Front", dir: [0, -1, 0.08] },
  { id: "back", label: "Back", dir: [0, 1, 0.08] },
  { id: "left", label: "Left", dir: [-1, 0, 0.08] },
  { id: "right", label: "Right", dir: [1, 0, 0.08] },
  { id: "iso", label: "Iso", dir: [1, -1, 0.8] }
];
function projectWorld(vp, p, w, h) {
  const x = p[0], y = p[1], z = p[2];
  const cx = vp[0] * x + vp[4] * y + vp[8] * z + vp[12];
  const cy = vp[1] * x + vp[5] * y + vp[9] * z + vp[13];
  const cw = vp[3] * x + vp[7] * y + vp[11] * z + vp[15];
  if (!Number.isFinite(cw) || cw <= 0.05) return null;
  const ndcX = cx / cw;
  const ndcY = cy / cw;
  if (ndcX < -1.2 || ndcX > 1.2 || ndcY < -1.2 || ndcY > 1.2) return null;
  return [(ndcX * 0.5 + 0.5) * w, (0.5 - ndcY * 0.5) * h];
}
function mountViewportGizmos(canvas, cb) {
  if (typeof document === "undefined" || !canvas.parentElement) {
    return { sync() {
    }, dispose() {
    } };
  }
  const parent = canvas.parentElement;
  const prevPos = parent.style.position;
  if (getComputedStyle(parent).position === "static") {
    parent.style.position = "relative";
  }
  const overlay = document.createElement("div");
  overlay.dataset.testid = "viewport-gizmos";
  overlay.setAttribute("role", "region");
  overlay.setAttribute("aria-label", "3D viewport gizmos");
  overlay.style.cssText = "position:absolute;inset:0;pointer-events:none;overflow:hidden;z-index:10;font-family:ui-sans-serif,system-ui,sans-serif;";
  const cube = document.createElement("div");
  cube.dataset.testid = "view-cube";
  cube.setAttribute("role", "group");
  cube.setAttribute("aria-label", "Orientation view cube");
  cube.style.cssText = "position:absolute;top:12px;right:12px;display:grid;grid-template-columns:repeat(3,34px);gap:3px;padding:4px;border-radius:8px;background:rgba(15,23,42,0.72);backdrop-filter:blur(6px);pointer-events:auto;box-shadow:0 2px 10px rgba(0,0,0,0.28);";
  const presetButtons = /* @__PURE__ */ new Map();
  const onPresetClick = (dir) => {
    const cam = cb.getCamera();
    const dx = cam.eye[0] - cam.target[0];
    const dy = cam.eye[1] - cam.target[1];
    const dz = cam.eye[2] - cam.target[2];
    const dist = Math.max(2, Math.hypot(dx, dy, dz));
    const len = Math.hypot(dir[0], dir[1], dir[2]) || 1;
    cb.setCamera(
      [
        cam.target[0] + dir[0] / len * dist,
        cam.target[1] + dir[1] / len * dist,
        cam.target[2] + dir[2] / len * dist
      ],
      cam.target,
      cam.fovY
    );
  };
  for (const preset of VIEW_PRESETS) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.dataset.face = preset.id;
    btn.textContent = preset.label.slice(0, 3).toUpperCase();
    btn.setAttribute("aria-label", `Orient camera to ${preset.label} view`);
    btn.style.cssText = "height:24px;border:1px solid rgba(255,255,255,0.2);border-radius:4px;background:rgba(30,41,59,0.85);color:#f8fafc;font-size:10px;font-weight:600;cursor:pointer;padding:0;line-height:1;";
    btn.addEventListener("click", () => onPresetClick(preset.dir));
    cube.appendChild(btn);
    presetButtons.set(preset.id, btn);
  }
  overlay.appendChild(cube);
  const handlesRoot = document.createElement("div");
  handlesRoot.dataset.testid = "section-box-gizmo";
  handlesRoot.setAttribute("role", "group");
  handlesRoot.setAttribute("aria-label", "Section box face handles");
  handlesRoot.style.cssText = "position:absolute;inset:0;pointer-events:none;";
  const handleButtons = /* @__PURE__ */ new Map();
  let dragging = null;
  const onPointerMove = (ev) => {
    if (!dragging) return;
    const dx = ev.clientX - dragging.startX;
    const dy = ev.clientY - dragging.startY;
    const [ax, ay] = dragging.axisPxPerMetre;
    const denom = ax * ax + ay * ay;
    if (denom < 1e-6) return;
    const deltaM = (dx * ax + dy * ay) / denom;
    const min = [...dragging.startBox.min];
    const max = [...dragging.startBox.max];
    const { axis, isMax } = dragging.face;
    const minGap = 0.25;
    if (isMax) {
      max[axis] = Math.max(min[axis] + minGap, dragging.startBox.max[axis] + deltaM);
    } else {
      min[axis] = Math.min(max[axis] - minGap, dragging.startBox.min[axis] + deltaM);
    }
    cb.setSectionBox(min, max);
  };
  const onPointerUp = () => {
    if (!dragging) return;
    dragging = null;
    window.removeEventListener("pointermove", onPointerMove);
    window.removeEventListener("pointerup", onPointerUp);
  };
  const vpScratch = new Float32Array(16);
  for (const face of SECTION_FACES) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.dataset.handle = face.id;
    btn.textContent = `${face.sign > 0 ? "+" : "\u2212"}${"XYZ"[face.axis]}`;
    btn.setAttribute("aria-label", face.label);
    btn.style.cssText = "position:absolute;transform:translate(-50%,-50%);min-width:28px;height:20px;padding:0 4px;border-radius:999px;border:1px solid #0f172a;background:#f59e0b;color:#0f172a;font-size:10px;font-weight:700;cursor:grab;pointer-events:auto;box-shadow:0 1px 4px rgba(0,0,0,0.35);display:none;";
    btn.addEventListener("pointerdown", (ev) => {
      const box = cb.getSectionBox();
      if (!box) return;
      ev.preventDefault();
      ev.stopPropagation();
      const rect = canvas.getBoundingClientRect();
      const w = Math.max(1, rect.width || canvas.width || 1);
      const h = Math.max(1, rect.height || canvas.height || 1);
      computeViewProj(cb.getCamera(), w, h, false, vpScratch);
      const center = [
        0.5 * (box.min[0] + box.max[0]),
        0.5 * (box.min[1] + box.max[1]),
        0.5 * (box.min[2] + box.max[2])
      ];
      center[face.axis] = face.isMax ? box.max[face.axis] : box.min[face.axis];
      const next = [...center];
      next[face.axis] += 1;
      const p0 = projectWorld(vpScratch, center, w, h);
      const p1 = projectWorld(vpScratch, next, w, h);
      const axisPx = p0 && p1 && Math.hypot(p1[0] - p0[0], p1[1] - p0[1]) > 0.5 ? [p1[0] - p0[0], p1[1] - p0[1]] : [face.axis === 0 ? 40 : 0, face.axis === 2 ? -40 : 20];
      dragging = {
        face,
        startX: ev.clientX,
        startY: ev.clientY,
        startBox: { min: [...box.min], max: [...box.max] },
        axisPxPerMetre: axisPx
      };
      window.addEventListener("pointermove", onPointerMove);
      window.addEventListener("pointerup", onPointerUp);
    });
    btn.addEventListener("keydown", (ev) => {
      const box = cb.getSectionBox();
      if (!box) return;
      const step = ev.shiftKey ? 1 : 0.25;
      let delta = 0;
      if (ev.key === "ArrowRight" || ev.key === "ArrowUp") delta = step;
      else if (ev.key === "ArrowLeft" || ev.key === "ArrowDown") delta = -step;
      else return;
      ev.preventDefault();
      const min = [...box.min];
      const max = [...box.max];
      if (face.isMax) {
        max[face.axis] = Math.max(min[face.axis] + 0.25, max[face.axis] + delta);
      } else {
        min[face.axis] = Math.min(max[face.axis] - 0.25, min[face.axis] + delta);
      }
      cb.setSectionBox(min, max);
    });
    handlesRoot.appendChild(btn);
    handleButtons.set(face.id, btn);
  }
  overlay.appendChild(handlesRoot);
  const dimBar = document.createElement("div");
  dimBar.dataset.testid = "dimension-gizmo";
  dimBar.setAttribute("role", "status");
  dimBar.setAttribute("aria-label", "Live model and section dimensions");
  dimBar.style.cssText = "position:absolute;left:12px;bottom:12px;padding:4px 8px;border-radius:6px;background:rgba(15,23,42,0.72);color:#f8fafc;font-size:11px;font-variant-numeric:tabular-nums;pointer-events:auto;backdrop-filter:blur(6px);";
  overlay.appendChild(dimBar);
  parent.appendChild(overlay);
  const sync = () => {
    const cam = cb.getCamera();
    const box = cb.getSectionBox();
    const bounds = cb.getBounds();
    const rect = canvas.getBoundingClientRect();
    const w = Math.max(1, rect.width || canvas.width || 1);
    const h = Math.max(1, rect.height || canvas.height || 1);
    const basis = computeCameraBasis(cam, w, h);
    let bestId = "";
    let bestDot = -Infinity;
    for (const preset of VIEW_PRESETS) {
      const len = Math.hypot(preset.dir[0], preset.dir[1], preset.dir[2]) || 1;
      const dot = -(basis.fwd[0] * preset.dir[0] + basis.fwd[1] * preset.dir[1] + basis.fwd[2] * preset.dir[2]) / len;
      if (dot > bestDot) {
        bestDot = dot;
        bestId = preset.id;
      }
    }
    for (const [id, btn] of presetButtons) {
      btn.style.background = id === bestId ? "#2563eb" : "rgba(30,41,59,0.85)";
    }
    if (box) {
      computeViewProj(cam, w, h, false, vpScratch);
      for (const face of SECTION_FACES) {
        const btn = handleButtons.get(face.id);
        const p = [
          0.5 * (box.min[0] + box.max[0]),
          0.5 * (box.min[1] + box.max[1]),
          0.5 * (box.min[2] + box.max[2])
        ];
        p[face.axis] = face.isMax ? box.max[face.axis] : box.min[face.axis];
        const pt = projectWorld(vpScratch, p, w, h);
        if (pt) {
          btn.style.display = "inline-flex";
          btn.style.alignItems = "center";
          btn.style.justifyContent = "center";
          btn.style.left = `${Math.max(18, Math.min(w - 18, pt[0]))}px`;
          btn.style.top = `${Math.max(14, Math.min(h - 14, pt[1]))}px`;
        } else {
          btn.style.display = "none";
        }
      }
      const dx = (box.max[0] - box.min[0]).toFixed(2);
      const dy = (box.max[1] - box.min[1]).toFixed(2);
      const dz = (box.max[2] - box.min[2]).toFixed(2);
      dimBar.textContent = `Section: ${dx} \xD7 ${dy} \xD7 ${dz} m`;
    } else {
      for (const btn of handleButtons.values()) {
        btn.style.display = "none";
      }
      const dx = (bounds.maxX - bounds.minX).toFixed(2);
      const dy = (bounds.maxY - bounds.minY).toFixed(2);
      const dz = (bounds.maxZ - bounds.minZ).toFixed(2);
      dimBar.textContent = `Bounds: ${dx} \xD7 ${dy} \xD7 ${dz} m`;
    }
  };
  sync();
  const dispose = () => {
    window.removeEventListener("pointermove", onPointerMove);
    window.removeEventListener("pointerup", onPointerUp);
    overlay.remove();
    parent.style.position = prevPos;
  };
  return { sync, dispose };
}

// src/viewport/webgl2.ts
var SHADOW_SIZE = 2048;
var REFINE_DELAY_MS = 100;
var FRAME_UNIFORM_FLOATS = 120;
var COMPOSITE_UNIFORM_FLOATS = 60;
function compileShader(gl, type, source, label) {
  const shader = gl.createShader(type);
  if (!shader) throw new Error(`failed to create WebGL2 shader (${label})`);
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(shader) ?? "unknown compile error";
    gl.deleteShader(shader);
    throw new Error(`WebGL2 shader compile failed (${label}): ${log}`);
  }
  return shader;
}
function linkProgram(gl, vertSrc, fragSrc, label) {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vertSrc, `${label}:vs`);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fragSrc, `${label}:fs`);
  const program = gl.createProgram();
  if (!program) {
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    throw new Error(`failed to create WebGL2 program (${label})`);
  }
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(program) ?? "unknown link error";
    gl.deleteProgram(program);
    throw new Error(`WebGL2 program link failed (${label}): ${log}`);
  }
  bindStandardBlocks(gl, program);
  return program;
}
function bindStandardBlocks(gl, program) {
  for (const name of [
    "FrameUniforms_block_0Vertex",
    "FrameUniforms_block_0Fragment",
    "CompositeUniforms_block_0Fragment"
  ]) {
    const idx = gl.getUniformBlockIndex(program, name);
    if (idx !== gl.INVALID_INDEX) {
      gl.uniformBlockBinding(program, idx, 0);
    }
  }
  gl.useProgram(program);
  const b1 = gl.getUniformLocation(program, "_group_0_binding_1_fs");
  if (b1 !== null) gl.uniform1i(b1, 0);
  const b2 = gl.getUniformLocation(program, "_group_0_binding_2_fs");
  if (b2 !== null) gl.uniform1i(b2, 1);
}
function computeViewMatrix(camera, out) {
  const { eye, target } = camera;
  let fx = target[0] - eye[0];
  let fy = target[1] - eye[1];
  let fz = target[2] - eye[2];
  const dist = Math.hypot(fx, fy, fz);
  if (dist > 1e-12) {
    fx /= dist;
    fy /= dist;
    fz /= dist;
  } else {
    fx = 0;
    fy = 1;
    fz = 0;
  }
  const useYUp = Math.abs(fz) > 0.9999;
  const upx = 0, upy = useYUp ? 1 : 0, upz = useYUp ? 0 : 1;
  let rx = fy * upz - fz * upy;
  let ry = fz * upx - fx * upz;
  let rz = fx * upy - fy * upx;
  const rLen = Math.hypot(rx, ry, rz) || 1;
  rx /= rLen;
  ry /= rLen;
  rz /= rLen;
  const ux = ry * fz - rz * fy;
  const uy = rz * fx - rx * fz;
  const uz = rx * fy - ry * fx;
  const tx = -(rx * eye[0] + ry * eye[1] + rz * eye[2]);
  const ty = -(ux * eye[0] + uy * eye[1] + uz * eye[2]);
  const tz = fx * eye[0] + fy * eye[1] + fz * eye[2];
  out[0] = rx;
  out[1] = ux;
  out[2] = -fx;
  out[3] = 0;
  out[4] = ry;
  out[5] = uy;
  out[6] = -fy;
  out[7] = 0;
  out[8] = rz;
  out[9] = uz;
  out[10] = -fz;
  out[11] = 0;
  out[12] = tx;
  out[13] = ty;
  out[14] = tz;
  out[15] = 1;
}
function makeSectionCapQuad(box, axis, isMax, out) {
  const x0 = box.min[0], y0 = box.min[1], z0 = box.min[2];
  const x1 = box.max[0], y1 = box.max[1], z1 = box.max[2];
  const c = isMax ? box.max[axis] : box.min[axis];
  let pts;
  if (axis === 0) {
    pts = isMax ? [c, y0, z0, c, y1, z0, c, y1, z1, c, y0, z0, c, y1, z1, c, y0, z1] : [c, y0, z0, c, y1, z1, c, y1, z0, c, y0, z0, c, y0, z1, c, y1, z1];
  } else if (axis === 1) {
    pts = isMax ? [x0, c, z0, x0, c, z1, x1, c, z1, x0, c, z0, x1, c, z1, x1, c, z0] : [x0, c, z0, x1, c, z1, x0, c, z1, x0, c, z0, x1, c, z0, x1, c, z1];
  } else {
    pts = isMax ? [x0, y0, c, x1, y0, c, x1, y1, c, x0, y0, c, x1, y1, c, x0, y1, c] : [x0, y0, c, x1, y1, c, x1, y0, c, x0, y0, c, x0, y1, c, x1, y1, c];
  }
  out.set(pts);
}
function createWebGL2Viewport(canvas, model, opts) {
  const rawGl = canvas.getContext("webgl2", {
    alpha: false,
    antialias: true,
    depth: true,
    stencil: true,
    preserveDrawingBuffer: true,
    powerPreference: "high-performance"
  });
  if (!rawGl) {
    throw new Error("WebGL2 context unavailable");
  }
  const gl = rawGl;
  const chunkSize = opts?.lod?.chunkSize ?? 24;
  const maxInstancesPerFrame = opts?.lod?.maxInstancesPerFrame ?? 25e4;
  const pbrGlsl = BIM_SHADERS2.modules.pbr.glsl;
  const pickGlsl = BIM_SHADERS2.modules.pick.glsl;
  const shadowGlsl = BIM_SHADERS2.modules.shadow.glsl;
  const capGlsl = BIM_SHADERS2.modules.cap.glsl;
  const skyGlsl = BIM_SHADERS2.modules.sky.glsl;
  const opaqueProgram = linkProgram(gl, pbrGlsl.vs_main, pbrGlsl.fs_color_only, "pbr-opaque");
  const glassProgram = linkProgram(gl, pbrGlsl.vs_main, pbrGlsl.fs_glass, "pbr-glass");
  const pickProgram = linkProgram(gl, pickGlsl.vs_pick, pickGlsl.fs_pick, "pick");
  const shadowProgram = linkProgram(gl, shadowGlsl.vs_shadow, shadowGlsl.fs_shadow, "shadow");
  const stencilProgram = linkProgram(gl, capGlsl.vs_stencil, capGlsl.fs_stencil, "cap-stencil");
  const capProgram = linkProgram(gl, capGlsl.vs_cap, capGlsl.fs_cap, "cap-quad");
  const skyProgram = linkProgram(gl, skyGlsl.vs_full, skyGlsl.fs_sky, "sky");
  const frameUbo = gl.createBuffer();
  const frameData = new Float32Array(FRAME_UNIFORM_FLOATS);
  gl.bindBuffer(gl.UNIFORM_BUFFER, frameUbo);
  gl.bufferData(gl.UNIFORM_BUFFER, frameData.byteLength, gl.DYNAMIC_DRAW);
  const compUbo = gl.createBuffer();
  const compData = new Float32Array(COMPOSITE_UNIFORM_FLOATS);
  gl.bindBuffer(gl.UNIFORM_BUFFER, compUbo);
  gl.bufferData(gl.UNIFORM_BUFFER, compData.byteLength, gl.DYNAMIC_DRAW);
  const materialsTex = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, materialsTex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  const skyDimsTex = gl.createTexture();
  let skyTexW = 0;
  let skyTexH = 0;
  gl.bindTexture(gl.TEXTURE_2D, skyDimsTex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  const shadowTex = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, shadowTex);
  gl.texImage2D(
    gl.TEXTURE_2D,
    0,
    gl.DEPTH_COMPONENT32F,
    SHADOW_SIZE,
    SHADOW_SIZE,
    0,
    gl.DEPTH_COMPONENT,
    gl.FLOAT,
    null
  );
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_FUNC, gl.LEQUAL);
  const shadowFbo = gl.createFramebuffer();
  gl.bindFramebuffer(gl.FRAMEBUFFER, shadowFbo);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, shadowTex, 0);
  gl.drawBuffers([gl.NONE]);
  gl.readBuffer(gl.NONE);
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  const pickFbo = gl.createFramebuffer();
  const pickTex = gl.createTexture();
  const pickDepth = gl.createRenderbuffer();
  let pickW = 0;
  let pickH = 0;
  const pickPixel = new Uint8Array(4);
  const skyVao = gl.createVertexArray();
  const capQuadBuf = gl.createBuffer();
  const capQuadVerts = new Float32Array(18);
  const capVao = gl.createVertexArray();
  gl.bindVertexArray(capVao);
  gl.bindBuffer(gl.ARRAY_BUFFER, capQuadBuf);
  gl.bufferData(gl.ARRAY_BUFFER, capQuadVerts.byteLength, gl.DYNAMIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
  gl.bindVertexArray(null);
  const timer = new FrameTimer();
  let camera = defaultCamera();
  let sectionBox = null;
  let quality = "interactive";
  let effectiveTier = "interactive";
  let sun = defaultSun();
  let style = "realistic";
  let lastGeneration = -1;
  let shadowDirty = true;
  let renderPending = false;
  let disposed = false;
  let refineTimer = null;
  const viewProj = new Float32Array(16);
  const viewMat = new Float32Array(16);
  const lightViewProj = new Float32Array(16);
  const frustumPlanes = new Float32Array(24);
  let familyBuffers = [];
  let allChunks = [];
  let sceneBounds = {
    minX: -5,
    minY: -5,
    minZ: 0,
    maxX: 5,
    maxY: 5,
    maxZ: 5,
    cx: 0,
    cy: 0,
    cz: 2.5,
    radius: 10
  };
  let hasSiteTerrain = false;
  let terrainFade = [0, 0, 0, 0];
  let hasTransmissive = false;
  let gizmos = null;
  function freeFamilyBuffers() {
    for (const fb of familyBuffers) {
      gl.deleteBuffer(fb.posBuf);
      gl.deleteBuffer(fb.normBuf);
      gl.deleteBuffer(fb.matBuf);
      gl.deleteBuffer(fb.instBuf);
      gl.deleteVertexArray(fb.vaoMain);
    }
    familyBuffers = [];
    allChunks = [];
  }
  function uploadMaterials(matTable) {
    const src = matTable.length >= MATERIAL_STRIDE ? matTable : DEFAULT_MATERIAL_DATA;
    const matCount = Math.max(1, Math.floor(src.length / MATERIAL_STRIDE));
    const texData = new Float32Array(matCount * 3 * 4);
    for (let m = 0; m < matCount; m++) {
      const s = m * MATERIAL_STRIDE;
      const d = m * 12;
      for (let k = 0; k < 12; k++) {
        texData[d + k] = src[s + k] ?? 0;
      }
    }
    gl.bindTexture(gl.TEXTURE_2D, materialsTex);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA32F, 3, matCount, 0, gl.RGBA, gl.FLOAT, texData);
  }
  function uploadScene(data) {
    freeFamilyBuffers();
    uploadMaterials(data.materials);
    sceneBounds = data.bounds;
    hasSiteTerrain = data.hasSiteTerrain;
    terrainFade = data.terrainFade;
    hasTransmissive = data.hasTransmissive;
    const nextBuffers = [];
    const nextChunks = [];
    for (const fData of data.families) {
      const fam = fData.family;
      if (fam.vertexCount === 0 || fData.instanceCount === 0) continue;
      const posBuf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, posBuf);
      gl.bufferData(gl.ARRAY_BUFFER, fam.positions, gl.STATIC_DRAW);
      const normBuf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, normBuf);
      gl.bufferData(gl.ARRAY_BUFFER, fam.normals, gl.STATIC_DRAW);
      const matBuf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, matBuf);
      gl.bufferData(gl.ARRAY_BUFFER, fam.matIds, gl.STATIC_DRAW);
      const instBuf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, instBuf);
      gl.bufferData(gl.ARRAY_BUFFER, fData.instanceData, gl.STATIC_DRAW);
      const vaoMain = gl.createVertexArray();
      gl.bindVertexArray(vaoMain);
      gl.bindBuffer(gl.ARRAY_BUFFER, posBuf);
      gl.enableVertexAttribArray(0);
      gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
      gl.bindBuffer(gl.ARRAY_BUFFER, normBuf);
      gl.enableVertexAttribArray(1);
      gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 0, 0);
      gl.bindBuffer(gl.ARRAY_BUFFER, matBuf);
      gl.enableVertexAttribArray(2);
      gl.vertexAttribIPointer(2, 1, gl.UNSIGNED_INT, 0, 0);
      gl.bindBuffer(gl.ARRAY_BUFFER, instBuf);
      for (let c = 0; c < 4; c++) {
        gl.enableVertexAttribArray(3 + c);
        gl.vertexAttribPointer(3 + c, 4, gl.FLOAT, false, INSTANCE_STRIDE_BYTES, c * 16);
        gl.vertexAttribDivisor(3 + c, 1);
      }
      gl.enableVertexAttribArray(7);
      gl.vertexAttribIPointer(7, 1, gl.UNSIGNED_INT, INSTANCE_STRIDE_BYTES, 64);
      gl.vertexAttribDivisor(7, 1);
      gl.enableVertexAttribArray(8);
      gl.vertexAttribIPointer(8, 1, gl.UNSIGNED_INT, INSTANCE_STRIDE_BYTES, 68);
      gl.vertexAttribDivisor(8, 1);
      gl.bindVertexArray(null);
      nextBuffers.push({
        familyId: fam.familyId,
        posBuf,
        normBuf,
        matBuf,
        instBuf,
        vaoMain,
        opaqueVertexCount: fam.opaqueVertexCount,
        transparentVertexCount: fam.transparentVertexCount,
        instanceCount: fData.instanceCount,
        chunks: fData.chunks
      });
      for (const ch of fData.chunks) {
        nextChunks.push(ch);
      }
    }
    familyBuffers = nextBuffers;
    allChunks = nextChunks;
    lastGeneration = model.generation();
    shadowDirty = true;
    gizmos?.sync();
  }
  function ensureSkyDimsTex(w, h) {
    if (skyTexW === w && skyTexH === h) return;
    skyTexW = w;
    skyTexH = h;
    gl.bindTexture(gl.TEXTURE_2D, skyDimsTex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
  }
  function ensurePickTarget(w, h) {
    if (pickW === w && pickH === h) return;
    pickW = w;
    pickH = h;
    gl.bindTexture(gl.TEXTURE_2D, pickTex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8UI, w, h, 0, gl.RGBA_INTEGER, gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.bindRenderbuffer(gl.RENDERBUFFER, pickDepth);
    gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, w, h);
    gl.bindFramebuffer(gl.FRAMEBUFFER, pickFbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, pickTex, 0);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, pickDepth);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }
  function syncFrameUniforms(w, h, tier) {
    const sDir = sunDirection(sun.azimuthDeg, sun.elevationDeg);
    computeViewProj(camera, w, h, false, viewProj);
    computeViewMatrix(camera, viewMat);
    computeLightViewProj(sceneBounds, sDir, false, lightViewProj);
    extractFrustumPlanes(viewProj, frustumPlanes);
    frameData.fill(0);
    frameData.set(viewProj, 0);
    frameData.set(viewMat, 16);
    frameData.set(lightViewProj, 32);
    frameData[48] = camera.eye[0];
    frameData[49] = camera.eye[1];
    frameData[50] = camera.eye[2];
    frameData[51] = 1;
    frameData[52] = sDir[0];
    frameData[53] = sDir[1];
    frameData[54] = sDir[2];
    frameData[55] = tier === "presentation" ? 1 : 0;
    if (sectionBox) {
      frameData[56] = sectionBox.min[0];
      frameData[57] = sectionBox.min[1];
      frameData[58] = sectionBox.min[2];
      frameData[59] = 1;
      frameData[60] = sectionBox.max[0];
      frameData[61] = sectionBox.max[1];
      frameData[62] = sectionBox.max[2];
      frameData[63] = 1;
    }
    const cap = capColorForStyle(style);
    frameData[68] = cap[0];
    frameData[69] = cap[1];
    frameData[70] = cap[2];
    frameData[71] = cap[3];
    frameData[72] = BG_COLOR[0];
    frameData[73] = BG_COLOR[1];
    frameData[74] = BG_COLOR[2];
    frameData[75] = BG_COLOR[3];
    frameData[76] = styleToCode(style);
    frameData[77] = tier === "presentation" ? 1 : 0;
    frameData[78] = 1 / SHADOW_SIZE;
    frameData[79] = hasSiteTerrain ? 1 : 0;
    frameData[80] = terrainFade[0];
    frameData[81] = terrainFade[1];
    frameData[82] = terrainFade[2];
    frameData[83] = terrainFade[3];
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, frameData);
  }
  function bindChunkInstances(fb, startInstance) {
    const byteOff = startInstance * INSTANCE_STRIDE_BYTES;
    gl.bindBuffer(gl.ARRAY_BUFFER, fb.instBuf);
    for (let c = 0; c < 4; c++) {
      gl.vertexAttribPointer(3 + c, 4, gl.FLOAT, false, INSTANCE_STRIDE_BYTES, byteOff + c * 16);
    }
    gl.vertexAttribIPointer(7, 1, gl.UNSIGNED_INT, INSTANCE_STRIDE_BYTES, byteOff + 64);
    gl.vertexAttribIPointer(8, 1, gl.UNSIGNED_INT, INSTANCE_STRIDE_BYTES, byteOff + 68);
  }
  function renderShadowPass() {
    gl.bindFramebuffer(gl.FRAMEBUFFER, shadowFbo);
    gl.viewport(0, 0, SHADOW_SIZE, SHADOW_SIZE);
    gl.enable(gl.DEPTH_TEST);
    gl.depthMask(true);
    gl.disable(gl.CULL_FACE);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.useProgram(shadowProgram);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);
    for (const fb of familyBuffers) {
      if (fb.opaqueVertexCount === 0) continue;
      gl.bindVertexArray(fb.vaoMain);
      bindChunkInstances(fb, 0);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, fb.opaqueVertexCount, fb.instanceCount);
    }
    gl.bindVertexArray(null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    shadowDirty = false;
  }
  function renderSkyPass(w, h) {
    ensureSkyDimsTex(w, h);
    const basis = computeCameraBasis(camera, w, h);
    const sDir = sunDirection(sun.azimuthDeg, sun.elevationDeg);
    compData.fill(0);
    compData[32] = basis.fwd[0];
    compData[33] = basis.fwd[1];
    compData[34] = basis.fwd[2];
    compData[35] = basis.tanHalfFov;
    compData[36] = basis.right[0];
    compData[37] = basis.right[1];
    compData[38] = basis.right[2];
    compData[39] = basis.aspect;
    compData[40] = -basis.up[0];
    compData[41] = -basis.up[1];
    compData[42] = -basis.up[2];
    compData[43] = 0;
    compData[52] = 0;
    compData[53] = styleToCode(style);
    compData[54] = effectiveTier === "presentation" ? 1 : 0;
    compData[55] = hasSiteTerrain ? 1 : 0;
    compData[56] = sDir[0];
    compData[57] = sDir[1];
    compData[58] = sDir[2];
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, compUbo);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, compData);
    gl.useProgram(skyProgram);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, skyDimsTex);
    gl.disable(gl.DEPTH_TEST);
    gl.depthMask(false);
    gl.disable(gl.CULL_FACE);
    gl.bindVertexArray(skyVao);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.bindVertexArray(null);
  }
  function renderSectionCaps(fbMap) {
    if (!sectionBox) return;
    const planes = [
      { axis: 0, isMax: false, n: [-1, 0, 0, -sectionBox.min[0]] },
      { axis: 0, isMax: true, n: [1, 0, 0, sectionBox.max[0]] },
      { axis: 1, isMax: false, n: [0, -1, 0, -sectionBox.min[1]] },
      { axis: 1, isMax: true, n: [0, 1, 0, sectionBox.max[1]] },
      { axis: 2, isMax: false, n: [0, 0, -1, -sectionBox.min[2]] },
      { axis: 2, isMax: true, n: [0, 0, 1, sectionBox.max[2]] }
    ];
    gl.enable(gl.STENCIL_TEST);
    for (const p of planes) {
      frameData[64] = p.n[0];
      frameData[65] = p.n[1];
      frameData[66] = p.n[2];
      frameData[67] = p.n[3];
      gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);
      gl.bufferSubData(gl.UNIFORM_BUFFER, 256, frameData.subarray(64, 68));
      gl.clearStencil(0);
      gl.clear(gl.STENCIL_BUFFER_BIT);
      gl.colorMask(false, false, false, false);
      gl.depthMask(false);
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LESS);
      gl.disable(gl.CULL_FACE);
      gl.stencilFunc(gl.ALWAYS, 0, 255);
      gl.stencilOpSeparate(gl.FRONT, gl.KEEP, gl.KEEP, gl.INCR_WRAP);
      gl.stencilOpSeparate(gl.BACK, gl.KEEP, gl.KEEP, gl.DECR_WRAP);
      gl.stencilMask(255);
      gl.useProgram(stencilProgram);
      for (const fb of fbMap.values()) {
        if (fb.opaqueVertexCount === 0) continue;
        gl.bindVertexArray(fb.vaoMain);
        bindChunkInstances(fb, 0);
        gl.drawArraysInstanced(gl.TRIANGLES, 0, fb.opaqueVertexCount, fb.instanceCount);
      }
      gl.colorMask(true, true, true, true);
      gl.depthMask(true);
      gl.depthFunc(gl.LEQUAL);
      gl.stencilFunc(gl.NOTEQUAL, 0, 255);
      gl.stencilOp(gl.KEEP, gl.KEEP, gl.KEEP);
      gl.stencilMask(0);
      makeSectionCapQuad(sectionBox, p.axis, p.isMax, capQuadVerts);
      gl.bindBuffer(gl.ARRAY_BUFFER, capQuadBuf);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, capQuadVerts);
      gl.useProgram(capProgram);
      gl.bindVertexArray(capVao);
      gl.drawArrays(gl.TRIANGLES, 0, 6);
    }
    gl.stencilMask(255);
    gl.disable(gl.STENCIL_TEST);
    gl.bindVertexArray(null);
  }
  function renderFrame() {
    if (disposed) return;
    if (model.generation() !== lastGeneration) {
      uploadScene(extractCanonicalScene(model, chunkSize));
    }
    const t0 = performance.now();
    const w = Math.max(1, canvas.width);
    const h = Math.max(1, canvas.height);
    const tier = effectiveTier;
    syncFrameUniforms(w, h, tier);
    if (tier === "presentation" && shadowDirty) {
      renderShadowPass();
      gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);
    }
    const visibleChunks = selectVisibleChunks(
      allChunks,
      frustumPlanes,
      camera.eye,
      maxInstancesPerFrame
    );
    const fbMap = /* @__PURE__ */ new Map();
    for (const fb of familyBuffers) fbMap.set(fb.familyId, fb);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, w, h);
    gl.clearColor(BG_COLOR[0], BG_COLOR[1], BG_COLOR[2], 1);
    gl.clearDepth(1);
    gl.clearStencil(0);
    gl.colorMask(true, true, true, true);
    gl.depthMask(true);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT | gl.STENCIL_BUFFER_BIT);
    renderSkyPass(w, h);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);
    gl.useProgram(opaqueProgram);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, materialsTex);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, shadowTex);
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LESS);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    gl.disable(gl.CULL_FACE);
    for (const ch of visibleChunks) {
      const fb = fbMap.get(ch.familyId);
      if (!fb || fb.opaqueVertexCount === 0) continue;
      gl.bindVertexArray(fb.vaoMain);
      bindChunkInstances(fb, ch.start);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, fb.opaqueVertexCount, ch.count);
    }
    if (sectionBox && tier === "presentation") {
      renderSectionCaps(fbMap);
    }
    if (hasTransmissive) {
      gl.useProgram(glassProgram);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, materialsTex);
      gl.enable(gl.BLEND);
      gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      gl.depthMask(false);
      gl.disable(gl.CULL_FACE);
      for (const ch of visibleChunks) {
        const fb = fbMap.get(ch.familyId);
        if (!fb || fb.transparentVertexCount === 0) continue;
        gl.bindVertexArray(fb.vaoMain);
        bindChunkInstances(fb, ch.start);
        gl.drawArraysInstanced(
          gl.TRIANGLES,
          fb.opaqueVertexCount,
          fb.transparentVertexCount,
          ch.count
        );
      }
      gl.depthMask(true);
      gl.disable(gl.BLEND);
    }
    gl.bindVertexArray(null);
    gl.finish();
    timer.record(performance.now() - t0);
    gizmos?.sync();
  }
  function scheduleRender() {
    if (disposed || renderPending) return;
    renderPending = true;
    const run = () => {
      renderPending = false;
      renderFrame();
    };
    if (typeof requestAnimationFrame === "function") {
      requestAnimationFrame(run);
    } else {
      setTimeout(run, 0);
    }
  }
  function scheduleRefine() {
    if (refineTimer !== null) {
      clearTimeout(refineTimer);
      refineTimer = null;
    }
    if (quality === "presentation") {
      effectiveTier = "interactive";
      refineTimer = setTimeout(() => {
        refineTimer = null;
        if (!disposed && quality === "presentation") {
          effectiveTier = "presentation";
          renderFrame();
        }
      }, REFINE_DELAY_MS);
    }
  }
  uploadScene(extractCanonicalScene(model, chunkSize));
  renderFrame();
  const api = {
    backend: "webgl2",
    setCamera(eye, target, fovY) {
      camera = {
        eye: [eye[0], eye[1], eye[2]],
        target: [target[0], target[1], target[2]],
        fovY
      };
      scheduleRefine();
      scheduleRender();
    },
    setSectionBox(min, max) {
      sectionBox = normalizeSectionBox(min, max);
      shadowDirty = true;
      gizmos?.sync();
      scheduleRender();
    },
    setQuality(mode) {
      quality = mode;
      effectiveTier = mode;
      if (refineTimer !== null) {
        clearTimeout(refineTimer);
        refineTimer = null;
      }
      shadowDirty = true;
      scheduleRender();
    },
    setSun(azimuthDeg, elevationDeg) {
      sun = { azimuthDeg, elevationDeg };
      shadowDirty = true;
      scheduleRender();
    },
    setDateTime(iso) {
      let az;
      let el;
      if (typeof model.solarPosition === "function") {
        const parsed = JSON.parse(model.solarPosition(iso));
        az = parsed.azimuthDeg;
        el = parsed.elevationDeg;
      } else {
        const angles = solarPositionIso(iso, 0, 0, 0);
        az = angles.azimuthModelDeg;
        el = angles.elevationDeg;
      }
      sun = { azimuthDeg: az, elevationDeg: el };
      shadowDirty = true;
      scheduleRender();
    },
    setPhase(phaseId, optionId) {
      if (typeof model.setPhase === "function") {
        model.setPhase(phaseId, optionId);
      }
      uploadScene(extractCanonicalScene(model, chunkSize));
      renderFrame();
    },
    setStyle(nextStyle) {
      style = nextStyle;
      scheduleRender();
    },
    setVisibility(mask) {
      if (typeof model.setVisibility === "function") {
        model.setVisibility(JSON.stringify(mask));
      }
      uploadScene(extractCanonicalScene(model, chunkSize));
      renderFrame();
    },
    async pick(x, y) {
      if (disposed) return null;
      if (model.generation() !== lastGeneration) {
        uploadScene(extractCanonicalScene(model, chunkSize));
      }
      const w = Math.max(1, canvas.width);
      const h = Math.max(1, canvas.height);
      const pxCoord = cssToCanvasPixel(canvas, x, y, true);
      if (!pxCoord) return null;
      ensurePickTarget(w, h);
      syncFrameUniforms(w, h, effectiveTier);
      gl.bindFramebuffer(gl.FRAMEBUFFER, pickFbo);
      gl.viewport(0, 0, w, h);
      gl.clearBufferuiv(gl.COLOR, 0, new Uint32Array([0, 0, 0, 0]));
      gl.clearDepth(1);
      gl.clear(gl.DEPTH_BUFFER_BIT);
      gl.enable(gl.DEPTH_TEST);
      gl.depthMask(true);
      gl.disable(gl.BLEND);
      gl.disable(gl.CULL_FACE);
      gl.useProgram(pickProgram);
      gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, frameUbo);
      for (const fb of familyBuffers) {
        if (fb.opaqueVertexCount + fb.transparentVertexCount === 0) continue;
        gl.bindVertexArray(fb.vaoMain);
        bindChunkInstances(fb, 0);
        gl.drawArraysInstanced(
          gl.TRIANGLES,
          0,
          fb.opaqueVertexCount + fb.transparentVertexCount,
          fb.instanceCount
        );
      }
      gl.readPixels(pxCoord[0], pxCoord[1], 1, 1, gl.RGBA_INTEGER, gl.UNSIGNED_BYTE, pickPixel);
      gl.bindVertexArray(null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      const idVal = pickPixel[0] | pickPixel[1] << 8 | pickPixel[2] << 16;
      if (idVal === 0) return null;
      const name = model.entityName(idVal - 1);
      return name || null;
    },
    refresh() {
      uploadScene(extractCanonicalScene(model, chunkSize));
      renderFrame();
    },
    frameStats() {
      return timer.stats();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      if (refineTimer !== null) {
        clearTimeout(refineTimer);
        refineTimer = null;
      }
      gizmos?.dispose();
      freeFamilyBuffers();
      gl.deleteBuffer(frameUbo);
      gl.deleteBuffer(compUbo);
      gl.deleteBuffer(capQuadBuf);
      gl.deleteVertexArray(skyVao);
      gl.deleteVertexArray(capVao);
      gl.deleteTexture(materialsTex);
      gl.deleteTexture(skyDimsTex);
      gl.deleteTexture(shadowTex);
      gl.deleteTexture(pickTex);
      gl.deleteRenderbuffer(pickDepth);
      gl.deleteFramebuffer(shadowFbo);
      gl.deleteFramebuffer(pickFbo);
      gl.deleteProgram(opaqueProgram);
      gl.deleteProgram(glassProgram);
      gl.deleteProgram(pickProgram);
      gl.deleteProgram(shadowProgram);
      gl.deleteProgram(stencilProgram);
      gl.deleteProgram(capProgram);
      gl.deleteProgram(skyProgram);
    }
  };
  if (opts?.gizmos !== false) {
    gizmos = mountViewportGizmos(canvas, {
      getCamera: () => camera,
      getBounds: () => sceneBounds,
      getSectionBox: () => sectionBox,
      setCamera: (eye, target, fovY) => api.setCamera(eye, target, fovY),
      setSectionBox: (min, max) => api.setSectionBox(min, max)
    });
  }
  return api;
}

// src/viewport/webgpu.ts
var SHADOW_SIZE2 = 2048;
var REFINE_DELAY_MS2 = 100;
var FRAME_UNIFORM_BYTES = 480;
var COMPOSITE_UNIFORM_BYTES = 240;
function makeBuffer(device, data, usage, label) {
  const size = Math.max(16, Math.ceil(data.byteLength / 4) * 4);
  const buf = device.createBuffer({ label, size, usage: usage | GPUBufferUsage.COPY_DST });
  if (data.byteLength > 0) {
    device.queue.writeBuffer(buf, 0, data.buffer, data.byteOffset, data.byteLength);
  }
  return buf;
}
function computeViewMatrix2(camera, out) {
  const { eye, target } = camera;
  let fx = target[0] - eye[0];
  let fy = target[1] - eye[1];
  let fz = target[2] - eye[2];
  const dist = Math.hypot(fx, fy, fz);
  if (dist > 1e-12) {
    fx /= dist;
    fy /= dist;
    fz /= dist;
  } else {
    fx = 0;
    fy = 1;
    fz = 0;
  }
  const useYUp = Math.abs(fz) > 0.9999;
  const upx = 0, upy = useYUp ? 1 : 0, upz = useYUp ? 0 : 1;
  let rx = fy * upz - fz * upy;
  let ry = fz * upx - fx * upz;
  let rz = fx * upy - fy * upx;
  const rLen = Math.hypot(rx, ry, rz) || 1;
  rx /= rLen;
  ry /= rLen;
  rz /= rLen;
  const ux = ry * fz - rz * fy;
  const uy = rz * fx - rx * fz;
  const uz = rx * fy - ry * fx;
  const tx = -(rx * eye[0] + ry * eye[1] + rz * eye[2]);
  const ty = -(ux * eye[0] + uy * eye[1] + uz * eye[2]);
  const tz = fx * eye[0] + fy * eye[1] + fz * eye[2];
  out[0] = rx;
  out[1] = ux;
  out[2] = -fx;
  out[3] = 0;
  out[4] = ry;
  out[5] = uy;
  out[6] = -fy;
  out[7] = 0;
  out[8] = rz;
  out[9] = uz;
  out[10] = -fz;
  out[11] = 0;
  out[12] = tx;
  out[13] = ty;
  out[14] = tz;
  out[15] = 1;
}
var VERTEX_BUFFER_LAYOUTS = [
  { arrayStride: 12, stepMode: "vertex", attributes: [{ shaderLocation: 0, offset: 0, format: "float32x3" }] },
  { arrayStride: 12, stepMode: "vertex", attributes: [{ shaderLocation: 1, offset: 0, format: "float32x3" }] },
  { arrayStride: 4, stepMode: "vertex", attributes: [{ shaderLocation: 2, offset: 0, format: "uint32" }] },
  {
    arrayStride: INSTANCE_STRIDE_BYTES,
    stepMode: "instance",
    attributes: [
      { shaderLocation: 3, offset: 0, format: "float32x4" },
      { shaderLocation: 4, offset: 16, format: "float32x4" },
      { shaderLocation: 5, offset: 32, format: "float32x4" },
      { shaderLocation: 6, offset: 48, format: "float32x4" },
      { shaderLocation: 7, offset: 64, format: "uint32" },
      { shaderLocation: 8, offset: 68, format: "uint32" }
    ]
  }
];
async function createWebGPUViewport(canvas, model, adapter, useOffscreenPresent = false, opts) {
  let gpuCtx = null;
  let ctx2d = null;
  if (useOffscreenPresent) {
    ctx2d = canvas.getContext("2d");
    if (!ctx2d) {
      throw new Error("2D presentation context unavailable for offscreen WebGPU fallback");
    }
  } else {
    gpuCtx = canvas.getContext("webgpu");
    if (!gpuCtx) {
      throw new Error("WebGPU canvas context unavailable");
    }
  }
  const chunkSize = opts?.lod?.chunkSize ?? 24;
  const maxInstancesPerFrame = opts?.lod?.maxInstancesPerFrame ?? 25e4;
  const device = await adapter.requestDevice();
  const format = useOffscreenPresent ? "rgba8unorm" : navigator.gpu.getPreferredCanvasFormat();
  if (gpuCtx) {
    gpuCtx.configure({ device, format, alphaMode: "opaque" });
  }
  const pbrMod = device.createShaderModule({ label: "bim-pbr", code: BIM_SHADERS2.modules.pbr.wgsl });
  const pickMod = device.createShaderModule({ label: "bim-pick", code: BIM_SHADERS2.modules.pick.wgsl });
  const shadowMod = device.createShaderModule({ label: "bim-shadow", code: BIM_SHADERS2.modules.shadow.wgsl });
  const skyMod = device.createShaderModule({ label: "bim-sky", code: BIM_SHADERS2.modules.sky.wgsl });
  const frameUbo = device.createBuffer({
    label: "frame-ubo",
    size: FRAME_UNIFORM_BYTES,
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST
  });
  const compUbo = device.createBuffer({
    label: "composite-ubo",
    size: COMPOSITE_UNIFORM_BYTES,
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST
  });
  const shadowTex = device.createTexture({
    label: "shadow-depth",
    size: [SHADOW_SIZE2, SHADOW_SIZE2],
    format: "depth32float",
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING
  });
  const shadowView = shadowTex.createView();
  const shadowSampler = device.createSampler({
    compare: "less-equal",
    magFilter: "linear",
    minFilter: "linear"
  });
  const pbrBgl = device.createBindGroupLayout({
    entries: [
      { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
      { binding: 1, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: "unfilterable-float" } },
      { binding: 2, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: "depth" } },
      { binding: 3, visibility: GPUShaderStage.FRAGMENT, sampler: { type: "comparison" } }
    ]
  });
  const shadowBgl = device.createBindGroupLayout({
    entries: [
      { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } }
    ]
  });
  const skyBgl = device.createBindGroupLayout({
    entries: [
      { binding: 0, visibility: GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
      { binding: 1, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: "float" } }
    ]
  });
  const [opaquePipeline, glassPipeline, pickPipeline, shadowPipeline, skyPipeline] = await Promise.all([
    device.createRenderPipelineAsync({
      label: "pbr-opaque",
      layout: device.createPipelineLayout({ bindGroupLayouts: [pbrBgl] }),
      vertex: { module: pbrMod, entryPoint: "vs_main", buffers: VERTEX_BUFFER_LAYOUTS },
      fragment: { module: pbrMod, entryPoint: "fs_color_only", targets: [{ format }] },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "less" }
    }),
    device.createRenderPipelineAsync({
      label: "pbr-glass",
      layout: device.createPipelineLayout({ bindGroupLayouts: [pbrBgl] }),
      vertex: { module: pbrMod, entryPoint: "vs_main", buffers: VERTEX_BUFFER_LAYOUTS },
      fragment: {
        module: pbrMod,
        entryPoint: "fs_glass",
        targets: [
          {
            format,
            blend: {
              color: { srcFactor: "src-alpha", dstFactor: "one-minus-src-alpha", operation: "add" },
              alpha: { srcFactor: "one", dstFactor: "one-minus-src-alpha", operation: "add" }
            }
          }
        ]
      },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: false, depthCompare: "less" }
    }),
    device.createRenderPipelineAsync({
      label: "pick",
      layout: device.createPipelineLayout({ bindGroupLayouts: [shadowBgl] }),
      vertex: { module: pickMod, entryPoint: "vs_pick", buffers: VERTEX_BUFFER_LAYOUTS },
      fragment: { module: pickMod, entryPoint: "fs_pick", targets: [{ format: "rgba8uint" }] },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: { format: "depth24plus", depthWriteEnabled: true, depthCompare: "less" }
    }),
    device.createRenderPipelineAsync({
      label: "shadow",
      layout: device.createPipelineLayout({ bindGroupLayouts: [shadowBgl] }),
      vertex: { module: shadowMod, entryPoint: "vs_shadow", buffers: VERTEX_BUFFER_LAYOUTS },
      fragment: { module: shadowMod, entryPoint: "fs_shadow", targets: [] },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: { format: "depth32float", depthWriteEnabled: true, depthCompare: "less" }
    }),
    device.createRenderPipelineAsync({
      label: "sky",
      layout: device.createPipelineLayout({ bindGroupLayouts: [skyBgl] }),
      vertex: { module: skyMod, entryPoint: "vs_full" },
      fragment: { module: skyMod, entryPoint: "fs_sky", targets: [{ format }] },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: false, depthCompare: "always" }
    })
  ]);
  const shadowBindGroup = device.createBindGroup({
    layout: shadowBgl,
    entries: [{ binding: 0, resource: { buffer: frameUbo } }]
  });
  let materialsTex = null;
  let pbrBindGroup = null;
  let depthTex = null;
  let skyDimsTex = null;
  let skyBindGroup = null;
  let targetW = 0;
  let targetH = 0;
  let families = [];
  let allChunks = [];
  let sceneBounds = {
    minX: -5,
    minY: -5,
    minZ: 0,
    maxX: 5,
    maxY: 5,
    maxZ: 5,
    cx: 0,
    cy: 0,
    cz: 2.5,
    radius: 10
  };
  let hasSiteTerrain = false;
  let terrainFade = [0, 0, 0, 0];
  let hasTransmissive = false;
  const timer = new FrameTimer();
  let camera = defaultCamera();
  let sectionBox = null;
  let quality = "interactive";
  let effectiveTier = "interactive";
  let sun = defaultSun();
  let style = "realistic";
  let lastGeneration = -1;
  let shadowDirty = true;
  let renderPending = false;
  let disposed = false;
  let refineTimer = null;
  let gizmos = null;
  const frameData = new Float32Array(FRAME_UNIFORM_BYTES / 4);
  const compData = new Float32Array(COMPOSITE_UNIFORM_BYTES / 4);
  const viewProj = new Float32Array(16);
  const viewMat = new Float32Array(16);
  const lightViewProj = new Float32Array(16);
  const frustumPlanes = new Float32Array(24);
  const frustumPlanesGl = new Float32Array(24);
  function freeFamilies() {
    for (const f of families) {
      f.posBuf.destroy();
      f.normBuf.destroy();
      f.matBuf.destroy();
      f.instBuf.destroy();
    }
    families = [];
    allChunks = [];
  }
  function uploadScene(data) {
    freeFamilies();
    materialsTex?.destroy();
    const matSrc = data.materials.length >= MATERIAL_STRIDE ? data.materials : DEFAULT_MATERIAL_DATA;
    const matCount = Math.max(1, Math.floor(matSrc.length / MATERIAL_STRIDE));
    const texData = new Float32Array(matCount * 3 * 4);
    for (let m = 0; m < matCount; m++) {
      const s = m * MATERIAL_STRIDE;
      const d = m * 12;
      for (let k = 0; k < 12; k++) {
        texData[d + k] = matSrc[s + k] ?? 0;
      }
    }
    materialsTex = device.createTexture({
      label: "materials-tex",
      size: [3, matCount],
      format: "rgba32float",
      usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST
    });
    device.queue.writeTexture(
      { texture: materialsTex },
      texData,
      { bytesPerRow: 3 * 16 },
      [3, matCount]
    );
    pbrBindGroup = device.createBindGroup({
      layout: pbrBgl,
      entries: [
        { binding: 0, resource: { buffer: frameUbo } },
        { binding: 1, resource: materialsTex.createView() },
        { binding: 2, resource: shadowView },
        { binding: 3, resource: shadowSampler }
      ]
    });
    sceneBounds = data.bounds;
    hasSiteTerrain = data.hasSiteTerrain;
    terrainFade = data.terrainFade;
    hasTransmissive = data.hasTransmissive;
    const nextFams = [];
    const nextChunks = [];
    for (const fData of data.families) {
      const fam = fData.family;
      if (fam.vertexCount === 0 || fData.instanceCount === 0) continue;
      nextFams.push({
        familyId: fam.familyId,
        posBuf: makeBuffer(device, fam.positions, GPUBufferUsage.VERTEX, `fam-${fam.familyId}-pos`),
        normBuf: makeBuffer(device, fam.normals, GPUBufferUsage.VERTEX, `fam-${fam.familyId}-norm`),
        matBuf: makeBuffer(device, fam.matIds, GPUBufferUsage.VERTEX, `fam-${fam.familyId}-mat`),
        instBuf: makeBuffer(device, new Uint8Array(fData.instanceData), GPUBufferUsage.VERTEX, `fam-${fam.familyId}-inst`),
        opaqueVertexCount: fam.opaqueVertexCount,
        transparentVertexCount: fam.transparentVertexCount,
        instanceCount: fData.instanceCount
      });
      for (const ch of fData.chunks) nextChunks.push(ch);
    }
    families = nextFams;
    allChunks = nextChunks;
    lastGeneration = model.generation();
    shadowDirty = true;
    gizmos?.sync();
  }
  function ensureSizeTargets(w, h) {
    if (targetW === w && targetH === h && depthTex && skyDimsTex && skyBindGroup) return;
    targetW = w;
    targetH = h;
    depthTex?.destroy();
    skyDimsTex?.destroy();
    depthTex = device.createTexture({
      label: "main-depth",
      size: [w, h],
      format: "depth24plus-stencil8",
      usage: GPUTextureUsage.RENDER_ATTACHMENT
    });
    skyDimsTex = device.createTexture({
      label: "sky-dims",
      size: [w, h],
      format: "rgba8unorm",
      usage: GPUTextureUsage.TEXTURE_BINDING
    });
    skyBindGroup = device.createBindGroup({
      layout: skyBgl,
      entries: [
        { binding: 0, resource: { buffer: compUbo } },
        { binding: 1, resource: skyDimsTex.createView() }
      ]
    });
  }
  function syncUniforms(w, h, tier) {
    const sDir = sunDirection(sun.azimuthDeg, sun.elevationDeg);
    computeViewProj(camera, w, h, true, viewProj);
    computeViewProj(camera, w, h, false, frustumPlanesGl);
    extractFrustumPlanes(frustumPlanesGl, frustumPlanes);
    computeViewMatrix2(camera, viewMat);
    computeLightViewProj(sceneBounds, sDir, true, lightViewProj);
    frameData.fill(0);
    frameData.set(viewProj, 0);
    frameData.set(viewMat, 16);
    frameData.set(lightViewProj, 32);
    frameData[48] = camera.eye[0];
    frameData[49] = camera.eye[1];
    frameData[50] = camera.eye[2];
    frameData[51] = 1;
    frameData[52] = sDir[0];
    frameData[53] = sDir[1];
    frameData[54] = sDir[2];
    frameData[55] = tier === "presentation" ? 1 : 0;
    if (sectionBox) {
      frameData[56] = sectionBox.min[0];
      frameData[57] = sectionBox.min[1];
      frameData[58] = sectionBox.min[2];
      frameData[59] = 1;
      frameData[60] = sectionBox.max[0];
      frameData[61] = sectionBox.max[1];
      frameData[62] = sectionBox.max[2];
      frameData[63] = 1;
    }
    const cap = capColorForStyle(style);
    frameData[68] = cap[0];
    frameData[69] = cap[1];
    frameData[70] = cap[2];
    frameData[71] = cap[3];
    frameData[72] = BG_COLOR[0];
    frameData[73] = BG_COLOR[1];
    frameData[74] = BG_COLOR[2];
    frameData[75] = BG_COLOR[3];
    frameData[76] = styleToCode(style);
    frameData[77] = tier === "presentation" ? 1 : 0;
    frameData[78] = 1 / SHADOW_SIZE2;
    frameData[79] = hasSiteTerrain ? 1 : 0;
    frameData[80] = terrainFade[0];
    frameData[81] = terrainFade[1];
    frameData[82] = terrainFade[2];
    frameData[83] = terrainFade[3];
    device.queue.writeBuffer(frameUbo, 0, frameData);
    const basis = computeCameraBasis(camera, w, h);
    compData.fill(0);
    compData[32] = basis.fwd[0];
    compData[33] = basis.fwd[1];
    compData[34] = basis.fwd[2];
    compData[35] = basis.tanHalfFov;
    compData[36] = basis.right[0];
    compData[37] = basis.right[1];
    compData[38] = basis.right[2];
    compData[39] = basis.aspect;
    compData[40] = basis.up[0];
    compData[41] = basis.up[1];
    compData[42] = basis.up[2];
    compData[53] = styleToCode(style);
    compData[54] = tier === "presentation" ? 1 : 0;
    compData[55] = hasSiteTerrain ? 1 : 0;
    compData[56] = sDir[0];
    compData[57] = sDir[1];
    compData[58] = sDir[2];
    device.queue.writeBuffer(compUbo, 0, compData);
  }
  function renderFrame() {
    if (disposed) return;
    if (model.generation() !== lastGeneration) {
      uploadScene(extractCanonicalScene(model, chunkSize));
    }
    const t0 = performance.now();
    const w = Math.max(1, canvas.width);
    const h = Math.max(1, canvas.height);
    ensureSizeTargets(w, h);
    syncUniforms(w, h, effectiveTier);
    const encoder = device.createCommandEncoder();
    if (effectiveTier === "presentation" && shadowDirty) {
      const sp = encoder.beginRenderPass({
        colorAttachments: [],
        depthStencilAttachment: {
          view: shadowView,
          depthClearValue: 1,
          depthLoadOp: "clear",
          depthStoreOp: "store"
        }
      });
      sp.setPipeline(shadowPipeline);
      sp.setBindGroup(0, shadowBindGroup);
      for (const f of families) {
        if (f.opaqueVertexCount === 0) continue;
        sp.setVertexBuffer(0, f.posBuf);
        sp.setVertexBuffer(1, f.normBuf);
        sp.setVertexBuffer(2, f.matBuf);
        sp.setVertexBuffer(3, f.instBuf);
        sp.draw(f.opaqueVertexCount, f.instanceCount, 0, 0);
      }
      sp.end();
      shadowDirty = false;
    }
    const visibleChunks = selectVisibleChunks(allChunks, frustumPlanes, camera.eye, maxInstancesPerFrame);
    const famMap = /* @__PURE__ */ new Map();
    for (const f of families) famMap.set(f.familyId, f);
    const offTex = useOffscreenPresent ? device.createTexture({
      size: [w, h],
      format,
      usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC
    }) : null;
    const colorView = offTex ? offTex.createView() : gpuCtx.getCurrentTexture().createView();
    const pass = encoder.beginRenderPass({
      colorAttachments: [
        {
          view: colorView,
          clearValue: { r: BG_COLOR[0], g: BG_COLOR[1], b: BG_COLOR[2], a: 1 },
          loadOp: "clear",
          storeOp: "store"
        }
      ],
      depthStencilAttachment: {
        view: depthTex.createView(),
        depthClearValue: 1,
        depthLoadOp: "clear",
        depthStoreOp: "store",
        stencilClearValue: 0,
        stencilLoadOp: "clear",
        stencilStoreOp: "store"
      }
    });
    pass.setPipeline(skyPipeline);
    pass.setBindGroup(0, skyBindGroup);
    pass.draw(3, 1, 0, 0);
    if (pbrBindGroup) {
      pass.setPipeline(opaquePipeline);
      pass.setBindGroup(0, pbrBindGroup);
      for (const ch of visibleChunks) {
        const f = famMap.get(ch.familyId);
        if (!f || f.opaqueVertexCount === 0) continue;
        pass.setVertexBuffer(0, f.posBuf);
        pass.setVertexBuffer(1, f.normBuf);
        pass.setVertexBuffer(2, f.matBuf);
        pass.setVertexBuffer(3, f.instBuf);
        pass.draw(f.opaqueVertexCount, ch.count, 0, ch.start);
      }
      if (hasTransmissive) {
        pass.setPipeline(glassPipeline);
        pass.setBindGroup(0, pbrBindGroup);
        for (const ch of visibleChunks) {
          const f = famMap.get(ch.familyId);
          if (!f || f.transparentVertexCount === 0) continue;
          pass.setVertexBuffer(0, f.posBuf);
          pass.setVertexBuffer(1, f.normBuf);
          pass.setVertexBuffer(2, f.matBuf);
          pass.setVertexBuffer(3, f.instBuf);
          pass.draw(f.transparentVertexCount, ch.count, f.opaqueVertexCount, ch.start);
        }
      }
    }
    pass.end();
    device.queue.submit([encoder.finish()]);
    offTex?.destroy();
    timer.record(performance.now() - t0);
    gizmos?.sync();
  }
  function scheduleRender() {
    if (disposed || renderPending) return;
    renderPending = true;
    const run = () => {
      renderPending = false;
      renderFrame();
    };
    if (typeof requestAnimationFrame === "function") requestAnimationFrame(run);
    else setTimeout(run, 0);
  }
  function scheduleRefine() {
    if (refineTimer !== null) {
      clearTimeout(refineTimer);
      refineTimer = null;
    }
    if (quality === "presentation") {
      effectiveTier = "interactive";
      refineTimer = setTimeout(() => {
        refineTimer = null;
        if (!disposed && quality === "presentation") {
          effectiveTier = "presentation";
          renderFrame();
        }
      }, REFINE_DELAY_MS2);
    }
  }
  uploadScene(extractCanonicalScene(model, chunkSize));
  renderFrame();
  const api = {
    backend: "webgpu",
    setCamera(eye, target, fovY) {
      camera = { eye: [eye[0], eye[1], eye[2]], target: [target[0], target[1], target[2]], fovY };
      scheduleRefine();
      scheduleRender();
    },
    setSectionBox(min, max) {
      sectionBox = normalizeSectionBox(min, max);
      shadowDirty = true;
      gizmos?.sync();
      scheduleRender();
    },
    setQuality(mode) {
      quality = mode;
      effectiveTier = mode;
      shadowDirty = true;
      scheduleRender();
    },
    setSun(azimuthDeg, elevationDeg) {
      sun = { azimuthDeg, elevationDeg };
      shadowDirty = true;
      scheduleRender();
    },
    setDateTime(iso) {
      if (typeof model.solarPosition === "function") {
        const parsed = JSON.parse(model.solarPosition(iso));
        sun = { azimuthDeg: parsed.azimuthDeg, elevationDeg: parsed.elevationDeg };
      } else {
        const angles = solarPositionIso(iso, 0, 0, 0);
        sun = { azimuthDeg: angles.azimuthModelDeg, elevationDeg: angles.elevationDeg };
      }
      shadowDirty = true;
      scheduleRender();
    },
    setPhase(phaseId, optionId) {
      if (typeof model.setPhase === "function") {
        model.setPhase(phaseId, optionId);
      }
      uploadScene(extractCanonicalScene(model, chunkSize));
      renderFrame();
    },
    setStyle(nextStyle) {
      style = nextStyle;
      scheduleRender();
    },
    setVisibility(mask) {
      if (typeof model.setVisibility === "function") {
        model.setVisibility(JSON.stringify(mask));
      }
      uploadScene(extractCanonicalScene(model, chunkSize));
      renderFrame();
    },
    async pick(x, y) {
      if (disposed) return null;
      if (model.generation() !== lastGeneration) {
        uploadScene(extractCanonicalScene(model, chunkSize));
      }
      const w = Math.max(1, canvas.width);
      const h = Math.max(1, canvas.height);
      const px = cssToCanvasPixel(canvas, x, y, false);
      if (!px) return null;
      syncUniforms(w, h, effectiveTier);
      const pTex = device.createTexture({
        size: [w, h],
        format: "rgba8uint",
        usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC
      });
      const pDepth = device.createTexture({
        size: [w, h],
        format: "depth24plus",
        usage: GPUTextureUsage.RENDER_ATTACHMENT
      });
      const readBuf = device.createBuffer({
        size: 256,
        usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ
      });
      const enc = device.createCommandEncoder();
      const pass = enc.beginRenderPass({
        colorAttachments: [
          { view: pTex.createView(), clearValue: { r: 0, g: 0, b: 0, a: 0 }, loadOp: "clear", storeOp: "store" }
        ],
        depthStencilAttachment: { view: pDepth.createView(), depthClearValue: 1, depthLoadOp: "clear", depthStoreOp: "store" }
      });
      pass.setPipeline(pickPipeline);
      pass.setBindGroup(0, shadowBindGroup);
      for (const f of families) {
        const vc = f.opaqueVertexCount + f.transparentVertexCount;
        if (vc === 0) continue;
        pass.setVertexBuffer(0, f.posBuf);
        pass.setVertexBuffer(1, f.normBuf);
        pass.setVertexBuffer(2, f.matBuf);
        pass.setVertexBuffer(3, f.instBuf);
        pass.draw(vc, f.instanceCount, 0, 0);
      }
      pass.end();
      enc.copyTextureToBuffer(
        { texture: pTex, origin: { x: px[0], y: px[1] } },
        { buffer: readBuf, bytesPerRow: 256 },
        { width: 1, height: 1 }
      );
      device.queue.submit([enc.finish()]);
      await readBuf.mapAsync(GPUMapMode.READ);
      const data = new Uint8Array(readBuf.getMappedRange(0, 4));
      const idVal = data[0] | data[1] << 8 | data[2] << 16;
      readBuf.unmap();
      readBuf.destroy();
      pTex.destroy();
      pDepth.destroy();
      if (idVal === 0) return null;
      return model.entityName(idVal - 1) || null;
    },
    refresh() {
      uploadScene(extractCanonicalScene(model, chunkSize));
      renderFrame();
    },
    frameStats() {
      return timer.stats();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      if (refineTimer !== null) clearTimeout(refineTimer);
      gizmos?.dispose();
      freeFamilies();
      materialsTex?.destroy();
      depthTex?.destroy();
      skyDimsTex?.destroy();
      shadowTex.destroy();
      frameUbo.destroy();
      compUbo.destroy();
      device.destroy();
    }
  };
  if (opts?.gizmos !== false) {
    gizmos = mountViewportGizmos(canvas, {
      getCamera: () => camera,
      getBounds: () => sceneBounds,
      getSectionBox: () => sectionBox,
      setCamera: (eye, target, fovY) => api.setCamera(eye, target, fovY),
      setSectionBox: (min, max) => api.setSectionBox(min, max)
    });
  }
  return api;
}

// src/viewport/three.ts
function mountThree(model, THREE) {
  const group = new THREE.Group();
  const famPos = model.familyPositions();
  const famNorm = model.familyNormals();
  const famIdx = model.familyIndices();
  const famTriMat = model.familyTriangleMaterial();
  const famRanges = model.familyRanges();
  const instances = model.instances();
  const instMesh = model.instanceMesh();
  const instEntity = model.instanceEntity();
  const matTable = model.materials();
  const familyCount = Math.floor(famRanges.length / 4);
  const instanceCount = Math.min(
    Math.floor(instances.length / 16),
    instMesh.length,
    instEntity.length
  );
  if (familyCount === 0 || instanceCount === 0 || famPos.length === 0) {
    return group;
  }
  const matCount = Math.floor(matTable.length / MATERIAL_STRIDE);
  const materials = [];
  if (matCount > 0) {
    for (let m = 0; m < matCount; m++) {
      const base = m * MATERIAL_STRIDE;
      const r = matTable[base] ?? 0.65;
      const g = matTable[base + 1] ?? 0.68;
      const b = matTable[base + 2] ?? 0.72;
      const a = matTable[base + 3] ?? 1;
      const roughness = matTable[base + 4] ?? 0.78;
      const metalness = matTable[base + 5] ?? 0.05;
      const transmission = matTable[base + 6] ?? 0;
      const color = new THREE.Color(r, g, b);
      if (transmission > 0.05 || a < 0.98) {
        materials.push(
          new THREE.MeshPhysicalMaterial({
            color,
            roughness,
            metalness,
            transmission,
            transparent: true,
            opacity: Math.max(0.15, Math.min(a, 1 - transmission * 0.75)),
            side: THREE.DoubleSide,
            depthWrite: false
          })
        );
      } else {
        materials.push(
          new THREE.MeshStandardMaterial({
            color,
            roughness,
            metalness
          })
        );
      }
    }
  } else {
    materials.push(
      new THREE.MeshStandardMaterial({
        color: 9213606,
        roughness: 0.78,
        metalness: 0.05
      })
    );
  }
  const byFamily = Array.from({ length: familyCount }, () => []);
  for (let i = 0; i < instanceCount; i++) {
    const f = instMesh[i];
    if (f >= familyCount) continue;
    const off = i * 16;
    const normSum = Math.abs(instances[off] ?? 0) + Math.abs(instances[off + 1] ?? 0) + Math.abs(instances[off + 2] ?? 0) + Math.abs(instances[off + 4] ?? 0) + Math.abs(instances[off + 5] ?? 0) + Math.abs(instances[off + 6] ?? 0) + Math.abs(instances[off + 8] ?? 0) + Math.abs(instances[off + 9] ?? 0) + Math.abs(instances[off + 10] ?? 0);
    if (normSum < 1e-9) continue;
    byFamily[f].push(i);
  }
  const tmpMat = new THREE.Matrix4();
  for (let f = 0; f < familyCount; f++) {
    const list = byFamily[f];
    if (list.length === 0) continue;
    const rBase = f * 4;
    const vOff = famRanges[rBase];
    const vCnt = famRanges[rBase + 1];
    const iOff = famRanges[rBase + 2];
    const iCnt = famRanges[rBase + 3];
    if (vCnt === 0 || iCnt === 0) continue;
    const posSlice = famPos.subarray(vOff * 3, (vOff + vCnt) * 3);
    const normSlice = famNorm.subarray(vOff * 3, (vOff + vCnt) * 3);
    const idxSlice = famIdx.subarray(iOff, iOff + iCnt);
    const geometry = new THREE.BufferGeometry();
    geometry.setAttribute("position", new THREE.BufferAttribute(posSlice, 3));
    geometry.setAttribute("normal", new THREE.BufferAttribute(normSlice, 3));
    geometry.setIndex(new THREE.BufferAttribute(idxSlice, 1));
    const tOff = Math.floor(iOff / 3);
    const tCnt = Math.floor(iCnt / 3);
    if (tCnt > 0 && materials.length > 1) {
      let runStart = 0;
      let curMat = Math.min(famTriMat[tOff] ?? 0, materials.length - 1);
      for (let t = 1; t < tCnt; t++) {
        const m = Math.min(famTriMat[tOff + t] ?? 0, materials.length - 1);
        if (m !== curMat) {
          geometry.addGroup(runStart * 3, (t - runStart) * 3, curMat);
          runStart = t;
          curMat = m;
        }
      }
      geometry.addGroup(runStart * 3, (tCnt - runStart) * 3, curMat);
    }
    const matArg = materials.length === 1 ? materials[0] : materials;
    const instanced = new THREE.InstancedMesh(geometry, matArg, list.length);
    instanced.name = `openbim-family-${f}`;
    instanced.frustumCulled = false;
    const entityIndices = new Array(list.length);
    for (let k = 0; k < list.length; k++) {
      const idx = list[k];
      const off = idx * 16;
      tmpMat.fromArray(instances, off);
      instanced.setMatrixAt(k, tmpMat);
      entityIndices[k] = instEntity[idx];
    }
    instanced.instanceMatrix.needsUpdate = true;
    instanced.userData.familyId = f;
    instanced.userData.entityIndices = entityIndices;
    group.add(instanced);
  }
  return group;
}

// src/viewport/index.ts
function isSoftwareAdapter(adapter) {
  const extended = adapter;
  if (extended.isFallbackAdapter === true) {
    return true;
  }
  const arch = extended.info?.architecture?.toLowerCase() ?? "";
  const desc = extended.info?.description?.toLowerCase() ?? "";
  return arch === "swiftshader" || desc.includes("swiftshader");
}
async function tryRequestAdapter() {
  if (typeof navigator === "undefined" || !navigator.gpu) {
    return null;
  }
  try {
    return await navigator.gpu.requestAdapter();
  } catch {
    return null;
  }
}
async function createViewport(canvas, model, opts) {
  const requested = opts?.backend ?? "auto";
  if (requested === "webgl2") {
    return createWebGL2Viewport(canvas, model, opts);
  }
  if (requested === "webgpu") {
    const adapter2 = await tryRequestAdapter();
    if (!adapter2) {
      throw new Error("WebGPU adapter unavailable");
    }
    return createWebGPUViewport(canvas, model, adapter2, isSoftwareAdapter(adapter2), opts);
  }
  const adapter = await tryRequestAdapter();
  if (adapter && !isSoftwareAdapter(adapter)) {
    try {
      return await createWebGPUViewport(canvas, model, adapter, false, opts);
    } catch {
    }
  }
  return createWebGL2Viewport(canvas, model, opts);
}

// src/sheet/svg.ts
var LAYERS = /* @__PURE__ */ new Set(["CUT", "PROJECTION", "HIDDEN", "HATCH", "DIMENSION", "ANNOTATION", "GRID", "SYMBOL"]);
var MM_PER_UNIT = {
  mm: 1,
  cm: 10,
  in: 25.4,
  pt: 25.4 / 72,
  pc: 25.4 / 6,
  px: 25.4 / 96,
  "": 25.4 / 96
};
var NON_RENDER_TAGS = /* @__PURE__ */ new Set([
  "defs",
  "clipPath",
  "pattern",
  "symbol",
  "marker",
  "mask",
  "style",
  "title",
  "desc",
  "metadata",
  "linearGradient",
  "radialGradient",
  "filter"
]);
var STYLE_KEYS = /* @__PURE__ */ new Set([
  "stroke",
  "stroke-width",
  "stroke-dasharray",
  "stroke-dashoffset",
  "stroke-linecap",
  "stroke-linejoin",
  "stroke-miterlimit",
  "stroke-opacity",
  "fill",
  "fill-opacity",
  "fill-rule",
  "opacity",
  "visibility",
  "display",
  "vector-effect",
  "clip-path",
  "clip-rule",
  "overflow",
  "font-family",
  "font-size",
  "font-weight",
  "font-style",
  "text-anchor",
  "dominant-baseline",
  "alignment-baseline",
  "paint-order"
]);
var INHERITED_KEYS = /* @__PURE__ */ new Set([
  "stroke",
  "stroke-width",
  "stroke-dasharray",
  "stroke-dashoffset",
  "stroke-linecap",
  "stroke-linejoin",
  "stroke-miterlimit",
  "stroke-opacity",
  "fill",
  "fill-opacity",
  "fill-rule",
  "visibility",
  "clip-rule",
  "font-family",
  "font-size",
  "font-weight",
  "font-style",
  "text-anchor",
  "dominant-baseline",
  "alignment-baseline",
  "paint-order"
]);
var NUM_RE = /[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/g;
var NUM_ONE_RE = /^\s*([-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?)\s*([a-zA-Z%]*)\s*$/;
var URL_REF_RE = /^\s*url\(\s*['"]?#([^)'"]+)['"]?\s*\)\s*$/;
var IDENTITY_MATRIX = [1, 0, 0, 1, 0, 0];
function multiplyMatrix(m1, m2) {
  return [
    m1[0] * m2[0] + m1[2] * m2[1],
    m1[1] * m2[0] + m1[3] * m2[1],
    m1[0] * m2[2] + m1[2] * m2[3],
    m1[1] * m2[2] + m1[3] * m2[3],
    m1[0] * m2[4] + m1[2] * m2[5] + m1[4],
    m1[1] * m2[4] + m1[3] * m2[5] + m1[5]
  ];
}
function applyMatrix(m, x, y) {
  return [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
}
function matrixScale(m) {
  const det = Math.abs(m[0] * m[3] - m[1] * m[2]);
  return Math.sqrt(det);
}
function parseNums(s) {
  if (!s) return [];
  const out = [];
  NUM_RE.lastIndex = 0;
  let match;
  while ((match = NUM_RE.exec(s)) !== null) {
    const v = Number(match[0]);
    if (Number.isFinite(v)) out.push(v);
  }
  return out;
}
function parseUnitLengthMm(s, fallback) {
  if (!s) return fallback;
  const m = NUM_ONE_RE.exec(s);
  if (!m || !m[1]) return fallback;
  const v = Number(m[1]);
  const unit = (m[2] ?? "").toLowerCase();
  if (!Number.isFinite(v)) return fallback;
  const factor = MM_PER_UNIT[unit];
  if (factor === void 0) return fallback;
  return v * factor;
}
function parseUserLength(s, fallback, unitScale = 1) {
  if (!s) return fallback;
  const m = NUM_ONE_RE.exec(s);
  if (!m || !m[1]) return fallback;
  const v = Number(m[1]);
  if (!Number.isFinite(v)) return fallback;
  const unit = (m[2] ?? "").toLowerCase();
  if (unit === "") return v;
  const mm = MM_PER_UNIT[unit];
  if (mm !== void 0) {
    return v * mm * unitScale;
  }
  if (unit === "%") {
    return v / 100 * fallback;
  }
  return v;
}
function parseFloatAttr(el, name, fallback = 0) {
  const raw = el.getAttribute(name);
  if (!raw) return fallback;
  const nums = parseNums(raw);
  return nums[0] ?? fallback;
}
function parseClampedUnit(raw, fallback) {
  if (!raw) return fallback;
  const v = Number(raw.trim());
  if (!Number.isFinite(v)) return fallback;
  return Math.max(0, Math.min(1, v));
}
function parseViewBox(s) {
  const v = parseNums(s);
  if (v.length !== 4) return null;
  const [x, y, w, h] = v;
  if (x === void 0 || y === void 0 || w === void 0 || h === void 0) return null;
  if (!(w > 0) || !(h > 0)) return null;
  return [x, y, w, h];
}
function computeViewportMatrix(vb, preserveAspectRatio, w, h) {
  if (!vb) return IDENTITY_MATRIX;
  const [vx, vy, vw, vh] = vb;
  const sx = w / vw;
  const sy = h / vh;
  const parts = (preserveAspectRatio ?? "xMidYMid meet").trim().split(/\s+/);
  const align = parts[0] === "defer" ? parts[1] ?? "xMidYMid" : parts[0] ?? "xMidYMid";
  const mode = parts[0] === "defer" ? parts[2] ?? "meet" : parts[1] ?? "meet";
  if (align === "none") {
    return [sx, 0, 0, sy, -vx * sx, -vy * sy];
  }
  const s = mode === "slice" ? Math.max(sx, sy) : Math.min(sx, sy);
  const xPart = align.slice(0, 4);
  const yPart = align.slice(4);
  const ax = xPart === "xMin" ? 0 : xPart === "xMax" ? 1 : 0.5;
  const ay = yPart === "YMin" ? 0 : yPart === "YMax" ? 1 : 0.5;
  const tx = ax * (w - vw * s);
  const ty = ay * (h - vh * s);
  return [s, 0, 0, s, tx - vx * s, ty - vy * s];
}
function parseTransform(s) {
  if (!s) return IDENTITY_MATRIX;
  let m = IDENTITY_MATRIX;
  const fnRe = /([a-zA-Z]+)\s*\(([^)]*)\)/g;
  let match;
  while ((match = fnRe.exec(s)) !== null) {
    const name = match[1];
    const v = parseNums(match[2]);
    let t = IDENTITY_MATRIX;
    switch (name) {
      case "matrix":
        if (v.length >= 6) {
          t = [v[0], v[1], v[2], v[3], v[4], v[5]];
        }
        break;
      case "translate":
        if (v.length >= 1) {
          t = [1, 0, 0, 1, v[0], v[1] ?? 0];
        }
        break;
      case "scale":
        if (v.length >= 1) {
          t = [v[0], 0, 0, v[1] ?? v[0], 0, 0];
        }
        break;
      case "rotate":
        if (v.length >= 1) {
          const rad = v[0] * Math.PI / 180;
          const c = Math.cos(rad);
          const sn = Math.sin(rad);
          const rot = [c, sn, -sn, c, 0, 0];
          if (v.length >= 3) {
            const cx = v[1];
            const cy = v[2];
            t = multiplyMatrix(multiplyMatrix([1, 0, 0, 1, cx, cy], rot), [1, 0, 0, 1, -cx, -cy]);
          } else {
            t = rot;
          }
        }
        break;
      case "skewX":
        if (v.length >= 1) {
          t = [1, 0, Math.tan(v[0] * Math.PI / 180), 1, 0, 0];
        }
        break;
      case "skewY":
        if (v.length >= 1) {
          t = [1, Math.tan(v[0] * Math.PI / 180), 0, 1, 0, 0];
        }
        break;
      default:
        break;
    }
    m = multiplyMatrix(m, t);
  }
  return m;
}
function parseStyleDecl(raw) {
  const out = {};
  if (!raw) return out;
  for (const part of raw.split(";")) {
    const colon = part.indexOf(":");
    if (colon < 0) continue;
    const key = part.slice(0, colon).trim().toLowerCase();
    const val = part.slice(colon + 1).trim();
    if (key && val) out[key] = val;
  }
  return out;
}
function parseCssRules(cssText) {
  const cleaned = cssText.replace(/\/\*[\s\S]*?\*\//g, "");
  const rules = [];
  const blockRe = /([^{}]+)\{([^}]*)\}/g;
  let match;
  while ((match = blockRe.exec(cleaned)) !== null) {
    const selList = match[1] ?? "";
    const decls = parseStyleDecl(match[2]);
    for (const sel of selList.split(",")) {
      const parts = sel.trim().split(/\s+/).filter(Boolean);
      if (parts.length > 0) rules.push({ selectors: parts, decls });
    }
  }
  return rules;
}
function matchSimpleSelector(sel, el) {
  const m = /^([A-Za-z][\w-]*|\*)?((?:[#.][\w-]+)*)$/.exec(sel);
  if (!m) return false;
  const tagName = el.localName || el.tagName;
  if (m[1] && m[1] !== "*" && m[1] !== tagName) return false;
  const qualifiers = m[2] ?? "";
  const classes = (el.getAttribute("class") ?? "").split(/\s+/).filter(Boolean);
  const qRe = /([#.])([\w-]+)/g;
  let q;
  while ((q = qRe.exec(qualifiers)) !== null) {
    const kind = q[1];
    const name = q[2] ?? "";
    if (kind === "#" && el.getAttribute("id") !== name) return false;
    if (kind === "." && !classes.includes(name)) return false;
  }
  return true;
}
function layerFromAttr(raw) {
  if (!raw) return null;
  const parts = raw.split(/[^A-Za-z0-9]+/);
  for (const tok of parts) {
    if (LAYERS.has(tok)) return tok;
  }
  return null;
}
function parseUrlRef(raw) {
  if (!raw) return null;
  const m = URL_REF_RE.exec(raw);
  return m?.[1] ?? null;
}
function parseDashArray(raw, mmToUser) {
  if (!raw) return null;
  const trimmed = raw.trim().toLowerCase();
  if (trimmed === "" || trimmed === "none") return null;
  const tokens = raw.trim().split(/[\s,]+/).filter(Boolean);
  const nums = [];
  for (const tok of tokens) {
    const v = parseUserLength(tok, -1, mmToUser);
    if (Number.isFinite(v) && v >= 0) nums.push(v);
  }
  if (nums.length === 0 || nums.every((n) => n === 0)) return null;
  return nums.length % 2 === 1 ? [...nums, ...nums] : nums;
}
function normalizeLineCap(raw) {
  if (raw === "round" || raw === "square") return raw;
  return "butt";
}
function normalizeLineJoin(raw) {
  if (raw === "round" || raw === "bevel") return raw;
  return "miter";
}
function normalizeTextAnchor(raw) {
  if (raw === "middle" || raw === "end") return raw;
  return "start";
}
function normalizeFillRule(raw) {
  return raw === "evenodd" ? "evenodd" : "nonzero";
}
function normalizeVisibility(raw) {
  if (raw === "hidden" || raw === "collapse") return raw;
  return "visible";
}
function resolveStyleProps(props, dataEntity, layer, mmToUser) {
  const strokeWidthRaw = parseUserLength(props["stroke-width"], 1, mmToUser);
  const miterRaw = Number((props["stroke-miterlimit"] ?? "4").trim());
  const fontSizeRaw = parseUserLength(props["font-size"], 16, mmToUser);
  return {
    stroke: props["stroke"] ?? "none",
    strokeWidth: Number.isFinite(strokeWidthRaw) && strokeWidthRaw >= 0 ? strokeWidthRaw : 1,
    strokeDasharray: parseDashArray(props["stroke-dasharray"], mmToUser),
    strokeDashoffset: parseUserLength(props["stroke-dashoffset"], 0, mmToUser),
    strokeLinecap: normalizeLineCap(props["stroke-linecap"]),
    strokeLinejoin: normalizeLineJoin(props["stroke-linejoin"]),
    strokeMiterlimit: Number.isFinite(miterRaw) && miterRaw >= 1 ? miterRaw : 4,
    strokeOpacity: parseClampedUnit(props["stroke-opacity"], 1),
    fill: props["fill"] ?? "#000000",
    fillOpacity: parseClampedUnit(props["fill-opacity"], 1),
    fillRule: normalizeFillRule(props["fill-rule"]),
    visibility: normalizeVisibility(props["visibility"]),
    vectorEffect: props["vector-effect"] ?? "none",
    fontFamily: props["font-family"] ?? "sans-serif",
    fontSize: Number.isFinite(fontSizeRaw) && fontSizeRaw > 0 ? fontSizeRaw : 16,
    fontWeight: props["font-weight"] ?? "normal",
    fontStyle: props["font-style"] ?? "normal",
    textAnchor: normalizeTextAnchor(props["text-anchor"]),
    dominantBaseline: props["dominant-baseline"] ?? props["alignment-baseline"] ?? "alphabetic",
    paintOrder: props["paint-order"] ?? "normal",
    clipRule: normalizeFillRule(props["clip-rule"]),
    dataEntity,
    layer
  };
}
function angleBetween(ux, uy, vx, vy) {
  return Math.atan2(ux * vy - uy * vx, ux * vx + uy * vy);
}
function arcToCubics(x0, y0, rxIn, ryIn, phiDeg, largeArc, sweep, x1, y1) {
  if (Math.hypot(x1 - x0, y1 - y0) < 1e-12) return [];
  let rx = Math.abs(rxIn);
  let ry = Math.abs(ryIn);
  if (rx < 1e-12 || ry < 1e-12) {
    return [{ op: "L", x: x1, y: y1 }];
  }
  const phi = phiDeg * Math.PI / 180;
  const cosPhi = Math.cos(phi);
  const sinPhi = Math.sin(phi);
  const dx = (x0 - x1) / 2;
  const dy = (y0 - y1) / 2;
  const xp = cosPhi * dx + sinPhi * dy;
  const yp = -sinPhi * dx + cosPhi * dy;
  const lam = xp * xp / (rx * rx) + yp * yp / (ry * ry);
  if (lam > 1) {
    const s = Math.sqrt(lam);
    rx *= s;
    ry *= s;
  }
  const rx2 = rx * rx;
  const ry2 = ry * ry;
  const xp2 = xp * xp;
  const yp2 = yp * yp;
  const num = Math.max(0, rx2 * ry2 - rx2 * yp2 - ry2 * xp2);
  const den = rx2 * yp2 + ry2 * xp2;
  let k = den > 0 ? Math.sqrt(num / den) : 0;
  if (largeArc === sweep) k = -k;
  const cxp = k * rx * yp / ry;
  const cyp = -k * ry * xp / rx;
  const cx = cosPhi * cxp - sinPhi * cyp + (x0 + x1) / 2;
  const cy = sinPhi * cxp + cosPhi * cyp + (y0 + y1) / 2;
  const theta1 = angleBetween(1, 0, (xp - cxp) / rx, (yp - cyp) / ry);
  let dTheta = angleBetween(
    (xp - cxp) / rx,
    (yp - cyp) / ry,
    (-xp - cxp) / rx,
    (-yp - cyp) / ry
  );
  if (!sweep && dTheta > 0) dTheta -= Math.PI * 2;
  else if (sweep && dTheta < 0) dTheta += Math.PI * 2;
  const segs = Math.max(1, Math.ceil(Math.abs(dTheta) / (Math.PI / 2)));
  const step = dTheta / segs;
  const alpha = 4 / 3 * Math.tan(step / 4);
  const out = [];
  for (let i = 0; i < segs; i++) {
    const t0 = theta1 + step * i;
    const t1 = t0 + step;
    const ct0 = Math.cos(t0);
    const st0 = Math.sin(t0);
    const ct1 = Math.cos(t1);
    const st1 = Math.sin(t1);
    const p1x = cx + rx * ct0 * cosPhi - ry * st0 * sinPhi;
    const p1y = cy + rx * ct0 * sinPhi + ry * st0 * cosPhi;
    const d1x = -rx * st0 * cosPhi - ry * ct0 * sinPhi;
    const d1y = -rx * st0 * sinPhi + ry * ct0 * cosPhi;
    const p2x = cx + rx * ct1 * cosPhi - ry * st1 * sinPhi;
    const p2y = cy + rx * ct1 * sinPhi + ry * st1 * cosPhi;
    const d2x = -rx * st1 * cosPhi - ry * ct1 * sinPhi;
    const d2y = -rx * st1 * sinPhi + ry * ct1 * cosPhi;
    out.push({
      op: "C",
      x1: p1x + alpha * d1x,
      y1: p1y + alpha * d1y,
      x2: p2x - alpha * d2x,
      y2: p2y - alpha * d2y,
      x: i === segs - 1 ? x1 : p2x,
      y: i === segs - 1 ? y1 : p2y
    });
  }
  return out;
}
var PathScanner = class {
  constructor(s) {
    this.s = s;
  }
  s;
  i = 0;
  skipWsComma() {
    while (this.i < this.s.length) {
      const ch = this.s.charCodeAt(this.i);
      if (ch === 32 || ch === 9 || ch === 10 || ch === 13 || ch === 44) {
        this.i++;
      } else {
        break;
      }
    }
  }
  peekCommand() {
    this.skipWsComma();
    if (this.i >= this.s.length) return null;
    const ch = this.s[this.i];
    if (ch >= "A" && ch <= "Z" || ch >= "a" && ch <= "z") {
      return ch;
    }
    return null;
  }
  readCommand() {
    this.skipWsComma();
    return this.s[this.i++];
  }
  hasValue() {
    this.skipWsComma();
    return this.i < this.s.length && this.peekCommand() === null;
  }
  readNumber() {
    this.skipWsComma();
    const start = this.i;
    const len = this.s.length;
    if (start >= len) return null;
    if (this.s[this.i] === "+" || this.s[this.i] === "-") this.i++;
    let hasDigits = false;
    while (this.i < len && this.s[this.i] >= "0" && this.s[this.i] <= "9") {
      hasDigits = true;
      this.i++;
    }
    if (this.i < len && this.s[this.i] === ".") {
      this.i++;
      while (this.i < len && this.s[this.i] >= "0" && this.s[this.i] <= "9") {
        hasDigits = true;
        this.i++;
      }
    }
    if (!hasDigits) {
      this.i = start;
      return null;
    }
    if (this.i < len && (this.s[this.i] === "e" || this.s[this.i] === "E")) {
      const expStart = this.i;
      this.i++;
      if (this.i < len && (this.s[this.i] === "+" || this.s[this.i] === "-")) this.i++;
      let hasExp = false;
      while (this.i < len && this.s[this.i] >= "0" && this.s[this.i] <= "9") {
        hasExp = true;
        this.i++;
      }
      if (!hasExp) this.i = expStart;
    }
    const v = Number(this.s.slice(start, this.i));
    return Number.isFinite(v) ? v : null;
  }
  readFlag() {
    this.skipWsComma();
    const ch = this.s[this.i];
    if (ch === "0") {
      this.i++;
      return false;
    }
    if (ch === "1") {
      this.i++;
      return true;
    }
    return null;
  }
};
function parsePathData(d) {
  const scanner = new PathScanner(d);
  const commands = [];
  const endpoints = [];
  let cmd = "";
  let cx = 0;
  let cy = 0;
  let sx = 0;
  let sy = 0;
  let lastCmd = "";
  let lastCtrlX = 0;
  let lastCtrlY = 0;
  while (true) {
    const nextCmd = scanner.peekCommand();
    if (nextCmd !== null) {
      cmd = scanner.readCommand();
    } else if (!cmd || !scanner.hasValue()) {
      break;
    }
    const rel = cmd >= "a" && cmd <= "z";
    const C = cmd.toUpperCase();
    const ox = rel ? cx : 0;
    const oy = rel ? cy : 0;
    if (C === "Z") {
      commands.push({ op: "Z" });
      cx = sx;
      cy = sy;
      lastCmd = "Z";
      cmd = "";
      continue;
    }
    if (C === "M") {
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x === null || y === null) break;
      cx = ox + x;
      cy = oy + y;
      sx = cx;
      sy = cy;
      commands.push({ op: "M", x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCmd = "M";
      cmd = rel ? "l" : "L";
      continue;
    }
    if (C === "L") {
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x === null || y === null) break;
      cx = ox + x;
      cy = oy + y;
      commands.push({ op: "L", x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCmd = "L";
      continue;
    }
    if (C === "H") {
      const x = scanner.readNumber();
      if (x === null) break;
      cx = ox + x;
      commands.push({ op: "L", x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCmd = "H";
      continue;
    }
    if (C === "V") {
      const y = scanner.readNumber();
      if (y === null) break;
      cy = oy + y;
      commands.push({ op: "L", x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCmd = "V";
      continue;
    }
    if (C === "C") {
      const x1 = scanner.readNumber();
      const y1 = scanner.readNumber();
      const x2 = scanner.readNumber();
      const y2 = scanner.readNumber();
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x1 === null || y1 === null || x2 === null || y2 === null || x === null || y === null) break;
      const ax2 = ox + x2;
      const ay2 = oy + y2;
      cx = ox + x;
      cy = oy + y;
      commands.push({ op: "C", x1: ox + x1, y1: oy + y1, x2: ax2, y2: ay2, x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCtrlX = ax2;
      lastCtrlY = ay2;
      lastCmd = "C";
      continue;
    }
    if (C === "S") {
      const x2 = scanner.readNumber();
      const y2 = scanner.readNumber();
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x2 === null || y2 === null || x === null || y === null) break;
      const ax1 = lastCmd === "C" || lastCmd === "S" ? 2 * cx - lastCtrlX : cx;
      const ay1 = lastCmd === "C" || lastCmd === "S" ? 2 * cy - lastCtrlY : cy;
      const ax2 = ox + x2;
      const ay2 = oy + y2;
      cx = ox + x;
      cy = oy + y;
      commands.push({ op: "C", x1: ax1, y1: ay1, x2: ax2, y2: ay2, x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCtrlX = ax2;
      lastCtrlY = ay2;
      lastCmd = "S";
      continue;
    }
    if (C === "Q") {
      const x1 = scanner.readNumber();
      const y1 = scanner.readNumber();
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x1 === null || y1 === null || x === null || y === null) break;
      const ax1 = ox + x1;
      const ay1 = oy + y1;
      cx = ox + x;
      cy = oy + y;
      commands.push({ op: "Q", x1: ax1, y1: ay1, x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCtrlX = ax1;
      lastCtrlY = ay1;
      lastCmd = "Q";
      continue;
    }
    if (C === "T") {
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x === null || y === null) break;
      const ax1 = lastCmd === "Q" || lastCmd === "T" ? 2 * cx - lastCtrlX : cx;
      const ay1 = lastCmd === "Q" || lastCmd === "T" ? 2 * cy - lastCtrlY : cy;
      cx = ox + x;
      cy = oy + y;
      commands.push({ op: "Q", x1: ax1, y1: ay1, x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCtrlX = ax1;
      lastCtrlY = ay1;
      lastCmd = "T";
      continue;
    }
    if (C === "A") {
      const rx = scanner.readNumber();
      const ry = scanner.readNumber();
      const phi = scanner.readNumber();
      const large = scanner.readFlag();
      const sweep = scanner.readFlag();
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (rx === null || ry === null || phi === null || large === null || sweep === null || x === null || y === null) {
        break;
      }
      const nx = ox + x;
      const ny = oy + y;
      const arcCmds = arcToCubics(cx, cy, rx, ry, phi, large, sweep, nx, ny);
      for (const ac of arcCmds) commands.push(ac);
      cx = nx;
      cy = ny;
      endpoints.push([cx, cy]);
      lastCmd = "A";
      continue;
    }
    break;
  }
  return { commands, endpoints };
}
function shapeToCommands(el) {
  const tag = el.localName || el.tagName;
  if (tag === "path") {
    const d = el.getAttribute("d") ?? "";
    if (!d.trim()) return null;
    const parsed = parsePathData(d);
    return parsed.commands.length > 0 ? parsed : null;
  }
  if (tag === "line") {
    const x1 = parseFloatAttr(el, "x1");
    const y1 = parseFloatAttr(el, "y1");
    const x2 = parseFloatAttr(el, "x2");
    const y2 = parseFloatAttr(el, "y2");
    return {
      commands: [
        { op: "M", x: x1, y: y1 },
        { op: "L", x: x2, y: y2 }
      ],
      endpoints: [
        [x1, y1],
        [x2, y2]
      ]
    };
  }
  if (tag === "polyline" || tag === "polygon") {
    const nums = parseNums(el.getAttribute("points"));
    if (nums.length < 2) return null;
    const commands = [];
    const endpoints = [];
    for (let i = 0; i + 1 < nums.length; i += 2) {
      const x = nums[i];
      const y = nums[i + 1];
      commands.push({ op: i === 0 ? "M" : "L", x, y });
      endpoints.push([x, y]);
    }
    if (tag === "polygon") commands.push({ op: "Z" });
    return { commands, endpoints };
  }
  if (tag === "rect") {
    const x = parseFloatAttr(el, "x");
    const y = parseFloatAttr(el, "y");
    const w = parseFloatAttr(el, "width");
    const h = parseFloatAttr(el, "height");
    if (!(w > 0) || !(h > 0)) return null;
    const rawRx = el.getAttribute("rx");
    const rawRy = el.getAttribute("ry");
    let rx = rawRx !== null ? parseFloatAttr(el, "rx") : 0;
    let ry = rawRy !== null ? parseFloatAttr(el, "ry") : 0;
    if (rawRx !== null && rawRy === null) ry = rx;
    if (rawRy !== null && rawRx === null) rx = ry;
    rx = Math.max(0, Math.min(rx, w / 2));
    ry = Math.max(0, Math.min(ry, h / 2));
    if (rx === 0 || ry === 0) {
      return {
        commands: [
          { op: "M", x, y },
          { op: "L", x: x + w, y },
          { op: "L", x: x + w, y: y + h },
          { op: "L", x, y: y + h },
          { op: "Z" }
        ],
        endpoints: [
          [x, y],
          [x + w, y],
          [x + w, y + h],
          [x, y + h]
        ]
      };
    }
    const commands = [{ op: "M", x: x + rx, y }];
    commands.push({ op: "L", x: x + w - rx, y });
    commands.push(...arcToCubics(x + w - rx, y, rx, ry, 0, false, true, x + w, y + ry));
    commands.push({ op: "L", x: x + w, y: y + h - ry });
    commands.push(...arcToCubics(x + w, y + h - ry, rx, ry, 0, false, true, x + w - rx, y + h));
    commands.push({ op: "L", x: x + rx, y: y + h });
    commands.push(...arcToCubics(x + rx, y + h, rx, ry, 0, false, true, x, y + h - ry));
    commands.push({ op: "L", x, y: y + ry });
    commands.push(...arcToCubics(x, y + ry, rx, ry, 0, false, true, x + rx, y));
    commands.push({ op: "Z" });
    return {
      commands,
      endpoints: [
        [x, y],
        [x + w, y],
        [x + w, y + h],
        [x, y + h]
      ]
    };
  }
  if (tag === "circle") {
    const cx = parseFloatAttr(el, "cx");
    const cy = parseFloatAttr(el, "cy");
    const r = parseFloatAttr(el, "r");
    if (!(r > 0)) return null;
    return ellipseCommands(cx, cy, r, r);
  }
  if (tag === "ellipse") {
    const cx = parseFloatAttr(el, "cx");
    const cy = parseFloatAttr(el, "cy");
    const rx = parseFloatAttr(el, "rx");
    const ry = parseFloatAttr(el, "ry");
    if (!(rx > 0) || !(ry > 0)) return null;
    return ellipseCommands(cx, cy, rx, ry);
  }
  return null;
}
function ellipseCommands(cx, cy, rx, ry) {
  const k = 0.5522847498307936;
  const kx = rx * k;
  const ky = ry * k;
  return {
    commands: [
      { op: "M", x: cx + rx, y: cy },
      { op: "C", x1: cx + rx, y1: cy + ky, x2: cx + kx, y2: cy + ry, x: cx, y: cy + ry },
      { op: "C", x1: cx - kx, y1: cy + ry, x2: cx - rx, y2: cy + ky, x: cx - rx, y: cy },
      { op: "C", x1: cx - rx, y1: cy - ky, x2: cx - kx, y2: cy - ry, x: cx, y: cy - ry },
      { op: "C", x1: cx + kx, y1: cy - ry, x2: cx + rx, y2: cy - ky, x: cx + rx, y: cy },
      { op: "Z" }
    ],
    endpoints: []
  };
}
function buildPath2D(commands) {
  if (typeof Path2D === "undefined") return null;
  const p = new Path2D();
  for (const c of commands) {
    switch (c.op) {
      case "M":
        p.moveTo(c.x, c.y);
        break;
      case "L":
        p.lineTo(c.x, c.y);
        break;
      case "C":
        p.bezierCurveTo(c.x1, c.y1, c.x2, c.y2, c.x, c.y);
        break;
      case "Q":
        p.quadraticCurveTo(c.x1, c.y1, c.x, c.y);
        break;
      case "Z":
        p.closePath();
        break;
    }
  }
  return p;
}
function traceCommands(ctx, commands) {
  for (const c of commands) {
    switch (c.op) {
      case "M":
        ctx.moveTo(c.x, c.y);
        break;
      case "L":
        ctx.lineTo(c.x, c.y);
        break;
      case "C":
        ctx.bezierCurveTo(c.x1, c.y1, c.x2, c.y2, c.x, c.y);
        break;
      case "Q":
        ctx.quadraticCurveTo(c.x1, c.y1, c.x, c.y);
        break;
      case "Z":
        ctx.closePath();
        break;
    }
  }
}
function commandsBounds(commands, m) {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  const push = (x, y) => {
    const [tx, ty] = applyMatrix(m, x, y);
    if (tx < minX) minX = tx;
    if (tx > maxX) maxX = tx;
    if (ty < minY) minY = ty;
    if (ty > maxY) maxY = ty;
  };
  for (const c of commands) {
    switch (c.op) {
      case "M":
      case "L":
        push(c.x, c.y);
        break;
      case "Q":
        push(c.x1, c.y1);
        push(c.x, c.y);
        break;
      case "C":
        push(c.x1, c.y1);
        push(c.x2, c.y2);
        push(c.x, c.y);
        break;
      case "Z":
        break;
    }
  }
  return Number.isFinite(minX) ? { minX, minY, maxX, maxY } : null;
}
function intersectRect(a, b) {
  if (!a) return b;
  if (!b) return a;
  return {
    minX: Math.max(a.minX, b.minX),
    minY: Math.max(a.minY, b.minY),
    maxX: Math.min(a.maxX, b.maxX),
    maxY: Math.min(a.maxY, b.maxY)
  };
}
function rectContains(r, x, y) {
  if (!r) return true;
  const eps = 1e-4;
  return x >= r.minX - eps && x <= r.maxX + eps && y >= r.minY - eps && y <= r.maxY + eps;
}
function collectById(root) {
  const map = /* @__PURE__ */ new Map();
  const stack = [root];
  while (stack.length > 0) {
    const el = stack.pop();
    const id = el.getAttribute("id");
    if (id && !map.has(id)) map.set(id, el);
    for (let i = el.children.length - 1; i >= 0; i--) {
      const child = el.children[i];
      if (child) stack.push(child);
    }
  }
  return map;
}
function collectCssRules(root) {
  const rules = [];
  const styles = root.getElementsByTagName("style");
  for (let i = 0; i < styles.length; i++) {
    const s = styles[i];
    if (s?.textContent) rules.push(...parseCssRules(s.textContent));
  }
  return rules;
}
function computeElementProps(el, ancestors, inherited, cssRules) {
  const out = {};
  for (const [k, v] of Object.entries(inherited)) {
    if (INHERITED_KEYS.has(k)) out[k] = v;
  }
  for (const k of STYLE_KEYS) {
    const attr = el.getAttribute(k);
    if (attr !== null) out[k] = attr;
  }
  const chain = [...ancestors, el];
  for (const rule of cssRules) {
    const lastSel = rule.selectors[rule.selectors.length - 1];
    if (!lastSel || !matchSimpleSelector(lastSel, el)) continue;
    let idx = chain.length - 2;
    let matched = true;
    for (let s = rule.selectors.length - 2; s >= 0; s--) {
      const sel = rule.selectors[s];
      while (idx >= 0 && !matchSimpleSelector(sel, chain[idx])) idx--;
      if (idx < 0) {
        matched = false;
        break;
      }
      idx--;
    }
    if (matched) {
      for (const [k, v] of Object.entries(rule.decls)) {
        if (STYLE_KEYS.has(k)) out[k] = v;
      }
    }
  }
  const inlineStyle = parseStyleDecl(el.getAttribute("style"));
  for (const [k, v] of Object.entries(inlineStyle)) {
    if (STYLE_KEYS.has(k)) out[k] = v;
  }
  return out;
}
function parseSvgSheet(svgText) {
  const parser = new DOMParser();
  const doc = parser.parseFromString(svgText, "image/svg+xml");
  const parseErr = doc.getElementsByTagName("parsererror")[0];
  if (parseErr) {
    throw new Error(`Invalid SVG: ${parseErr.textContent?.trim() || "parse error"}`);
  }
  const rootEl = doc.documentElement;
  if (!rootEl || (rootEl.localName || rootEl.tagName) !== "svg") {
    throw new Error("Invalid SVG: root element is not <svg>");
  }
  const ids = collectById(rootEl);
  const cssRules = collectCssRules(rootEl);
  const rootVb = parseViewBox(rootEl.getAttribute("viewBox"));
  const widthAttr = parseUnitLengthMm(rootEl.getAttribute("width"), null);
  const heightAttr = parseUnitLengthMm(rootEl.getAttribute("height"), null);
  const width = widthAttr ?? (rootVb ? rootVb[2] : 100);
  const height = heightAttr ?? (rootVb ? rootVb[3] : 100);
  if (!(width > 0) || !(height > 0)) {
    throw new Error("Invalid SVG: sheet dimensions must be positive");
  }
  const mmToUser = rootVb ? Math.min(rootVb[2] / width, rootVb[3] / height) : 96 / 25.4;
  const clipCache = /* @__PURE__ */ new Map();
  const patternCache = /* @__PURE__ */ new Map();
  const activeUseIds = /* @__PURE__ */ new Set();
  const rawEndpoints = [];
  function resolveClipPath(refId) {
    if (!refId) return null;
    if (clipCache.has(refId)) return clipCache.get(refId) ?? null;
    const el = ids.get(refId);
    if (!el || (el.localName || el.tagName) !== "clipPath") {
      clipCache.set(refId, null);
      return null;
    }
    const units = el.getAttribute("clipPathUnits") === "objectBoundingBox" ? "objectBoundingBox" : "userSpaceOnUse";
    const transform = parseTransform(el.getAttribute("transform"));
    const clipRule = normalizeFillRule(el.getAttribute("clip-rule") ?? void 0);
    const shapes = [];
    const visitClip = (parent, parentTransform) => {
      for (let i = 0; i < parent.children.length; i++) {
        const ch = parent.children[i];
        const chTag = ch.localName || ch.tagName;
        const chTransform = multiplyMatrix(parentTransform, parseTransform(ch.getAttribute("transform")));
        if (chTag === "use") {
          const href = ch.getAttribute("href") ?? ch.getAttribute("xlink:href") ?? "";
          const target = ids.get(href.replace(/^#/, ""));
          if (target) {
            const x = parseFloatAttr(ch, "x");
            const y = parseFloatAttr(ch, "y");
            const um = multiplyMatrix(chTransform, [1, 0, 0, 1, x, y]);
            const parsed2 = shapeToCommands(target);
            if (parsed2) shapes.push({ commands: parsed2.commands, transform: um });
          }
          continue;
        }
        const parsed = shapeToCommands(ch);
        if (parsed) {
          shapes.push({ commands: parsed.commands, transform: chTransform });
        } else if (chTag === "g") {
          visitClip(ch, chTransform);
        }
      }
    };
    visitClip(el, IDENTITY_MATRIX);
    const result = { units, transform, shapes, clipRule };
    clipCache.set(refId, result);
    return result;
  }
  function clipPathBounds(cp, ctm) {
    if (cp.units === "objectBoundingBox" || cp.shapes.length === 0) return null;
    const base = multiplyMatrix(ctm, cp.transform);
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const s of cp.shapes) {
      const b = commandsBounds(s.commands, multiplyMatrix(base, s.transform));
      if (!b) continue;
      if (b.minX < minX) minX = b.minX;
      if (b.minY < minY) minY = b.minY;
      if (b.maxX > maxX) maxX = b.maxX;
      if (b.maxY > maxY) maxY = b.maxY;
    }
    return Number.isFinite(minX) ? { minX, minY, maxX, maxY } : null;
  }
  function parsePattern(el, id) {
    const pw = parseFloatAttr(el, "width", 0);
    const ph = parseFloatAttr(el, "height", 0);
    const px = parseFloatAttr(el, "x", 0);
    const py = parseFloatAttr(el, "y", 0);
    const viewBox = parseViewBox(el.getAttribute("viewBox"));
    const preserveAspectRatio = el.getAttribute("preserveAspectRatio") ?? "xMidYMid meet";
    const patternUnits = el.getAttribute("patternUnits") === "userSpaceOnUse" ? "userSpaceOnUse" : "objectBoundingBox";
    const patternContentUnits = el.getAttribute("patternContentUnits") === "objectBoundingBox" ? "objectBoundingBox" : "userSpaceOnUse";
    const patternTransform = parseTransform(el.getAttribute("patternTransform"));
    const children = [];
    for (let i = 0; i < el.children.length; i++) {
      const ch = el.children[i];
      const node = walk(ch, IDENTITY_MATRIX, null, {}, [], null, null, false);
      if (node) children.push(node);
    }
    return {
      id,
      x: px,
      y: py,
      width: pw,
      height: ph,
      viewBox,
      preserveAspectRatio,
      patternUnits,
      patternContentUnits,
      patternTransform,
      children
    };
  }
  for (const [id, el] of ids) {
    if ((el.localName || el.tagName) === "pattern") {
      patternCache.set(id, parsePattern(el, id));
    }
  }
  function walkTextSpans(el, parentProps, ancestors, dataEntity, layer, baseX, baseY, spans) {
    for (let i = 0; i < el.childNodes.length; i++) {
      const child = el.childNodes[i];
      if (child.nodeType === 3 || child.nodeType === 4) {
        const text = child.nodeValue ?? "";
        if (text.length > 0) {
          spans.push({
            text,
            x: baseX,
            y: baseY,
            dx: 0,
            dy: 0,
            hasX: false,
            hasY: false,
            style: resolveStyleProps(parentProps, dataEntity, layer, mmToUser)
          });
        }
      } else if (child.nodeType === 1) {
        const childEl = child;
        const cTag = childEl.localName || childEl.tagName;
        if (cTag === "tspan") {
          const props = computeElementProps(childEl, ancestors, parentProps, cssRules);
          if (props["display"] === "none") continue;
          const xs = parseNums(childEl.getAttribute("x"));
          const ys = parseNums(childEl.getAttribute("y"));
          const dxs = parseNums(childEl.getAttribute("dx"));
          const dys = parseNums(childEl.getAttribute("dy"));
          const before = spans.length;
          walkTextSpans(
            childEl,
            props,
            [...ancestors, childEl],
            childEl.getAttribute("data-entity") ?? dataEntity,
            layerFromAttr(childEl.getAttribute("id")) ?? layerFromAttr(childEl.getAttribute("data-layer")) ?? layerFromAttr(childEl.getAttribute("class")) ?? layer,
            xs[0] ?? baseX,
            ys[0] ?? baseY,
            spans
          );
          if (spans.length > before) {
            const first = spans[before];
            first.hasX = xs.length > 0;
            first.hasY = ys.length > 0;
            first.dx = dxs[0] ?? 0;
            first.dy = dys[0] ?? 0;
          }
        }
      }
    }
  }
  function walk(el, parentCtm, parentClipBox, inherited, ancestors, parentLayer, parentEntity, collectSnaps) {
    const tag = el.localName || el.tagName;
    if (el !== rootEl && NON_RENDER_TAGS.has(tag)) return null;
    const props = computeElementProps(el, ancestors, inherited, cssRules);
    if (props["display"] === "none") return null;
    const opacityRaw = props["opacity"] !== void 0 ? Number(props["opacity"]) : 1;
    const opacity = Number.isFinite(opacityRaw) ? Math.max(0, Math.min(1, opacityRaw)) : 1;
    const layer = layerFromAttr(el.getAttribute("id")) ?? layerFromAttr(el.getAttribute("data-layer")) ?? layerFromAttr(el.getAttribute("class")) ?? parentLayer;
    const dataEntity = el.getAttribute("data-entity") ?? parentEntity;
    let localTransform = parseTransform(el.getAttribute("transform"));
    let clipPath = resolveClipPath(parseUrlRef(props["clip-path"]));
    let nextClipBox = parentClipBox;
    if (el === rootEl) {
      localTransform = multiplyMatrix(
        localTransform,
        computeViewportMatrix(rootVb, el.getAttribute("preserveAspectRatio"), width, height)
      );
    } else if (tag === "svg") {
      const x = parseFloatAttr(el, "x");
      const y = parseFloatAttr(el, "y");
      const sw = parseFloatAttr(el, "width", width);
      const sh = parseFloatAttr(el, "height", height);
      const vb = parseViewBox(el.getAttribute("viewBox"));
      if (props["overflow"] !== "visible" && props["overflow"] !== "auto") {
        const overflowClip = {
          units: "userSpaceOnUse",
          transform: IDENTITY_MATRIX,
          clipRule: "nonzero",
          shapes: [
            {
              transform: IDENTITY_MATRIX,
              commands: [
                { op: "M", x, y },
                { op: "L", x: x + sw, y },
                { op: "L", x: x + sw, y: y + sh },
                { op: "L", x, y: y + sh },
                { op: "Z" }
              ]
            }
          ]
        };
        if (!clipPath) clipPath = overflowClip;
      }
      localTransform = multiplyMatrix(
        multiplyMatrix(localTransform, [1, 0, 0, 1, x, y]),
        computeViewportMatrix(vb, el.getAttribute("preserveAspectRatio"), sw, sh)
      );
    }
    const ctm = multiplyMatrix(parentCtm, localTransform);
    if (clipPath) {
      nextClipBox = intersectRect(nextClipBox, clipPathBounds(clipPath, ctm));
    }
    if (tag === "use") {
      const href = el.getAttribute("href") ?? el.getAttribute("xlink:href") ?? "";
      const refId = href.replace(/^#/, "");
      const target = ids.get(refId);
      if (!target || activeUseIds.has(refId)) return null;
      activeUseIds.add(refId);
      const x = parseFloatAttr(el, "x");
      const y = parseFloatAttr(el, "y");
      const useTransform = multiplyMatrix(localTransform, [1, 0, 0, 1, x, y]);
      const child = walk(
        target,
        multiplyMatrix(parentCtm, useTransform),
        nextClipBox,
        props,
        [...ancestors, el],
        layer,
        dataEntity,
        collectSnaps
      );
      activeUseIds.delete(refId);
      if (!child) return null;
      return {
        kind: "group",
        transform: useTransform,
        opacity,
        clipPath,
        clipBox: nextClipBox,
        children: [child]
      };
    }
    if (tag === "text") {
      const xs = parseNums(el.getAttribute("x"));
      const ys = parseNums(el.getAttribute("y"));
      const x = xs[0] ?? 0;
      const y = ys[0] ?? 0;
      const spans = [];
      walkTextSpans(el, props, [...ancestors, el], dataEntity, layer, x, y, spans);
      if (spans.length === 0) return null;
      return {
        kind: "text",
        transform: localTransform,
        opacity,
        clipPath,
        style: resolveStyleProps(props, dataEntity, layer, mmToUser),
        x,
        y,
        spans
      };
    }
    const shape = shapeToCommands(el);
    if (shape) {
      const style = resolveStyleProps(props, dataEntity, layer, mmToUser);
      const hasStroke = style.stroke !== "none" && style.stroke !== "transparent" && style.strokeWidth > 0;
      const hasFill = style.fill !== "none" && style.fill !== "transparent";
      if (!hasStroke && !hasFill) return null;
      if (collectSnaps && style.visibility === "visible" && layer !== "HATCH") {
        for (const [ex, ey] of shape.endpoints) {
          const [sx, sy] = applyMatrix(ctm, ex, ey);
          if (rectContains(nextClipBox, sx, sy)) {
            rawEndpoints.push([sx, sy]);
          }
        }
      }
      return {
        kind: "shape",
        transform: localTransform,
        opacity,
        clipPath,
        style,
        commands: shape.commands,
        path2d: buildPath2D(shape.commands)
      };
    }
    const children = [];
    for (let i = 0; i < el.children.length; i++) {
      const ch = el.children[i];
      const node = walk(ch, ctm, nextClipBox, props, [...ancestors, el], layer, dataEntity, collectSnaps);
      if (node) children.push(node);
    }
    return {
      kind: "group",
      transform: localTransform,
      opacity,
      clipPath,
      clipBox: nextClipBox,
      children
    };
  }
  const root = walk(rootEl, IDENTITY_MATRIX, null, {}, [], null, null, true) ?? {
    kind: "group",
    transform: IDENTITY_MATRIX,
    opacity: 1,
    clipPath: null,
    clipBox: null,
    children: []
  };
  const deduped = dedupeEndpoints(rawEndpoints, 1e-3);
  return {
    width,
    height,
    root,
    patterns: patternCache,
    endpoints: deduped
  };
}
function dedupeEndpoints(points, tol) {
  if (points.length === 0) return new Float64Array(0);
  const cell = tol * 2;
  const grid = /* @__PURE__ */ new Map();
  const out = [];
  const tolSq = tol * tol;
  for (const [x, y] of points) {
    if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
    const gx = Math.floor(x / cell);
    const gy = Math.floor(y / cell);
    let found = false;
    for (let dx = -1; dx <= 1 && !found; dx++) {
      for (let dy = -1; dy <= 1 && !found; dy++) {
        const bucket = grid.get(`${gx + dx},${gy + dy}`);
        if (!bucket) continue;
        for (const [bx, by] of bucket) {
          const ddx = x - bx;
          const ddy = y - by;
          if (ddx * ddx + ddy * ddy <= tolSq) {
            found = true;
            break;
          }
        }
      }
    }
    if (!found) {
      const key = `${gx},${gy}`;
      let bucket = grid.get(key);
      if (!bucket) {
        bucket = [];
        grid.set(key, bucket);
      }
      bucket.push([x, y]);
      out.push(x, y);
    }
  }
  return new Float64Array(out);
}

// src/sheet/ir.ts
var LIGHT_VECTOR_THEME = {
  ink: "#18212c",
  mutedInk: "#5b6d82",
  hatchStroke: "#73869c",
  hatchFill: "rgba(209, 219, 232, 0.45)",
  gridInk: "#8a94a0",
  dimInk: "#334155",
  accent: "#1d5bbf",
  haloColor: "#ffffff"
};
var DARK_VECTOR_THEME = {
  ink: "#e4ebf5",
  mutedInk: "#8ea4be",
  hatchStroke: "#6b829e",
  hatchFill: "rgba(48, 64, 84, 0.55)",
  gridInk: "#8a94a0",
  dimInk: "#b8c7d9",
  accent: "#5b9bff",
  haloColor: "#141920"
};
var PAPER_MARGIN_MM = 10;
function isVectorDrawingJson(input) {
  const t = input.trimStart();
  return t.startsWith("{");
}
function parseVectorDrawing(json) {
  const parsed = JSON.parse(json);
  if (!parsed || typeof parsed !== "object" || !Array.isArray(parsed.primitives)) {
    throw new Error("Invalid bim-draw vector IR JSON: missing primitives array");
  }
  const scale = typeof parsed.scale === "number" && parsed.scale > 0 ? parsed.scale : 10;
  const width_mm = typeof parsed.width_mm === "number" && parsed.width_mm > 0 ? parsed.width_mm : 100;
  const height_mm = typeof parsed.height_mm === "number" && parsed.height_mm > 0 ? parsed.height_mm : 100;
  const bounds = Array.isArray(parsed.bounds) && parsed.bounds.length === 2 ? [parsed.bounds[0], parsed.bounds[1]] : [
    [0, 0],
    [width_mm / scale, height_mm / scale]
  ];
  return {
    view: typeof parsed.view === "string" ? parsed.view : "",
    scale,
    width_mm,
    height_mm,
    bounds,
    display_units: typeof parsed.display_units === "string" ? parsed.display_units : "mm",
    layers: Array.isArray(parsed.layers) ? parsed.layers : [],
    primitives: parsed.primitives
  };
}
function extractVectorDrawingEndpointsMm(ir) {
  const lo = ir.bounds[0];
  const hi = ir.bounds[1];
  const s = ir.scale > 0 ? ir.scale : 10;
  const out = [];
  const seen = /* @__PURE__ */ new Set();
  const pushPt = (p) => {
    const x = PAPER_MARGIN_MM + (p[0] - lo[0]) * s;
    const y = PAPER_MARGIN_MM + (hi[1] - p[1]) * s;
    const key = `${Math.round(x * 100)},${Math.round(y * 100)}`;
    if (!seen.has(key)) {
      seen.add(key);
      out.push(x, y);
    }
  };
  for (const prim of ir.primitives) {
    if (prim.kind === "path") {
      for (const seg of prim.segments) {
        if (seg.type === "line") {
          pushPt(seg.a);
          pushPt(seg.b);
        }
      }
    } else if (prim.kind === "symbol") {
      for (const seg of prim.paths) {
        if (seg.type === "line") {
          pushPt(seg.a);
          pushPt(seg.b);
        }
      }
    }
  }
  return new Float64Array(out);
}
function mapTextAlign(anchor) {
  if (anchor === "middle") return "center";
  if (anchor === "end") return "right";
  return "left";
}
function traceSegments(ctx, segments, mapPt, pxPerMetre, closed) {
  ctx.beginPath();
  for (const seg of segments) {
    if (seg.type === "line") {
      const [x0, y0] = mapPt(seg.a[0], seg.a[1]);
      const [x1, y1] = mapPt(seg.b[0], seg.b[1]);
      ctx.moveTo(x0, y0);
      ctx.lineTo(x1, y1);
    } else {
      const [cx, cy] = mapPt(seg.center[0], seg.center[1]);
      const r = Math.abs(seg.radius) * pxPerMetre;
      if (r < 1e-4) continue;
      const sweep = seg.end_angle - seg.start_angle;
      if (Math.abs(sweep) >= Math.PI * 2 - 1e-5) {
        ctx.moveTo(cx + r, cy);
        ctx.arc(cx, cy, r, 0, Math.PI * 2, false);
      } else {
        const sx = cx + r * Math.cos(seg.start_angle);
        const sy = cy - r * Math.sin(seg.start_angle);
        ctx.moveTo(sx, sy);
        ctx.arc(cx, cy, r, -seg.start_angle, -seg.end_angle, sweep > 0);
      }
    }
  }
  if (closed && segments.length > 1) {
    ctx.closePath();
  }
}
function traceRings(ctx, rings, mapPt) {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  ctx.beginPath();
  for (const ring of rings) {
    if (ring.length < 3) continue;
    for (let i = 0; i < ring.length; i++) {
      const [sx, sy] = mapPt(ring[i][0], ring[i][1]);
      if (sx < minX) minX = sx;
      if (sy < minY) minY = sy;
      if (sx > maxX) maxX = sx;
      if (sy > maxY) maxY = sy;
      if (i === 0) ctx.moveTo(sx, sy);
      else ctx.lineTo(sx, sy);
    }
    ctx.closePath();
  }
  return Number.isFinite(minX) ? { minX, minY, maxX, maxY } : null;
}
function drawHatchPattern(ctx, pattern, bounds, strokeColor, lineWidth, spacingPx) {
  const { minX, minY, maxX, maxY } = bounds;
  const spanY = maxY - minY;
  const spanX = maxX - minX;
  if (spanX < 0.5 || spanY < 0.5) return;
  const step = Math.max(4, Math.min(28, spacingPx));
  ctx.strokeStyle = strokeColor;
  ctx.lineWidth = lineWidth;
  ctx.setLineDash([]);
  switch (pattern) {
    case "solid":
      return;
    case "brick": {
      ctx.beginPath();
      let row = 0;
      for (let y = minY; y <= maxY + step; y += step) {
        ctx.moveTo(minX, y);
        ctx.lineTo(maxX, y);
        const offset = row % 2 * step;
        for (let x = minX + offset; x <= maxX; x += step * 2) {
          ctx.moveTo(x, y);
          ctx.lineTo(x, Math.min(maxY, y + step));
        }
        row++;
      }
      ctx.stroke();
      return;
    }
    case "wood": {
      ctx.beginPath();
      for (let y = minY; y <= maxY; y += step * 0.85) {
        ctx.moveTo(minX, y);
        ctx.lineTo(maxX, y);
      }
      ctx.stroke();
      return;
    }
    case "insulation": {
      ctx.beginPath();
      for (let d = minX - spanY; d <= maxX + spanY; d += step) {
        ctx.moveTo(d, maxY);
        ctx.lineTo(d + spanY, minY);
        ctx.moveTo(d, minY);
        ctx.lineTo(d + spanY, maxY);
      }
      ctx.stroke();
      return;
    }
    case "steel": {
      ctx.beginPath();
      for (let d = minX - spanY; d <= maxX + spanY; d += step * 1.4) {
        ctx.moveTo(d, maxY);
        ctx.lineTo(d + spanY, minY);
        ctx.moveTo(d + 2.5, maxY);
        ctx.lineTo(d + 2.5 + spanY, minY);
      }
      ctx.stroke();
      return;
    }
    case "glass": {
      ctx.beginPath();
      for (let d = minX - spanY; d <= maxX + spanY; d += step * 2.2) {
        ctx.moveTo(d, maxY);
        ctx.lineTo(d + spanY, minY);
      }
      ctx.stroke();
      return;
    }
    case "concrete": {
      ctx.beginPath();
      for (let d = minX - spanY; d <= maxX + spanY; d += step * 1.25) {
        ctx.moveTo(d, maxY);
        ctx.lineTo(d + spanY, minY);
      }
      ctx.stroke();
      ctx.fillStyle = strokeColor;
      for (let y = minY + step * 0.5; y < maxY; y += step * 1.5) {
        for (let x = minX + step * 0.5; x < maxX; x += step * 1.5) {
          ctx.fillRect(x, y, 1.2, 1.2);
        }
      }
      return;
    }
    default: {
      ctx.beginPath();
      for (let d = minX - spanY; d <= maxX + spanY; d += step) {
        ctx.moveTo(d, maxY);
        ctx.lineTo(d + spanY, minY);
      }
      ctx.stroke();
    }
  }
}
function drawTextLabel(ctx, x, y, text, fontPx, anchor, rotationRad, color, haloColor = "#ffffff") {
  if (!text || fontPx < 2) return;
  const clampedPx = Math.max(7, Math.min(48, fontPx));
  ctx.save();
  ctx.translate(x, y);
  if (Math.abs(rotationRad) > 1e-4) {
    ctx.rotate(-rotationRad);
  }
  ctx.font = `500 ${clampedPx}px "Inter", "SF Pro Text", system-ui, sans-serif`;
  ctx.textAlign = mapTextAlign(anchor);
  ctx.textBaseline = "middle";
  if (haloColor && haloColor !== "none") {
    ctx.strokeStyle = haloColor;
    ctx.lineWidth = Math.max(2, clampedPx * 0.32);
    ctx.lineJoin = "round";
    ctx.miterLimit = 2;
    ctx.setLineDash([]);
    ctx.strokeText(text, 0, 0);
  }
  ctx.fillStyle = color;
  ctx.fillText(text, 0, 0);
  ctx.restore();
}
function drawDimensionSegment(ctx, a, b, offset, text, mapPt, fontPx, strokeWidth, color, haloColor, labelAt, labelRotation) {
  const dx = b[0] - a[0];
  const dy = b[1] - a[1];
  const len = Math.hypot(dx, dy);
  if (len < 1e-6) return;
  const nx = -dy / len;
  const ny = dx / len;
  const ao = [a[0] + nx * offset, a[1] + ny * offset];
  const bo = [b[0] + nx * offset, b[1] + ny * offset];
  const [ax, ay] = mapPt(a[0], a[1]);
  const [bx, by] = mapPt(b[0], b[1]);
  const [aox, aoy] = mapPt(ao[0], ao[1]);
  const [box, boy] = mapPt(bo[0], bo[1]);
  ctx.save();
  ctx.strokeStyle = color;
  ctx.lineWidth = strokeWidth;
  ctx.setLineDash([]);
  ctx.beginPath();
  if (Math.abs(offset) > 1e-4) {
    ctx.moveTo(ax, ay);
    ctx.lineTo(aox, aoy);
    ctx.moveTo(bx, by);
    ctx.lineTo(box, boy);
  }
  ctx.moveTo(aox, aoy);
  ctx.lineTo(box, boy);
  ctx.stroke();
  const ang = Math.atan2(boy - aoy, box - aox);
  const tickR = Math.max(3, Math.min(7, fontPx * 0.45));
  const ta = ang + Math.PI * 0.25;
  const tx = Math.cos(ta) * tickR;
  const ty = Math.sin(ta) * tickR;
  ctx.beginPath();
  ctx.lineWidth = strokeWidth * 1.4;
  ctx.moveTo(aox - tx, aoy - ty);
  ctx.lineTo(aox + tx, aoy + ty);
  ctx.moveTo(box - tx, boy - ty);
  ctx.lineTo(box + tx, boy + ty);
  ctx.stroke();
  if (labelAt) {
    const [lx, ly] = mapPt(labelAt[0], labelAt[1]);
    drawTextLabel(ctx, lx, ly, text, fontPx, "middle", labelRotation ?? 0, color, haloColor);
  } else {
    const mx = (aox + box) * 0.5;
    const my = (aoy + boy) * 0.5;
    let textRot = -ang;
    while (textRot > Math.PI * 0.5) textRot -= Math.PI;
    while (textRot < -Math.PI * 0.5) textRot += Math.PI;
    const perpX = Math.sin(ang) * (fontPx * 0.72);
    const perpY = -Math.cos(ang) * (fontPx * 0.72);
    drawTextLabel(ctx, mx + perpX, my + perpY, text, fontPx, "middle", textRot, color, haloColor);
  }
  ctx.restore();
}
function renderVectorDrawing(ctx, ir, mapPt, pxPerMetre, theme = LIGHT_VECTOR_THEME) {
  const layerMap = /* @__PURE__ */ new Map();
  for (const l of ir.layers) {
    layerMap.set(l.name, l);
  }
  const mmScale = ir.scale > 0 ? ir.scale : 10;
  const pxPerMm = pxPerMetre / mmScale;
  const strokePx = (layerName, overrideMm) => {
    const def = layerMap.get(layerName);
    const wMm = overrideMm ?? def?.width_mm ?? 0.25;
    if (theme.strictPaperScale) {
      return Math.max(0.25, wMm * pxPerMm);
    }
    const raw = wMm * pxPerMm;
    if (layerName === "CUT") return Math.max(1.6, Math.min(4.5, raw * 1.4));
    if (layerName === "HATCH" || layerName === "GRID") return Math.max(0.75, Math.min(1.6, raw));
    return Math.max(0.95, Math.min(3, raw * 1.15));
  };
  const colorFor = (layerName, entity) => {
    if (theme.selectedEntity && entity === theme.selectedEntity) {
      return theme.accent;
    }
    const custom = theme.entityColors?.get(entity);
    if (custom) return custom;
    if (layerName === "GRID") return theme.gridInk;
    if (layerName === "DIMENSION" || layerName === "ANNOTATION") return theme.dimInk;
    if (layerName === "PROJECTION" || layerName === "HIDDEN" || layerName === "OVERHEAD") {
      return theme.mutedInk;
    }
    return theme.ink;
  };
  const dashFor = (layerName, dashed) => {
    const def = layerMap.get(layerName);
    const style = def?.style ?? (dashed ? "dashed" : "solid");
    if (style === "dashed" || dashed) {
      const d = Math.max(4, 2.16 * pxPerMm);
      const g = Math.max(2, 0.54 * pxPerMm);
      return [d, g];
    }
    if (style === "dashdot") {
      const d = Math.max(6, 3 * pxPerMm);
      const g = Math.max(2, 1 * pxPerMm);
      return [d, g, 1.5, g];
    }
    return [];
  };
  for (const prim of ir.primitives) {
    if (prim.kind !== "fill") continue;
    const isSel = Boolean(theme.selectedEntity && prim.entity === theme.selectedEntity);
    const customCol = theme.entityColors?.get(prim.entity);
    ctx.save();
    const bounds = traceRings(ctx, prim.rings, mapPt);
    if (bounds) {
      ctx.fillStyle = isSel ? "rgba(29, 91, 191, 0.18)" : customCol ? customCol : prim.color || theme.hatchFill;
      if (customCol) {
        ctx.globalAlpha = 0.32;
      }
      ctx.fill("evenodd");
      ctx.globalAlpha = 1;
      if (prim.pattern && prim.pattern !== "solid") {
        ctx.clip("evenodd");
        drawHatchPattern(
          ctx,
          prim.pattern,
          bounds,
          isSel ? theme.accent : theme.hatchStroke,
          Math.max(0.7, strokePx("HATCH")),
          Math.max(5, 1.8 * pxPerMm)
        );
      }
    }
    ctx.restore();
  }
  for (const prim of ir.primitives) {
    if (prim.kind === "fill") continue;
    if (prim.kind === "path") {
      const col = colorFor(prim.layer, prim.entity);
      const sw = strokePx(prim.layer, prim.stroke_mm);
      const isSel = Boolean(theme.selectedEntity && prim.entity === theme.selectedEntity);
      ctx.save();
      ctx.strokeStyle = col;
      ctx.lineWidth = isSel ? Math.max(sw, 2.4) : sw;
      ctx.lineCap = "round";
      ctx.lineJoin = "round";
      ctx.setLineDash(dashFor(prim.layer, prim.dashed));
      traceSegments(ctx, prim.segments, mapPt, pxPerMetre, prim.closed);
      ctx.stroke();
      ctx.restore();
    } else if (prim.kind === "symbol") {
      const col = colorFor(prim.layer, prim.entity);
      const sw = strokePx(prim.layer);
      const isSel = Boolean(theme.selectedEntity && prim.entity === theme.selectedEntity);
      ctx.save();
      if (prim.fills.length > 0) {
        const b = traceRings(ctx, prim.fills, mapPt);
        if (b) {
          ctx.fillStyle = isSel ? theme.accent : col;
          ctx.globalAlpha = isSel ? 0.35 : 0.16;
          ctx.fill("evenodd");
          ctx.globalAlpha = 1;
        }
      }
      if (prim.paths.length > 0) {
        ctx.strokeStyle = col;
        ctx.lineWidth = isSel ? Math.max(sw, 2.2) : sw;
        ctx.lineCap = "round";
        ctx.lineJoin = "round";
        ctx.setLineDash(dashFor(prim.layer, false));
        traceSegments(ctx, prim.paths, mapPt, pxPerMetre, false);
        ctx.stroke();
      }
      for (const t of prim.texts) {
        const [tx, ty] = mapPt(t.at[0], t.at[1]);
        const fontPx = t.height_mm * pxPerMm;
        drawTextLabel(ctx, tx, ty, t.text, fontPx, t.anchor, t.rotation, col, theme.haloColor ?? "#ffffff");
      }
      ctx.restore();
    } else if (prim.kind === "dimension") {
      const col = colorFor(prim.layer, prim.entity);
      const sw = Math.max(0.85, strokePx(prim.layer));
      const fontPx = Math.max(9, 2.5 * pxPerMm);
      const halo = theme.haloColor ?? "#ffffff";
      if (prim.chain && prim.chain.length > 0) {
        for (const seg of prim.chain) {
          drawDimensionSegment(ctx, seg.a, seg.b, prim.offset, seg.text, mapPt, fontPx, sw, col, halo);
        }
      } else {
        drawDimensionSegment(
          ctx,
          prim.a,
          prim.b,
          prim.offset,
          prim.text,
          mapPt,
          fontPx,
          sw,
          col,
          halo,
          prim.label_at,
          prim.label_rotation
        );
      }
    } else if (prim.kind === "text") {
      const col = colorFor(prim.layer, prim.entity);
      const [tx, ty] = mapPt(prim.at[0], prim.at[1]);
      const fontPx = prim.height_mm * pxPerMm;
      drawTextLabel(ctx, tx, ty, prim.text, fontPx, prim.anchor, prim.rotation, col, theme.haloColor ?? "#ffffff");
    }
  }
}

// src/sheet/index.ts
var FIT_MARGIN = 0.94;
var PAPER_MARGIN_MM2 = 10;
var SNAP_RADIUS_CSS = 12;
var SNAP_HALF_CSS = 5;
var SNAP_COLOR = "#0066ff";
var SNAP_STROKE_CSS = 2;
var URL_REF_RE2 = /^\s*url\(\s*['"]?#([^)'"]+)['"]?\s*\)\s*$/;
function mapTextAlign2(anchor) {
  if (anchor === "middle") return "center";
  if (anchor === "end") return "right";
  return "left";
}
function mapTextBaseline(baseline) {
  switch (baseline) {
    case "middle":
    case "central":
      return "middle";
    case "hanging":
    case "text-before-edge":
      return "hanging";
    case "text-after-edge":
    case "ideographic":
      return "ideographic";
    default:
      return "alphabetic";
  }
}
function isVisiblePaint(paint) {
  const p = paint.trim().toLowerCase();
  return p !== "" && p !== "none" && p !== "transparent";
}
function extractUrlId(paint) {
  const m = URL_REF_RE2.exec(paint);
  return m?.[1] ?? null;
}
function createSheetView(canvas, svgOrDrawing, opts) {
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    throw new Error("Could not acquire 2D canvas context");
  }
  let svgSheet = null;
  let vectorIr = null;
  let sheetWidth = 100;
  let sheetHeight = 100;
  let endpoints;
  if (isVectorDrawingJson(svgOrDrawing)) {
    vectorIr = parseVectorDrawing(svgOrDrawing);
    sheetWidth = Math.max(1e-3, vectorIr.width_mm);
    sheetHeight = Math.max(1e-3, vectorIr.height_mm);
    endpoints = extractVectorDrawingEndpointsMm(vectorIr);
  } else {
    svgSheet = parseSvgSheet(svgOrDrawing);
    sheetWidth = svgSheet.width;
    sheetHeight = svgSheet.height;
    endpoints = svgSheet.endpoints;
  }
  const resolveDpr = () => {
    const raw = opts?.dpr ?? (typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1);
    return Number.isFinite(raw) && raw > 0 ? raw : 1;
  };
  let dpr = resolveDpr();
  let cssWidth = 0;
  let cssHeight = 0;
  let fitScale = 1;
  let scale = 1;
  let panX = 0;
  let panY = 0;
  let initialized = false;
  let snapIndex = -1;
  let lastPointerCss = null;
  let dragging = false;
  let dragButton = -1;
  let dragLastX = 0;
  let dragLastY = 0;
  let disposed = false;
  let rafId = 0;
  const patternCanvases = /* @__PURE__ */ new Map();
  const measureCanvasCss = () => {
    const rect = canvas.getBoundingClientRect();
    if (rect.width > 0 && rect.height > 0) {
      return [rect.width, rect.height];
    }
    if (canvas.clientWidth > 0 && canvas.clientHeight > 0) {
      return [canvas.clientWidth, canvas.clientHeight];
    }
    return [canvas.width / dpr || 1, canvas.height / dpr || 1];
  };
  const syncBackingStore = () => {
    const nextDpr = resolveDpr();
    const [nextW, nextH] = measureCanvasCss();
    const targetW = Math.max(1, Math.round(nextW * nextDpr));
    const targetH = Math.max(1, Math.round(nextH * nextDpr));
    const changed = nextDpr !== dpr || Math.abs(nextW - cssWidth) > 0.01 || Math.abs(nextH - cssHeight) > 0.01 || canvas.width !== targetW || canvas.height !== targetH;
    dpr = nextDpr;
    cssWidth = nextW;
    cssHeight = nextH;
    if (canvas.width !== targetW) canvas.width = targetW;
    if (canvas.height !== targetH) canvas.height = targetH;
    return changed;
  };
  const resetFit = () => {
    const sx = cssWidth / sheetWidth;
    const sy = cssHeight / sheetHeight;
    fitScale = Math.max(1e-6, Math.min(sx, sy) * FIT_MARGIN);
    scale = fitScale;
    panX = (cssWidth - sheetWidth * scale) / 2;
    panY = (cssHeight - sheetHeight * scale) / 2;
    initialized = true;
  };
  const applyClipPath = (clipPath) => {
    if (clipPath.units === "objectBoundingBox" || clipPath.shapes.length === 0) return;
    ctx.beginPath();
    for (const s of clipPath.shapes) {
      ctx.save();
      ctx.transform(
        clipPath.transform[0],
        clipPath.transform[1],
        clipPath.transform[2],
        clipPath.transform[3],
        clipPath.transform[4],
        clipPath.transform[5]
      );
      ctx.transform(
        s.transform[0],
        s.transform[1],
        s.transform[2],
        s.transform[3],
        s.transform[4],
        s.transform[5]
      );
      traceCommands(ctx, s.commands);
      ctx.restore();
    }
    ctx.clip(clipPath.clipRule);
  };
  const resolveFillPattern = (pat, ctm) => {
    if (!(pat.width > 0) || !(pat.height > 0)) return null;
    if (pat.patternUnits === "objectBoundingBox") return null;
    const effScale = Math.max(1e-3, matrixScale(ctm) * scale * dpr);
    const tilePxW = Math.max(4, Math.min(1024, Math.round(pat.width * effScale)));
    const tilePxH = Math.max(4, Math.min(1024, Math.round(pat.height * effScale)));
    const scaleKey = Math.max(1, Math.round(tilePxW / Math.max(pat.width, 1e-3)));
    let cached = patternCanvases.get(pat.id);
    if (!cached || cached.scaleKey !== scaleKey) {
      const off = document.createElement("canvas");
      off.width = Math.max(4, Math.min(1024, Math.round(pat.width * scaleKey)));
      off.height = Math.max(4, Math.min(1024, Math.round(pat.height * scaleKey)));
      const octx = off.getContext("2d");
      if (octx) {
        octx.save();
        octx.scale(off.width / pat.width, off.height / pat.height);
        if (pat.viewBox) {
          const [vx, vy, vw, vh] = pat.viewBox;
          const sx = pat.width / vw;
          const sy = pat.height / vh;
          octx.transform(sx, 0, 0, sy, -vx * sx, -vy * sy);
        }
        for (const ch of pat.children) {
          renderNodeToContext(octx, ch, IDENTITY_MATRIX, Math.min(sxOf(off, pat), syOf(off, pat)), 1);
        }
        octx.restore();
      }
      cached = { scaleKey, canvas: off };
      patternCanvases.set(pat.id, cached);
    }
    const pattern = ctx.createPattern(cached.canvas, "repeat");
    if (!pattern) return null;
    if (typeof DOMMatrix !== "undefined" && typeof pattern.setTransform === "function") {
      const pt = pat.patternTransform;
      const sx = pat.width / cached.canvas.width;
      const sy = pat.height / cached.canvas.height;
      const dm = new DOMMatrix([pt[0], pt[1], pt[2], pt[3], pt[4], pt[5]]);
      dm.translateSelf(pat.x, pat.y);
      dm.scaleSelf(sx, sy);
      pattern.setTransform(dm);
    }
    return pattern;
  };
  const sxOf = (c, p) => c.width / p.width;
  const syOf = (c, p) => c.height / p.height;
  const renderShapeToContext = (target, style, commands, path2d, ctm, viewScale, viewDpr) => {
    if (style.visibility !== "visible") return;
    const doPath = () => {
      target.beginPath();
      traceCommands(target, commands);
    };
    if (isVisiblePaint(style.fill) && style.fillOpacity > 0) {
      target.save();
      target.globalAlpha *= style.fillOpacity;
      const patId = extractUrlId(style.fill);
      let fillStyle = style.fill;
      if (patId && target === ctx && svgSheet) {
        const pat = svgSheet.patterns.get(patId);
        if (pat) {
          const cp = resolveFillPattern(pat, ctm);
          if (cp) fillStyle = cp;
        }
      }
      target.fillStyle = fillStyle;
      if (path2d) {
        target.fill(path2d, style.fillRule);
      } else {
        doPath();
        target.fill(style.fillRule);
      }
      target.restore();
    }
    if (isVisiblePaint(style.stroke) && style.strokeWidth > 0 && style.strokeOpacity > 0) {
      target.save();
      target.globalAlpha *= style.strokeOpacity;
      target.strokeStyle = style.stroke;
      target.lineCap = style.strokeLinecap;
      target.lineJoin = style.strokeLinejoin;
      target.miterLimit = style.strokeMiterlimit;
      const invScale = style.vectorEffect === "non-scaling-stroke" ? 1 / Math.max(1e-6, matrixScale(ctm) * viewScale) : 1;
      target.lineWidth = style.strokeWidth * invScale;
      if (style.strokeDasharray) {
        target.setLineDash(
          invScale === 1 ? style.strokeDasharray : style.strokeDasharray.map((d) => d * invScale)
        );
        target.lineDashOffset = style.strokeDashoffset * invScale;
      } else {
        target.setLineDash([]);
        target.lineDashOffset = 0;
      }
      if (path2d) {
        target.stroke(path2d);
      } else {
        doPath();
        target.stroke();
      }
      target.restore();
    }
    void viewDpr;
  };
  const renderNodeToContext = (target, node, parentCtm, viewScale, viewDpr) => {
    target.save();
    const t = node.transform;
    target.transform(t[0], t[1], t[2], t[3], t[4], t[5]);
    const ctm = multiplyMatrix(parentCtm, t);
    if (node.clipPath && target === ctx) {
      applyClipPath(node.clipPath);
    }
    if (node.opacity < 1) {
      target.globalAlpha *= node.opacity;
    }
    if (node.kind === "group") {
      for (const child of node.children) {
        renderNodeToContext(target, child, ctm, viewScale, viewDpr);
      }
    } else if (node.kind === "shape") {
      renderShapeToContext(target, node.style, node.commands, node.path2d, ctm, viewScale, viewDpr);
    } else if (node.kind === "text") {
      let curX = node.x;
      let curY = node.y;
      for (const span of node.spans) {
        if (span.hasX) curX = span.x;
        if (span.hasY) curY = span.y;
        curX += span.dx;
        curY += span.dy;
        const st = span.style;
        if (st.visibility !== "visible" || span.text.length === 0) continue;
        const textScale = Math.max(1, 100 / Math.max(st.fontSize, 0.01));
        target.save();
        target.translate(curX, curY);
        target.scale(1 / textScale, 1 / textScale);
        target.font = `${st.fontStyle} ${st.fontWeight} ${st.fontSize * textScale}px ${st.fontFamily}`;
        target.textAlign = mapTextAlign2(st.textAnchor);
        target.textBaseline = mapTextBaseline(st.dominantBaseline);
        const drawFill = () => {
          if (isVisiblePaint(st.fill) && st.fillOpacity > 0) {
            target.save();
            target.globalAlpha *= st.fillOpacity;
            target.fillStyle = st.fill;
            target.fillText(span.text, 0, 0);
            target.restore();
          }
        };
        const drawStroke = () => {
          if (isVisiblePaint(st.stroke) && st.strokeWidth > 0 && st.strokeOpacity > 0) {
            target.save();
            target.globalAlpha *= st.strokeOpacity;
            target.strokeStyle = st.stroke;
            target.lineWidth = st.strokeWidth * textScale;
            target.lineJoin = "round";
            target.miterLimit = 2;
            target.setLineDash([]);
            target.strokeText(span.text, 0, 0);
            target.restore();
          }
        };
        const po = st.paintOrder.trim().toLowerCase();
        if (po.startsWith("stroke")) {
          drawStroke();
          drawFill();
        } else {
          drawFill();
          drawStroke();
        }
        const metrics = target.measureText(span.text);
        curX += metrics.width / textScale;
        target.restore();
      }
    }
    target.restore();
  };
  const renderSnapGlyph = () => {
    if (snapIndex < 0) return;
    const ex = endpoints[snapIndex * 2];
    const ey = endpoints[snapIndex * 2 + 1];
    if (ex === void 0 || ey === void 0) return;
    const sx = ex * scale + panX;
    const sy = ey * scale + panY;
    ctx.save();
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.globalAlpha = 1;
    ctx.setLineDash([]);
    ctx.strokeStyle = SNAP_COLOR;
    ctx.lineWidth = SNAP_STROKE_CSS;
    ctx.lineJoin = "miter";
    ctx.strokeRect(
      sx - SNAP_HALF_CSS,
      sy - SNAP_HALF_CSS,
      SNAP_HALF_CSS * 2,
      SNAP_HALF_CSS * 2
    );
    ctx.restore();
  };
  const render = () => {
    if (disposed) return;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.globalAlpha = 1;
    ctx.setLineDash([]);
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    ctx.save();
    if (vectorIr) {
      const lo = vectorIr.bounds[0];
      const hi = vectorIr.bounds[1];
      const mmPerM = vectorIr.scale > 0 ? vectorIr.scale : 10;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      renderVectorDrawing(
        ctx,
        vectorIr,
        (u, v) => {
          const xMm = PAPER_MARGIN_MM2 + (u - lo[0]) * mmPerM;
          const yMm = PAPER_MARGIN_MM2 + (hi[1] - v) * mmPerM;
          return [xMm * scale + panX, yMm * scale + panY];
        },
        mmPerM * scale,
        { ...LIGHT_VECTOR_THEME, strictPaperScale: true }
      );
    } else if (svgSheet) {
      ctx.setTransform(scale * dpr, 0, 0, scale * dpr, panX * dpr, panY * dpr);
      renderNodeToContext(ctx, svgSheet.root, IDENTITY_MATRIX, scale, dpr);
    }
    ctx.restore();
    renderSnapGlyph();
  };
  const scheduleRender = () => {
    if (disposed || rafId !== 0) return;
    rafId = requestAnimationFrame(() => {
      rafId = 0;
      render();
    });
  };
  const findNearestEndpoint = (cssX, cssY) => {
    const pts = endpoints;
    const count = pts.length / 2;
    if (count === 0) return -1;
    const maxDistSq = SNAP_RADIUS_CSS * SNAP_RADIUS_CSS;
    let bestIdx = -1;
    let bestDistSq = maxDistSq;
    for (let i = 0; i < count; i++) {
      const ex = pts[i * 2] * scale + panX;
      const ey = pts[i * 2 + 1] * scale + panY;
      const dx = ex - cssX;
      const dy = ey - cssY;
      const d2 = dx * dx + dy * dy;
      if (d2 <= bestDistSq) {
        bestDistSq = d2;
        bestIdx = i;
      }
    }
    return bestIdx;
  };
  const pointerToCss = (ev) => {
    const rect = canvas.getBoundingClientRect();
    return [ev.clientX - rect.left, ev.clientY - rect.top];
  };
  const updateSnapAt = (cssX, cssY) => {
    const next = findNearestEndpoint(cssX, cssY);
    if (next !== snapIndex) {
      snapIndex = next;
      scheduleRender();
    }
  };
  const updatePan = (clientX, clientY) => {
    const dx = clientX - dragLastX;
    const dy = clientY - dragLastY;
    dragLastX = clientX;
    dragLastY = clientY;
    panX += dx;
    panY += dy;
    scheduleRender();
  };
  const onPointerMove = (ev) => {
    if (disposed || dragging) return;
    const [px, py] = pointerToCss(ev);
    lastPointerCss = [px, py];
    updateSnapAt(px, py);
  };
  const onWindowPointerMove = (ev) => {
    if (disposed || !dragging) return;
    const [px, py] = pointerToCss(ev);
    lastPointerCss = [px, py];
    updatePan(ev.clientX, ev.clientY);
  };
  const onPointerLeave = () => {
    if (disposed || dragging) return;
    lastPointerCss = null;
    if (snapIndex !== -1) {
      snapIndex = -1;
      scheduleRender();
    }
  };
  const onPointerDown = (ev) => {
    if (disposed) return;
    if (ev.button !== 0 && ev.button !== 1) return;
    ev.preventDefault();
    dragging = true;
    dragButton = ev.button;
    dragLastX = ev.clientX;
    dragLastY = ev.clientY;
    if (snapIndex !== -1) {
      snapIndex = -1;
      scheduleRender();
    }
    window.addEventListener("pointermove", onWindowPointerMove);
    window.addEventListener("pointerup", onPointerUp);
    window.addEventListener("pointercancel", onPointerUp);
  };
  const onPointerUp = (ev) => {
    if (!dragging) return;
    if (ev.type === "pointerup" && ev.button !== dragButton) return;
    dragging = false;
    dragButton = -1;
    window.removeEventListener("pointermove", onWindowPointerMove);
    window.removeEventListener("pointerup", onPointerUp);
    window.removeEventListener("pointercancel", onPointerUp);
    const [px, py] = pointerToCss(ev);
    if (px >= 0 && py >= 0 && px <= cssWidth && py <= cssHeight) {
      lastPointerCss = [px, py];
      updateSnapAt(px, py);
    } else {
      lastPointerCss = null;
    }
  };
  const onWheel = (ev) => {
    if (disposed) return;
    ev.preventDefault();
    const [px, py] = pointerToCss(ev);
    const dy = ev.deltaMode === 1 ? ev.deltaY * 16 : ev.deltaMode === 2 ? ev.deltaY * cssHeight : ev.deltaY;
    const minScale = fitScale * 0.1;
    const maxScale = fitScale * 100;
    const nextScale = Math.min(maxScale, Math.max(minScale, scale * Math.exp(-dy * 15e-4)));
    if (nextScale === scale) return;
    const sheetX = (px - panX) / scale;
    const sheetY = (py - panY) / scale;
    scale = nextScale;
    panX = px - sheetX * scale;
    panY = py - sheetY * scale;
    if (lastPointerCss) {
      snapIndex = dragging ? -1 : findNearestEndpoint(px, py);
    }
    scheduleRender();
  };
  canvas.addEventListener("pointermove", onPointerMove);
  canvas.addEventListener("pointerleave", onPointerLeave);
  canvas.addEventListener("pointerdown", onPointerDown);
  canvas.addEventListener("wheel", onWheel, { passive: false });
  let resizeObserver = null;
  if (typeof ResizeObserver !== "undefined") {
    resizeObserver = new ResizeObserver(() => {
      if (disposed) return;
      const oldW = cssWidth;
      const oldH = cssHeight;
      if (syncBackingStore()) {
        if (!initialized) {
          resetFit();
        } else if (oldW > 0 && oldH > 0) {
          const cx = (oldW / 2 - panX) / scale;
          const cy = (oldH / 2 - panY) / scale;
          panX = cssWidth / 2 - cx * scale;
          panY = cssHeight / 2 - cy * scale;
        }
        scheduleRender();
      }
    });
    resizeObserver.observe(canvas);
  }
  syncBackingStore();
  resetFit();
  render();
  return {
    fit() {
      if (disposed) return;
      syncBackingStore();
      resetFit();
      scheduleRender();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      if (rafId !== 0) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      resizeObserver?.disconnect();
      canvas.removeEventListener("pointermove", onPointerMove);
      canvas.removeEventListener("pointerleave", onPointerLeave);
      canvas.removeEventListener("pointerdown", onPointerDown);
      canvas.removeEventListener("wheel", onWheel);
      window.removeEventListener("pointermove", onWindowPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
      window.removeEventListener("pointercancel", onPointerUp);
      patternCanvases.clear();
    }
  };
}
export {
  BIM_SHADERS2 as BIM_SHADERS,
  DARK_VECTOR_THEME,
  ENTITY_FLAG_PHASE_DEMOLISHED,
  ENTITY_FLAG_SELECTED,
  ENTITY_FLAG_SITE,
  LIGHT_VECTOR_THEME,
  buildSpatialChunks,
  createSheetView,
  createViewport,
  extractCanonicalScene,
  isVectorDrawingJson,
  mountThree,
  parseVectorDrawing,
  renderVectorDrawing,
  selectVisibleChunks,
  solarPositionIso
};
