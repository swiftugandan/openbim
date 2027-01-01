import { type Entity, asNum, asNumList, asRef } from "../state/types";

export type Vec3 = readonly [number, number, number];
export type Mat4 = readonly number[];

export interface CameraLike {
  readonly eye: Vec3;
  readonly target: Vec3;
  readonly fov: number;
}

export const IDENTITY_MAT4: Mat4 = [
  1, 0, 0, 0,
  0, 1, 0, 0,
  0, 0, 1, 0,
  0, 0, 0, 1,
];

export function add3(a: Vec3, b: Vec3): [number, number, number] {
  return [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
}

export function sub3(a: Vec3, b: Vec3): [number, number, number] {
  return [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
}

export function scale3(a: Vec3, s: number): [number, number, number] {
  return [a[0] * s, a[1] * s, a[2] * s];
}

export function dot3(a: Vec3, b: Vec3): number {
  return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

export function cross3(a: Vec3, b: Vec3): [number, number, number] {
  return [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ];
}

export function len3(a: Vec3): number {
  return Math.hypot(a[0], a[1], a[2]);
}

export function dist3(a: Vec3, b: Vec3): number {
  return Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
}

export function normalize3(a: Vec3): [number, number, number] | null {
  const l = len3(a);
  if (!(l > 1e-12) || !Number.isFinite(l)) return null;
  return [a[0] / l, a[1] / l, a[2] / l];
}

export function mulMat4(a: Mat4, b: Mat4): number[] {
  const out = new Array<number>(16).fill(0);
  for (let col = 0; col < 4; col++) {
    for (let row = 0; row < 4; row++) {
      let s = 0;
      for (let k = 0; k < 4; k++) {
        s += a[k * 4 + row]! * b[col * 4 + k]!;
      }
      out[col * 4 + row] = s;
    }
  }
  return out;
}

export function applyMat4(m: Mat4, p: Vec3): [number, number, number] {
  const w = m[3]! * p[0] + m[7]! * p[1] + m[11]! * p[2] + m[15]!;
  const invW = w !== 0 && Number.isFinite(w) ? 1 / w : 1;
  return [
    (m[0]! * p[0] + m[4]! * p[1] + m[8]! * p[2] + m[12]!) * invW,
    (m[1]! * p[0] + m[5]! * p[1] + m[9]! * p[2] + m[13]!) * invW,
    (m[2]! * p[0] + m[6]! * p[1] + m[10]! * p[2] + m[14]!) * invW,
  ];
}

export function applyLinearMat4(m: Mat4, v: Vec3): [number, number, number] {
  return [
    m[0]! * v[0] + m[4]! * v[1] + m[8]! * v[2],
    m[1]! * v[0] + m[5]! * v[1] + m[9]! * v[2],
    m[2]! * v[0] + m[6]! * v[1] + m[10]! * v[2],
  ];
}

export function invertMat4(m: Mat4): number[] | null {
  const inv = new Array<number>(16);
  const m0 = m[0]!, m1 = m[1]!, m2 = m[2]!, m3 = m[3]!;
  const m4 = m[4]!, m5 = m[5]!, m6 = m[6]!, m7 = m[7]!;
  const m8 = m[8]!, m9 = m[9]!, m10 = m[10]!, m11 = m[11]!;
  const m12 = m[12]!, m13 = m[13]!, m14 = m[14]!, m15 = m[15]!;

  inv[0] = m5 * m10 * m15 - m5 * m11 * m14 - m9 * m6 * m15 + m9 * m7 * m14 + m13 * m6 * m11 - m13 * m7 * m10;
  inv[4] = -m4 * m10 * m15 + m4 * m11 * m14 + m8 * m6 * m15 - m8 * m7 * m14 - m12 * m6 * m11 + m12 * m7 * m10;
  inv[8] = m4 * m9 * m15 - m4 * m11 * m13 - m8 * m5 * m15 + m8 * m7 * m13 + m12 * m5 * m11 - m12 * m7 * m9;
  inv[12] = -m4 * m9 * m14 + m4 * m10 * m13 + m8 * m5 * m14 - m8 * m6 * m13 - m12 * m5 * m10 + m12 * m6 * m9;

  inv[1] = -m1 * m10 * m15 + m1 * m11 * m14 + m9 * m2 * m15 - m9 * m3 * m14 - m13 * m2 * m11 + m13 * m3 * m10;
  inv[5] = m0 * m10 * m15 - m0 * m11 * m14 - m8 * m2 * m15 + m8 * m3 * m14 + m12 * m2 * m11 - m12 * m3 * m10;
  inv[9] = -m0 * m9 * m15 + m0 * m11 * m13 + m8 * m1 * m15 - m8 * m3 * m13 - m12 * m1 * m11 + m12 * m3 * m9;
  inv[13] = m0 * m9 * m14 - m0 * m10 * m13 - m8 * m1 * m14 + m8 * m2 * m13 + m12 * m1 * m10 - m12 * m2 * m9;

  inv[2] = m1 * m6 * m15 - m1 * m7 * m14 - m5 * m2 * m15 + m5 * m3 * m14 + m13 * m2 * m7 - m13 * m3 * m6;
  inv[6] = -m0 * m6 * m15 + m0 * m7 * m14 + m4 * m2 * m15 - m4 * m3 * m14 - m12 * m2 * m7 + m12 * m3 * m6;
  inv[10] = m0 * m5 * m15 - m0 * m7 * m13 - m4 * m1 * m15 + m4 * m3 * m13 + m12 * m1 * m7 - m12 * m3 * m5;
  inv[14] = -m0 * m5 * m14 + m0 * m6 * m13 + m4 * m1 * m14 - m4 * m2 * m13 - m12 * m1 * m6 + m12 * m2 * m5;

  inv[3] = -m1 * m6 * m11 + m1 * m7 * m10 + m5 * m2 * m11 - m5 * m3 * m10 - m9 * m2 * m7 + m9 * m3 * m6;
  inv[7] = m0 * m6 * m11 - m0 * m7 * m10 - m4 * m2 * m11 + m4 * m3 * m10 + m8 * m2 * m7 - m8 * m3 * m6;
  inv[11] = -m0 * m5 * m11 + m0 * m7 * m9 + m4 * m1 * m11 - m4 * m3 * m9 - m8 * m1 * m7 + m8 * m3 * m5;
  inv[15] = m0 * m5 * m10 - m0 * m6 * m9 - m4 * m1 * m10 + m4 * m2 * m9 + m8 * m1 * m6 - m8 * m2 * m5;

  const det = m0 * inv[0] + m1 * inv[4] + m2 * inv[8] + m3 * inv[12];
  if (!Number.isFinite(det) || Math.abs(det) < 1e-18) return null;
  const invDet = 1 / det;
  for (let i = 0; i < 16; i++) inv[i] = inv[i]! * invDet;
  return inv;
}

export function readEntityTransform(e: Entity): Mat4 | null {
  if (e.props.transform === undefined) return IDENTITY_MAT4;
  const nums = asNumList(e.props.transform);
  return nums.length === 16 ? nums : null;
}

export interface CameraBasis {
  readonly eye: Vec3;
  readonly f: [number, number, number];
  readonly r: [number, number, number];
  readonly u: [number, number, number];
  readonly tanHalfFov: number;
  readonly width: number;
  readonly height: number;
}

export function cameraBasis(cam: CameraLike, width: number, height: number): CameraBasis | null {
  const f = normalize3(sub3(cam.target, cam.eye));
  if (!f || !(width > 0) || !(height > 0) || !(cam.fov > 0 && cam.fov < Math.PI)) {
    return null;
  }
  const up: Vec3 = Math.hypot(f[0], f[1]) < 1e-12 ? [0, 1, 0] : [0, 0, 1];
  const r = normalize3(cross3(f, up));
  if (!r) return null;
  const u = cross3(r, f);
  return { eye: cam.eye, f, r, u, tanHalfFov: Math.tan(cam.fov * 0.5), width, height };
}

export function projectPoint(basis: CameraBasis, p: Vec3): [number, number] | null {
  const d = sub3(p, basis.eye);
  const z = dot3(d, basis.f);
  if (!(z > 1e-6)) return null;
  const asp = basis.width / basis.height;
  const nx = dot3(d, basis.r) / (z * basis.tanHalfFov * asp);
  const ny = dot3(d, basis.u) / (z * basis.tanHalfFov);
  return [(nx + 1) * 0.5 * basis.width, (1 - ny) * 0.5 * basis.height];
}

export function projectSegment(
  basis: CameraBasis,
  a: Vec3,
  b: Vec3,
): readonly [[number, number], [number, number]] | null {
  const near = 0.05;
  const za = dot3(sub3(a, basis.eye), basis.f);
  const zb = dot3(sub3(b, basis.eye), basis.f);
  if (za <= near && zb <= near) return null;
  let pa = a;
  let pb = b;
  if (za < near) {
    const t = (near - za) / (zb - za);
    pa = add3(a, scale3(sub3(b, a), t));
  } else if (zb < near) {
    const t = (near - zb) / (za - zb);
    pb = add3(b, scale3(sub3(a, b), t));
  }
  const sa = projectPoint(basis, pa);
  const sb = projectPoint(basis, pb);
  if (!sa || !sb) return null;
  return [sa, sb];
}

export function cameraRay(basis: CameraBasis, cursorX: number, cursorY: number): [number, number, number] {
  const asp = basis.width / basis.height;
  const nx = (2 * cursorX / basis.width - 1) * basis.tanHalfFov * asp;
  const ny = (1 - 2 * cursorY / basis.height) * basis.tanHalfFov;
  const dir = add3(basis.f, add3(scale3(basis.r, nx), scale3(basis.u, ny)));
  return normalize3(dir) ?? basis.f;
}

/** Parameter `t` of the closest point on line `origin + t * dir` (unit `dir`) to ray `eye + s * rayDir`. */
export function closestParamOnLine(eye: Vec3, rayDir: Vec3, origin: Vec3, dir: Vec3): number {
  const w0 = sub3(origin, eye);
  const b = dot3(dir, rayDir);
  const den = 1 - b * b;
  if (Math.abs(den) <= 1e-12) return 0;
  const dd = dot3(dir, w0);
  const ee = dot3(rayDir, w0);
  return (b * ee - dd) / den;
}

export function planeBasis(normal: Vec3): { u: [number, number, number]; v: [number, number, number]; n: [number, number, number] } {
  const n = normalize3(normal) ?? [0, 0, 1];
  if (Math.abs(n[2]) > 0.9999) {
    return n[2] >= 0 ? { u: [1, 0, 0], v: [0, 1, 0], n: [0, 0, 1] } : { u: [1, 0, 0], v: [0, -1, 0], n: [0, 0, -1] };
  }
  const u = normalize3(cross3([0, 0, 1], n)) ?? [1, 0, 0];
  const v = normalize3(cross3(n, u)) ?? [0, 1, 0];
  return { u, v, n };
}

export function newellNormal(points: readonly Vec3[]): [number, number, number] | null {
  let nx = 0;
  let ny = 0;
  let nz = 0;
  const n = points.length;
  for (let i = 0; i < n; i++) {
    const p = points[i]!;
    const q = points[(i + 1) % n]!;
    nx += (p[1] - q[1]) * (p[2] + q[2]);
    ny += (p[2] - q[2]) * (p[0] + q[0]);
    nz += (p[0] - q[0]) * (p[1] + q[1]);
  }
  return normalize3([nx, ny, nz]);
}

export interface ShapeTarget {
  readonly shapeId: string;
  readonly worldTransform: Mat4;
  readonly invTransform: Mat4;
  readonly shape: Entity;
}

/**
 * Resolves a Shape or ComponentInstance entity into the editable `Shape` entity and its combined
 * world transform (so face/edge tools on a ComponentInstance edit its definition's Shape).
 */
export function resolveShapeTarget(entities: ReadonlyMap<string, Entity>, entityId: string): ShapeTarget | null {
  const entity = entities.get(entityId);
  if (!entity) return null;
  if (entity.kind === "Shape") {
    const t = readEntityTransform(entity);
    if (!t) return null;
    const inv = invertMat4(t);
    if (!inv) return null;
    return { shapeId: entity.id, worldTransform: t, invTransform: inv, shape: entity };
  }
  if (entity.kind === "ComponentInstance") {
    const defId = asRef(entity.props.definition);
    if (!defId) return null;
    const def = entities.get(defId);
    if (!def || def.kind !== "ComponentDefinition") return null;
    const shapeId = asRef(def.props.shape);
    if (!shapeId) return null;
    const shape = entities.get(shapeId);
    if (!shape || shape.kind !== "Shape") return null;
    const mi = readEntityTransform(entity);
    const ms = readEntityTransform(shape);
    if (!mi || !ms) return null;
    const combined = mulMat4(mi, ms);
    const inv = invertMat4(combined);
    if (!inv) return null;
    return { shapeId: shape.id, worldTransform: combined, invTransform: inv, shape };
  }
  return null;
}

export function getShapeVertices(shape: Entity): [number, number, number][] {
  const flat = asNumList(shape.props.vertices);
  const out: [number, number, number][] = [];
  for (let i = 0; i + 2 < flat.length; i += 3) {
    out.push([flat[i]!, flat[i + 1]!, flat[i + 2]!]);
  }
  return out;
}

export function cleanZero(n: number): number {
  return n === 0 ? 0 : n;
}

export function cleanVec3(v: Vec3): [number, number, number] {
  return [cleanZero(v[0]), cleanZero(v[1]), cleanZero(v[2])];
}

export function rayPlaneIntersect(
  eye: Vec3,
  rayDir: Vec3,
  planePoint: Vec3,
  planeNormal: Vec3,
): [number, number, number] | null {
  const denom = dot3(rayDir, planeNormal);
  if (Math.abs(denom) <= 1e-12) return null;
  const t = dot3(sub3(planePoint, eye), planeNormal) / denom;
  if (!(t > 0) || !Number.isFinite(t)) return null;
  return add3(eye, scale3(rayDir, t));
}

export function distToSegment3(p: Vec3, a: Vec3, b: Vec3): number {
  const ab = sub3(b, a);
  const ab2 = dot3(ab, ab);
  if (ab2 <= 1e-18) return dist3(p, a);
  const t = Math.max(0, Math.min(1, dot3(sub3(p, a), ab) / ab2));
  return dist3(p, add3(a, scale3(ab, t)));
}

export function isLoopConvex(loop: readonly Vec3[], normal: Vec3): boolean {
  const n = loop.length;
  if (n < 3) return false;
  let sign = 0;
  for (let i = 0; i < n; i++) {
    const a = loop[i]!;
    const b = loop[(i + 1) % n]!;
    const c = loop[(i + 2) % n]!;
    const cz = dot3(cross3(sub3(b, a), sub3(c, b)), normal);
    if (Math.abs(cz) <= 1e-10) continue;
    const s = cz > 0 ? 1 : -1;
    if (sign === 0) sign = s;
    else if (sign !== s) return false;
  }
  return sign !== 0;
}

export function computeFaceOffsetDistance(
  outerLocal: readonly Vec3[],
  localNormal: Vec3,
  originLocal: Vec3,
  hitLocal: Vec3,
): number {
  const m = outerLocal.length;
  if (m < 3) return 0;

  const inwardEdges: Array<{ a: Vec3; inward: [number, number, number]; segDist: number }> = [];
  for (let i = 0; i < m; i++) {
    const a = outerLocal[i]!;
    const b = outerLocal[(i + 1) % m]!;
    const edge = sub3(b, a);
    const inward = normalize3(cross3(localNormal, edge));
    if (!inward) continue;
    inwardEdges.push({ a, inward, segDist: distToSegment3(originLocal, a, b) });
  }
  if (inwardEdges.length === 0) return 0;

  if (isLoopConvex(outerLocal, localNormal)) {
    const minSigned = (p: Vec3): number => {
      let best = Infinity;
      for (const e of inwardEdges) {
        const d = dot3(sub3(p, e.a), e.inward);
        if (d < best) best = d;
      }
      return Number.isFinite(best) ? best : 0;
    };
    return minSigned(hitLocal) - minSigned(originLocal);
  }

  // Non-convex fallback: project displacement onto the nearest edge's inward normal.
  let nearest = inwardEdges[0]!;
  for (let i = 1; i < inwardEdges.length; i++) {
    if (inwardEdges[i]!.segDist < nearest.segDist) {
      nearest = inwardEdges[i]!;
    }
  }
  return dot3(sub3(hitLocal, originLocal), nearest.inward);
}

export function getShapeSelection(shape: Entity): {
  faces?: number[];
  edges?: [number, number][];
  vertices?: number[];
} | null {
  const faceIds = asNumList(shape.props.face_ids);
  if (faceIds.length > 0) {
    return { faces: faceIds };
  }
  const rawEdges = asNumList(shape.props.edges);
  if (rawEdges.length >= 2) {
    const edges: [number, number][] = [];
    for (let i = 0; i + 1 < rawEdges.length; i += 2) {
      edges.push([Math.trunc(rawEdges[i]!), Math.trunc(rawEdges[i + 1]!)]);
    }
    if (edges.length > 0) return { edges };
  }
  const verts = asNumList(shape.props.vertices);
  if (verts.length >= 3) {
    const count = Math.floor(verts.length / 3);
    if (count > 0) {
      return { vertices: Array.from({ length: count }, (_, i) => i) };
    }
  }
  return null;
}

export function parseScaleFactors(text: string): [number, number, number] | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  const parts = trimmed.split(",").map((s) => s.trim());
  const numRe = /^[+-]?(?:\d+\.?\d*|\.\d+)$/;
  if (parts.length === 1) {
    if (!numRe.test(parts[0]!)) return null;
    const f = Number(parts[0]);
    if (!Number.isFinite(f)) return null;
    return [cleanZero(f), cleanZero(f), cleanZero(f)];
  }
  if (parts.length === 3) {
    const vals: number[] = [];
    for (const p of parts) {
      if (!numRe.test(p)) return null;
      const f = Number(p);
      if (!Number.isFinite(f)) return null;
      vals.push(cleanZero(f));
    }
    return [vals[0]!, vals[1]!, vals[2]!];
  }
  return null;
}

export function getShapeFaceData(
  target: ShapeTarget,
  faceId: number,
): {
  localNormal: [number, number, number];
  worldNormal: [number, number, number];
  localLoops: [number, number, number][][];
  worldLoops: [number, number, number][][];
} | null {
  const verts = getShapeVertices(target.shape);
  const faces = target.shape.props.faces;
  const ids = target.shape.props.face_ids;
  if (!Array.isArray(faces) || !Array.isArray(ids)) return null;
  const idx = ids.findIndex((x) => typeof x === "number" && x === faceId);
  if (idx < 0 || idx >= faces.length) return null;
  const rawFace = faces[idx];
  if (!Array.isArray(rawFace) || rawFace.length === 0) return null;
  const localLoops: [number, number, number][][] = [];
  const worldLoops: [number, number, number][][] = [];
  for (const rawLoop of rawFace) {
    if (!Array.isArray(rawLoop)) continue;
    const ll: [number, number, number][] = [];
    const wl: [number, number, number][] = [];
    for (const vi of rawLoop) {
      if (typeof vi !== "number" || !Number.isInteger(vi) || vi < 0 || vi >= verts.length) return null;
      const lv = verts[vi]!;
      ll.push(lv);
      wl.push(applyMat4(target.worldTransform, lv));
    }
    if (ll.length >= 3) {
      localLoops.push(ll);
      worldLoops.push(wl);
    }
  }
  if (localLoops.length === 0) return null;
  const localNormal = newellNormal(localLoops[0]!);
  const worldNormal = newellNormal(worldLoops[0]!);
  if (!localNormal || !worldNormal) return null;
  return { localNormal, worldNormal, localLoops, worldLoops };
}

export interface ShapeEdgeData {
  readonly shapeId: string;
  readonly pair: [number, number];
  readonly worldEdge: readonly [[number, number, number], [number, number, number]];
}

/** Matches `bim_sketch::Shape::from_entity` edge order so inference `ref.index` resolves cleanly. */
export function getShapeEdgeData(
  entities: ReadonlyMap<string, Entity>,
  entityId: string,
  edgeIndex: number,
): ShapeEdgeData | null {
  const target = resolveShapeTarget(entities, entityId);
  if (!target || edgeIndex < 0) return null;
  const verts = getShapeVertices(target.shape);
  const seen = new Set<string>();
  const edges: [number, number][] = [];
  const pushEdge = (a: number, b: number) => {
    if (a === b || a < 0 || b < 0 || a >= verts.length || b >= verts.length) return;
    const lo = Math.min(a, b);
    const hi = Math.max(a, b);
    const k = `${lo}:${hi}`;
    if (seen.has(k)) return;
    seen.add(k);
    edges.push([lo, hi]);
  };

  const faces = target.shape.props.faces;
  if (Array.isArray(faces)) {
    for (const f of faces) {
      if (!Array.isArray(f)) continue;
      for (const lp of f) {
        if (!Array.isArray(lp)) continue;
        for (let i = 0; i < lp.length; i++) {
          const a = lp[i];
          const b = lp[(i + 1) % lp.length];
          if (typeof a === "number" && typeof b === "number") {
            pushEdge(a, b);
          }
        }
      }
    }
  }
  const loose = asNumList(target.shape.props.edges);
  for (let i = 0; i + 1 < loose.length; i += 2) {
    pushEdge(Math.trunc(loose[i]!), Math.trunc(loose[i + 1]!));
  }
  const pair = edges[edgeIndex];
  if (!pair) return null;
  return {
    shapeId: target.shapeId,
    pair,
    worldEdge: [
      applyMat4(target.worldTransform, verts[pair[0]]!),
      applyMat4(target.worldTransform, verts[pair[1]]!),
    ],
  };
}

export function getShapeWorldEdge(
  entities: ReadonlyMap<string, Entity>,
  entityId: string,
  edgeIndex: number,
): readonly [[number, number, number], [number, number, number]] | null {
  return getShapeEdgeData(entities, entityId, edgeIndex)?.worldEdge ?? null;
}

export function collectPlacedShapeVertices(entities: ReadonlyMap<string, Entity>): [number, number, number][] {
  const defShapes = new Set<string>();
  for (const e of entities.values()) {
    if (e.kind === "ComponentDefinition") {
      const sid = asRef(e.props.shape);
      if (sid) defShapes.add(sid);
    }
  }
  const pts: [number, number, number][] = [];
  for (const e of entities.values()) {
    if (e.kind === "Shape") {
      if (defShapes.has(e.id)) continue;
      const t = readEntityTransform(e);
      if (!t) continue;
      for (const v of getShapeVertices(e)) {
        pts.push(applyMat4(t, v));
      }
    } else if (e.kind === "ComponentInstance") {
      const target = resolveShapeTarget(entities, e.id);
      if (!target) continue;
      for (const v of getShapeVertices(target.shape)) {
        pts.push(applyMat4(target.worldTransform, v));
      }
    }
  }
  return pts;
}

export function getActiveLevelElevation(entities: ReadonlyMap<string, Entity>, levelId: string): number {
  const lvl = entities.get(levelId);
  return lvl ? asNum(lvl.props.elevation, 0) : 0;
}
