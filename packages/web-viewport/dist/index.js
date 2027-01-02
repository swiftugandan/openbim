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
function computeTerrainFade(positions, indices, triEntity, entityFlags) {
  if (!entityFlags || entityFlags.length === 0 || triEntity.length === 0 || indices.length < 3) {
    return { hasSite: false, fade: [0, 0, 0, 0] };
  }
  let anySite = false;
  for (let i = 0; i < entityFlags.length; i++) {
    if (((entityFlags[i] ?? 0) & 1) !== 0) {
      anySite = true;
      break;
    }
  }
  if (!anySite) {
    return { hasSite: false, fade: [0, 0, 0, 0] };
  }
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  let found = false;
  const triCount = Math.min(triEntity.length, Math.floor(indices.length / 3));
  for (let t = 0; t < triCount; t++) {
    const ent = triEntity[t] ?? 0;
    if (((entityFlags[ent] ?? 0) & 1) === 0) continue;
    found = true;
    const base = t * 3;
    for (let k = 0; k < 3; k++) {
      const vBase = (indices[base + k] ?? 0) * 3;
      const x = positions[vBase] ?? 0;
      const y = positions[vBase + 1] ?? 0;
      if (x < minX) minX = x;
      if (y < minY) minY = y;
      if (x > maxX) maxX = x;
      if (y > maxY) maxY = y;
    }
  }
  if (!found) {
    return { hasSite: false, fade: [0, 0, 0, 0] };
  }
  const cx = 0.5 * (minX + maxX);
  const cy = 0.5 * (minY + maxY);
  const hx = 0.5 * (maxX - minX);
  const hy = 0.5 * (maxY - minY);
  const minHalf = Math.min(hx, hy);
  if (minHalf >= 2) {
    return { hasSite: true, fade: [cx, cy, minHalf * 0.62, minHalf * 0.99] };
  }
  return { hasSite: true, fade: [0, 0, 0, 0] };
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
function computeSceneBounds(positions) {
  if (positions.length < 3) {
    return { minX: -5, minY: -5, minZ: 0, maxX: 5, maxY: 5, maxZ: 5, cx: 0, cy: 0, cz: 2.5, radius: 10 };
  }
  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  for (let i = 0; i + 2 < positions.length; i += 3) {
    const x = positions[i];
    const y = positions[i + 1];
    const z = positions[i + 2];
    if (x < minX) minX = x;
    if (y < minY) minY = y;
    if (z < minZ) minZ = z;
    if (x > maxX) maxX = x;
    if (y > maxY) maxY = y;
    if (z > maxZ) maxZ = z;
  }
  const cx = (minX + maxX) * 0.5;
  const cy = (minY + maxY) * 0.5;
  const cz = (minZ + maxZ) * 0.5;
  const radius = Math.max(2, Math.hypot(maxX - minX, maxY - minY, maxZ - minZ) * 0.55);
  return { minX, minY, minZ, maxX, maxY, maxZ, cx, cy, cz, radius };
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
function hasTransmissiveMaterial(materials) {
  for (let i = 0; i + (MATERIAL_STRIDE - 1) < materials.length; i += MATERIAL_STRIDE) {
    if ((materials[i + 6] ?? 0) > 0.05 || (materials[i + 3] ?? 1) < 0.98) {
      return true;
    }
  }
  return false;
}
function normalizeSectionBox(min, max) {
  if (max === null) return null;
  return {
    min: [Math.min(min[0], max[0]), Math.min(min[1], max[1]), Math.min(min[2], max[2])],
    max: [Math.max(min[0], max[0]), Math.max(min[1], max[1]), Math.max(min[2], max[2])]
  };
}
function isPointInsideBox(p, box, eps = 1e-4) {
  return p[0] >= box.min[0] - eps && p[0] <= box.max[0] + eps && p[1] >= box.min[1] - eps && p[1] <= box.max[1] + eps && p[2] >= box.min[2] - eps && p[2] <= box.max[2] + eps;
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
function isIdentityIndices(indices, vertexCount) {
  if (indices.length !== vertexCount) return false;
  for (let i = 0; i < indices.length; i++) {
    if (indices[i] !== i) return false;
  }
  return true;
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

// src/viewport/instancing.ts
var MIN_ENTITIES_FOR_INSTANCING = 32;
var MAX_PROTOTYPE_TRIS = 64;
var TILE_GRID_X = 8;
var TILE_GRID_Y = 4;
function buildInstancedPrototypes(positions, normals, indices, triEntity, triMaterial) {
  const triCount = triEntity.length;
  if (triCount < MIN_ENTITIES_FOR_INSTANCING || indices.length < triCount * 3) {
    return null;
  }
  const hasMat = triMaterial !== void 0 && triMaterial.length >= triCount;
  const seenEntities = /* @__PURE__ */ new Set();
  const runs = [];
  let curEnt = triEntity[0];
  let curStart = 0;
  for (let t = 1; t < triCount; t++) {
    const e = triEntity[t];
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
  const buckets = /* @__PURE__ */ new Map();
  const allProtos = [];
  const maxFloatScratch = new Float32Array(MAX_PROTOTYPE_TRIS * 9);
  const normScratch = new Float32Array(MAX_PROTOTYPE_TRIS * 9);
  const matScratch = new Uint32Array(MAX_PROTOTYPE_TRIS * 3);
  for (let r = 0; r < runs.length; r++) {
    const run = runs[r];
    const entTris = run.count;
    if (entTris <= 0 || entTris > MAX_PROTOTYPE_TRIS) {
      if (runs.length < 128) return null;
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
      const vBase = indices[k] * 3;
      const x = positions[vBase];
      const y = positions[vBase + 1];
      const z = positions[vBase + 2];
      if (x < minX) minX = x;
      if (y < minY) minY = y;
      if (z < minZ) minZ = z;
      if (x > maxX) maxX = x;
      if (y > maxY) maxY = y;
      if (z > maxZ) maxZ = z;
    }
    const inst = {
      ox: minX,
      oy: minY,
      oz: minZ,
      entId: run.ent + 1,
      minX,
      minY,
      minZ,
      maxX,
      maxY,
      maxZ
    };
    if (entTris > MAX_PROTOTYPE_TRIS) {
      const vc2 = entTris * 3;
      const pArr = new Float32Array(vc2 * 3);
      const nArr = new Float32Array(vc2 * 3);
      const mArr = new Uint32Array(vc2);
      for (let c = 0; c < vc2; c++) {
        const vBase = indices[iStart + c] * 3;
        const dst = c * 3;
        pArr[dst] = positions[vBase] - minX;
        pArr[dst + 1] = positions[vBase + 1] - minY;
        pArr[dst + 2] = positions[vBase + 2] - minZ;
        nArr[dst] = normals[vBase];
        nArr[dst + 1] = normals[vBase + 1];
        nArr[dst + 2] = normals[vBase + 2];
        mArr[c] = hasMat ? triMaterial[run.start + Math.floor(c / 3)] : 0;
      }
      allProtos.push({
        positions: pArr,
        normals: nArr,
        matIds: mArr,
        localMaxX: maxX - minX,
        localMaxY: maxY - minY,
        localMaxZ: maxZ - minZ,
        vertexCount: vc2,
        instances: [inst]
      });
      continue;
    }
    const vc = entTris * 3;
    const len = vc * 3;
    let h1 = 2166136261 >>> 0;
    let h2 = 2654435769 >>> 0;
    for (let c = 0; c < vc; c++) {
      const vBase = indices[iStart + c] * 3;
      const lx = positions[vBase] - minX;
      const ly = positions[vBase + 1] - minY;
      const lz = positions[vBase + 2] - minZ;
      const nx = normals[vBase];
      const ny = normals[vBase + 1];
      const nz = normals[vBase + 2];
      const mId = hasMat ? triMaterial[run.start + Math.floor(c / 3)] : 0;
      const dst = c * 3;
      maxFloatScratch[dst] = lx;
      maxFloatScratch[dst + 1] = ly;
      maxFloatScratch[dst + 2] = lz;
      normScratch[dst] = nx;
      normScratch[dst + 1] = ny;
      normScratch[dst + 2] = nz;
      matScratch[c] = mId;
      const qx = Math.round(lx * 1e4);
      const qy = Math.round(ly * 1e4);
      const qz = Math.round(lz * 1e4);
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
    let matched = null;
    if (list) {
      for (const cand of list) {
        if (cand.vertexCount !== vc) continue;
        let same = true;
        for (let k = 0; k < len; k++) {
          if (Math.abs(cand.positions[k] - maxFloatScratch[k]) > 2e-4) {
            same = false;
            break;
          }
          if (Math.abs(cand.normals[k] - normScratch[k]) > 0.02) {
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
      const builder = {
        positions: maxFloatScratch.slice(0, len),
        normals: normScratch.slice(0, len),
        matIds: matScratch.slice(0, vc),
        localMaxX: maxX - minX,
        localMaxY: maxY - minY,
        localMaxZ: maxZ - minZ,
        vertexCount: vc,
        instances: [inst]
      };
      allProtos.push(builder);
      if (!list) {
        list = [];
        buckets.set(key, list);
      }
      list.push(builder);
    }
    if (r === 255 && allProtos.length > 128) {
      return null;
    }
  }
  if (allProtos.length * 4 > runs.length) {
    return null;
  }
  return allProtos.map(finalizePrototype);
}
function finalizePrototype(proto) {
  const n = proto.instances.length;
  const tiles = [];
  let ordered;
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
    const cells = Array.from({ length: cellCount }, () => []);
    for (const inst of proto.instances) {
      const ix = Math.min(gx - 1, Math.max(0, Math.floor((inst.ox - minX) / spanX * gx)));
      const iy = Math.min(gy - 1, Math.max(0, Math.floor((inst.oy - minY) / spanY * gy)));
      cells[iy * gx + ix].push(inst);
    }
    ordered = [];
    for (const cell of cells) {
      if (cell.length === 0) continue;
      const start = ordered.length;
      for (let i = 0; i < cell.length; i++) {
        ordered.push(cell[i]);
      }
      tiles.push(computeTileBounds(ordered, start, cell.length));
    }
  }
  const instanceData = new ArrayBuffer(n * 16);
  const f32 = new Float32Array(instanceData);
  const u32 = new Uint32Array(instanceData);
  for (let i = 0; i < n; i++) {
    const inst = ordered[i];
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
    tiles
  };
}
function computeTileBounds(ordered, start, count) {
  let minX = Infinity;
  let minY = Infinity;
  let minZ = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  let maxZ = -Infinity;
  const end = start + count;
  for (let i = start; i < end; i++) {
    const inst = ordered[i];
    if (inst.minX < minX) minX = inst.minX;
    if (inst.minY < minY) minY = inst.minY;
    if (inst.minZ < minZ) minZ = inst.minZ;
    if (inst.maxX > maxX) maxX = inst.maxX;
    if (inst.maxY > maxY) maxY = inst.maxY;
    if (inst.maxZ > maxZ) maxZ = inst.maxZ;
  }
  return { start, count, minX, minY, minZ, maxX, maxY, maxZ };
}

// src/viewport/shaders.ts
var CUBE_VERTS = [
  // -X face
  [0, 0, 0],
  [0, 0, 1],
  [0, 1, 1],
  [0, 0, 0],
  [0, 1, 1],
  [0, 1, 0],
  // +X face
  [1, 0, 0],
  [1, 1, 0],
  [1, 1, 1],
  [1, 0, 0],
  [1, 1, 1],
  [1, 0, 1],
  // -Y face
  [0, 0, 0],
  [1, 0, 0],
  [1, 0, 1],
  [0, 0, 0],
  [1, 0, 1],
  [0, 0, 1],
  // +Y face
  [0, 1, 0],
  [0, 1, 1],
  [1, 1, 1],
  [0, 1, 0],
  [1, 1, 1],
  [1, 1, 0],
  // -Z face
  [0, 0, 0],
  [0, 1, 0],
  [1, 1, 0],
  [0, 0, 0],
  [1, 1, 0],
  [1, 0, 0],
  // +Z face
  [0, 0, 1],
  [1, 0, 1],
  [1, 1, 1],
  [0, 0, 1],
  [1, 1, 1],
  [0, 1, 1]
];
var glslCubeList = CUBE_VERTS.map(([x, y, z]) => `vec3(${x}.0, ${y}.0, ${z}.0)`).join(",\n  ");
var wgslCubeList = CUBE_VERTS.map(([x, y, z]) => `vec3<f32>(${x}.0, ${y}.0, ${z}.0)`).join(",\n  ");
var GLSL_VERT_SKY = `#version 300 es
precision highp float;

out vec2 v_ndc;

void main() {
  float x = float((gl_VertexID << 1) & 2) * 2.0 - 1.0;
  float y = float(gl_VertexID & 2) * 2.0 - 1.0;
  v_ndc = vec2(x, y);
  gl_Position = vec4(x, y, 0.0, 1.0);
}
`;
var GLSL_FRAG_SKY = `#version 300 es
precision highp float;
precision highp int;

in vec2 v_ndc;

uniform vec4 u_camFwd;   // xyz = forward, w = tan(fovY / 2)
uniform vec4 u_camRight; // xyz = right, w = aspect
uniform vec4 u_camUp;    // xyz = up
uniform int u_style;
uniform int u_hasSiteTerrain;

out vec4 fragColor;

vec3 skyColorSrgbDir(vec3 dir, float hasSite) {
  vec3 horizon = vec3(0.86, 0.90, 0.95);
  vec3 zenith = vec3(0.50, 0.68, 0.88);
  vec3 ground = vec3(0.68, 0.71, 0.75);
  if (dir.z >= 0.0) {
    return mix(horizon, zenith, pow(max(clamp(dir.z, 0.0, 1.0), 1e-6), 0.7));
  }
  if (hasSite > 0.5) {
    return horizon * 0.98;
  }
  return mix(horizon * 0.96, ground, clamp(-dir.z * 2.2, 0.0, 1.0));
}

void main() {
  vec3 dir = normalize(
    u_camFwd.xyz
    + u_camRight.xyz * (v_ndc.x * u_camRight.w * u_camFwd.w)
    + u_camUp.xyz * (v_ndc.y * u_camFwd.w)
  );
  if (u_style >= 2) {
    vec3 tech = mix(vec3(0.94, 0.95, 0.97), vec3(0.88, 0.91, 0.95), clamp(dir.z * 0.5 + 0.5, 0.0, 1.0));
    fragColor = vec4(tech, 1.0);
    return;
  }
  fragColor = vec4(skyColorSrgbDir(dir, float(u_hasSiteTerrain)), 1.0);
}
`;
var GLSL_VERT_FAST = `#version 300 es
precision highp float;
precision highp int;
precision highp usampler2D;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;

uniform mat4 u_viewProj;
uniform usampler2D u_triEntity;
uniform int u_triWidth;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;
flat out uint v_mat;

void main() {
  uint triIdx = uint(gl_VertexID) / 3u;
  uint w = uint(max(u_triWidth, 1));
  ivec2 tc = ivec2(int(triIdx % w), int(triIdx / w));
  v_entity = texelFetch(u_triEntity, tc, 0).r + 1u;
  v_mat = 0u;
  v_worldPos = a_position;
  v_normal = a_normal;
  gl_Position = u_viewProj * vec4(a_position, 1.0);
}
`;
var GLSL_VERT_FAST_SHADED = `#version 300 es
precision highp float;
precision highp int;
precision highp usampler2D;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;

uniform mat4 u_viewProj;
uniform usampler2D u_triEntity;
uniform int u_triWidth;
uniform int u_hasSiteTerrain;
uniform usampler2D u_triMat;
uniform int u_triMatWidth;
uniform int u_hasTriMat;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;
flat out uint v_mat;

void main() {
  uint triIdx = uint(gl_VertexID) / 3u;
  if (u_hasSiteTerrain != 0) {
    uint ew = uint(max(u_triWidth, 1));
    v_entity = texelFetch(u_triEntity, ivec2(int(triIdx % ew), int(triIdx / ew)), 0).r + 1u;
  } else {
    v_entity = 0u;
  }
  if (u_hasTriMat != 0) {
    uint w = uint(max(u_triMatWidth, 1));
    v_mat = texelFetch(u_triMat, ivec2(int(triIdx % w), int(triIdx / w)), 0).r;
  } else {
    v_mat = 0u;
  }
  v_worldPos = a_position;
  v_normal = a_normal;
  gl_Position = u_viewProj * vec4(a_position, 1.0);
}
`;
var GLSL_VERT_INSTANCED = `#version 300 es
precision highp float;
precision highp int;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;
layout(location = 2) in vec3 a_offset;
layout(location = 3) in uint a_entity;
layout(location = 4) in uint a_mat;

uniform mat4 u_viewProj;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;
flat out uint v_mat;

void main() {
  vec3 pos = a_position + a_offset;
  v_worldPos = pos;
  v_normal = a_normal;
  v_entity = a_entity;
  v_mat = a_mat;
  gl_Position = u_viewProj * vec4(pos, 1.0);
}
`;
var GLSL_VERT_INSTANCED_SHADED = `#version 300 es
precision highp float;
precision highp int;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;
layout(location = 2) in vec3 a_offset;
layout(location = 3) in uint a_entity;
layout(location = 4) in uint a_mat;

uniform mat4 u_viewProj;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;
flat out uint v_mat;

void main() {
  vec3 pos = a_position + a_offset;
  v_worldPos = pos;
  v_normal = a_normal;
  v_entity = a_entity;
  v_mat = a_mat;
  gl_Position = u_viewProj * vec4(pos, 1.0);
}
`;
var GLSL_VERT_INDEXED = `#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;
precision highp usampler2D;

uniform mat4 u_viewProj;
uniform sampler2D u_positions;
uniform sampler2D u_normals;
uniform usampler2D u_indices;
uniform usampler2D u_triEntity;
uniform usampler2D u_triMat;
uniform int u_posWidth;
uniform int u_normWidth;
uniform int u_idxWidth;
uniform int u_triWidth;
uniform int u_triMatWidth;
uniform int u_hasTriMat;

out vec3 v_worldPos;
out vec3 v_normal;
flat out uint v_entity;
flat out uint v_mat;

float fetchF(sampler2D tex, int width, uint i) {
  uint w = uint(max(width, 1));
  return texelFetch(tex, ivec2(int(i % w), int(i / w)), 0).r;
}

uint fetchU(usampler2D tex, int width, uint i) {
  uint w = uint(max(width, 1));
  return texelFetch(tex, ivec2(int(i % w), int(i / w)), 0).r;
}

void main() {
  uint corner = uint(gl_VertexID);
  uint triIdx = corner / 3u;
  uint vIdx = fetchU(u_indices, u_idxWidth, corner);
  uint base = vIdx * 3u;
  vec3 pos = vec3(
    fetchF(u_positions, u_posWidth, base),
    fetchF(u_positions, u_posWidth, base + 1u),
    fetchF(u_positions, u_posWidth, base + 2u)
  );
  vec3 nrm = vec3(
    fetchF(u_normals, u_normWidth, base),
    fetchF(u_normals, u_normWidth, base + 1u),
    fetchF(u_normals, u_normWidth, base + 2u)
  );
  v_entity = fetchU(u_triEntity, u_triWidth, triIdx) + 1u;
  v_mat = u_hasTriMat != 0 ? fetchU(u_triMat, u_triMatWidth, triIdx) : 0u;
  v_worldPos = pos;
  v_normal = nrm;
  gl_Position = u_viewProj * vec4(pos, 1.0);
}
`;
var GLSL_FRAG_SHADED = `#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;
precision highp usampler2D;

in vec3 v_worldPos;
in vec3 v_normal;
flat in uint v_entity;
flat in uint v_mat;

uniform int u_clipEnabled;
uniform vec3 u_boxMin;
uniform vec3 u_boxMax;
uniform vec3 u_eyePos;
uniform vec3 u_sunDir;
uniform int u_style;          // 0 = realistic, 1 = clay, 2 = technical
uniform int u_quality;        // 0 = interactive, 1 = presentation
uniform int u_passMode;       // 0 = all, 1 = opaque only, 2 = glass only
uniform sampler2D u_materials;
uniform int u_matWidth;
uniform int u_matCount;
uniform mat4 u_lightViewProj;
uniform sampler2D u_shadowMap;
uniform int u_shadowEnabled;
uniform float u_invShadowSize;
uniform int u_hasSiteTerrain;
uniform vec4 u_terrainFade;   // xy = site center, z = inner radius, w = outer radius
uniform usampler2D u_entityFlags;
uniform int u_entFlagsWidth;

out vec4 fragColor;

const float PI = 3.14159265359;

float fetchMat(uint idx) {
  uint w = uint(max(u_matWidth, 1));
  return texelFetch(u_materials, ivec2(int(idx % w), int(idx / w)), 0).r;
}

float hash12(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

vec2 hash22(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * vec3(0.1031, 0.1030, 0.0973));
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.xx + p3.yz) * p3.zy);
}

float valueNoise(vec2 p) {
  vec2 i = floor(p);
  vec2 f = fract(p);
  vec2 s = f * f * (3.0 - 2.0 * f);
  float a = hash12(i);
  float b = hash12(i + vec2(1.0, 0.0));
  float c = hash12(i + vec2(0.0, 1.0));
  float d = hash12(i + vec2(1.0, 1.0));
  return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}

float fbm3(vec2 pIn) {
  vec2 p = pIn;
  float v = 0.0;
  float a = 0.5;
  for (int i = 0; i < 3; i++) {
    v += a * valueNoise(p);
    p = p * 2.03 + vec2(17.1, 31.7);
    a *= 0.5;
  }
  return v;
}

struct ProcSample {
  vec3 albedo;
  float roughness;
  float height;
};

ProcSample evalProcedural2d(vec2 uv, uint texId, vec3 baseCol, float baseRough) {
  if (texId == 1u) {
    vec2 grid = vec2(4.0, 11.0);
    float rowF = floor(uv.y * grid.y);
    float stagger = (fract(rowF * 0.5) > 0.25) ? 0.5 : 0.0;
    vec2 bp = vec2(uv.x * grid.x + stagger, uv.y * grid.y);
    vec2 bid = floor(bp);
    vec2 cell = fract(bp);
    vec2 rnd = hash22(bid);
    float jitter = (valueNoise(uv * 36.0) - 0.5) * 0.012;
    float edgeU = min(cell.x, 1.0 - cell.x) + jitter * 0.45;
    float edgeV = min(cell.y, 1.0 - cell.y) + jitter;
    float mortarU = 1.0 - smoothstep(0.022, 0.036, edgeU);
    float mortarV = 1.0 - smoothstep(0.065, 0.092, edgeV);
    float mortar = clamp(max(mortarU, mortarV), 0.0, 1.0);
    float grain = fbm3(uv * 22.0 + rnd * 5.7);
    float val = 0.78 + 0.38 * rnd.x;
    float warm = (rnd.y - 0.5) * 0.18;
    vec3 brickMul = val * vec3(1.0 + warm, 1.0 - warm * 0.35, 1.0 - warm * 0.65) * (0.88 + 0.24 * grain);
    vec3 brickCol = baseCol * brickMul;
    vec3 mortarCol = vec3(0.42, 0.40, 0.36) * (0.86 + 0.28 * fbm3(uv * 16.0));
    return ProcSample(
      mix(brickCol, mortarCol, mortar),
      mix(clamp(baseRough - 0.04 + (rnd.x - 0.5) * 0.10, 0.45, 0.96), 0.96, mortar),
      (1.0 - mortar) * (0.82 + 0.18 * grain)
    );
  }
  if (texId == 2u) {
    vec2 grid = vec2(3.0, 5.0);
    float rowF = floor(uv.y * grid.y);
    float stagger = (fract(rowF * 0.5) > 0.25) ? 0.5 : 0.0;
    vec2 sp = vec2(uv.x * grid.x + stagger, uv.y * grid.y);
    vec2 sid = floor(sp);
    vec2 cell = fract(sp);
    vec2 rnd = hash22(sid);
    float seamU = 1.0 - smoothstep(0.012, 0.026, min(cell.x, 1.0 - cell.x));
    float seamV = 1.0 - smoothstep(0.020, 0.055, cell.y);
    float seam = clamp(max(seamU, seamV), 0.0, 1.0);
    float cleave = fbm3(vec2(uv.x * 9.0, uv.y * 38.0) + rnd * 11.3);
    float val = 0.72 + 0.52 * rnd.x;
    vec3 tint = vec3(0.96 + rnd.y * 0.08, 0.97 + rnd.y * 0.04, 1.00 + rnd.y * 0.10);
    vec3 col = baseCol * val * tint * (0.84 + 0.30 * cleave) * (1.0 - seam * 0.50);
    float h = (0.28 + 0.62 * (1.0 - cell.y) + 0.10 * cleave) * (1.0 - seam * 0.85);
    return ProcSample(
      col,
      clamp(baseRough + (rnd.x - 0.5) * 0.24 + (cleave - 0.5) * 0.12 + seam * 0.22, 0.30, 0.96),
      h
    );
  }
  if (texId == 3u) {
    float planks = 6.0;
    float py = uv.y * planks;
    float rowF = floor(py);
    float cellY = fract(py);
    float buttShift = hash12(vec2(rowF, 3.7)) * 3.0;
    float px = uv.x * 0.5 + buttShift;
    float colF = floor(px);
    float cellX = fract(px);
    vec2 rnd = hash22(vec2(colF, rowF));
    float seamY = 1.0 - smoothstep(0.018, 0.042, min(cellY, 1.0 - cellY));
    float seamX = 1.0 - smoothstep(0.004, 0.010, min(cellX, 1.0 - cellX));
    float seam = clamp(max(seamY, seamX), 0.0, 1.0);
    float g = fbm3(vec2(uv.x * 3.2, uv.y * 44.0) + rnd * 19.3);
    float rings = 0.5 + 0.5 * sin(py * 6.2 + g * 5.2 + rnd.y * 6.28318);
    float fiber = valueNoise(vec2(uv.x * 6.0, uv.y * 120.0) + rnd * 7.1);
    float grain = 0.55 * rings + 0.45 * fiber;
    float delta = grain - 0.5;
    float tone = 0.78 + 0.32 * rnd.x;
    vec3 warmShift = vec3(1.0 + delta * 0.24, 1.0 + delta * 0.07, 1.0 - delta * 0.18);
    return ProcSample(
      baseCol * tone * warmShift * (1.0 - seam * 0.52),
      clamp(baseRough + delta * 0.20 + (rnd.y - 0.5) * 0.10 + seam * 0.24, 0.25, 0.96),
      (0.76 + 0.24 * grain) * (1.0 - seam * 0.90)
    );
  }
  if (texId == 4u) {
    float macroN = fbm3(uv * 2.1);
    float speckle = valueNoise(uv * 36.0) * 0.62 + valueNoise(uv * 88.0) * 0.38;
    float formU = 1.0 - smoothstep(0.004, 0.011, min(fract(uv.x), 1.0 - fract(uv.x)));
    float formV = 1.0 - smoothstep(0.005, 0.014, min(fract(uv.y * 2.0), 1.0 - fract(uv.y * 2.0)));
    float joint = clamp(max(formU, formV), 0.0, 1.0);
    float shade = (0.80 + 0.34 * macroN) * (0.90 + 0.20 * speckle) * (1.0 - joint * 0.16);
    return ProcSample(
      baseCol * shade,
      clamp(baseRough + (macroN - 0.5) * 0.16 + (speckle - 0.5) * 0.12, 0.55, 0.98),
      0.55 * macroN + 0.35 * speckle + 0.10 - joint * 0.30
    );
  }
  if (texId == 5u) {
    float trowel = fbm3(uv * 3.0);
    float micro = valueNoise(uv * 44.0);
    float shade = 0.93 + 0.08 * trowel + 0.05 * micro;
    return ProcSample(
      baseCol * shade,
      clamp(baseRough + (micro - 0.5) * 0.08, 0.72, 0.98),
      0.45 * trowel + 0.55 * micro
    );
  }
  if (texId == 6u) {
    float turfPatch = fbm3(uv * 2.4);
    float clump = fbm3(uv * 11.0 + vec2(5.2, 1.3));
    float blade = valueNoise(uv * 56.0);
    vec3 bot = vec3(0.76 + turfPatch * 0.46, 0.84 + clump * 0.38, 0.66 + turfPatch * 0.24);
    float micro = 0.80 + 0.38 * blade;
    return ProcSample(
      baseCol * bot * micro,
      clamp(0.86 + (1.0 - clump) * 0.12, 0.80, 0.99),
      0.35 * clump + 0.65 * blade
    );
  }
  // 7: Ceramic/terracotta tile grid with crisp grout lines.
  vec2 grid = vec2(2.0, 2.0);
  vec2 tp = uv * grid;
  vec2 tid = floor(tp);
  vec2 cell = fract(tp);
  vec2 rnd = hash22(tid);
  float edge = min(min(cell.x, 1.0 - cell.x), min(cell.y, 1.0 - cell.y));
  float grout = 1.0 - smoothstep(0.022, 0.036, edge);
  float pillow = smoothstep(0.022, 0.09, edge);
  float glz = valueNoise(uv * 14.0 + rnd * 9.1);
  vec3 tileCol = baseCol * (0.86 + 0.28 * rnd.x) * (0.93 + 0.14 * glz)
    * vec3(1.0 + (rnd.y - 0.5) * 0.07, 1.0, 1.0 - (rnd.y - 0.5) * 0.07);
  vec3 groutCol = vec3(0.44, 0.43, 0.41) * (0.90 + 0.20 * valueNoise(uv * 32.0));
  return ProcSample(
    mix(tileCol, groutCol, grout),
    mix(clamp(baseRough - 0.14 + (rnd.x - 0.5) * 0.08, 0.18, 0.90), 0.94, grout),
    (0.75 + 0.25 * pillow) * (1.0 - grout)
  );
}

struct TriplanarSample {
  vec3 albedo;
  float roughness;
  vec3 normal;
};

TriplanarSample sampleTriplanar(
  vec3 worldPos,
  vec3 n,
  uint texId,
  float texScale,
  vec3 baseCol,
  float baseRough,
  float camDist,
  bool withBump
) {
  float scale = max(texScale, 0.05);
  vec3 an = max(abs(n), vec3(1e-5));
  vec3 p4 = (an * an) * (an * an);
  vec3 w = p4 / max(p4.x + p4.y + p4.z, 1e-5);
  float eps = 0.008;
  float bumpGain = 1.10;
  if (texId == 1u) bumpGain = 1.45;
  else if (texId == 2u) bumpGain = 1.15;
  else if (texId == 3u) bumpGain = 0.85;
  else if (texId == 4u) bumpGain = 0.75;
  else if (texId == 5u) bumpGain = 0.32;
  else if (texId == 6u) bumpGain = 0.95;

  float detailFade = 1.0 - smoothstep(18.0, 58.0, camDist);
  int tapCount = withBump ? 3 : 1;

  vec3 accCol = vec3(0.0);
  float accRough = 0.0;
  vec3 accPert = vec3(0.0);

  for (int axis = 0; axis < 3; axis++) {
    float wa = (axis == 0) ? w.x : ((axis == 1) ? w.y : w.z);
    if (wa <= 0.01) continue;
    vec2 uv = (axis == 0)
      ? vec2(worldPos.y, worldPos.z) / scale
      : ((axis == 1) ? vec2(worldPos.x, worldPos.z) / scale : vec2(worldPos.x, worldPos.y) / scale);
    vec3 aCol = vec3(0.0);
    float aRough = 0.0;
    float h0 = 0.0;
    float hx = 0.0;
    float hy = 0.0;
    for (int tap = 0; tap < 3; tap++) {
      if (tap >= tapCount) break;
      vec2 tuv = uv + ((tap == 1) ? vec2(eps, 0.0) : ((tap == 2) ? vec2(0.0, eps) : vec2(0.0)));
      ProcSample s = evalProcedural2d(tuv, texId, baseCol, baseRough);
      if (tap == 0) {
        aCol = s.albedo;
        aRough = s.roughness;
        h0 = s.height;
      } else if (tap == 1) {
        hx = s.height - h0;
      } else {
        hy = s.height - h0;
      }
    }
    accCol += aCol * wa;
    accRough += aRough * wa;
    if (withBump) {
      if (axis == 0) accPert += vec3(0.0, -hx, -hy) * wa;
      else if (axis == 1) accPert += vec3(-hx, 0.0, -hy) * wa;
      else accPert += vec3(-hx, -hy, 0.0) * wa;
    }
  }

  vec3 nPert = withBump ? normalize(n + accPert * (bumpGain * detailFade)) : n;
  return TriplanarSample(clamp(accCol, 0.0, 1.0), clamp(accRough, 0.05, 1.0), nPert);
}

float distributionGGX(float ndh, float rough) {
  float a = max(rough * rough, 0.002);
  float a2 = a * a;
  float d = ndh * ndh * (a2 - 1.0) + 1.0;
  return a2 / max(PI * d * d, 1e-6);
}

float geometrySchlickGGX(float ndx, float rough) {
  float r = rough + 1.0;
  float k = (r * r) * 0.125;
  return ndx / max(ndx * (1.0 - k) + k, 1e-5);
}

float geometrySmith(float ndv, float ndl, float rough) {
  return geometrySchlickGGX(ndv, rough) * geometrySchlickGGX(ndl, rough);
}

vec3 fresnelSchlick(float cosTheta, vec3 f0) {
  float t = clamp(1.0 - cosTheta, 0.0, 1.0);
  float t2 = t * t;
  return f0 + (1.0 - f0) * (t2 * t2 * t);
}

vec3 sampleSkyLinear(vec3 dir) {
  vec3 horizon = vec3(0.72, 0.78, 0.86);
  vec3 zenith = vec3(0.24, 0.44, 0.76);
  vec3 ground = vec3(0.28, 0.27, 0.25);
  if (dir.z >= 0.0) {
    return mix(horizon, zenith, pow(max(clamp(dir.z, 0.0, 1.0), 1e-6), 0.65));
  }
  return mix(horizon * 0.75, ground, clamp(-dir.z * 2.5, 0.0, 1.0));
}

vec3 skyColorSrgbDir(vec3 dir, float hasSite) {
  vec3 horizon = vec3(0.86, 0.90, 0.95);
  vec3 zenith = vec3(0.50, 0.68, 0.88);
  vec3 ground = vec3(0.68, 0.71, 0.75);
  if (dir.z >= 0.0) {
    return mix(horizon, zenith, pow(max(clamp(dir.z, 0.0, 1.0), 1e-6), 0.7));
  }
  if (hasSite > 0.5) {
    return horizon * 0.98;
  }
  return mix(horizon * 0.96, ground, clamp(-dir.z * 2.2, 0.0, 1.0));
}

float sampleShadowPcf(vec3 worldPos, vec3 nGeom, float ndlGeom) {
  if (u_shadowEnabled == 0 || ndlGeom <= 0.0) return 1.0;
  float offset = max(0.025, 0.05 * (1.0 - ndlGeom));
  vec4 lp = u_lightViewProj * vec4(worldPos + nGeom * offset, 1.0);
  if (abs(lp.w) < 1e-6) return 1.0;
  vec3 ndc = lp.xyz / lp.w;
  vec3 uv = ndc * 0.5 + 0.5;
  if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || uv.z < 0.0 || uv.z > 1.0) {
    return 1.0;
  }
  float texel = u_invShadowSize > 0.0 ? u_invShadowSize : (1.0 / 2048.0);
  float lit = 0.0;
  for (int dy = -1; dy <= 1; dy++) {
    for (int dx = -1; dx <= 1; dx++) {
      float depth = texture(u_shadowMap, uv.xy + vec2(float(dx), float(dy)) * texel).r;
      lit += (uv.z - 0.0012 <= depth) ? 1.0 : 0.0;
    }
  }
  return lit / 9.0;
}

vec3 linearToSrgb(vec3 c) {
  vec3 x = clamp(c, 0.0, 1.0);
  vec3 lo = x * 12.92;
  vec3 hi = 1.055 * pow(max(x, vec3(1e-6)), vec3(1.0 / 2.4)) - 0.055;
  return mix(hi, lo, vec3(lessThanEqual(x, vec3(0.0031308))));
}

vec3 acesFilmic(vec3 xIn) {
  vec3 x = max(xIn, 0.0);
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
}

void main() {
  if (u_clipEnabled != 0) {
    if (any(lessThan(v_worldPos, u_boxMin)) || any(greaterThan(v_worldPos, u_boxMax))) {
      discard;
    }
  }

  uint mIdx = u_matCount > 0 ? min(v_mat, uint(u_matCount - 1)) : 0u;
  uint mBase = mIdx * 12u;
  vec4 baseCol = vec4(
    fetchMat(mBase),
    fetchMat(mBase + 1u),
    fetchMat(mBase + 2u),
    fetchMat(mBase + 3u)
  );
  float roughness = clamp(fetchMat(mBase + 4u), 0.05, 1.0);
  float metallic = clamp(fetchMat(mBase + 5u), 0.0, 1.0);
  float transmission = clamp(fetchMat(mBase + 6u), 0.0, 1.0);
  float texIdF = fetchMat(mBase + 8u);
  float texScale = fetchMat(mBase + 9u);

  bool isGlass = (transmission > 0.05 || baseCol.a < 0.98);
  if (u_passMode == 1 && isGlass) discard;
  if (u_passMode == 2 && !isGlass) discard;

  float nLen = length(v_normal);
  vec3 nGeom = nLen > 1e-6 ? v_normal / nLen : vec3(0.0, 0.0, 1.0);
  if (!gl_FrontFacing) nGeom = -nGeom;

  vec3 camVec = u_eyePos - v_worldPos;
  float camDist = length(camVec);
  vec3 v = camVec / max(camDist, 1e-5);
  vec3 sunDir = normalize(u_sunDir);

  if (isGlass) {
    float ndvG = max(dot(nGeom, v), 0.001);
    vec3 hG = normalize(sunDir + v);
    float fG = 0.04 + 0.96 * pow(max(1.0 - ndvG, 1e-6), 5.0);
    vec3 reflSky = sampleSkyLinear(reflect(-v, nGeom));
    float specG = distributionGGX(max(dot(nGeom, hG), 0.0), clamp(roughness, 0.04, 0.6)) * 0.25;
    vec3 colG = mix(baseCol.rgb * 0.85, reflSky, 0.35 + fG * 0.55) + vec3(1.0, 0.98, 0.94) * specG;
    float alphaG = clamp((1.0 - transmission * 0.82) * baseCol.a + fG * 0.18, 0.10, 0.92);
    if (u_style == 1) {
      colG = vec3(0.72, 0.74, 0.76);
      alphaG = 0.30;
    } else if (u_style >= 2) {
      colG = vec3(0.68, 0.82, 0.92);
      alphaG = 0.24;
    }
    fragColor = vec4(linearToSrgb(acesFilmic(colG)), alphaG);
    return;
  }

  vec3 albedo = baseCol.rgb;
  vec3 n = nGeom;
  // Procedural textures strictly disabled in Clay and Technical render styles.
  uint rawTexId = (u_style == 0) ? uint(max(texIdF + 0.5, 0.0)) : 0u;

  if (u_style == 1) {
    albedo = vec3(0.68, 0.65, 0.61);
    roughness = 0.90;
    metallic = 0.0;
  } else if (u_style >= 2) {
    albedo = vec3(0.88, 0.90, 0.93);
    roughness = 0.95;
    metallic = 0.0;
  } else if (u_quality == 1 && rawTexId >= 1u && rawTexId <= 7u) {
    TriplanarSample s = sampleTriplanar(v_worldPos, nGeom, rawTexId, texScale, albedo, roughness, camDist, u_quality == 1);
    albedo = s.albedo;
    roughness = s.roughness;
    n = s.normal;
  }

  float ndv = max(dot(n, v), 0.001);
  vec3 fillDir = normalize(vec3(-sunDir.x, -sunDir.y, max(0.35, sunDir.z * 0.85)));
  vec3 f0 = mix(vec3(0.04), albedo, metallic);

  // Key sun light (Cook-Torrance BRDF + 3\xD73 PCF soft shadows in presentation tier).
  float ndlSun = max(dot(n, sunDir), 0.0);
  float ndlGeom = max(dot(nGeom, sunDir), 0.0);
  vec3 hSun = normalize(sunDir + v);
  float dSun = distributionGGX(max(dot(n, hSun), 0.0), roughness);
  float gSun = geometrySmith(ndv, ndlSun, roughness);
  vec3 fSun = fresnelSchlick(max(dot(hSun, v), 0.0), f0);
  vec3 specSun = (dSun * gSun * fSun) / max(4.0 * ndv * max(ndlSun, 0.001), 1e-4);
  vec3 kdSun = (vec3(1.0) - fSun) * (1.0 - metallic);
  vec3 sunRad = vec3(1.28, 1.22, 1.12);
  float shadow = ndlGeom > 0.0 ? sampleShadowPcf(v_worldPos, nGeom, ndlGeom) : 1.0;
  vec3 loSun = (kdSun * albedo + specSun * 0.35) * sunRad * ndlSun * shadow;

  // Soft cool sky-bounce fill opposite the sun.
  float ndlFill = max(dot(n, fillDir), 0.0);
  vec3 hFill = normalize(fillDir + v);
  float dFill = distributionGGX(max(dot(n, hFill), 0.0), roughness);
  float gFill = geometrySmith(ndv, ndlFill, roughness);
  vec3 fFill = fresnelSchlick(max(dot(hFill, v), 0.0), f0);
  vec3 specFill = (dFill * gFill * fFill) / max(4.0 * ndv * max(ndlFill, 0.001), 1e-4);
  vec3 kdFill = (vec3(1.0) - fFill) * (1.0 - metallic);
  vec3 fillRad = vec3(0.30, 0.34, 0.42);
  vec3 loFill = (kdFill * albedo + specFill * 0.22) * fillRad * ndlFill;

  // Balanced sky-to-ground indirect hemisphere bounce + environment reflection for metals.
  float hemiT = clamp(0.5 * n.z + 0.5, 0.0, 1.0);
  vec3 hemiLight = mix(vec3(0.26, 0.24, 0.20), vec3(0.44, 0.49, 0.58), hemiT);
  vec3 fEnv = fresnelSchlick(ndv, f0);
  vec3 kdEnv = (vec3(1.0) - fEnv) * (1.0 - metallic);
  vec3 reflDir = reflect(-v, n);
  vec3 envCol = sampleSkyLinear(reflDir);
  float reflWeight = 1.0 - roughness * 0.65;
  vec3 ambient = kdEnv * albedo * hemiLight + fEnv * mix(envCol, albedo * 0.95, metallic * 0.55) * reflWeight * 0.65;

  vec3 color = ambient + loSun + loFill;
  vec3 srgb = linearToSrgb(acesFilmic(color));
  if (u_style >= 2) {
    float flatL = clamp(0.76 + 0.14 * ndlSun + 0.08 * hemiT, 0.72, 1.0);
    srgb = linearToSrgb(acesFilmic(vec3(0.88, 0.90, 0.93) * flatL));
  }

  // Crease edge accent (presentation) or crisp dark ink lines (technical), on geometric normal.
  if (u_style >= 2 || u_quality == 1) {
    float edge = clamp(length(dFdx(nGeom)) + length(dFdy(nGeom)), 0.0, 1.0);
    if (u_style >= 2) {
      srgb = mix(srgb, vec3(0.09, 0.11, 0.15), smoothstep(0.12, 0.40, edge));
    } else {
      srgb *= (1.0 - 0.14 * smoothstep(0.25, 0.65, edge));
    }
  }

  // Smooth radial terrain horizon fade blending distant Site edges into the sky horizon.
  if (
    u_hasSiteTerrain != 0 &&
    u_terrainFade.w > u_terrainFade.z &&
    nGeom.z > 0.35 &&
    u_clipEnabled == 0 &&
    u_style < 2 &&
    v_entity > 0u
  ) {
    uint efIdx = v_entity - 1u;
    uint efW = uint(max(u_entFlagsWidth, 1));
    uint eFlags = texelFetch(u_entityFlags, ivec2(int(efIdx % efW), int(efIdx / efW)), 0).r;
    if ((eFlags & 1u) != 0u) {
      float r = length(v_worldPos.xy - u_terrainFade.xy);
      float fade = smoothstep(u_terrainFade.z, u_terrainFade.w, r);
      if (fade > 0.0) {
        vec3 skySrgb = skyColorSrgbDir(-v, 1.0);
        srgb = mix(srgb, skySrgb, fade);
      }
    }
  }

  fragColor = vec4(srgb, 1.0);
}
`;
var GLSL_FRAG_SHADOW = `#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;

in vec3 v_worldPos;
flat in uint v_mat;

uniform int u_clipEnabled;
uniform vec3 u_boxMin;
uniform vec3 u_boxMax;
uniform sampler2D u_materials;
uniform int u_matWidth;
uniform int u_matCount;

out vec4 fragColor;

float fetchMat(uint idx) {
  uint w = uint(max(u_matWidth, 1));
  return texelFetch(u_materials, ivec2(int(idx % w), int(idx / w)), 0).r;
}

void main() {
  if (u_clipEnabled != 0) {
    if (any(lessThan(v_worldPos, u_boxMin)) || any(greaterThan(v_worldPos, u_boxMax))) {
      discard;
    }
  }
  uint mIdx = u_matCount > 0 ? min(v_mat, uint(u_matCount - 1)) : 0u;
  uint mBase = mIdx * 12u;
  float alpha = fetchMat(mBase + 3u);
  float transmission = fetchMat(mBase + 6u);
  if (transmission > 0.05 || alpha < 0.98) {
    discard;
  }
  fragColor = vec4(0.0);
}
`;
var GLSL_FRAG_EMPTY = `#version 300 es
precision highp float;
out vec4 fragColor;
void main() {
  fragColor = vec4(0.0);
}
`;
var GLSL_FRAG_PICK = `#version 300 es
precision highp float;
precision highp int;

in vec3 v_worldPos;
in vec3 v_normal;
flat in uint v_entity;

uniform int u_clipEnabled;
uniform vec3 u_boxMin;
uniform vec3 u_boxMax;

out vec4 fragColor;

void main() {
  if (u_clipEnabled != 0) {
    if (any(lessThan(v_worldPos, u_boxMin)) || any(greaterThan(v_worldPos, u_boxMax))) {
      discard;
    }
  }
  float r = float(v_entity & 0xFFu) / 255.0;
  float g = float((v_entity >> 8u) & 0xFFu) / 255.0;
  float b = float((v_entity >> 16u) & 0xFFu) / 255.0;
  fragColor = vec4(r, g, b, 1.0);
}
`;
var GLSL_VERT_BOX = `#version 300 es
precision highp float;

uniform mat4 u_viewProj;
uniform vec3 u_boxMin;
uniform vec3 u_boxMax;

const vec3 CUBE[36] = vec3[36](
  ${glslCubeList}
);

void main() {
  vec3 p = mix(u_boxMin, u_boxMax, CUBE[gl_VertexID]);
  gl_Position = u_viewProj * vec4(p, 1.0);
}
`;
var GLSL_FRAG_BOX = `#version 300 es
precision highp float;

uniform vec4 u_capColor;
out vec4 fragColor;

void main() {
  fragColor = u_capColor;
}
`;
var WGSL_SHADER = `
struct Uniforms {
  viewProj: mat4x4<f32>,
  lightViewProj: mat4x4<f32>,
  boxMin: vec4<f32>,       // xyz = min, w = clipEnabled (0/1)
  boxMax: vec4<f32>,       // xyz = max, w = matCount
  capColor: vec4<f32>,
  eyePos: vec4<f32>,       // xyz = camera eye, w = passMode (0 all, 1 opaque, 2 glass)
  sunDir: vec4<f32>,       // xyz = unit sun dir, w = shadowEnabled (0/1)
  params: vec4<f32>,       // x = style (0/1/2), y = quality (0/1), z = hasTriMat (0/1), w = hasSiteTerrain (0/1)
  camFwd: vec4<f32>,       // xyz = forward, w = tan(fovY / 2)
  camRight: vec4<f32>,     // xyz = right, w = aspect
  camUp: vec4<f32>,        // xyz = up, w = 0
  terrainFade: vec4<f32>,  // xy = site center, z = inner radius, w = outer radius
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var<storage, read> positions: array<f32>;
@group(0) @binding(2) var<storage, read> normals: array<f32>;
@group(0) @binding(3) var<storage, read> indices: array<u32>;
@group(0) @binding(4) var<storage, read> triEntity: array<u32>;
@group(0) @binding(5) var<storage, read> triMaterial: array<u32>;
@group(0) @binding(6) var<storage, read> materials: array<vec4<f32>>;
@group(0) @binding(7) var shadowMap: texture_depth_2d;
@group(0) @binding(8) var shadowSampler: sampler_comparison;
@group(0) @binding(9) var<storage, read> entityFlags: array<u32>;

struct VsOut {
  @builtin(position) clipPos: vec4<f32>,
  @location(0) worldPos: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) @interpolate(flat) entity: u32,
  @location(3) @interpolate(flat) matId: u32,
};

struct SkyVsOut {
  @builtin(position) clipPos: vec4<f32>,
  @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) vid: u32) -> SkyVsOut {
  let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;
  let y = f32(vid & 2u) * 2.0 - 1.0;
  var out: SkyVsOut;
  out.clipPos = vec4<f32>(x, y, 0.0, 1.0);
  out.ndc = vec2<f32>(x, y);
  return out;
}

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  let triIdx = vid / 3u;
  let vIdx = indices[vid];
  let base = vIdx * 3u;
  let pos = vec3<f32>(positions[base], positions[base + 1u], positions[base + 2u]);
  let nrm = vec3<f32>(normals[base], normals[base + 1u], normals[base + 2u]);
  var out: VsOut;
  out.clipPos = u.viewProj * vec4<f32>(pos, 1.0);
  out.worldPos = pos;
  out.normal = nrm;
  out.entity = triEntity[triIdx] + 1u;
  out.matId = select(0u, triMaterial[triIdx], u.params.z > 0.5);
  return out;
}

@vertex
fn vs_shadow(@builtin(vertex_index) vid: u32) -> VsOut {
  let triIdx = vid / 3u;
  let vIdx = indices[vid];
  let base = vIdx * 3u;
  let pos = vec3<f32>(positions[base], positions[base + 1u], positions[base + 2u]);
  let nrm = vec3<f32>(normals[base], normals[base + 1u], normals[base + 2u]);
  var out: VsOut;
  out.clipPos = u.lightViewProj * vec4<f32>(pos, 1.0);
  out.worldPos = pos;
  out.normal = nrm;
  out.entity = 0u;
  out.matId = select(0u, triMaterial[triIdx], u.params.z > 0.5);
  return out;
}

const PI: f32 = 3.14159265359;

fn hash12(p: vec2<f32>) -> f32 {
  var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
  p3 = p3 + dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

fn hash22(p: vec2<f32>) -> vec2<f32> {
  var p3 = fract(vec3<f32>(p.xyx) * vec3<f32>(0.1031, 0.1030, 0.0973));
  p3 = p3 + dot(p3, p3.yzx + 33.33);
  return fract((p3.xx + p3.yz) * p3.zy);
}

fn value_noise(p: vec2<f32>) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let s = f * f * (3.0 - 2.0 * f);
  let a = hash12(i);
  let b = hash12(i + vec2<f32>(1.0, 0.0));
  let c = hash12(i + vec2<f32>(0.0, 1.0));
  let d = hash12(i + vec2<f32>(1.0, 1.0));
  return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}

fn fbm3(p_in: vec2<f32>) -> f32 {
  var p = p_in;
  var v = 0.0;
  var a = 0.5;
  for (var i: i32 = 0; i < 3; i = i + 1) {
    v = v + a * value_noise(p);
    p = p * 2.03 + vec2<f32>(17.1, 31.7);
    a = a * 0.5;
  }
  return v;
}

struct ProcSample {
  albedo: vec3<f32>,
  roughness: f32,
  height: f32,
};

fn eval_procedural_2d(uv: vec2<f32>, tex_id: u32, base_col: vec3<f32>, base_rough: f32) -> ProcSample {
  if (tex_id == 1u) {
    let grid = vec2<f32>(4.0, 11.0);
    let row_f = floor(uv.y * grid.y);
    let stagger = select(0.0, 0.5, fract(row_f * 0.5) > 0.25);
    let bp = vec2<f32>(uv.x * grid.x + stagger, uv.y * grid.y);
    let bid = floor(bp);
    let cell = fract(bp);
    let rnd = hash22(bid);
    let jitter = (value_noise(uv * 36.0) - 0.5) * 0.012;
    let edge_u = min(cell.x, 1.0 - cell.x) + jitter * 0.45;
    let edge_v = min(cell.y, 1.0 - cell.y) + jitter;
    let mortar_u = 1.0 - smoothstep(0.022, 0.036, edge_u);
    let mortar_v = 1.0 - smoothstep(0.065, 0.092, edge_v);
    let mortar = clamp(max(mortar_u, mortar_v), 0.0, 1.0);
    let grain = fbm3(uv * 22.0 + rnd * 5.7);
    let val = 0.78 + 0.38 * rnd.x;
    let warm = (rnd.y - 0.5) * 0.18;
    let brick_mul = val * vec3<f32>(1.0 + warm, 1.0 - warm * 0.35, 1.0 - warm * 0.65) * (0.88 + 0.24 * grain);
    let brick_col = base_col * brick_mul;
    let mortar_col = vec3<f32>(0.42, 0.40, 0.36) * (0.86 + 0.28 * fbm3(uv * 16.0));
    return ProcSample(
      mix(brick_col, mortar_col, mortar),
      mix(clamp(base_rough - 0.04 + (rnd.x - 0.5) * 0.10, 0.45, 0.96), 0.96, mortar),
      (1.0 - mortar) * (0.82 + 0.18 * grain),
    );
  }
  if (tex_id == 2u) {
    let grid = vec2<f32>(3.0, 5.0);
    let row_f = floor(uv.y * grid.y);
    let stagger = select(0.0, 0.5, fract(row_f * 0.5) > 0.25);
    let sp = vec2<f32>(uv.x * grid.x + stagger, uv.y * grid.y);
    let sid = floor(sp);
    let cell = fract(sp);
    let rnd = hash22(sid);
    let seam_u = 1.0 - smoothstep(0.012, 0.026, min(cell.x, 1.0 - cell.x));
    let seam_v = 1.0 - smoothstep(0.020, 0.055, cell.y);
    let seam = clamp(max(seam_u, seam_v), 0.0, 1.0);
    let cleave = fbm3(vec2<f32>(uv.x * 9.0, uv.y * 38.0) + rnd * 11.3);
    let val = 0.72 + 0.52 * rnd.x;
    let tint = vec3<f32>(0.96 + rnd.y * 0.08, 0.97 + rnd.y * 0.04, 1.00 + rnd.y * 0.10);
    let col = base_col * val * tint * (0.84 + 0.30 * cleave) * (1.0 - seam * 0.50);
    let h = (0.28 + 0.62 * (1.0 - cell.y) + 0.10 * cleave) * (1.0 - seam * 0.85);
    return ProcSample(
      col,
      clamp(base_rough + (rnd.x - 0.5) * 0.24 + (cleave - 0.5) * 0.12 + seam * 0.22, 0.30, 0.96),
      h,
    );
  }
  if (tex_id == 3u) {
    let planks = 6.0;
    let py = uv.y * planks;
    let row_f = floor(py);
    let cell_y = fract(py);
    let butt_shift = hash12(vec2<f32>(row_f, 3.7)) * 3.0;
    let px = uv.x * 0.5 + butt_shift;
    let col_f = floor(px);
    let cell_x = fract(px);
    let rnd = hash22(vec2<f32>(col_f, row_f));
    let seam_y = 1.0 - smoothstep(0.018, 0.042, min(cell_y, 1.0 - cell_y));
    let seam_x = 1.0 - smoothstep(0.004, 0.010, min(cell_x, 1.0 - cell_x));
    let seam = clamp(max(seam_y, seam_x), 0.0, 1.0);
    let g = fbm3(vec2<f32>(uv.x * 3.2, uv.y * 44.0) + rnd * 19.3);
    let rings = 0.5 + 0.5 * sin(py * 6.2 + g * 5.2 + rnd.y * 6.28318);
    let fiber = value_noise(vec2<f32>(uv.x * 6.0, uv.y * 120.0) + rnd * 7.1);
    let grain = 0.55 * rings + 0.45 * fiber;
    let delta = grain - 0.5;
    let tone = 0.78 + 0.32 * rnd.x;
    let warm_shift = vec3<f32>(1.0 + delta * 0.24, 1.0 + delta * 0.07, 1.0 - delta * 0.18);
    return ProcSample(
      base_col * tone * warm_shift * (1.0 - seam * 0.52),
      clamp(base_rough + delta * 0.20 + (rnd.y - 0.5) * 0.10 + seam * 0.24, 0.25, 0.96),
      (0.76 + 0.24 * grain) * (1.0 - seam * 0.90),
    );
  }
  if (tex_id == 4u) {
    let macro_n = fbm3(uv * 2.1);
    let speckle = value_noise(uv * 36.0) * 0.62 + value_noise(uv * 88.0) * 0.38;
    let form_u = 1.0 - smoothstep(0.004, 0.011, min(fract(uv.x), 1.0 - fract(uv.x)));
    let form_v = 1.0 - smoothstep(0.005, 0.014, min(fract(uv.y * 2.0), 1.0 - fract(uv.y * 2.0)));
    let joint = clamp(max(form_u, form_v), 0.0, 1.0);
    let shade = (0.80 + 0.34 * macro_n) * (0.90 + 0.20 * speckle) * (1.0 - joint * 0.16);
    return ProcSample(
      base_col * shade,
      clamp(base_rough + (macro_n - 0.5) * 0.16 + (speckle - 0.5) * 0.12, 0.55, 0.98),
      0.55 * macro_n + 0.35 * speckle + 0.10 - joint * 0.30,
    );
  }
  if (tex_id == 5u) {
    let trowel = fbm3(uv * 3.0);
    let micro = value_noise(uv * 44.0);
    let shade = 0.93 + 0.08 * trowel + 0.05 * micro;
    return ProcSample(
      base_col * shade,
      clamp(base_rough + (micro - 0.5) * 0.08, 0.72, 0.98),
      0.45 * trowel + 0.55 * micro,
    );
  }
  if (tex_id == 6u) {
    let turf_patch = fbm3(uv * 2.4);
    let clump = fbm3(uv * 11.0 + vec2<f32>(5.2, 1.3));
    let blade = value_noise(uv * 56.0);
    let bot = vec3<f32>(0.76 + turf_patch * 0.46, 0.84 + clump * 0.38, 0.66 + turf_patch * 0.24);
    let micro = 0.80 + 0.38 * blade;
    return ProcSample(
      base_col * bot * micro,
      clamp(0.86 + (1.0 - clump) * 0.12, 0.80, 0.99),
      0.35 * clump + 0.65 * blade,
    );
  }
  let grid = vec2<f32>(2.0, 2.0);
  let tp = uv * grid;
  let tid = floor(tp);
  let cell = fract(tp);
  let rnd = hash22(tid);
  let edge = min(min(cell.x, 1.0 - cell.x), min(cell.y, 1.0 - cell.y));
  let grout = 1.0 - smoothstep(0.022, 0.036, edge);
  let pillow = smoothstep(0.022, 0.09, edge);
  let glz = value_noise(uv * 14.0 + rnd * 9.1);
  let tile_col = base_col * (0.86 + 0.28 * rnd.x) * (0.93 + 0.14 * glz)
    * vec3<f32>(1.0 + (rnd.y - 0.5) * 0.07, 1.0, 1.0 - (rnd.y - 0.5) * 0.07);
  let grout_col = vec3<f32>(0.44, 0.43, 0.41) * (0.90 + 0.20 * value_noise(uv * 32.0));
  return ProcSample(
    mix(tile_col, grout_col, grout),
    mix(clamp(base_rough - 0.14 + (rnd.x - 0.5) * 0.08, 0.18, 0.90), 0.94, grout),
    (0.75 + 0.25 * pillow) * (1.0 - grout),
  );
}

struct TriplanarSample {
  albedo: vec3<f32>,
  roughness: f32,
  normal: vec3<f32>,
};

fn sample_triplanar(
  world_pos: vec3<f32>,
  n: vec3<f32>,
  tex_id: u32,
  tex_scale: f32,
  base_col: vec3<f32>,
  base_rough: f32,
  cam_dist: f32,
  with_bump: bool,
) -> TriplanarSample {
  let scale = max(tex_scale, 0.05);
  let an = max(abs(n), vec3<f32>(1e-5));
  let p4 = (an * an) * (an * an);
  let w = p4 / max(p4.x + p4.y + p4.z, 1e-5);
  let eps = 0.008;
  let bump_gain = select(
    select(
      select(
        select(
          select(
            select(1.10, 0.95, tex_id == 6u),
            0.32,
            tex_id == 5u,
          ),
          0.75,
          tex_id == 4u,
        ),
        0.85,
        tex_id == 3u,
      ),
      1.15,
      tex_id == 2u,
    ),
    1.45,
    tex_id == 1u,
  );
  let detail_fade = 1.0 - smoothstep(18.0, 58.0, cam_dist);
  let tap_count = select(1u, 3u, with_bump);

  var acc_col = vec3<f32>(0.0);
  var acc_rough = 0.0;
  var acc_pert = vec3<f32>(0.0);

  for (var axis: u32 = 0u; axis < 3u; axis = axis + 1u) {
    var wa = w.x;
    var uv = vec2<f32>(world_pos.y, world_pos.z) / scale;
    if (axis == 1u) {
      wa = w.y;
      uv = vec2<f32>(world_pos.x, world_pos.z) / scale;
    } else if (axis == 2u) {
      wa = w.z;
      uv = vec2<f32>(world_pos.x, world_pos.y) / scale;
    }
    if (wa <= 0.01) {
      continue;
    }
    var a_col = vec3<f32>(0.0);
    var a_rough = 0.0;
    var h0 = 0.0;
    var hx = 0.0;
    var hy = 0.0;
    for (var tap: u32 = 0u; tap < 3u; tap = tap + 1u) {
      if (tap >= tap_count) {
        break;
      }
      var tuv = uv;
      if (tap == 1u) {
        tuv = uv + vec2<f32>(eps, 0.0);
      } else if (tap == 2u) {
        tuv = uv + vec2<f32>(0.0, eps);
      }
      let s = eval_procedural_2d(tuv, tex_id, base_col, base_rough);
      if (tap == 0u) {
        a_col = s.albedo;
        a_rough = s.roughness;
        h0 = s.height;
      } else if (tap == 1u) {
        hx = s.height - h0;
      } else {
        hy = s.height - h0;
      }
    }
    acc_col = acc_col + a_col * wa;
    acc_rough = acc_rough + a_rough * wa;
    if (with_bump) {
      if (axis == 0u) {
        acc_pert = acc_pert + vec3<f32>(0.0, -hx, -hy) * wa;
      } else if (axis == 1u) {
        acc_pert = acc_pert + vec3<f32>(-hx, 0.0, -hy) * wa;
      } else {
        acc_pert = acc_pert + vec3<f32>(-hx, -hy, 0.0) * wa;
      }
    }
  }

  let n_pert = select(n, normalize(n + acc_pert * (bump_gain * detail_fade)), with_bump);
  return TriplanarSample(clamp(acc_col, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(acc_rough, 0.05, 1.0), n_pert);
}

fn distribution_ggx(ndh: f32, rough: f32) -> f32 {
  let a = max(rough * rough, 0.002);
  let a2 = a * a;
  let d = ndh * ndh * (a2 - 1.0) + 1.0;
  return a2 / max(PI * d * d, 1e-6);
}

fn geometry_schlick_ggx(ndx: f32, rough: f32) -> f32 {
  let r = rough + 1.0;
  let k = (r * r) * 0.125;
  return ndx / max(ndx * (1.0 - k) + k, 1e-5);
}

fn geometry_smith(ndv: f32, ndl: f32, rough: f32) -> f32 {
  return geometry_schlick_ggx(ndv, rough) * geometry_schlick_ggx(ndl, rough);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
  let t = clamp(1.0 - cos_theta, 0.0, 1.0);
  let t2 = t * t;
  return f0 + (vec3<f32>(1.0) - f0) * (t2 * t2 * t);
}

fn sample_sky_linear(dir: vec3<f32>) -> vec3<f32> {
  let horizon = vec3<f32>(0.72, 0.78, 0.86);
  let zenith = vec3<f32>(0.24, 0.44, 0.76);
  let ground = vec3<f32>(0.28, 0.27, 0.25);
  if (dir.z >= 0.0) {
    return mix(horizon, zenith, pow(max(clamp(dir.z, 0.0, 1.0), 1e-6), 0.65));
  }
  return mix(horizon * 0.75, ground, clamp(-dir.z * 2.5, 0.0, 1.0));
}

fn sky_color_srgb_dir(dir: vec3<f32>, has_site: f32) -> vec3<f32> {
  let horizon = vec3<f32>(0.86, 0.90, 0.95);
  let zenith = vec3<f32>(0.50, 0.68, 0.88);
  let ground = vec3<f32>(0.68, 0.71, 0.75);
  if (dir.z >= 0.0) {
    return mix(horizon, zenith, pow(max(clamp(dir.z, 0.0, 1.0), 1e-6), 0.7));
  }
  if (has_site > 0.5) {
    return horizon * 0.98;
  }
  return mix(horizon * 0.96, ground, clamp(-dir.z * 2.2, 0.0, 1.0));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
  let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
  let lo = x * 12.92;
  let hi = 1.055 * pow(max(x, vec3<f32>(1e-6)), vec3<f32>(1.0 / 2.4)) - 0.055;
  return select(hi, lo, x <= vec3<f32>(0.0031308));
}

fn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {
  let x = max(x_in, vec3<f32>(0.0));
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn sample_shadow_pcf(worldPos: vec3<f32>, nGeom: vec3<f32>, ndlGeom: f32) -> f32 {
  let offset = max(0.025, 0.05 * (1.0 - ndlGeom));
  let lp = u.lightViewProj * vec4<f32>(worldPos + nGeom * offset, 1.0);
  let ndc = lp.xyz / max(abs(lp.w), 1e-6);
  let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
  let cmpZ = clamp(ndc.z - 0.0012, 0.0, 1.0);
  let texel = 1.0 / 2048.0;
  var lit = 0.0;
  for (var dy = -1; dy <= 1; dy = dy + 1) {
    for (var dx = -1; dx <= 1; dx = dx + 1) {
      let off = vec2<f32>(f32(dx), f32(dy)) * texel;
      lit = lit + textureSampleCompare(shadowMap, shadowSampler, clamp(uv + off, vec2<f32>(0.0), vec2<f32>(1.0)), cmpZ);
    }
  }
  let inBounds = uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0 && ndc.z >= 0.0 && ndc.z <= 1.0;
  let useShadow = u.sunDir.w > 0.5 && ndlGeom > 0.0 && inBounds;
  return select(1.0, lit / 9.0, useShadow);
}

fn eval_glass(worldPos: vec3<f32>, nGeom: vec3<f32>, baseCol: vec4<f32>, rawRough: f32, transmission: f32) -> vec4<f32> {
  let v = normalize(u.eyePos.xyz - worldPos);
  let ndv = max(dot(nGeom, v), 0.001);
  let sunDir = normalize(u.sunDir.xyz);
  let h = normalize(sunDir + v);
  let roughness = clamp(rawRough, 0.04, 0.6);
  let f = 0.04 + 0.96 * pow(max(1.0 - ndv, 1e-6), 5.0);
  let reflSky = sample_sky_linear(reflect(-v, nGeom));
  let spec = distribution_ggx(max(dot(nGeom, h), 0.0), roughness) * 0.25;
  var col = mix(baseCol.rgb * 0.85, reflSky, 0.35 + f * 0.55) + vec3<f32>(1.0, 0.98, 0.94) * spec;
  var alpha = clamp((1.0 - transmission * 0.82) * baseCol.a + f * 0.18, 0.10, 0.92);
  let style = u.params.x;
  if (style > 0.5 && style < 1.5) {
    col = vec3<f32>(0.72, 0.74, 0.76);
    alpha = 0.30;
  } else if (style >= 1.5) {
    col = vec3<f32>(0.68, 0.82, 0.92);
    alpha = 0.24;
  }
  return vec4<f32>(linear_to_srgb(aces_filmic(col)), alpha);
}

fn eval_pbr_srgb(
  worldPos: vec3<f32>,
  nGeom: vec3<f32>,
  baseCol: vec4<f32>,
  pbr: vec4<f32>,
  tex: vec4<f32>,
  entity: u32,
  shadow: f32,
  applyEdges: bool,
  edge: f32,
) -> vec3<f32> {
  let style = u.params.x;
  let camVec = u.eyePos.xyz - worldPos;
  let camDist = length(camVec);
  let v = camVec / max(camDist, 1e-5);
  let sunDir = normalize(u.sunDir.xyz);

  var albedo = baseCol.rgb;
  var roughness = clamp(pbr.x, 0.05, 1.0);
  var metallic = clamp(pbr.y, 0.0, 1.0);
  var n = nGeom;
  let rawTexId = select(0u, u32(max(tex.x + 0.5, 0.0)), style < 0.5);

  if (style > 0.5 && style < 1.5) {
    albedo = vec3<f32>(0.68, 0.65, 0.61);
    roughness = 0.90;
    metallic = 0.0;
  } else if (style >= 1.5) {
    albedo = vec3<f32>(0.88, 0.90, 0.93);
    roughness = 0.95;
    metallic = 0.0;
  } else if (applyEdges && rawTexId >= 1u && rawTexId <= 7u) {
    let s = sample_triplanar(worldPos, nGeom, rawTexId, tex.y, albedo, roughness, camDist, applyEdges);
    albedo = s.albedo;
    roughness = s.roughness;
    n = s.normal;
  }

  let ndv = max(dot(n, v), 0.001);
  let fillDir = normalize(vec3<f32>(-sunDir.x, -sunDir.y, max(0.35, sunDir.z * 0.85)));
  let f0 = mix(vec3<f32>(0.04), albedo, metallic);

  let ndlSun = max(dot(n, sunDir), 0.0);
  let hSun = normalize(sunDir + v);
  let dSun = distribution_ggx(max(dot(n, hSun), 0.0), roughness);
  let gSun = geometry_smith(ndv, ndlSun, roughness);
  let fSun = fresnel_schlick(max(dot(hSun, v), 0.0), f0);
  let specSun = (dSun * gSun * fSun) / max(4.0 * ndv * max(ndlSun, 0.001), 1e-4);
  let kdSun = (vec3<f32>(1.0) - fSun) * (1.0 - metallic);
  let sunRad = vec3<f32>(1.28, 1.22, 1.12);
  let loSun = (kdSun * albedo + specSun * 0.35) * sunRad * ndlSun * shadow;

  let ndlFill = max(dot(n, fillDir), 0.0);
  let hFill = normalize(fillDir + v);
  let dFill = distribution_ggx(max(dot(n, hFill), 0.0), roughness);
  let gFill = geometry_smith(ndv, ndlFill, roughness);
  let fFill = fresnel_schlick(max(dot(hFill, v), 0.0), f0);
  let specFill = (dFill * gFill * fFill) / max(4.0 * ndv * max(ndlFill, 0.001), 1e-4);
  let kdFill = (vec3<f32>(1.0) - fFill) * (1.0 - metallic);
  let fillRad = vec3<f32>(0.30, 0.34, 0.42);
  let loFill = (kdFill * albedo + specFill * 0.22) * fillRad * ndlFill;

  let hemiT = clamp(0.5 * n.z + 0.5, 0.0, 1.0);
  let hemiLight = mix(vec3<f32>(0.26, 0.24, 0.20), vec3<f32>(0.44, 0.49, 0.58), hemiT);
  let fEnv = fresnel_schlick(ndv, f0);
  let kdEnv = (vec3<f32>(1.0) - fEnv) * (1.0 - metallic);
  let reflDir = reflect(-v, n);
  let envCol = sample_sky_linear(reflDir);
  let reflWeight = 1.0 - roughness * 0.65;
  let ambient = kdEnv * albedo * hemiLight + fEnv * mix(envCol, albedo * 0.95, metallic * 0.55) * reflWeight * 0.65;

  let color = ambient + loSun + loFill;
  var srgb = linear_to_srgb(aces_filmic(color));
  if (style >= 1.5) {
    let flatL = clamp(0.76 + 0.14 * ndlSun + 0.08 * hemiT, 0.72, 1.0);
    srgb = linear_to_srgb(aces_filmic(vec3<f32>(0.88, 0.90, 0.93) * flatL));
  }

  if (applyEdges) {
    if (style >= 1.5) {
      srgb = mix(srgb, vec3<f32>(0.09, 0.11, 0.15), smoothstep(0.12, 0.40, edge));
    } else if (u.params.y > 0.5) {
      srgb = srgb * (1.0 - 0.14 * smoothstep(0.25, 0.65, edge));
    }
  }

  if (
    u.params.w > 0.5 &&
    u.terrainFade.w > u.terrainFade.z &&
    nGeom.z > 0.35 &&
    u.boxMin.w < 0.5 &&
    style < 1.5 &&
    entity > 0u
  ) {
    let efIdx = entity - 1u;
    if (efIdx < arrayLength(&entityFlags) && (entityFlags[efIdx] & 1u) != 0u) {
      let r = length(worldPos.xy - u.terrainFade.xy);
      let fade = smoothstep(u.terrainFade.z, u.terrainFade.w, r);
      if (fade > 0.0) {
        let skySrgb = sky_color_srgb_dir(-v, 1.0);
        srgb = mix(srgb, skySrgb, fade);
      }
    }
  }
  return srgb;
}

@fragment
fn fs_sky(in: SkyVsOut) -> @location(0) vec4<f32> {
  let dir = normalize(
    u.camFwd.xyz
    + u.camRight.xyz * (in.ndc.x * u.camRight.w * u.camFwd.w)
    + u.camUp.xyz * (in.ndc.y * u.camFwd.w)
  );
  if (u.params.x >= 1.5) {
    let tech = mix(vec3<f32>(0.94, 0.95, 0.97), vec3<f32>(0.88, 0.91, 0.95), clamp(dir.z * 0.5 + 0.5, 0.0, 1.0));
    return vec4<f32>(tech, 1.0);
  }
  return vec4<f32>(sky_color_srgb_dir(dir, u.params.w), 1.0);
}

@fragment
fn fs_interactive(in: VsOut, @builtin(front_facing) isFront: bool) -> @location(0) vec4<f32> {
  if (u.boxMin.w > 0.5) {
    if (any(in.worldPos < u.boxMin.xyz) || any(in.worldPos > u.boxMax.xyz)) {
      discard;
    }
  }
  let maxMat = max(u32(u.boxMax.w), 1u) - 1u;
  let mIdx = min(in.matId, maxMat);
  let baseCol = materials[mIdx * 3u];
  let pbr = materials[mIdx * 3u + 1u];
  let tex = materials[mIdx * 3u + 2u];
  let transmission = clamp(pbr.z, 0.0, 1.0);

  let isGlass = transmission > 0.05 || baseCol.a < 0.98;
  let passMode = u.eyePos.w;
  if (passMode > 0.5 && passMode < 1.5 && isGlass) {
    discard;
  }
  if (passMode >= 1.5 && !isGlass) {
    discard;
  }

  let nLen = length(in.normal);
  var nGeom = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / nLen, nLen > 1e-6);
  if (!isFront) {
    nGeom = -nGeom;
  }
  if (isGlass) {
    return eval_glass(in.worldPos, nGeom, baseCol, pbr.x, transmission);
  }
  let srgb = eval_pbr_srgb(in.worldPos, nGeom, baseCol, pbr, tex, in.entity, 1.0, false, 0.0);
  return vec4<f32>(srgb, 1.0);
}

@fragment
fn fs_shaded(in: VsOut, @builtin(front_facing) isFront: bool) -> @location(0) vec4<f32> {
  // Compute derivatives and shadow sampling in uniform control flow before any discard.
  let nLen = length(in.normal);
  var nGeom = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / nLen, nLen > 1e-6);
  if (!isFront) {
    nGeom = -nGeom;
  }
  let edge = clamp(length(dpdx(nGeom)) + length(dpdy(nGeom)), 0.0, 1.0);
  let sunDir = normalize(u.sunDir.xyz);
  let ndlGeom = max(dot(nGeom, sunDir), 0.0);
  var shadow = 1.0;
  if (u.sunDir.w > 0.5) {
    shadow = sample_shadow_pcf(in.worldPos, nGeom, ndlGeom);
  }

  if (u.boxMin.w > 0.5) {
    if (any(in.worldPos < u.boxMin.xyz) || any(in.worldPos > u.boxMax.xyz)) {
      discard;
    }
  }

  let maxMat = max(u32(u.boxMax.w), 1u) - 1u;
  let mIdx = min(in.matId, maxMat);
  let baseCol = materials[mIdx * 3u];
  let pbr = materials[mIdx * 3u + 1u];
  let tex = materials[mIdx * 3u + 2u];
  let transmission = clamp(pbr.z, 0.0, 1.0);

  let isGlass = transmission > 0.05 || baseCol.a < 0.98;
  let passMode = u.eyePos.w;
  if (passMode > 0.5 && passMode < 1.5 && isGlass) {
    discard;
  }
  if (passMode >= 1.5 && !isGlass) {
    discard;
  }

  if (isGlass) {
    return eval_glass(in.worldPos, nGeom, baseCol, pbr.x, transmission);
  }
  let srgb = eval_pbr_srgb(in.worldPos, nGeom, baseCol, pbr, tex, in.entity, shadow, true, edge);
  return vec4<f32>(srgb, 1.0);
}

@fragment
fn fs_shadow(in: VsOut) {
  if (u.boxMin.w > 0.5) {
    if (any(in.worldPos < u.boxMin.xyz) || any(in.worldPos > u.boxMax.xyz)) {
      discard;
    }
  }
  let maxMat = max(u32(u.boxMax.w), 1u) - 1u;
  let mIdx = min(in.matId, maxMat);
  let baseCol = materials[mIdx * 3u];
  let pbr = materials[mIdx * 3u + 1u];
  if (pbr.z > 0.05 || baseCol.a < 0.98) {
    discard;
  }
}

@fragment
fn fs_empty() -> @location(0) vec4<f32> {
  return vec4<f32>(0.0);
}

@fragment
fn fs_pick(in: VsOut) -> @location(0) vec4<f32> {
  if (u.boxMin.w > 0.5) {
    if (any(in.worldPos < u.boxMin.xyz) || any(in.worldPos > u.boxMax.xyz)) {
      discard;
    }
  }
  let r = f32(in.entity & 0xFFu) / 255.0;
  let g = f32((in.entity >> 8u) & 0xFFu) / 255.0;
  let b = f32((in.entity >> 16u) & 0xFFu) / 255.0;
  return vec4<f32>(r, g, b, 1.0);
}

const CUBE = array<vec3<f32>, 36>(
  ${wgslCubeList}
);

@vertex
fn vs_box(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {
  let p = mix(u.boxMin.xyz, u.boxMax.xyz, CUBE[vid]);
  return u.viewProj * vec4<f32>(p, 1.0);
}

@fragment
fn fs_box() -> @location(0) vec4<f32> {
  return u.capColor;
}
`;

// src/viewport/webgl2.ts
var SHADOW_SIZE = 2048;
var REFINE_DELAY_MS = 100;
function compileShader(gl, type, source) {
  const shader = gl.createShader(type);
  if (!shader) throw new Error("failed to create WebGL2 shader");
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(shader) ?? "unknown shader compile error";
    gl.deleteShader(shader);
    throw new Error(`WebGL2 shader compile failed: ${log}`);
  }
  return shader;
}
function linkProgram(gl, vertSrc, fragSrc) {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vertSrc);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fragSrc);
  const program = gl.createProgram();
  if (!program) {
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    throw new Error("failed to create WebGL2 program");
  }
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(program) ?? "unknown program link error";
    gl.deleteProgram(program);
    throw new Error(`WebGL2 program link failed: ${log}`);
  }
  return program;
}
function createModelProgram(gl, vertSrc, fragSrc) {
  const program = linkProgram(gl, vertSrc, fragSrc);
  return {
    program,
    viewProj: gl.getUniformLocation(program, "u_viewProj"),
    triEntity: gl.getUniformLocation(program, "u_triEntity"),
    triWidth: gl.getUniformLocation(program, "u_triWidth"),
    triMat: gl.getUniformLocation(program, "u_triMat"),
    triMatWidth: gl.getUniformLocation(program, "u_triMatWidth"),
    hasTriMat: gl.getUniformLocation(program, "u_hasTriMat"),
    positions: gl.getUniformLocation(program, "u_positions"),
    normals: gl.getUniformLocation(program, "u_normals"),
    indices: gl.getUniformLocation(program, "u_indices"),
    posWidth: gl.getUniformLocation(program, "u_posWidth"),
    normWidth: gl.getUniformLocation(program, "u_normWidth"),
    idxWidth: gl.getUniformLocation(program, "u_idxWidth"),
    clipEnabled: gl.getUniformLocation(program, "u_clipEnabled"),
    boxMin: gl.getUniformLocation(program, "u_boxMin"),
    boxMax: gl.getUniformLocation(program, "u_boxMax"),
    eyePos: gl.getUniformLocation(program, "u_eyePos"),
    sunDir: gl.getUniformLocation(program, "u_sunDir"),
    style: gl.getUniformLocation(program, "u_style"),
    quality: gl.getUniformLocation(program, "u_quality"),
    passMode: gl.getUniformLocation(program, "u_passMode"),
    materials: gl.getUniformLocation(program, "u_materials"),
    matWidth: gl.getUniformLocation(program, "u_matWidth"),
    matCount: gl.getUniformLocation(program, "u_matCount"),
    lightViewProj: gl.getUniformLocation(program, "u_lightViewProj"),
    shadowMap: gl.getUniformLocation(program, "u_shadowMap"),
    shadowEnabled: gl.getUniformLocation(program, "u_shadowEnabled"),
    invShadowSize: gl.getUniformLocation(program, "u_invShadowSize"),
    hasSiteTerrain: gl.getUniformLocation(program, "u_hasSiteTerrain"),
    terrainFade: gl.getUniformLocation(program, "u_terrainFade"),
    entityFlags: gl.getUniformLocation(program, "u_entityFlags"),
    entFlagsWidth: gl.getUniformLocation(program, "u_entFlagsWidth")
  };
}
function createSkyProgram(gl) {
  const program = linkProgram(gl, GLSL_VERT_SKY, GLSL_FRAG_SKY);
  return {
    program,
    camFwd: gl.getUniformLocation(program, "u_camFwd"),
    camRight: gl.getUniformLocation(program, "u_camRight"),
    camUp: gl.getUniformLocation(program, "u_camUp"),
    style: gl.getUniformLocation(program, "u_style"),
    hasSiteTerrain: gl.getUniformLocation(program, "u_hasSiteTerrain")
  };
}
function createBoxProgram(gl) {
  const program = linkProgram(gl, GLSL_VERT_BOX, GLSL_FRAG_BOX);
  return {
    program,
    viewProj: gl.getUniformLocation(program, "u_viewProj"),
    boxMin: gl.getUniformLocation(program, "u_boxMin"),
    boxMax: gl.getUniformLocation(program, "u_boxMax"),
    capColor: gl.getUniformLocation(program, "u_capColor")
  };
}
function configureDataTexture(gl, tex) {
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
}
function populateTextureFromPbo(gl, tex, pbo, scalarCount, isUint, maxTexSize) {
  configureDataTexture(gl, tex);
  const internalFmt = isUint ? gl.R32UI : gl.R32F;
  const fmt = isUint ? gl.RED_INTEGER : gl.RED;
  const type = isUint ? gl.UNSIGNED_INT : gl.FLOAT;
  if (scalarCount <= 0) {
    gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, null);
    gl.texImage2D(gl.TEXTURE_2D, 0, internalFmt, 1, 1, 0, fmt, type, null);
    return 1;
  }
  const width = Math.min(4096, maxTexSize, scalarCount);
  const height = Math.ceil(scalarCount / width);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
  gl.pixelStorei(gl.UNPACK_ROW_LENGTH, 0);
  gl.pixelStorei(gl.UNPACK_SKIP_PIXELS, 0);
  gl.pixelStorei(gl.UNPACK_SKIP_ROWS, 0);
  gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, null);
  gl.texImage2D(gl.TEXTURE_2D, 0, internalFmt, width, height, 0, fmt, type, null);
  gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, pbo);
  const fullRows = Math.floor(scalarCount / width);
  const rem = scalarCount - fullRows * width;
  if (fullRows > 0) {
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, width, fullRows, fmt, type, 0);
  }
  if (rem > 0) {
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, fullRows, rem, 1, fmt, type, fullRows * width * 4);
  }
  gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, null);
  return width;
}
function mustCreateBuffer(gl) {
  const b = gl.createBuffer();
  if (!b) throw new Error("failed to create WebGL2 buffer");
  return b;
}
function mustCreateTexture(gl) {
  const t = gl.createTexture();
  if (!t) throw new Error("failed to create WebGL2 texture");
  return t;
}
function mustCreateVao(gl) {
  const v = gl.createVertexArray();
  if (!v) throw new Error("failed to create WebGL2 VAO");
  return v;
}
function createWebGL2Viewport(canvas, model) {
  const gl = canvas.getContext("webgl2", {
    antialias: true,
    depth: true,
    stencil: true,
    alpha: false,
    preserveDrawingBuffer: true
  });
  if (!gl) {
    throw new Error("WebGL2 context unavailable");
  }
  const maxTexSize = Math.max(256, gl.getParameter(gl.MAX_TEXTURE_SIZE));
  const fastShaded = createModelProgram(gl, GLSL_VERT_FAST_SHADED, GLSL_FRAG_SHADED);
  const fastShadow = createModelProgram(gl, GLSL_VERT_FAST_SHADED, GLSL_FRAG_SHADOW);
  const fastStencil = createModelProgram(gl, GLSL_VERT_FAST_SHADED, GLSL_FRAG_EMPTY);
  const fastPick = createModelProgram(gl, GLSL_VERT_FAST, GLSL_FRAG_PICK);
  const idxShaded = createModelProgram(gl, GLSL_VERT_INDEXED, GLSL_FRAG_SHADED);
  const idxShadow = createModelProgram(gl, GLSL_VERT_INDEXED, GLSL_FRAG_SHADOW);
  const idxStencil = createModelProgram(gl, GLSL_VERT_INDEXED, GLSL_FRAG_EMPTY);
  const idxPick = createModelProgram(gl, GLSL_VERT_INDEXED, GLSL_FRAG_PICK);
  const instShaded = createModelProgram(gl, GLSL_VERT_INSTANCED_SHADED, GLSL_FRAG_SHADED);
  const instShadow = createModelProgram(gl, GLSL_VERT_INSTANCED_SHADED, GLSL_FRAG_SHADOW);
  const instStencil = createModelProgram(gl, GLSL_VERT_INSTANCED_SHADED, GLSL_FRAG_EMPTY);
  const instPick = createModelProgram(gl, GLSL_VERT_INSTANCED, GLSL_FRAG_PICK);
  const skyProg = createSkyProgram(gl);
  const boxProg = createBoxProgram(gl);
  const posBuf = mustCreateBuffer(gl);
  const normBuf = mustCreateBuffer(gl);
  const idxBuf = mustCreateBuffer(gl);
  const triBuf = mustCreateBuffer(gl);
  const triMatBuf = mustCreateBuffer(gl);
  const matBuf = mustCreateBuffer(gl);
  const entFlagsBuf = mustCreateBuffer(gl);
  const triTex = mustCreateTexture(gl);
  const triMatTex = mustCreateTexture(gl);
  const matTex = mustCreateTexture(gl);
  const entFlagsTex = mustCreateTexture(gl);
  const posTex = mustCreateTexture(gl);
  const normTex = mustCreateTexture(gl);
  const idxTex = mustCreateTexture(gl);
  const fastVao = mustCreateVao(gl);
  gl.bindVertexArray(fastVao);
  gl.bindBuffer(gl.ARRAY_BUFFER, posBuf);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
  gl.bindBuffer(gl.ARRAY_BUFFER, normBuf);
  gl.enableVertexAttribArray(1);
  gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 0, 0);
  gl.bindVertexArray(null);
  const emptyVao = mustCreateVao(gl);
  const shadowFbo = gl.createFramebuffer();
  if (!shadowFbo) throw new Error("failed to create WebGL2 shadow framebuffer");
  const shadowTex = mustCreateTexture(gl);
  configureDataTexture(gl, shadowTex);
  gl.texImage2D(
    gl.TEXTURE_2D,
    0,
    gl.DEPTH_COMPONENT24,
    SHADOW_SIZE,
    SHADOW_SIZE,
    0,
    gl.DEPTH_COMPONENT,
    gl.UNSIGNED_INT,
    null
  );
  gl.bindFramebuffer(gl.FRAMEBUFFER, shadowFbo);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, shadowTex, 0);
  gl.drawBuffers([gl.NONE]);
  gl.readBuffer(gl.NONE);
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  const pickFbo = gl.createFramebuffer();
  if (!pickFbo) throw new Error("failed to create WebGL2 pick framebuffer");
  const pickTex = mustCreateTexture(gl);
  const pickDepth = gl.createRenderbuffer();
  if (!pickDepth) throw new Error("failed to create WebGL2 pick depth renderbuffer");
  let pickW = 0;
  let pickH = 0;
  let triWidth = 1;
  let triMatWidth = 1;
  let hasTriMat = 0;
  let matWidth = 1;
  let matCount = 1;
  let entFlagsWidth = 1;
  let hasSiteTerrain = false;
  let terrainFade = [0, 0, 0, 0];
  let sceneHasGlass = false;
  let posWidth = 1;
  let normWidth = 1;
  let idxWidth = 1;
  let useFastPath = true;
  let drawVertexCount = 0;
  let gpuPrototypes = null;
  let uploadedGeneration = -1;
  let sceneBounds = computeSceneBounds(new Float32Array(0));
  let camera = defaultCamera();
  let sun = defaultSun();
  let style = "realistic";
  let requestedQuality = "presentation";
  let effectiveQuality = "interactive";
  let sectionBox = null;
  const viewProj = new Float32Array(16);
  const lightViewProj = new Float32Array(16);
  const frustumPlanes = new Float32Array(24);
  const pickPixel = new Uint8Array(4);
  const timer = new FrameTimer();
  let dirty = true;
  let rafId = 0;
  let refineTimer = null;
  let disposed = false;
  function disposePrototypes() {
    if (!gpuPrototypes) return;
    for (const proto of gpuPrototypes) {
      for (const tile of proto.tiles) {
        gl.deleteVertexArray(tile.vao);
      }
      gl.deleteBuffer(proto.posBuf);
      gl.deleteBuffer(proto.normBuf);
      gl.deleteBuffer(proto.matIdBuf);
      gl.deleteBuffer(proto.instBuf);
    }
    gpuPrototypes = null;
  }
  function ensurePickTarget(w, h) {
    if (pickW === w && pickH === h) return;
    pickW = w;
    pickH = h;
    configureDataTexture(gl, pickTex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.bindRenderbuffer(gl.RENDERBUFFER, pickDepth);
    gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, w, h);
    gl.bindFramebuffer(gl.FRAMEBUFFER, pickFbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, pickTex, 0);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, pickDepth);
    const status = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    if (status !== gl.FRAMEBUFFER_COMPLETE) {
      throw new Error(`WebGL2 pick framebuffer incomplete: 0x${status.toString(16)}`);
    }
  }
  function uploadMaterials(rawMats) {
    const mats = rawMats && rawMats.length >= MATERIAL_STRIDE ? rawMats : DEFAULT_MATERIAL_DATA;
    matCount = Math.max(1, Math.floor(mats.length / MATERIAL_STRIDE));
    sceneHasGlass = hasTransmissiveMaterial(mats);
    gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, matBuf);
    gl.bufferData(gl.PIXEL_UNPACK_BUFFER, mats, gl.STATIC_DRAW);
    matWidth = populateTextureFromPbo(gl, matTex, matBuf, mats.length, false, maxTexSize);
    gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, null);
  }
  function uploadEntityFlags(rawFlags) {
    const flags = rawFlags && rawFlags.length > 0 ? rawFlags : new Uint32Array(1);
    gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, entFlagsBuf);
    gl.bufferData(gl.PIXEL_UNPACK_BUFFER, flags, gl.STATIC_DRAW);
    entFlagsWidth = populateTextureFromPbo(gl, entFlagsTex, entFlagsBuf, flags.length, true, maxTexSize);
    gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, null);
  }
  function uploadGeometry() {
    disposePrototypes();
    const positions = model.positions();
    const normals = model.normals();
    const indices = model.indices();
    const triEntity = model.triangleEntity();
    const triMaterial = model.triangleMaterial?.();
    const rawMats = model.materials?.();
    const rawFlags = model.entityFlags?.();
    gl.bindVertexArray(null);
    uploadMaterials(rawMats);
    uploadEntityFlags(rawFlags);
    const tf = computeTerrainFade(positions, indices, triEntity, rawFlags);
    hasSiteTerrain = tf.hasSite;
    terrainFade = tf.fade;
    sceneBounds = computeSceneBounds(positions);
    drawVertexCount = Math.min(triEntity.length * 3, indices.length);
    const protos = buildInstancedPrototypes(positions, normals, indices, triEntity, triMaterial);
    if (protos !== null) {
      const built = [];
      for (const proto of protos) {
        const pBuf = mustCreateBuffer(gl);
        gl.bindBuffer(gl.ARRAY_BUFFER, pBuf);
        gl.bufferData(gl.ARRAY_BUFFER, proto.positions, gl.STATIC_DRAW);
        const nBuf = mustCreateBuffer(gl);
        gl.bindBuffer(gl.ARRAY_BUFFER, nBuf);
        gl.bufferData(gl.ARRAY_BUFFER, proto.normals, gl.STATIC_DRAW);
        const mBuf = mustCreateBuffer(gl);
        gl.bindBuffer(gl.ARRAY_BUFFER, mBuf);
        gl.bufferData(gl.ARRAY_BUFFER, proto.matIds, gl.STATIC_DRAW);
        const iBuf = mustCreateBuffer(gl);
        gl.bindBuffer(gl.ARRAY_BUFFER, iBuf);
        gl.bufferData(gl.ARRAY_BUFFER, proto.instanceData, gl.STATIC_DRAW);
        const tiles = proto.tiles.map((t) => {
          const vao = mustCreateVao(gl);
          gl.bindVertexArray(vao);
          gl.bindBuffer(gl.ARRAY_BUFFER, pBuf);
          gl.enableVertexAttribArray(0);
          gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
          gl.vertexAttribDivisor(0, 0);
          gl.bindBuffer(gl.ARRAY_BUFFER, nBuf);
          gl.enableVertexAttribArray(1);
          gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 0, 0);
          gl.vertexAttribDivisor(1, 0);
          const byteOffset = t.start * 16;
          gl.bindBuffer(gl.ARRAY_BUFFER, iBuf);
          gl.enableVertexAttribArray(2);
          gl.vertexAttribPointer(2, 3, gl.FLOAT, false, 16, byteOffset);
          gl.vertexAttribDivisor(2, 1);
          gl.enableVertexAttribArray(3);
          gl.vertexAttribIPointer(3, 1, gl.UNSIGNED_INT, 16, byteOffset + 12);
          gl.vertexAttribDivisor(3, 1);
          gl.bindBuffer(gl.ARRAY_BUFFER, mBuf);
          gl.enableVertexAttribArray(4);
          gl.vertexAttribIPointer(4, 1, gl.UNSIGNED_INT, 0, 0);
          gl.vertexAttribDivisor(4, 0);
          gl.bindVertexArray(null);
          return {
            vao,
            count: t.count,
            minX: t.minX,
            minY: t.minY,
            minZ: t.minZ,
            maxX: t.maxX,
            maxY: t.maxY,
            maxZ: t.maxZ
          };
        });
        built.push({
          posBuf: pBuf,
          normBuf: nBuf,
          matIdBuf: mBuf,
          instBuf: iBuf,
          vertexCount: proto.vertexCount,
          tiles
        });
      }
      gl.bindBuffer(gl.ARRAY_BUFFER, null);
      gpuPrototypes = built;
      uploadedGeneration = model.generation();
      return;
    }
    gl.bindBuffer(gl.ARRAY_BUFFER, posBuf);
    gl.bufferData(gl.ARRAY_BUFFER, positions, gl.STATIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, normBuf);
    gl.bufferData(gl.ARRAY_BUFFER, normals, gl.STATIC_DRAW);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, idxBuf);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, indices, gl.STATIC_DRAW);
    gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, triBuf);
    gl.bufferData(gl.PIXEL_UNPACK_BUFFER, triEntity, gl.STATIC_DRAW);
    triWidth = populateTextureFromPbo(gl, triTex, triBuf, triEntity.length, true, maxTexSize);
    if (triMaterial && triMaterial.length > 0) {
      gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, triMatBuf);
      gl.bufferData(gl.PIXEL_UNPACK_BUFFER, triMaterial, gl.STATIC_DRAW);
      triMatWidth = populateTextureFromPbo(gl, triMatTex, triMatBuf, triMaterial.length, true, maxTexSize);
      hasTriMat = 1;
    } else {
      hasTriMat = 0;
      triMatWidth = 1;
    }
    const vertexCount = positions.length / 3;
    useFastPath = isIdentityIndices(indices, vertexCount);
    if (!useFastPath) {
      posWidth = populateTextureFromPbo(gl, posTex, posBuf, positions.length, false, maxTexSize);
      normWidth = populateTextureFromPbo(gl, normTex, normBuf, normals.length, false, maxTexSize);
      idxWidth = populateTextureFromPbo(gl, idxTex, idxBuf, indices.length, true, maxTexSize);
    }
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, null);
    gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, null);
    uploadedGeneration = model.generation();
  }
  function bindClipUniforms(prog, clipEnabled) {
    if (clipEnabled && sectionBox !== null) {
      gl.uniform1i(prog.clipEnabled, 1);
      gl.uniform3f(prog.boxMin, sectionBox.min[0], sectionBox.min[1], sectionBox.min[2]);
      gl.uniform3f(prog.boxMax, sectionBox.max[0], sectionBox.max[1], sectionBox.max[2]);
    } else if (prog.clipEnabled !== null) {
      gl.uniform1i(prog.clipEnabled, 0);
    }
  }
  function bindShadingUniforms(prog, vpMatrix, clipEnabled, passMode, shadowEnabled) {
    gl.useProgram(prog.program);
    gl.uniformMatrix4fv(prog.viewProj, false, vpMatrix);
    bindClipUniforms(prog, clipEnabled);
    if (prog.triMat !== null) {
      gl.activeTexture(gl.TEXTURE4);
      gl.bindTexture(gl.TEXTURE_2D, triMatTex);
      gl.uniform1i(prog.triMat, 4);
      gl.uniform1i(prog.triMatWidth, triMatWidth);
      gl.uniform1i(prog.hasTriMat, hasTriMat);
    }
    if (prog.materials !== null) {
      gl.activeTexture(gl.TEXTURE5);
      gl.bindTexture(gl.TEXTURE_2D, matTex);
      gl.uniform1i(prog.materials, 5);
      gl.uniform1i(prog.matWidth, matWidth);
      gl.uniform1i(prog.matCount, matCount);
    }
    if (prog.entityFlags !== null) {
      gl.activeTexture(gl.TEXTURE7);
      gl.bindTexture(gl.TEXTURE_2D, entFlagsTex);
      gl.uniform1i(prog.entityFlags, 7);
      gl.uniform1i(prog.entFlagsWidth, entFlagsWidth);
    }
    if (prog.eyePos !== null) {
      gl.uniform3f(prog.eyePos, camera.eye[0], camera.eye[1], camera.eye[2]);
    }
    if (prog.sunDir !== null) {
      const sd = sunDirection(sun.azimuthDeg, sun.elevationDeg);
      gl.uniform3f(prog.sunDir, sd[0], sd[1], sd[2]);
    }
    if (prog.style !== null) {
      gl.uniform1i(prog.style, styleToCode(style));
    }
    if (prog.quality !== null) {
      gl.uniform1i(prog.quality, effectiveQuality === "presentation" ? 1 : 0);
    }
    if (prog.passMode !== null) {
      gl.uniform1i(prog.passMode, passMode);
    }
    if (prog.lightViewProj !== null) {
      gl.uniformMatrix4fv(prog.lightViewProj, false, lightViewProj);
    }
    if (prog.shadowMap !== null) {
      gl.activeTexture(gl.TEXTURE6);
      gl.bindTexture(gl.TEXTURE_2D, shadowTex);
      gl.uniform1i(prog.shadowMap, 6);
      gl.uniform1i(prog.shadowEnabled, shadowEnabled ? 1 : 0);
    }
    if (prog.invShadowSize !== null) {
      gl.uniform1f(prog.invShadowSize, 1 / SHADOW_SIZE);
    }
    if (prog.hasSiteTerrain !== null) {
      gl.uniform1i(prog.hasSiteTerrain, hasSiteTerrain ? 1 : 0);
    }
    if (prog.terrainFade !== null) {
      gl.uniform4f(prog.terrainFade, terrainFade[0], terrainFade[1], terrainFade[2], terrainFade[3]);
    }
  }
  function drawSkyPass(w, h) {
    const basis = computeCameraBasis(camera, w, h);
    gl.disable(gl.DEPTH_TEST);
    gl.depthMask(false);
    gl.disable(gl.STENCIL_TEST);
    gl.disable(gl.BLEND);
    gl.disable(gl.CULL_FACE);
    gl.useProgram(skyProg.program);
    gl.uniform4f(skyProg.camFwd, basis.fwd[0], basis.fwd[1], basis.fwd[2], basis.tanHalfFov);
    gl.uniform4f(skyProg.camRight, basis.right[0], basis.right[1], basis.right[2], basis.aspect);
    gl.uniform4f(skyProg.camUp, basis.up[0], basis.up[1], basis.up[2], 0);
    gl.uniform1i(skyProg.style, styleToCode(style));
    gl.uniform1i(skyProg.hasSiteTerrain, hasSiteTerrain ? 1 : 0);
    gl.bindVertexArray(emptyVao);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.depthMask(true);
  }
  function drawInstanced(prog, vpMatrix, clipEnabled, passMode, shadowEnabled, frustumCull) {
    const protos = gpuPrototypes;
    if (!protos) return;
    bindShadingUniforms(prog, vpMatrix, clipEnabled, passMode, shadowEnabled);
    const box = clipEnabled ? sectionBox : null;
    for (let p = 0; p < protos.length; p++) {
      const proto = protos[p];
      const tiles = proto.tiles;
      const vc = proto.vertexCount;
      for (let t = 0; t < tiles.length; t++) {
        const tile = tiles[t];
        if (box !== null) {
          if (tile.maxX < box.min[0] || tile.minX > box.max[0] || tile.maxY < box.min[1] || tile.minY > box.max[1] || tile.maxZ < box.min[2] || tile.minZ > box.max[2]) {
            continue;
          }
        }
        if (frustumCull && !isAabbInFrustum(frustumPlanes, tile.minX, tile.minY, tile.minZ, tile.maxX, tile.maxY, tile.maxZ)) {
          continue;
        }
        gl.bindVertexArray(tile.vao);
        gl.drawArraysInstanced(gl.TRIANGLES, 0, vc, tile.count);
      }
    }
  }
  function bindModelProgram(prog, vpMatrix, clipEnabled, passMode, shadowEnabled) {
    bindShadingUniforms(prog, vpMatrix, clipEnabled, passMode, shadowEnabled);
    if (prog.triEntity !== null) {
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, triTex);
      gl.uniform1i(prog.triEntity, 0);
      gl.uniform1i(prog.triWidth, triWidth);
    }
    if (!useFastPath) {
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, posTex);
      gl.uniform1i(prog.positions, 1);
      gl.uniform1i(prog.posWidth, posWidth);
      gl.activeTexture(gl.TEXTURE2);
      gl.bindTexture(gl.TEXTURE_2D, normTex);
      gl.uniform1i(prog.normals, 2);
      gl.uniform1i(prog.normWidth, normWidth);
      gl.activeTexture(gl.TEXTURE3);
      gl.bindTexture(gl.TEXTURE_2D, idxTex);
      gl.uniform1i(prog.indices, 3);
      gl.uniform1i(prog.idxWidth, idxWidth);
      gl.bindVertexArray(emptyVao);
    } else {
      gl.bindVertexArray(fastVao);
    }
  }
  function bindBoxProgram(box) {
    const cap = capColorForStyle(style);
    gl.useProgram(boxProg.program);
    gl.uniformMatrix4fv(boxProg.viewProj, false, viewProj);
    gl.uniform3f(boxProg.boxMin, box.min[0], box.min[1], box.min[2]);
    gl.uniform3f(boxProg.boxMax, box.max[0], box.max[1], box.max[2]);
    gl.uniform4f(boxProg.capColor, cap[0], cap[1], cap[2], cap[3]);
    gl.bindVertexArray(emptyVao);
  }
  function drawScenePass(prog, vpMatrix, clipEnabled, passMode, shadowEnabled, frustumCull = true) {
    if (gpuPrototypes !== null) {
      drawInstanced(prog, vpMatrix, clipEnabled, passMode, shadowEnabled, frustumCull);
    } else {
      bindModelProgram(prog, vpMatrix, clipEnabled, passMode, shadowEnabled);
      gl.drawArrays(gl.TRIANGLES, 0, drawVertexCount);
    }
  }
  function renderShadowPass(clipEnabled) {
    const sd = sunDirection(sun.azimuthDeg, sun.elevationDeg);
    computeLightViewProj(sceneBounds, sd, false, lightViewProj);
    gl.activeTexture(gl.TEXTURE6);
    gl.bindTexture(gl.TEXTURE_2D, null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, shadowFbo);
    gl.viewport(0, 0, SHADOW_SIZE, SHADOW_SIZE);
    gl.colorMask(false, false, false, false);
    gl.depthMask(true);
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LESS);
    gl.disable(gl.STENCIL_TEST);
    gl.disable(gl.BLEND);
    gl.disable(gl.CULL_FACE);
    gl.clearDepth(1);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    const shadowProg = gpuPrototypes !== null ? instShadow : useFastPath ? fastShadow : idxShadow;
    drawScenePass(shadowProg, lightViewProj, clipEnabled, 1, false, false);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.colorMask(true, true, true, true);
  }
  function renderFrame() {
    if (disposed) return;
    const t0 = performance.now();
    dirty = false;
    if (model.generation() !== uploadedGeneration) {
      uploadGeometry();
    }
    const w = canvas.width;
    const h = canvas.height;
    if (w <= 0 || h <= 0) return;
    const useShadows = effectiveQuality === "presentation" && drawVertexCount > 0;
    if (useShadows) {
      renderShadowPass(sectionBox !== null);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, w, h);
    gl.frontFace(gl.CCW);
    gl.disable(gl.SCISSOR_TEST);
    gl.disable(gl.BLEND);
    gl.disable(gl.DITHER);
    gl.colorMask(true, true, true, true);
    gl.depthMask(true);
    gl.stencilMask(255);
    gl.clearColor(BG_COLOR[0], BG_COLOR[1], BG_COLOR[2], BG_COLOR[3]);
    gl.clearDepth(1);
    gl.clearStencil(0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT | gl.STENCIL_BUFFER_BIT);
    drawSkyPass(w, h);
    if (drawVertexCount > 0) {
      computeViewProj(camera, w, h, false, viewProj);
      if (gpuPrototypes !== null) {
        extractFrustumPlanes(viewProj, frustumPlanes);
      }
      const shaded = gpuPrototypes !== null ? instShaded : useFastPath ? fastShaded : idxShaded;
      const stencil = gpuPrototypes !== null ? instStencil : useFastPath ? fastStencil : idxStencil;
      const opaquePassMode = sceneHasGlass ? 1 : 0;
      if (sectionBox !== null && !isPointInsideBox(camera.eye, sectionBox)) {
        gl.colorMask(false, false, false, false);
        gl.depthMask(true);
        gl.enable(gl.DEPTH_TEST);
        gl.depthFunc(gl.ALWAYS);
        gl.disable(gl.STENCIL_TEST);
        gl.enable(gl.CULL_FACE);
        gl.cullFace(gl.BACK);
        bindBoxProgram(sectionBox);
        gl.drawArrays(gl.TRIANGLES, 0, 36);
        gl.depthMask(false);
        gl.depthFunc(gl.LESS);
        gl.enable(gl.STENCIL_TEST);
        gl.stencilMask(255);
        gl.stencilFunc(gl.ALWAYS, 0, 255);
        gl.stencilOpSeparate(gl.FRONT, gl.KEEP, gl.KEEP, gl.INCR_WRAP);
        gl.stencilOpSeparate(gl.BACK, gl.KEEP, gl.KEEP, gl.DECR_WRAP);
        gl.disable(gl.CULL_FACE);
        drawScenePass(stencil, viewProj, false, 0, false);
        gl.depthMask(true);
        gl.clear(gl.DEPTH_BUFFER_BIT);
        gl.colorMask(true, true, true, true);
        gl.depthFunc(gl.ALWAYS);
        gl.stencilMask(0);
        gl.stencilFunc(gl.NOTEQUAL, 0, 255);
        gl.stencilOp(gl.KEEP, gl.KEEP, gl.KEEP);
        gl.enable(gl.CULL_FACE);
        gl.cullFace(gl.BACK);
        bindBoxProgram(sectionBox);
        gl.drawArrays(gl.TRIANGLES, 0, 36);
        gl.disable(gl.STENCIL_TEST);
        gl.stencilMask(255);
        gl.depthFunc(gl.LESS);
        drawScenePass(shaded, viewProj, true, opaquePassMode, useShadows);
      } else {
        gl.enable(gl.DEPTH_TEST);
        gl.depthFunc(gl.LESS);
        gl.disable(gl.STENCIL_TEST);
        gl.enable(gl.CULL_FACE);
        gl.cullFace(gl.BACK);
        drawScenePass(shaded, viewProj, sectionBox !== null, opaquePassMode, useShadows);
      }
      if (sceneHasGlass) {
        gl.enable(gl.BLEND);
        gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
        gl.depthMask(false);
        gl.disable(gl.CULL_FACE);
        drawScenePass(shaded, viewProj, sectionBox !== null, 2, useShadows);
        gl.depthMask(true);
        gl.disable(gl.BLEND);
      }
    }
    gl.bindVertexArray(null);
    timer.record(performance.now() - t0);
  }
  function scheduleRender() {
    dirty = true;
    if (rafId !== 0 || disposed) return;
    rafId = requestAnimationFrame(() => {
      rafId = 0;
      if (dirty && !disposed) {
        renderFrame();
      }
    });
  }
  function clearRefineTimer() {
    if (refineTimer !== null) {
      clearTimeout(refineTimer);
      refineTimer = null;
    }
  }
  function scheduleRefine() {
    if (requestedQuality !== "presentation") return;
    effectiveQuality = "interactive";
    clearRefineTimer();
    refineTimer = setTimeout(() => {
      refineTimer = null;
      if (!disposed && requestedQuality === "presentation") {
        effectiveQuality = "presentation";
        scheduleRender();
      }
    }, REFINE_DELAY_MS);
  }
  uploadGeometry();
  scheduleRender();
  scheduleRefine();
  return {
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
      scheduleRender();
    },
    setQuality(mode) {
      clearRefineTimer();
      requestedQuality = mode;
      effectiveQuality = mode;
      scheduleRender();
    },
    setSun(azimuthDeg, elevationDeg) {
      sun = { azimuthDeg, elevationDeg };
      scheduleRender();
    },
    setStyle(nextStyle) {
      style = nextStyle;
      scheduleRender();
    },
    setVisibility(mask) {
      if (disposed) return;
      model.setVisibility?.(JSON.stringify(mask));
      if (model.generation() !== uploadedGeneration) {
        uploadGeometry();
      }
      scheduleRender();
    },
    async pick(x, y) {
      if (disposed) return null;
      if (model.generation() !== uploadedGeneration) {
        uploadGeometry();
      }
      const w = canvas.width;
      const h = canvas.height;
      const coords = cssToCanvasPixel(canvas, x, y, true);
      if (!coords || drawVertexCount === 0) return null;
      ensurePickTarget(w, h);
      computeViewProj(camera, w, h, false, viewProj);
      if (gpuPrototypes !== null) {
        extractFrustumPlanes(viewProj, frustumPlanes);
      }
      gl.bindFramebuffer(gl.FRAMEBUFFER, pickFbo);
      gl.viewport(0, 0, w, h);
      gl.disable(gl.SCISSOR_TEST);
      gl.disable(gl.BLEND);
      gl.disable(gl.DITHER);
      gl.disable(gl.STENCIL_TEST);
      gl.disable(gl.CULL_FACE);
      gl.colorMask(true, true, true, true);
      gl.depthMask(true);
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LESS);
      gl.clearColor(0, 0, 0, 0);
      gl.clearDepth(1);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      const pickProg = gpuPrototypes !== null ? instPick : useFastPath ? fastPick : idxPick;
      drawScenePass(pickProg, viewProj, sectionBox !== null, 0, false);
      gl.readPixels(coords[0], coords[1], 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pickPixel);
      gl.bindVertexArray(null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      const id = (pickPixel[0] ?? 0) | (pickPixel[1] ?? 0) << 8 | (pickPixel[2] ?? 0) << 16;
      if (id === 0) return null;
      return model.entityName(id - 1) || null;
    },
    refresh() {
      if (disposed) return;
      if (model.generation() !== uploadedGeneration) {
        uploadGeometry();
      }
      scheduleRender();
    },
    frameStats() {
      return timer.stats();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      clearRefineTimer();
      if (rafId !== 0) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      disposePrototypes();
      gl.deleteBuffer(posBuf);
      gl.deleteBuffer(normBuf);
      gl.deleteBuffer(idxBuf);
      gl.deleteBuffer(triBuf);
      gl.deleteBuffer(triMatBuf);
      gl.deleteBuffer(matBuf);
      gl.deleteBuffer(entFlagsBuf);
      gl.deleteTexture(triTex);
      gl.deleteTexture(triMatTex);
      gl.deleteTexture(matTex);
      gl.deleteTexture(entFlagsTex);
      gl.deleteTexture(posTex);
      gl.deleteTexture(normTex);
      gl.deleteTexture(idxTex);
      gl.deleteTexture(shadowTex);
      gl.deleteFramebuffer(shadowFbo);
      gl.deleteTexture(pickTex);
      gl.deleteRenderbuffer(pickDepth);
      gl.deleteFramebuffer(pickFbo);
      gl.deleteVertexArray(fastVao);
      gl.deleteVertexArray(emptyVao);
      for (const p of [
        fastShaded,
        fastShadow,
        fastStencil,
        fastPick,
        idxShaded,
        idxShadow,
        idxStencil,
        idxPick,
        instShaded,
        instShadow,
        instStencil,
        instPick,
        skyProg,
        boxProg
      ]) {
        gl.deleteProgram(p.program);
      }
    }
  };
}

