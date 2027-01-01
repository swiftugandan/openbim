import { getEffectiveEntityProps, resolveFurnitureSize } from "../state/catalog";
import { wallThickness } from "../state/ops";
import { type Entity, type Point2, asNum, asNumList, asRef } from "../state/types";

export interface SegmentProjection {
  readonly t: number;
  readonly along: number;
  readonly length: number;
  readonly dist: number;
  readonly closest: Point2;
}

export function projectPointToSegment(p: Point2, a: Point2, b: Point2): SegmentProjection {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const lenSq = dx * dx + dy * dy;
  if (lenSq < 1e-12) {
    const dist = Math.hypot(p.x - a.x, p.y - a.y);
    return { t: 0, along: 0, length: 0, dist, closest: a };
  }
  const length = Math.sqrt(lenSq);
  const rawT = ((p.x - a.x) * dx + (p.y - a.y) * dy) / lenSq;
  const t = Math.max(0, Math.min(1, rawT));
  const closest = { x: a.x + t * dx, y: a.y + t * dy };
  const dist = Math.hypot(p.x - closest.x, p.y - closest.y);
  return { t, along: t * length, length, dist, closest };
}

export function wallEndpoints(wall: Entity): { a: Point2; b: Point2; length: number } {
  const a = { x: asNum(wall.props.x1), y: asNum(wall.props.y1) };
  const b = { x: asNum(wall.props.x2), y: asNum(wall.props.y2) };
  return { a, b, length: Math.hypot(b.x - a.x, b.y - a.y) };
}

export function findSnapEndpoint(
  walls: readonly Entity[],
  point: Point2,
  maxDistWorld: number,
): Point2 | null {
  let best: Point2 | null = null;
  let bestDist = maxDistWorld;
  for (const wall of walls) {
    const { a, b } = wallEndpoints(wall);
    const da = Math.hypot(point.x - a.x, point.y - a.y);
    if (da <= bestDist) {
      bestDist = da;
      best = a;
    }
    const db = Math.hypot(point.x - b.x, point.y - b.y);
    if (db <= bestDist) {
      bestDist = db;
      best = b;
    }
  }
  return best;
}

export function hitTestWalls(
  entities: ReadonlyMap<string, Entity>,
  walls: readonly Entity[],
  point: Point2,
  extraTolWorld: number,
): { wall: Entity; projection: SegmentProjection } | null {
  let best: { wall: Entity; projection: SegmentProjection } | null = null;
  let bestDist = Infinity;

  for (const wall of walls) {
    const { a, b } = wallEndpoints(wall);
    const projection = projectPointToSegment(point, a, b);
    const halfT = wallThickness(entities, wall) * 0.5;
    if (projection.dist <= halfT + extraTolWorld && projection.dist < bestDist) {
      bestDist = projection.dist;
      best = { wall, projection };
    }
  }
  return best;
}

export function hitTestOpenings(
  entities: ReadonlyMap<string, Entity>,
  openings: readonly Entity[],
  point: Point2,
  extraTolWorld: number,
): Entity | null {
  let best: Entity | null = null;
  let bestDist = Infinity;

  for (const opening of openings) {
    const hostId = asRef(opening.props.host);
    if (!hostId) continue;
    const wall = entities.get(hostId);
    if (!wall || wall.kind !== "Wall") continue;
    const { a, b, length } = wallEndpoints(wall);
    if (length < 1e-6) continue;
    const ux = (b.x - a.x) / length;
    const uy = (b.y - a.y) / length;
    const eff = getEffectiveEntityProps(entities, opening).props;
    const offset = asNum(eff.offset);
    const width = asNum(eff.width, 0.9);
    const oA = { x: a.x + ux * offset, y: a.y + uy * offset };
    const oB = { x: a.x + ux * (offset + width), y: a.y + uy * (offset + width) };
    const proj = projectPointToSegment(point, oA, oB);
    const halfT = wallThickness(entities, wall) * 0.5;
    if (proj.dist <= halfT + extraTolWorld && proj.dist < bestDist) {
      bestDist = proj.dist;
      best = opening;
    }
  }
  return best;
}

export function pointInFlatPolygon(p: Point2, coords: readonly number[]): boolean {
  const n = Math.floor(coords.length / 2);
  if (n < 3) return false;
  let inside = false;
  for (let i = 0, j = n - 1; i < n; j = i++) {
    const xi = coords[i * 2]!;
    const yi = coords[i * 2 + 1]!;
    const xj = coords[j * 2]!;
    const yj = coords[j * 2 + 1]!;
    const intersects =
      yi > p.y !== yj > p.y && p.x < ((xj - xi) * (p.y - yi)) / (yj - yi || 1e-12) + xi;
    if (intersects) inside = !inside;
  }
  return inside;
}

export function hitTestSlabs(slabs: readonly Entity[], point: Point2): Entity | null {
  for (let i = slabs.length - 1; i >= 0; i--) {
    const slab = slabs[i]!;
    const boundary = asNumList(slab.props.boundary);
    if (pointInFlatPolygon(point, boundary)) {
      return slab;
    }
  }
  return null;
}

export function hitTestRoofs(roofs: readonly Entity[], point: Point2): Entity | null {
  for (let i = roofs.length - 1; i >= 0; i--) {
    const roof = roofs[i]!;
    const boundary = asNumList(roof.props.boundary);
    if (pointInFlatPolygon(point, boundary)) {
      return roof;
    }
  }
  return null;
}

export function hitTestFurniture(
  entities: ReadonlyMap<string, Entity>,
  furniture: readonly Entity[],
  point: Point2,
  extraTolWorld: number,
): Entity | null {
  for (let i = furniture.length - 1; i >= 0; i--) {
    const item = furniture[i]!;
    const x = asNum(item.props.x);
    const y = asNum(item.props.y);
    const angle = asNum(item.props.angle, 0);
    const [w, d] = resolveFurnitureSize(entities, item);
    const dx = point.x - x;
    const dy = point.y - y;
    const cos = Math.cos(angle);
    const sin = Math.sin(angle);
    const u = dx * cos + dy * sin;
    const v = -dx * sin + dy * cos;
    if (Math.abs(u) <= w * 0.5 + extraTolWorld && Math.abs(v) <= d * 0.5 + extraTolWorld) {
      return item;
    }
  }
  return null;
}
