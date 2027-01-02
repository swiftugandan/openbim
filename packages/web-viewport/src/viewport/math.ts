import type { CameraState, FrameStats, RenderStyle, SceneBounds, SectionBox, SunState, Vec3 } from "../types";

export const BG_COLOR: readonly [number, number, number, number] = [0.92, 0.94, 0.97, 1.0];
/** Neutral architectural slate-grey cap color (no forced terracotta on neutral cut solids). */
export const CAP_COLOR: readonly [number, number, number, number] = [0.38, 0.40, 0.43, 1.0];

/** Number of f32 scalars per packed material entry (3 × vec4<f32>, 48 B, spec/web.md). */
export const MATERIAL_STRIDE = 12;

/**
 * Fallback 12-float packed PBR material:
 * [r, g, b, a, roughness, metallic, transmission, hatch, texture_id, texture_scale, 0, 0].
 */
export const DEFAULT_MATERIAL_DATA = new Float32Array([
  0.65, 0.68, 0.72, 1.0,
  0.78, 0.05, 0.0, 0.0,
  0.0, 1.0, 0.0, 0.0,
]);

/** Style-aware section-box cap tint matching native wgpu neutral fallbacks without forcing terracotta. */
export function capColorForStyle(style: RenderStyle): readonly [number, number, number, number] {
  if (style === "clay") return [0.50, 0.46, 0.42, 1.0];
  if (style === "technical") return [0.22, 0.25, 0.30, 1.0];
  return CAP_COLOR;
}

export interface CameraBasis {
  readonly fwd: [number, number, number];
  readonly right: [number, number, number];
  readonly up: [number, number, number];
  readonly tanHalfFov: number;
  readonly aspect: number;
}

/** Computes orthonormal world-space camera basis vectors matching `computeViewProj` (up = +z). */
export function computeCameraBasis(camera: CameraState, width: number, height: number): CameraBasis {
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
    aspect,
  };
}

export interface TerrainFadeInfo {
  readonly hasSite: boolean;
  /** [centerX, centerY, innerRadius, outerRadius] (outer <= inner disables fade). */
  readonly fade: readonly [number, number, number, number];
}

/**
 * Computes radial Site terrain horizon fade parameters matching `crates/bim-render/src/gpu.rs`
 * from entity flag bit 0 (`Site`).
 */
export function computeTerrainFade(
  positions: Float32Array,
  indices: Uint32Array,
  triEntity: Uint32Array,
  entityFlags: Uint32Array | undefined,
): TerrainFadeInfo {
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
  if (minHalf >= 2.0) {
    return { hasSite: true, fade: [cx, cy, minHalf * 0.62, minHalf * 0.99] };
  }
  return { hasSite: true, fade: [0, 0, 0, 0] };
}

export function defaultCamera(): CameraState {
  return {
    eye: [10, -10, 8],
    target: [0, 0, 1.5],
    fovY: 0.8,
  };
}

export function defaultSun(): SunState {
  return { azimuthDeg: 35, elevationDeg: 45 };
}

export function styleToCode(style: RenderStyle): number {
  if (style === "clay") return 1;
  if (style === "technical") return 2;
  return 0;
}

/** Converts (azimuthDeg clockwise from +Y North, elevationDeg above XY horizon) to a unit vector toward the sun. */
export function sunDirection(azimuthDeg: number, elevationDeg: number): [number, number, number] {
  const az = (azimuthDeg * Math.PI) / 180;
  const el = (Math.max(5, Math.min(89, elevationDeg)) * Math.PI) / 180;
  const cosEl = Math.cos(el);
  return [cosEl * Math.sin(az), cosEl * Math.cos(az), Math.sin(el)];
}