// src/viewport/webgpu.ts
var UNIFORM_BYTES = 288;
var SHADOW_SIZE2 = 2048;
var READBACK_BYTES_PER_ROW = 256;
var REFINE_DELAY_MS2 = 100;
function alignBytesPerRow(width) {
  return Math.ceil(width * 4 / 256) * 256;
}
function createStorageBuffer(device, view, label) {
  const size = Math.max(16, Math.ceil(view.byteLength / 4) * 4);
  const buffer = device.createBuffer({
    label,
    size,
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST
  });
  if (view.byteLength > 0) {
    device.queue.writeBuffer(buffer, 0, view.buffer, view.byteOffset, view.byteLength);
  }
  return buffer;
}
async function createWebGPUViewport(canvas, model, adapter, useOffscreenPresent = false) {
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
  const device = await adapter.requestDevice();
  const format = useOffscreenPresent ? "rgba8unorm" : navigator.gpu.getPreferredCanvasFormat();
  if (gpuCtx) {
    gpuCtx.configure({ device, format, alphaMode: "opaque" });
  }
  const shaderModule = device.createShaderModule({ label: "openbim-wgsl", code: WGSL_SHADER });
  const shadowBindGroupLayout = device.createBindGroupLayout({
    label: "openbim-shadow-bgl",
    entries: [
      { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
      { binding: 1, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 2, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 3, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 4, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 5, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 6, visibility: GPUShaderStage.FRAGMENT, buffer: { type: "read-only-storage" } },
      { binding: 9, visibility: GPUShaderStage.FRAGMENT, buffer: { type: "read-only-storage" } }
    ]
  });
  const shadowPipelineLayout = device.createPipelineLayout({ bindGroupLayouts: [shadowBindGroupLayout] });
  const mainBindGroupLayout = device.createBindGroupLayout({
    label: "openbim-main-bgl",
    entries: [
      { binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } },
      { binding: 1, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 2, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 3, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 4, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 5, visibility: GPUShaderStage.VERTEX, buffer: { type: "read-only-storage" } },
      { binding: 6, visibility: GPUShaderStage.FRAGMENT, buffer: { type: "read-only-storage" } },
      { binding: 7, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: "depth" } },
      { binding: 8, visibility: GPUShaderStage.FRAGMENT, sampler: { type: "comparison" } },
      { binding: 9, visibility: GPUShaderStage.FRAGMENT, buffer: { type: "read-only-storage" } }
    ]
  });
  const mainPipelineLayout = device.createPipelineLayout({ bindGroupLayouts: [mainBindGroupLayout] });
  const [skyPipeline, interactivePipeline, pickPipeline] = await Promise.all([
    device.createRenderPipelineAsync({
      label: "sky",
      layout: shadowPipelineLayout,
      vertex: { module: shaderModule, entryPoint: "vs_sky" },
      fragment: { module: shaderModule, entryPoint: "fs_sky", targets: [{ format }] },
      primitive: { topology: "triangle-list", cullMode: "none" },
      depthStencil: {
        format: "depth24plus-stencil8",
        depthWriteEnabled: false,
        depthCompare: "always",
        stencilFront: { compare: "always", failOp: "keep", depthFailOp: "keep", passOp: "keep" },
        stencilBack: { compare: "always", failOp: "keep", depthFailOp: "keep", passOp: "keep" },
        stencilReadMask: 0,
        stencilWriteMask: 0
      }
    }),
    device.createRenderPipelineAsync({
      label: "interactive",
      layout: shadowPipelineLayout,
      vertex: { module: shaderModule, entryPoint: "vs_main" },
      fragment: { module: shaderModule, entryPoint: "fs_interactive", targets: [{ format }] },
      primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
      depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "less" }
    }),
    device.createRenderPipelineAsync({
      label: "pick",
      layout: shadowPipelineLayout,
      vertex: { module: shaderModule, entryPoint: "vs_main" },
      fragment: { module: shaderModule, entryPoint: "fs_pick", targets: [{ format: "rgba8unorm" }] },
      primitive: { topology: "triangle-list", cullMode: "none", frontFace: "ccw" },
      depthStencil: { format: "depth24plus", depthWriteEnabled: true, depthCompare: "less" }
    })
  ]);
  let shadowPipeline = null;
  let shadedPipeline = null;
  let glassPipeline = null;
  let boxDepthPipeline = null;
  let stencilCountPipeline = null;
  let boxCapPipeline = null;
  function getShadowPipeline() {
    if (!shadowPipeline) {
      shadowPipeline = device.createRenderPipeline({
        label: "shadow",
        layout: shadowPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_shadow" },
        fragment: { module: shaderModule, entryPoint: "fs_shadow", targets: [] },
        primitive: { topology: "triangle-list", cullMode: "none", frontFace: "ccw" },
        depthStencil: { format: "depth32float", depthWriteEnabled: true, depthCompare: "less" }
      });
    }
    return shadowPipeline;
  }
  function getShadedPipeline() {
    if (!shadedPipeline) {
      shadedPipeline = device.createRenderPipeline({
        label: "shaded",
        layout: mainPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_main" },
        fragment: { module: shaderModule, entryPoint: "fs_shaded", targets: [{ format }] },
        primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
        depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "less" }
      });
    }
    return shadedPipeline;
  }
  function getGlassPipeline() {
    if (!glassPipeline) {
      glassPipeline = device.createRenderPipeline({
        label: "glass",
        layout: mainPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_main" },
        fragment: {
          module: shaderModule,
          entryPoint: "fs_shaded",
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
        primitive: { topology: "triangle-list", cullMode: "none", frontFace: "ccw" },
        depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: false, depthCompare: "less" }
      });
    }
    return glassPipeline;
  }
  function getBoxPipelines() {
    if (!boxDepthPipeline) {
      boxDepthPipeline = device.createRenderPipeline({
        label: "box-depth",
        layout: shadowPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_box" },
        fragment: { module: shaderModule, entryPoint: "fs_empty", targets: [{ format, writeMask: 0 }] },
        primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
        depthStencil: { format: "depth24plus-stencil8", depthWriteEnabled: true, depthCompare: "always" }
      });
      stencilCountPipeline = device.createRenderPipeline({
        label: "stencil-count",
        layout: shadowPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_main" },
        fragment: { module: shaderModule, entryPoint: "fs_empty", targets: [{ format, writeMask: 0 }] },
        primitive: { topology: "triangle-list", cullMode: "none", frontFace: "ccw" },
        depthStencil: {
          format: "depth24plus-stencil8",
          depthWriteEnabled: false,
          depthCompare: "less",
          stencilFront: { compare: "always", failOp: "keep", depthFailOp: "keep", passOp: "increment-wrap" },
          stencilBack: { compare: "always", failOp: "keep", depthFailOp: "keep", passOp: "decrement-wrap" },
          stencilReadMask: 255,
          stencilWriteMask: 255
        }
      });
      boxCapPipeline = device.createRenderPipeline({
        label: "box-cap",
        layout: shadowPipelineLayout,
        vertex: { module: shaderModule, entryPoint: "vs_box" },
        fragment: { module: shaderModule, entryPoint: "fs_box", targets: [{ format }] },
        primitive: { topology: "triangle-list", cullMode: "back", frontFace: "ccw" },
        depthStencil: {
          format: "depth24plus-stencil8",
          depthWriteEnabled: true,
          depthCompare: "always",
          stencilFront: { compare: "not-equal", failOp: "keep", depthFailOp: "keep", passOp: "keep" },
          stencilBack: { compare: "not-equal", failOp: "keep", depthFailOp: "keep", passOp: "keep" },
          stencilReadMask: 255,
          stencilWriteMask: 0
        }
      });
    }
    return { depth: boxDepthPipeline, stencil: stencilCountPipeline, cap: boxCapPipeline };
  }
  const shadowTex = device.createTexture({
    label: "openbim-shadow-map",
    size: [SHADOW_SIZE2, SHADOW_SIZE2],
    format: "depth32float",
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING
  });
  const shadowTexView = shadowTex.createView();
  const shadowSampler = device.createSampler({
    label: "openbim-shadow-sampler",
    compare: "less-equal",
    magFilter: "linear",
    minFilter: "linear"
  });
  const opaqueUniformBuffer = device.createBuffer({
    label: "openbim-uniforms-opaque",
    size: UNIFORM_BYTES,
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST
  });
  const glassUniformBuffer = device.createBuffer({
    label: "openbim-uniforms-glass",
    size: UNIFORM_BYTES,
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST
  });
  const uniformData = new Float32Array(UNIFORM_BYTES / 4);
  const viewProjView = uniformData.subarray(0, 16);
  const lightViewProjView = uniformData.subarray(16, 32);
  const pickReadbackBuffer = device.createBuffer({
    label: "openbim-pick-readback",
    size: READBACK_BYTES_PER_ROW,
    usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ
  });
  let posBuf = null;
  let normBuf = null;
  let idxBuf = null;
  let triBuf = null;
  let triMatBuf = null;
  let matBuf = null;
  let entFlagsBuf = null;
  let shadowBindGroup = null;
  let opaqueBindGroup = null;
  let glassBindGroup = null;
  let drawVertexCount = 0;
  let matCount = 1;
  let hasTriMat = 0;
  let hasSiteTerrain = false;
  let terrainFade = [0, 0, 0, 0];
  let sceneHasGlass = false;
  let uploadedGeneration = -1;
  let sceneBounds = computeSceneBounds(new Float32Array(0));
  let dsTex = null;
  let dsW = 0;
  let dsH = 0;
  let presentTex = null;
  let presentReadback = null;
  let presentBytesPerRow = 0;
  let presentPixels = null;
  let presentW = 0;
  let presentH = 0;
  let pickTex = null;
  let pickDepthTex = null;
  let pickW = 0;
  let pickH = 0;
  let camera = defaultCamera();
  let sun = defaultSun();
  let style = "realistic";
  let requestedQuality = "presentation";
  let effectiveQuality = "interactive";
  let sectionBox = null;
  const timer = new FrameTimer();
  let dirty = true;
  let rafId = 0;
  let refineTimer = null;
  let presenting = false;
  let disposed = false;
  let pickChain = Promise.resolve();
  function destroyGeometryBuffers() {
    posBuf?.destroy();
    normBuf?.destroy();
    idxBuf?.destroy();
    triBuf?.destroy();
    triMatBuf?.destroy();
    matBuf?.destroy();
    entFlagsBuf?.destroy();
    posBuf = normBuf = idxBuf = triBuf = triMatBuf = matBuf = entFlagsBuf = null;
    shadowBindGroup = opaqueBindGroup = glassBindGroup = null;
  }
  function uploadGeometry() {
    destroyGeometryBuffers();
    const positions = model.positions();
    const normals = model.normals();
    const indices = model.indices();
    const triEntity = model.triangleEntity();
    const triMaterial = model.triangleMaterial?.();
    const rawMats = model.materials?.();
    const rawFlags = model.entityFlags?.();
    const mats = rawMats && rawMats.length >= MATERIAL_STRIDE ? rawMats : DEFAULT_MATERIAL_DATA;
    matCount = Math.max(1, Math.floor(mats.length / MATERIAL_STRIDE));
    sceneHasGlass = hasTransmissiveMaterial(mats);
    hasTriMat = triMaterial && triMaterial.length > 0 ? 1 : 0;
    const tf = computeTerrainFade(positions, indices, triEntity, rawFlags);
    hasSiteTerrain = tf.hasSite;
    terrainFade = tf.fade;
    sceneBounds = computeSceneBounds(positions);
    posBuf = createStorageBuffer(device, positions, "positions");
    normBuf = createStorageBuffer(device, normals, "normals");
    idxBuf = createStorageBuffer(device, indices, "indices");
    triBuf = createStorageBuffer(device, triEntity, "triEntity");
    triMatBuf = createStorageBuffer(
      device,
      triMaterial && triMaterial.length > 0 ? triMaterial : new Uint32Array(1),
      "triMaterial"
    );
    matBuf = createStorageBuffer(device, mats, "materials");
    entFlagsBuf = createStorageBuffer(
      device,
      rawFlags && rawFlags.length > 0 ? rawFlags : new Uint32Array(1),
      "entityFlags"
    );
    shadowBindGroup = device.createBindGroup({
      layout: shadowBindGroupLayout,
      entries: [
        { binding: 0, resource: { buffer: opaqueUniformBuffer } },
        { binding: 1, resource: { buffer: posBuf } },
        { binding: 2, resource: { buffer: normBuf } },
        { binding: 3, resource: { buffer: idxBuf } },
        { binding: 4, resource: { buffer: triBuf } },
        { binding: 5, resource: { buffer: triMatBuf } },
        { binding: 6, resource: { buffer: matBuf } },
        { binding: 9, resource: { buffer: entFlagsBuf } }
      ]
    });
    opaqueBindGroup = device.createBindGroup({
      layout: mainBindGroupLayout,
      entries: [
        { binding: 0, resource: { buffer: opaqueUniformBuffer } },
        { binding: 1, resource: { buffer: posBuf } },
        { binding: 2, resource: { buffer: normBuf } },
        { binding: 3, resource: { buffer: idxBuf } },
        { binding: 4, resource: { buffer: triBuf } },
        { binding: 5, resource: { buffer: triMatBuf } },
        { binding: 6, resource: { buffer: matBuf } },
        { binding: 7, resource: shadowTexView },
        { binding: 8, resource: shadowSampler },
        { binding: 9, resource: { buffer: entFlagsBuf } }
      ]
    });
    glassBindGroup = device.createBindGroup({
      layout: mainBindGroupLayout,
      entries: [
        { binding: 0, resource: { buffer: glassUniformBuffer } },
        { binding: 1, resource: { buffer: posBuf } },
        { binding: 2, resource: { buffer: normBuf } },
        { binding: 3, resource: { buffer: idxBuf } },
        { binding: 4, resource: { buffer: triBuf } },
        { binding: 5, resource: { buffer: triMatBuf } },
        { binding: 6, resource: { buffer: matBuf } },
        { binding: 7, resource: shadowTexView },
        { binding: 8, resource: shadowSampler },
        { binding: 9, resource: { buffer: entFlagsBuf } }
      ]
    });
    drawVertexCount = Math.min(triEntity.length * 3, indices.length);
    uploadedGeneration = model.generation();
  }
  function ensureDepthStencil(w, h) {
    if (dsTex && dsW === w && dsH === h) return dsTex;
    dsTex?.destroy();
    dsW = w;
    dsH = h;
    dsTex = device.createTexture({
      size: [w, h],
      format: "depth24plus-stencil8",
      usage: GPUTextureUsage.RENDER_ATTACHMENT
    });
    return dsTex;
  }
  function ensurePresentTargets(w, h) {
    if (presentTex && presentReadback && presentPixels && presentW === w && presentH === h) {
      return {
        texture: presentTex,
        readback: presentReadback,
        bytesPerRow: presentBytesPerRow,
        pixels: presentPixels
      };
    }
    presentTex?.destroy();
    presentReadback?.destroy();
    presentW = w;
    presentH = h;
    presentBytesPerRow = alignBytesPerRow(w);
    presentTex = device.createTexture({
      size: [w, h],
      format: "rgba8unorm",
      usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC
    });
    presentReadback = device.createBuffer({
      size: presentBytesPerRow * h,
      usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ
    });
    presentPixels = new Uint8ClampedArray(new ArrayBuffer(w * h * 4));
    return {
      texture: presentTex,
      readback: presentReadback,
      bytesPerRow: presentBytesPerRow,
      pixels: presentPixels
    };
  }
  function ensurePickTargets(w, h) {
    if (pickTex && pickDepthTex && pickW === w && pickH === h) {
      return { color: pickTex, depth: pickDepthTex };
    }
    pickTex?.destroy();
    pickDepthTex?.destroy();
    pickW = w;
    pickH = h;
    pickTex = device.createTexture({
      size: [w, h],
      format: "rgba8unorm",
      usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC
    });
    pickDepthTex = device.createTexture({
      size: [w, h],
      format: "depth24plus",
      usage: GPUTextureUsage.RENDER_ATTACHMENT
    });
    return { color: pickTex, depth: pickDepthTex };
  }
  function writeUniforms(w, h, useShadows) {
    computeViewProj(camera, w, h, true, viewProjView);
    const sd = sunDirection(sun.azimuthDeg, sun.elevationDeg);
    computeLightViewProj(sceneBounds, sd, true, lightViewProjView);
    const basis = computeCameraBasis(camera, w, h);
    const cap = capColorForStyle(style);
    if (sectionBox !== null) {
      uniformData[32] = sectionBox.min[0];
      uniformData[33] = sectionBox.min[1];
      uniformData[34] = sectionBox.min[2];
      uniformData[35] = 1;
      uniformData[36] = sectionBox.max[0];
      uniformData[37] = sectionBox.max[1];
      uniformData[38] = sectionBox.max[2];
      uniformData[39] = matCount;
    } else {
      uniformData[32] = 0;
      uniformData[33] = 0;
      uniformData[34] = 0;
      uniformData[35] = 0;
      uniformData[36] = 0;
      uniformData[37] = 0;
      uniformData[38] = 0;
      uniformData[39] = matCount;
    }
    uniformData[40] = cap[0];
    uniformData[41] = cap[1];
    uniformData[42] = cap[2];
    uniformData[43] = cap[3];
    uniformData[44] = camera.eye[0];
    uniformData[45] = camera.eye[1];
    uniformData[46] = camera.eye[2];
    uniformData[47] = sceneHasGlass ? 1 : 0;
    uniformData[48] = sd[0];
    uniformData[49] = sd[1];
    uniformData[50] = sd[2];
    uniformData[51] = useShadows ? 1 : 0;
    uniformData[52] = styleToCode(style);
    uniformData[53] = effectiveQuality === "presentation" ? 1 : 0;
    uniformData[54] = hasTriMat;
    uniformData[55] = hasSiteTerrain ? 1 : 0;
    uniformData[56] = basis.fwd[0];
    uniformData[57] = basis.fwd[1];
    uniformData[58] = basis.fwd[2];
    uniformData[59] = basis.tanHalfFov;
    uniformData[60] = basis.right[0];
    uniformData[61] = basis.right[1];
    uniformData[62] = basis.right[2];
    uniformData[63] = basis.aspect;
    uniformData[64] = basis.up[0];
    uniformData[65] = basis.up[1];
    uniformData[66] = basis.up[2];
    uniformData[67] = 0;
    uniformData[68] = terrainFade[0];
    uniformData[69] = terrainFade[1];
    uniformData[70] = terrainFade[2];
    uniformData[71] = terrainFade[3];
    device.queue.writeBuffer(opaqueUniformBuffer, 0, uniformData.buffer, uniformData.byteOffset, UNIFORM_BYTES);
    if (sceneHasGlass) {
      uniformData[47] = 2;
      device.queue.writeBuffer(glassUniformBuffer, 0, uniformData.buffer, uniformData.byteOffset, UNIFORM_BYTES);
    }
  }
  function encodeScene(encoder, colorView, dsView, useShadows) {
    const clearValue = { r: BG_COLOR[0], g: BG_COLOR[1], b: BG_COLOR[2], a: BG_COLOR[3] };
    if (drawVertexCount === 0 || !opaqueBindGroup || !shadowBindGroup) {
      const pass2 = encoder.beginRenderPass({
        colorAttachments: [{ view: colorView, clearValue, loadOp: "clear", storeOp: "store" }],
        depthStencilAttachment: {
          view: dsView,
          depthClearValue: 1,
          depthLoadOp: "clear",
          depthStoreOp: "discard",
          stencilClearValue: 0,
          stencilLoadOp: "clear",
          stencilStoreOp: "discard"
        }
      });
      if (shadowBindGroup) {
        pass2.setBindGroup(0, shadowBindGroup);
        pass2.setPipeline(skyPipeline);
        pass2.draw(3);
      }
      pass2.end();
      return;
    }
    if (useShadows) {
      const shadowPass = encoder.beginRenderPass({
        colorAttachments: [],
        depthStencilAttachment: {
          view: shadowTexView,
          depthClearValue: 1,
          depthLoadOp: "clear",
          depthStoreOp: "store"
        }
      });
      shadowPass.setBindGroup(0, shadowBindGroup);
      shadowPass.setPipeline(getShadowPipeline());
      shadowPass.draw(drawVertexCount);
      shadowPass.end();
    }
    const activeBindGroup = useShadows ? opaqueBindGroup : shadowBindGroup;
    const activeOpaquePipeline = useShadows ? getShadedPipeline() : interactivePipeline;
    if (sectionBox !== null && !isPointInsideBox(camera.eye, sectionBox)) {
      const box = getBoxPipelines();
      const stencilPass = encoder.beginRenderPass({
        colorAttachments: [{ view: colorView, clearValue, loadOp: "clear", storeOp: "store" }],
        depthStencilAttachment: {
          view: dsView,
          depthClearValue: 1,
          depthLoadOp: "clear",
          depthStoreOp: "store",
          stencilClearValue: 0,
          stencilLoadOp: "clear",
          stencilStoreOp: "store"
        }
      });
      stencilPass.setBindGroup(0, shadowBindGroup);
      stencilPass.setPipeline(box.depth);
      stencilPass.draw(36);
      stencilPass.setPipeline(box.stencil);
      stencilPass.draw(drawVertexCount);
      stencilPass.end();
      const mainPass = encoder.beginRenderPass({
        colorAttachments: [{ view: colorView, loadOp: "load", storeOp: "store" }],
        depthStencilAttachment: {
          view: dsView,
          depthClearValue: 1,
          depthLoadOp: "clear",
          depthStoreOp: "discard",
          stencilLoadOp: "load",
          stencilStoreOp: "discard"
        }
      });
      mainPass.setBindGroup(0, shadowBindGroup);
      mainPass.setPipeline(skyPipeline);
      mainPass.draw(3);
      mainPass.setStencilReference(0);
      mainPass.setPipeline(box.cap);
      mainPass.draw(36);
      mainPass.setBindGroup(0, activeBindGroup);
      mainPass.setPipeline(activeOpaquePipeline);
      mainPass.draw(drawVertexCount);
      if (sceneHasGlass && glassBindGroup) {
        mainPass.setBindGroup(0, glassBindGroup);
        mainPass.setPipeline(getGlassPipeline());
        mainPass.draw(drawVertexCount);
      }
      mainPass.end();
      return;
    }
    const pass = encoder.beginRenderPass({
      colorAttachments: [{ view: colorView, clearValue, loadOp: "clear", storeOp: "store" }],
      depthStencilAttachment: {
        view: dsView,
        depthClearValue: 1,
        depthLoadOp: "clear",
        depthStoreOp: "discard",
        stencilClearValue: 0,
        stencilLoadOp: "clear",
        stencilStoreOp: "discard"
      }
    });
    pass.setBindGroup(0, shadowBindGroup);
    pass.setPipeline(skyPipeline);
    pass.draw(3);
    pass.setBindGroup(0, activeBindGroup);
    pass.setPipeline(activeOpaquePipeline);
    pass.draw(drawVertexCount);
    if (sceneHasGlass && glassBindGroup) {
      pass.setBindGroup(0, glassBindGroup);
      pass.setPipeline(getGlassPipeline());
      pass.draw(drawVertexCount);
    }
    pass.end();
  }
  function renderFrame() {
    if (disposed) return;
    if (useOffscreenPresent && presenting) {
      return;
    }
    const t0 = performance.now();
    dirty = false;
    if (model.generation() !== uploadedGeneration) {
      uploadGeometry();
    }
    const w = canvas.width;
    const h = canvas.height;
    if (w <= 0 || h <= 0) return;
    const useShadows = effectiveQuality === "presentation" && drawVertexCount > 0;
    const dsView = ensureDepthStencil(w, h).createView();
    writeUniforms(w, h, useShadows);
    if (gpuCtx) {
      const colorView = gpuCtx.getCurrentTexture().createView();
      const encoder2 = device.createCommandEncoder();
      encodeScene(encoder2, colorView, dsView, useShadows);
      device.queue.submit([encoder2.finish()]);
      timer.record(performance.now() - t0);
      return;
    }
    presenting = true;
    const target = ensurePresentTargets(w, h);
    const encoder = device.createCommandEncoder();
    encodeScene(encoder, target.texture.createView(), dsView, useShadows);
    encoder.copyTextureToBuffer(
      { texture: target.texture },
      { buffer: target.readback, bytesPerRow: target.bytesPerRow },
      { width: w, height: h }
    );
    device.queue.submit([encoder.finish()]);
    const rowBytes = w * 4;
    void target.readback.mapAsync(GPUMapMode.READ).then(() => {
      if (disposed) return;
      const mapped = new Uint8Array(target.readback.getMappedRange());
      for (let y = 0; y < h; y++) {
        const srcStart = y * target.bytesPerRow;
        target.pixels.set(mapped.subarray(srcStart, srcStart + rowBytes), y * rowBytes);
      }
      target.readback.unmap();
      ctx2d.putImageData(new ImageData(target.pixels, w, h), 0, 0);
      timer.record(performance.now() - t0);
    }).catch(() => {
    }).finally(() => {
      presenting = false;
      if (dirty && !disposed) {
        scheduleRender();
      }
    });
  }
  function scheduleRender() {
    dirty = true;
    if (rafId !== 0 || disposed) return;
    rafId = requestAnimationFrame(() => {
      rafId = 0;
      if (dirty && !disposed) {
        renderFrame();
      }
    });
  }
  function clearRefineTimer() {
    if (refineTimer !== null) {
      clearTimeout(refineTimer);
      refineTimer = null;
    }
  }
  function scheduleRefine() {
    if (requestedQuality !== "presentation") return;
    effectiveQuality = "interactive";
    clearRefineTimer();
    refineTimer = setTimeout(() => {
      refineTimer = null;
      if (!disposed && requestedQuality === "presentation") {
        effectiveQuality = "presentation";
        scheduleRender();
      }
    }, REFINE_DELAY_MS2);
  }
  async function doPick(x, y) {
    if (disposed) return null;
    if (model.generation() !== uploadedGeneration) {
      uploadGeometry();
    }
    const w = canvas.width;
    const h = canvas.height;
    const coords = cssToCanvasPixel(canvas, x, y, false);
    if (!coords || drawVertexCount === 0 || !shadowBindGroup) return null;
    const targets = ensurePickTargets(w, h);
    writeUniforms(w, h, false);
    const encoder = device.createCommandEncoder();
    const pass = encoder.beginRenderPass({
      colorAttachments: [
        {
          view: targets.color.createView(),
          clearValue: { r: 0, g: 0, b: 0, a: 0 },
          loadOp: "clear",
          storeOp: "store"
        }
      ],
      depthStencilAttachment: {
        view: targets.depth.createView(),
        depthClearValue: 1,
        depthLoadOp: "clear",
        depthStoreOp: "discard"
      }
    });
    pass.setBindGroup(0, shadowBindGroup);
    pass.setPipeline(pickPipeline);
    pass.draw(drawVertexCount);
    pass.end();
    encoder.copyTextureToBuffer(
      { texture: targets.color, origin: { x: coords[0], y: coords[1] } },
      { buffer: pickReadbackBuffer, bytesPerRow: READBACK_BYTES_PER_ROW },
      { width: 1, height: 1 }
    );
    device.queue.submit([encoder.finish()]);
    await pickReadbackBuffer.mapAsync(GPUMapMode.READ);
    const bytes = new Uint8Array(pickReadbackBuffer.getMappedRange(0, 4));
    const id = (bytes[0] ?? 0) | (bytes[1] ?? 0) << 8 | (bytes[2] ?? 0) << 16;
    pickReadbackBuffer.unmap();
    if (id === 0) return null;
    return model.entityName(id - 1) || null;
  }
  uploadGeometry();
  scheduleRender();
  scheduleRefine();
  return {
    backend: "webgpu",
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
      scheduleRender();
    },
    setQuality(mode) {
      clearRefineTimer();
      requestedQuality = mode;
      effectiveQuality = mode;
      scheduleRender();
    },
    setSun(azimuthDeg, elevationDeg) {
      sun = { azimuthDeg, elevationDeg };
      scheduleRender();
    },
    setStyle(nextStyle) {
      style = nextStyle;
      scheduleRender();
    },
    setVisibility(mask) {
      if (disposed) return;
      model.setVisibility?.(JSON.stringify(mask));
      if (model.generation() !== uploadedGeneration) {
        uploadGeometry();
      }
      scheduleRender();
    },
    pick(x, y) {
      const next = pickChain.then(() => doPick(x, y));
      pickChain = next.catch(() => void 0);
      return next;
    },
    refresh() {
      if (disposed) return;
      if (model.generation() !== uploadedGeneration) {
        uploadGeometry();
      }
      scheduleRender();
    },
    frameStats() {
      return timer.stats();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      clearRefineTimer();
      if (rafId !== 0) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      destroyGeometryBuffers();
      shadowTex.destroy();
      dsTex?.destroy();
      presentTex?.destroy();
      presentReadback?.destroy();
      pickTex?.destroy();
      pickDepthTex?.destroy();
      opaqueUniformBuffer.destroy();
      glassUniformBuffer.destroy();
      pickReadbackBuffer.destroy();
      device.destroy();
    }
  };
}

// src/viewport/three.ts
function mountThree(model, THREE) {
  const group = new THREE.Group();
  const positions = model.positions();
  const normals = model.normals();
  const indices = model.indices();
  if (positions.length === 0 || indices.length === 0) {
    return group;
  }
  const geometry = new THREE.BufferGeometry();
  geometry.setAttribute("position", new THREE.BufferAttribute(positions, 3));
  geometry.setAttribute("normal", new THREE.BufferAttribute(normals, 3));
  geometry.setIndex(new THREE.BufferAttribute(indices, 1));
  const matTable = model.materials?.();
  const triMat = model.triangleMaterial?.();
  const matCount = matTable ? Math.floor(matTable.length / MATERIAL_STRIDE) : 0;
  if (matCount > 0 && matTable && triMat && triMat.length > 0) {
    const materials = [];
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
    const triCount = Math.min(triMat.length, Math.floor(indices.length / 3));
    if (triCount > 0) {
      let runStart = 0;
      let curMat = Math.min(triMat[0] ?? 0, matCount - 1);
      for (let t = 1; t < triCount; t++) {
        const m = Math.min(triMat[t] ?? 0, matCount - 1);
        if (m !== curMat) {
          geometry.addGroup(runStart * 3, (t - runStart) * 3, curMat);
          runStart = t;
          curMat = m;
        }
      }
      geometry.addGroup(runStart * 3, (triCount - runStart) * 3, curMat);
    }
    const mesh = new THREE.Mesh(geometry, materials.length === 1 ? materials[0] : materials);
    mesh.name = "openbim-model";
    mesh.frustumCulled = false;
    group.add(mesh);
  } else {
    const material = new THREE.MeshStandardMaterial({
      color: 9213606,
      roughness: 0.78,
      metalness: 0.05
    });
    const mesh = new THREE.Mesh(geometry, material);
    mesh.name = "openbim-model";
    mesh.frustumCulled = false;
    group.add(mesh);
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
    return createWebGL2Viewport(canvas, model);
  }
  if (requested === "webgpu") {
    const adapter2 = await tryRequestAdapter();
    if (!adapter2) {
      throw new Error("WebGPU adapter unavailable");
    }
    return createWebGPUViewport(canvas, model, adapter2, isSoftwareAdapter(adapter2));
  }
  const adapter = await tryRequestAdapter();
  if (adapter && !isSoftwareAdapter(adapter)) {
    try {
      return await createWebGPUViewport(canvas, model, adapter, false);
    } catch {
    }
  }
  return createWebGL2Viewport(canvas, model);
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
  DARK_VECTOR_THEME,
  LIGHT_VECTOR_THEME,
  createSheetView,
  createViewport,
  isVectorDrawingJson,
  mountThree,
  parseVectorDrawing,
  renderVectorDrawing
};