export function computeSceneBounds(positions: Float32Array): SceneBounds {
  if (positions.length < 3) {
    return { minX: -5, minY: -5, minZ: 0, maxX: 5, maxY: 5, maxZ: 5, cx: 0, cy: 0, cz: 2.5, radius: 10 };
  }
  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  for (let i = 0; i + 2 < positions.length; i += 3) {
    const x = positions[i]!;
    const y = positions[i + 1]!;
    const z = positions[i + 2]!;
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
  const radius = Math.max(2.0, Math.hypot(maxX - minX, maxY - minY, maxZ - minZ) * 0.55);
  return { minX, minY, minZ, maxX, maxY, maxZ, cx, cy, cz, radius };
}

/**
 * Orthographic directional-light view-projection matrix covering the scene bounding sphere.
 * `zeroToOne` selects WebGPU NDC depth [0, 1] instead of WebGL2 [-1, 1].
 */
export function computeLightViewProj(
  bounds: SceneBounds,
  sunDir: readonly [number, number, number],
  zeroToOne: boolean,
  out: Float32Array,
): Float32Array {
  const r = bounds.radius;
  const ex = bounds.cx + sunDir[0] * r * 2.2;
  const ey = bounds.cy + sunDir[1] * r * 2.2;
  const ez = bounds.cz + sunDir[2] * r * 2.2;

  // Forward points from light eye toward scene center (-sunDir).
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

  // Column-major P_ortho * V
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

/** Returns true if any material in the packed 12-float PBR table has transmission > 0.05 or alpha < 0.98. */
export function hasTransmissiveMaterial(materials: Float32Array): boolean {
  for (let i = 0; i + (MATERIAL_STRIDE - 1) < materials.length; i += MATERIAL_STRIDE) {
    if ((materials[i + 6] ?? 0) > 0.05 || (materials[i + 3] ?? 1) < 0.98) {
      return true;
    }
  }
  return false;
}

export function normalizeSectionBox(min: Vec3, max: Vec3 | null): SectionBox | null {
  if (max === null) return null;
  return {
    min: [Math.min(min[0], max[0]), Math.min(min[1], max[1]), Math.min(min[2], max[2])],
    max: [Math.max(min[0], max[0]), Math.max(min[1], max[1]), Math.max(min[2], max[2])],
  };
}

export function isPointInsideBox(p: Vec3, box: SectionBox, eps = 1e-4): boolean {
  return (
    p[0] >= box.min[0] - eps &&
    p[0] <= box.max[0] + eps &&
    p[1] >= box.min[1] - eps &&
    p[1] <= box.max[1] + eps &&
    p[2] >= box.min[2] - eps &&
    p[2] <= box.max[2] + eps
  );
}

/**
 * Right-handed perspective view-projection matrix (up = +z, vertical fovY in radians).
 * `zeroToOne` selects WebGPU NDC depth [0, 1] instead of WebGL2 [-1, 1].
 */
export function computeViewProj(
  camera: CameraState,
  width: number,
  height: number,
  zeroToOne: boolean,
  out: Float32Array,
): Float32Array {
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

  // Fallback up hint when viewing almost straight along +/-z.
  const useYUp = Math.abs(fz) > 0.9999;
  const upx = 0;
  const upy = useYUp ? 1 : 0;
  const upz = useYUp ? 0 : 1;

  // r = normalize(f x up)
  let rx = fy * upz - fz * upy;
  let ry = fz * upx - fx * upz;
  let rz = fx * upy - fy * upx;
  const rLen = Math.hypot(rx, ry, rz) || 1;
  rx /= rLen;
  ry /= rLen;
  rz /= rLen;

  // u = r x f
  const ux = ry * fz - rz * fy;
  const uy = rz * fx - rx * fz;
  const uz = rx * fy - ry * fx;

  const aspect = height > 0 ? width / height : 1;
  const clampedFov = Math.max(1e-4, Math.min(Math.PI - 1e-4, fovY));
  const pY = 1 / Math.tan(clampedFov * 0.5);
  const pX = pY / aspect;

  const near = Math.min(0.5, Math.max(0.05, dist * 0.01));
  const far = Math.max(2000, dist * 100);

  const tx = -(rx * eye[0] + ry * eye[1] + rz * eye[2]);
  const ty = -(ux * eye[0] + uy * eye[1] + uz * eye[2]);
  const tz = fx * eye[0] + fy * eye[1] + fz * eye[2];

  const a = zeroToOne ? -far / (far - near) : -(far + near) / (far - near);
  const b = zeroToOne ? -(far * near) / (far - near) : -(2 * far * near) / (far - near);

  // Column-major product P * V.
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

export function cssToCanvasPixel(
  canvas: HTMLCanvasElement,
  cssX: number,
  cssY: number,
  flipY: boolean,
): [number, number] | null {
  const w = canvas.width;
  const h = canvas.height;
  if (w <= 0 || h <= 0) return null;
  const rect = canvas.getBoundingClientRect();
  const cw = rect.width > 0 ? rect.width : w;
  const ch = rect.height > 0 ? rect.height : h;
  const px = Math.floor((cssX / cw) * w);
  const pyTop = Math.floor((cssY / ch) * h);
  if (px < 0 || px >= w || pyTop < 0 || pyTop >= h) return null;
  return [px, flipY ? h - 1 - pyTop : pyTop];
}

export function isIdentityIndices(indices: Uint32Array, vertexCount: number): boolean {
  if (indices.length !== vertexCount) return false;
  for (let i = 0; i < indices.length; i++) {
    if (indices[i] !== i) return false;
  }
  return true;
}

export class FrameTimer {
  private readonly samples: Float64Array;
  private readonly scratch: Float64Array;
  private count = 0;
  private cursor = 0;
  private total = 0;

  constructor(capacity = 240) {
    this.samples = new Float64Array(capacity);
    this.scratch = new Float64Array(capacity);
  }

  record(ms: number): void {
    const safe = Number.isFinite(ms) && ms >= 0 ? ms : 0;
    this.samples[this.cursor] = safe;
    this.cursor = (this.cursor + 1) % this.samples.length;
    if (this.count < this.samples.length) this.count++;
    this.total++;
  }

  stats(): FrameStats {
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
}

/**
 * Extracts 6 normalized inward-pointing clip frustum planes (Gribb-Hartmann) from a column-major
 * OpenGL NDC [-1, 1] view-projection matrix into `out` (24 floats: nx, ny, nz, d per plane).
 */
export function extractFrustumPlanes(vp: Float32Array, out: Float32Array): void {
  const m0 = vp[0]!, m1 = vp[1]!, m2 = vp[2]!, m3 = vp[3]!;
  const m4 = vp[4]!, m5 = vp[5]!, m6 = vp[6]!, m7 = vp[7]!;
  const m8 = vp[8]!, m9 = vp[9]!, m10 = vp[10]!, m11 = vp[11]!;
  const m12 = vp[12]!, m13 = vp[13]!, m14 = vp[14]!, m15 = vp[15]!;

  // Left: row3 + row0
  writePlane(out, 0, m3 + m0, m7 + m4, m11 + m8, m15 + m12);
  // Right: row3 - row0
  writePlane(out, 4, m3 - m0, m7 - m4, m11 - m8, m15 - m12);
  // Bottom: row3 + row1
  writePlane(out, 8, m3 + m1, m7 + m5, m11 + m9, m15 + m13);
  // Top: row3 - row1
  writePlane(out, 12, m3 - m1, m7 - m5, m11 - m9, m15 - m13);
  // Near: row3 + row2
  writePlane(out, 16, m3 + m2, m7 + m6, m11 + m10, m15 + m14);
  // Far: row3 - row2
  writePlane(out, 20, m3 - m2, m7 - m6, m11 - m10, m15 - m14);
}

function writePlane(out: Float32Array, off: number, nx: number, ny: number, nz: number, d: number): void {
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

/** Returns false if the axis-aligned bounding box lies completely outside any frustum plane. */
export function isAabbInFrustum(
  planes: Float32Array,
  minX: number,
  minY: number,
  minZ: number,
  maxX: number,
  maxY: number,
  maxZ: number,
): boolean {
  for (let i = 0; i < 24; i += 4) {
    const nx = planes[i]!;
    const ny = planes[i + 1]!;
    const nz = planes[i + 2]!;
    const d = planes[i + 3]!;
    const px = nx >= 0 ? maxX : minX;
    const py = ny >= 0 ? maxY : minY;
    const pz = nz >= 0 ? maxZ : minZ;
    if (nx * px + ny * py + nz * pz + d < 0) {
      return false;
    }
  }
  return true;
}

