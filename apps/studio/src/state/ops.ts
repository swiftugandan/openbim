import { resolveFurnitureSize } from "./catalog";
import { collectPlacedShapeVertices } from "../tools/sketchMath";
import {
  type DocOp,
  type Entity,
  type JsonOpsDoc,
  type ModelBounds,
  type Point2,
  type Value,
  asNum,
  asNumList,
  asRef,
  cloneValue,
} from "./types";

export const DEFAULT_LEVEL_ID = "L0";
export const DEFAULT_WALL_TYPE_ID = "WT";
export const DEFAULT_MATERIAL_ID = "MAT_concrete";
export const DEFAULT_CUT_HEIGHT = 1.2;
export const DEFAULT_WALL_HEIGHT = 3.0;
export const DEFAULT_SLAB_THICKNESS = 0.2;
export const DEFAULT_DOOR_WIDTH = 0.9;
export const DEFAULT_DOOR_HEIGHT = 2.1;

/** Default wall layer material (schema v2: conductivity lives on the `Material`). */
export function defaultMaterialOp(id: string = DEFAULT_MATERIAL_ID): DocOp {
  return {
    op: "create",
    id,
    kind: "Material",
    props: {
      name: "concrete",
      conductivity: 1.4,
    },
  };
}

/** Default single-layer wall type referencing `materialId` (schema v2 `List[Ref Material]`). */
export function defaultWallTypeOp(id: string = DEFAULT_WALL_TYPE_ID, materialId: string = DEFAULT_MATERIAL_ID): DocOp {
  return {
    op: "create",
    id,
    kind: "WallType",
    props: {
      layer_thickness: [0.2],
      layer_material: [{ ref: materialId }],
      layer_role: ["core"],
    },
  };
}

export function defaultProjectOps(): DocOp[] {
  return [
    {
      op: "create",
      id: DEFAULT_LEVEL_ID,
      kind: "Level",
      props: {
        elevation: 0,
      },
    },
    defaultMaterialOp(),
    defaultWallTypeOp(),
  ];
}

export function serializeOps(ops: readonly DocOp[]): string {
  const doc: JsonOpsDoc = { schema: 4, ops };
  return JSON.stringify(doc);
}

export function serializeEntitiesSnapshot(entities: ReadonlyMap<string, Entity>): string {
  const ops: DocOp[] = [];
  for (const entity of entities.values()) {
    ops.push({
      op: "create",
      id: entity.id,
      kind: entity.kind,
      props: cloneProps(entity.props),
    });
  }
  return serializeOps(ops);
}

export function cloneProps(props: Record<string, Value>): Record<string, Value> {
  const out: Record<string, Value> = {};
  for (const [k, v] of Object.entries(props)) {
    out[k] = cloneValue(v);
  }
  return out;
}

export function cloneEntity(entity: Entity): Entity {
  return {
    id: entity.id,
    kind: entity.kind,
    props: cloneProps(entity.props),
  };
}

export function applyOpsToMap(entities: Map<string, Entity>, ops: readonly DocOp[]): void {
  for (const op of ops) {
    switch (op.op) {
      case "create": {
        if (entities.has(op.id)) {
          throw new Error(`Entity ${op.id} already exists`);
        }
        entities.set(op.id, {
          id: op.id,
          kind: op.kind,
          props: op.props ? cloneProps(op.props) : {},
        });
        break;
      }
      case "set": {
        const entity = entities.get(op.id);
        if (!entity) {
          throw new Error(`Entity ${op.id} not found`);
        }
        entity.props[op.key] = cloneValue(op.value);
        break;
      }
      case "delete": {
        if (!entities.delete(op.id)) {
          throw new Error(`Entity ${op.id} not found`);
        }
        break;
      }
    }
  }
}

/**
 * Computes exact inverse ops that restore `before` after `forwardOps` are applied.
 * Operates on a scratch clone so `before` is never mutated.
 */
export function computeInverseOps(
  before: ReadonlyMap<string, Entity>,
  forwardOps: readonly DocOp[],
): DocOp[] {
  const scratch = new Map<string, Entity>();
  for (const [id, entity] of before) {
    scratch.set(id, cloneEntity(entity));
  }

  const inverseSteps: DocOp[][] = [];
  for (const op of forwardOps) {
    if (op.op === "create") {
      inverseSteps.push([{ op: "delete", id: op.id }]);
      scratch.set(op.id, {
        id: op.id,
        kind: op.kind,
        props: op.props ? cloneProps(op.props) : {},
      });
    } else if (op.op === "set") {
      const entity = scratch.get(op.id);
      if (!entity) {
        throw new Error(`Entity ${op.id} not found while inverting set`);
      }
      if (Object.prototype.hasOwnProperty.call(entity.props, op.key)) {
        const prev = entity.props[op.key];
        if (prev !== undefined) {
          inverseSteps.push([{ op: "set", id: op.id, key: op.key, value: cloneValue(prev) }]);
        }
      } else {
        // bim-doc has no unset op; delete+recreate faithfully restores absent optional props.
        const snapshot = cloneProps(entity.props);
        inverseSteps.push([
          { op: "delete", id: op.id },
          { op: "create", id: op.id, kind: entity.kind, props: snapshot },
        ]);
      }
      entity.props[op.key] = cloneValue(op.value);
    } else if (op.op === "delete") {
      const entity = scratch.get(op.id);
      if (!entity) {
        throw new Error(`Entity ${op.id} not found while inverting delete`);
      }
      inverseSteps.push([
        { op: "create", id: entity.id, kind: entity.kind, props: cloneProps(entity.props) },
      ]);
      scratch.delete(op.id);
    }
  }

  const out: DocOp[] = [];
  for (let i = inverseSteps.length - 1; i >= 0; i--) {
    const step = inverseSteps[i];
    if (step) out.push(...step);
  }
  return out;
}

export function nextEntityId(entities: ReadonlyMap<string, Entity>, prefix: string): string {
  let maxN = 0;
  for (const id of entities.keys()) {
    if (id.startsWith(prefix)) {
      const suffix = id.slice(prefix.length);
      if (/^\d+$/.test(suffix)) {
        const n = Number.parseInt(suffix, 10);
        if (n > maxN) maxN = n;
      }
    }
  }
  return `${prefix}${maxN + 1}`;
}

export function roundCoord(n: number): number {
  return Math.round(n * 10000) / 10000;
}

export function wallThickness(entities: ReadonlyMap<string, Entity>, wall: Entity): number {
  const typeId = asRef(wall.props.type);
  if (!typeId) return 0.2;
  const wallType = entities.get(typeId);
  if (!wallType) return 0.2;
  const layers = asNumList(wallType.props.layer_thickness);
  if (layers.length === 0) return 0.2;
  const sum = layers.reduce((acc, v) => acc + Math.max(0, v), 0);
  return sum > 1e-4 ? sum : 0.2;
}

export function ensureCounterClockwise(points: readonly Point2[]): Point2[] {
  if (points.length < 3) return [...points];
  let area2 = 0;
  for (let i = 0; i < points.length; i++) {
    const a = points[i]!;
    const b = points[(i + 1) % points.length]!;
    area2 += a.x * b.y - b.x * a.y;
  }
  return area2 < 0 ? [...points].reverse() : [...points];
}

export function buildWallOps(
  id: string,
  levelId: string,
  wallTypeId: string,
  start: Point2,
  end: Point2,
  height = DEFAULT_WALL_HEIGHT,
): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "Wall",
      props: {
        level: { ref: levelId },
        type: { ref: wallTypeId },
        x1: roundCoord(start.x),
        y1: roundCoord(start.y),
        x2: roundCoord(end.x),
        y2: roundCoord(end.y),
        height: roundCoord(height),
        base_offset: 0,
      },
    },
  ];
}

export function buildSlabOps(
  id: string,
  levelId: string,
  points: readonly Point2[],
  thickness = DEFAULT_SLAB_THICKNESS,
): DocOp[] {
  const ccw = ensureCounterClockwise(points);
  const boundary: number[] = [];
  for (const p of ccw) {
    boundary.push(roundCoord(p.x), roundCoord(p.y));
  }
  return [
    {
      op: "create",
      id,
      kind: "Slab",
      props: {
        level: { ref: levelId },
        boundary,
        thickness: roundCoord(thickness),
      },
    },
  ];
}

export function buildDoorOps(
  id: string,
  wall: Entity,
  clickAlongWall: number,
  wallLength: number,
): DocOp[] {
  const maxUsable = Math.max(0.2, wallLength - 0.1);
  const width = Math.min(DEFAULT_DOOR_WIDTH, maxUsable);
  const maxOffset = Math.max(0, wallLength - width);
  const offset = Math.max(0, Math.min(maxOffset, clickAlongWall - width * 0.5));
  const wallHeight = asNum(wall.props.height, DEFAULT_WALL_HEIGHT);
  const height = Math.max(0.1, Math.min(DEFAULT_DOOR_HEIGHT, wallHeight));

  return [
    {
      op: "create",
      id,
      kind: "Opening",
      props: {
        host: { ref: wall.id },
        kind: "door",
        offset: roundCoord(offset),
        sill: 0,
        width: roundCoord(width),
        height: roundCoord(height),
      },
    },
  ];
}

export function buildLevelOps(id: string, elevation: number): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "Level",
      props: {
        elevation: roundCoord(elevation),
      },
    },
  ];
}

export function buildFurnitureOps(
  id: string,
  levelId: string,
  productId: string,
  point: Point2,
  angle = 0,
): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "Furniture",
      props: {
        level: { ref: levelId },
        x: roundCoord(point.x),
        y: roundCoord(point.y),
        angle,
        product: { ref: productId },
      },
    },
  ];
}

export function defaultStructuralMaterialOp(id = "MAT_steel"): DocOp {
  return {
    op: "create",
    id,
    kind: "Material",
    props: {
      name: "steel",
      E: 2.1e11,
      G: 8.1e10,
      density: 7850,
      fy: 3.55e8,
    },
  };
}

export function buildWindowOps(
  id: string,
  wall: Entity,
  clickAlongWall: number,
  wallLength: number,
): DocOp[] {
  const maxUsable = Math.max(0.3, wallLength - 0.1);
  const width = Math.min(1.2, maxUsable);
  const maxOffset = Math.max(0, wallLength - width);
  const offset = Math.max(0, Math.min(maxOffset, clickAlongWall - width * 0.5));
  const wallHeight = asNum(wall.props.height, DEFAULT_WALL_HEIGHT);
  const sill = Math.min(0.9, Math.max(0.2, wallHeight * 0.3));
  const height = Math.max(0.3, Math.min(1.2, wallHeight - sill - 0.1));

  return [
    {
      op: "create",
      id,
      kind: "Opening",
      props: {
        host: { ref: wall.id },
        kind: "window",
        offset: roundCoord(offset),
        sill: roundCoord(sill),
        width: roundCoord(width),
        height: roundCoord(height),
        mullions_x: 1,
        mullions_y: 0,
        frame_width: 0.06,
        frame_depth: 0.1,
        sill_projection: 0.05,
      },
    },
  ];
}

export function buildRoofOps(
  roofId: string,
  planeId: string,
  levelId: string,
  points: readonly Point2[],
  baseHeight = DEFAULT_WALL_HEIGHT,
  slope = 0.35,
  thickness = 0.2,
): DocOp[] {
  const ccw = ensureCounterClockwise(points);
  const boundary: number[] = [];
  for (const p of ccw) {
    boundary.push(roundCoord(p.x), roundCoord(p.y));
  }
  return [
    {
      op: "create",
      id: roofId,
      kind: "Roof",
      props: {
        level: { ref: levelId },
        fascia_depth: 0.2,
        soffit_width: 0.0,
        gutter: false,
      },
    },
    {
      op: "create",
      id: planeId,
      kind: "RoofPlane",
      props: {
        roof: { ref: roofId },
        boundary,
        slope: roundCoord(slope),
        angle: 0,
        thickness: roundCoord(thickness),
        eave_elevation: roundCoord(baseHeight),
      },
    },
  ];
}

export function buildRoofPlaneOps(
  planeId: string,
  roofId: string,
  points: readonly Point2[],
  eaveElevation = DEFAULT_WALL_HEIGHT,
  slope = 0.35,
  angle = 0,
  thickness = 0.2,
): DocOp[] {
  const ccw = ensureCounterClockwise(points);
  const boundary: number[] = [];
  for (const p of ccw) {
    boundary.push(roundCoord(p.x), roundCoord(p.y));
  }
  return [
    {
      op: "create",
      id: planeId,
      kind: "RoofPlane",
      props: {
        roof: { ref: roofId },
        boundary,
        slope: roundCoord(Math.max(0, slope)),
        angle: roundCoord(angle),
        thickness: roundCoord(Math.max(0.05, thickness)),
        eave_elevation: roundCoord(eaveElevation),
      },
    },
  ];
}

export function buildRoofOpeningOps(
  id: string,
  hostId: string,
  points: readonly Point2[],
): DocOp[] {
  const ccw = ensureCounterClockwise(points);
  const boundary: number[] = [];
  for (const p of ccw) {
    boundary.push(roundCoord(p.x), roundCoord(p.y));
  }
  return [
    {
      op: "create",
      id,
      kind: "RoofOpening",
      props: {
        host: { ref: hostId },
        boundary,
      },
    },
  ];
}

export function buildChimneyOps(
  id: string,
  levelId: string,
  pt: Point2,
  materialId: string,
  width = 0.8,
  depth = 0.8,
  height = 4.6,
): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "Chimney",
      props: {
        level: { ref: levelId },
        x: roundCoord(pt.x),
        y: roundCoord(pt.y),
        width: roundCoord(Math.max(0.2, width)),
        depth: roundCoord(Math.max(0.2, depth)),
        height: roundCoord(Math.max(0.5, height)),
        coping_overhang: 0.06,
        flue_count: 1,
        flashing: true,
        material: { ref: materialId },
      },
    },
  ];
}

export function buildRailingOps(
  id: string,
  levelId: string,
  start: Point2,
  end: Point2,
  z = 0,
  height = 1.0,
): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "Railing",
      props: {
        level: { ref: levelId },
        path: [
          roundCoord(start.x),
          roundCoord(start.y),
          roundCoord(z),
          roundCoord(end.x),
          roundCoord(end.y),
          roundCoord(z),
        ],
        height: roundCoord(Math.max(0.3, height)),
        post_spacing: 1.0,
        rail_radius: 0.025,
      },
    },
  ];
}

export function buildFoundationOps(
  id: string,
  hostId: string,
  kind: "strip" | "pad",
  width?: number,
  depth = 0.6,
  thickness = 0.35,
): DocOp[] {
  const w = width ?? (kind === "pad" ? 1.2 : 0.6);
  return [
    {
      op: "create",
      id,
      kind: "Foundation",
      props: {
        kind,
        host: { ref: hostId },
        width: roundCoord(Math.max(0.2, w)),
        depth: roundCoord(Math.max(0, depth)),
        thickness: roundCoord(Math.max(0.1, thickness)),
      },
    },
  ];
}

export function buildCurtainWallOps(
  id: string,
  levelId: string,
  start: Point2,
  end: Point2,
  height = DEFAULT_WALL_HEIGHT,
  uSpacing = 1.5,
  vSpacing = 1.5,
): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "CurtainWall",
      props: {
        level: { ref: levelId },
        x1: roundCoord(start.x),
        y1: roundCoord(start.y),
        x2: roundCoord(end.x),
        y2: roundCoord(end.y),
        height: roundCoord(Math.max(0.5, height)),
        u_spacing: roundCoord(Math.max(0.3, uSpacing)),
        v_spacing: roundCoord(Math.max(0.3, vSpacing)),
        mullion_width: 0.06,
        mullion_depth: 0.14,
        panel_thickness: 0.028,
      },
    },
  ];
}

export function buildSectionMarkerOps(
  id: string,
  label: string,
  start: Point2,
  end: Point2,
  direction: "left" | "right" = "left",
): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "SectionMarker",
      props: {
        label,
        x1: roundCoord(start.x),
        y1: roundCoord(start.y),
        x2: roundCoord(end.x),
        y2: roundCoord(end.y),
        direction,
      },
    },
  ];
}

export function buildDetailMarkerOps(
  id: string,
  label: string,
  view: string,
  center: Point2,
  w = 2.0,
  h = 2.0,
  scale = 10,
): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "DetailMarker",
      props: {
        label,
        view,
        x: roundCoord(center.x - w * 0.5),
        y: roundCoord(center.y - h * 0.5),
        w: roundCoord(Math.max(0.2, w)),
        h: roundCoord(Math.max(0.2, h)),
        scale: roundCoord(Math.max(1, scale)),
      },
    },
  ];
}

export function buildConstraintOps(
  id: string,
  kind: "coincident" | "parallel" | "perpendicular" | "distance" | "angle" | "datum" | "align_grid" | "expr",
  aId: string,
  bId?: string | null,
  value?: number,
): DocOp[] {
  const props: Record<string, Value> = {
    kind,
    a: { ref: aId },
  };
  if (bId) {
    props.b = { ref: bId };
  }
  if (value !== undefined && Number.isFinite(value)) {
    props.value = roundCoord(value);
  }
  return [
    {
      op: "create",
      id,
      kind: "Constraint",
      props,
    },
  ];
}

export function buildModelLinkOps(
  id: string,
  path: string,
  discipline = "arch",
  active = true,
): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "ModelLink",
      props: {
        path: path.trim() || "linked/site.json",
        discipline: discipline.trim() || "arch",
        active,
      },
    },
  ];
}

export function buildStairOps(
  stairId: string,
  flightId: string,
  baseLevelId: string,
  topLevelId: string,
  start: Point2,
  angle: number,
  width = 1.0,
  riserCount = 16,
  tread = 0.28,
): DocOp[] {
  return [
    {
      op: "create",
      id: stairId,
      kind: "Stair",
      props: {
        base: { ref: baseLevelId },
        top: { ref: topLevelId },
        structure: "waist_slab",
        waist_thickness: 0.18,
      },
    },
    {
      op: "create",
      id: flightId,
      kind: "StairFlight",
      props: {
        stair: { ref: stairId },
        x: roundCoord(start.x),
        y: roundCoord(start.y),
        angle: roundCoord(angle),
        width: roundCoord(width),
        riser_count: riserCount,
        tread: roundCoord(tread),
      },
    },
  ];
}

export function buildColumnOps(
  id: string,
  baseLevelId: string,
  topLevelId: string,
  pt: Point2,
  materialId: string,
  sectionB = 0.3,
  sectionH = 0.3,
): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "Column",
      props: {
        x: roundCoord(pt.x),
        y: roundCoord(pt.y),
        base: { ref: baseLevelId },
        top: { ref: topLevelId },
        section_b: roundCoord(sectionB),
        section_h: roundCoord(sectionH),
        material: { ref: materialId },
      },
    },
  ];
}

export function buildBeamOps(
  id: string,
  levelId: string,
  start: Point2,
  end: Point2,
  materialId: string,
  sectionB = 0.25,
  sectionH = 0.4,
): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "Beam",
      props: {
        level: { ref: levelId },
        x1: roundCoord(start.x),
        y1: roundCoord(start.y),
        x2: roundCoord(end.x),
        y2: roundCoord(end.y),
        section_b: roundCoord(sectionB),
        section_h: roundCoord(sectionH),
        z_offset: 0,
        material: { ref: materialId },
      },
    },
  ];
}

export function buildSpaceOps(
  id: string,
  levelId: string,
  pt: Point2,
  name: string,
  use = "living",
): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "Space",
      props: {
        level: { ref: levelId },
        x: roundCoord(pt.x),
        y: roundCoord(pt.y),
        name,
        use,
      },
    },
  ];
}

export function buildGridOps(id: string, label: string, start: Point2, end: Point2): DocOp[] {
  return [
    {
      op: "create",
      id,
      kind: "Grid",
      props: {
        label,
        x1: roundCoord(start.x),
        y1: roundCoord(start.y),
        x2: roundCoord(end.x),
        y2: roundCoord(end.y),
      },
    },
  ];
}

export function buildDimensionOps(
  pAId: string,
  pBId: string,
  dimId: string,
  a: Point2,
  b: Point2,
  view: string,
  offset = 0.6,
): DocOp[] {
  return [
    {
      op: "create",
      id: pAId,
      kind: "Point",
      props: { x: roundCoord(a.x), y: roundCoord(a.y), z: 0 },
    },
    {
      op: "create",
      id: pBId,
      kind: "Point",
      props: { x: roundCoord(b.x), y: roundCoord(b.y), z: 0 },
    },
    {
      op: "create",
      id: dimId,
      kind: "Dimension",
      props: {
        a: { ref: pAId },
        b: { ref: pBId },
        view,
        offset: roundCoord(offset),
      },
    },
  ];
}

export function buildMepSystemOps(
  id: string,
  name = "Cold Water",
  service = "cold_water",
  medium = "water",
): DocOp[] {
  const props: Record<string, Value> = {
    name,
    service,
    medium,
  };
  if (medium === "water") {
    props.density = 998.2;
    props.viscosity = 0.001;
  } else if (medium === "air") {
    props.density = 1.2;
    props.viscosity = 0.0000181;
  }
  return [
    {
      op: "create",
      id,
      kind: "MepSystem",
      props,
    },
  ];
}

export function buildPortOps(
  id: string,
  systemId: string,
  pt: Point2,
  z: number,
  kind: "source" | "sink" | "junction",
  medium: string,
): DocOp[] {
  const props: Record<string, Value> = {
    system: { ref: systemId },
    x: roundCoord(pt.x),
    y: roundCoord(pt.y),
    z: roundCoord(z),
    kind,
  };
  if (medium !== "electricity") {
    if (kind === "source") {
      props.pressure = medium === "air" ? 250 : 300000;
    } else if (kind === "sink") {
      props.flow = medium === "air" ? 0.05 : 0.0005;
    }
  }
  return [
    {
      op: "create",
      id,
      kind: "Port",
      props,
    },
  ];
}

export function buildSegmentOps(
  id: string,
  fromPortId: string,
  toPortId: string,
  service: string | null,
  medium: string,
): DocOp[] {
  const props: Record<string, Value> = {
    from: { ref: fromPortId },
    to: { ref: toPortId },
    minor_k: 0,
  };
  if (medium === "air" || service === "supply_air" || service === "return_air") {
    props.shape = "rect";
    props.width = 0.25;
    props.height = 0.15;
    props.roughness = 0.00015;
  } else {
    props.shape = "round";
    props.diameter = service === "drainage" ? 0.1 : medium === "electricity" ? 0.02 : 0.025;
    props.roughness = service === "drainage" ? 0.00015 : medium === "electricity" ? 0.000015 : 0.000045;
  }
  if (service) {
    props.service = service;
  }
  return [
    {
      op: "create",
      id,
      kind: "Segment",
      props,
    },
  ];
}

export function computeBounds(entities: ReadonlyMap<string, Entity>): ModelBounds | null {
  let minX = Infinity;
  let minY = Infinity;
  let minZ = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  let maxZ = -Infinity;

  const include = (x: number, y: number, z: number): void => {
    if (x < minX) minX = x;
    if (y < minY) minY = y;
    if (z < minZ) minZ = z;
    if (x > maxX) maxX = x;
    if (y > maxY) maxY = y;
    if (z > maxZ) maxZ = z;
  };

  for (const entity of entities.values()) {
    if (entity.kind === "Wall") {
      const level = asRef(entity.props.level);
      const levelElev = level ? asNum(entities.get(level)?.props.elevation, 0) : 0;
      const base = levelElev + asNum(entity.props.base_offset, 0);
      const top = base + asNum(entity.props.height, DEFAULT_WALL_HEIGHT);
      const t = wallThickness(entities, entity) * 0.5;
      const x1 = asNum(entity.props.x1);
      const y1 = asNum(entity.props.y1);
      const x2 = asNum(entity.props.x2);
      const y2 = asNum(entity.props.y2);
      include(Math.min(x1, x2) - t, Math.min(y1, y2) - t, base);
      include(Math.max(x1, x2) + t, Math.max(y1, y2) + t, top);
    } else if (entity.kind === "Slab") {
      const level = asRef(entity.props.level);
      const top = level ? asNum(entities.get(level)?.props.elevation, 0) : 0;
      const base = top - asNum(entity.props.thickness, DEFAULT_SLAB_THICKNESS);
      const boundary = asNumList(entity.props.boundary);
      for (let i = 0; i + 1 < boundary.length; i += 2) {
        include(boundary[i]!, boundary[i + 1]!, base);
        include(boundary[i]!, boundary[i + 1]!, top);
      }
    } else if (entity.kind === "Roof" || entity.kind === "RoofPlane") {
      const roofRef = entity.kind === "RoofPlane" ? asRef(entity.props.roof) : null;
      const roofEnt = roofRef ? entities.get(roofRef) : entity;
      const level = roofEnt ? asRef(roofEnt.props.level) : null;
      const levelElev = level ? asNum(entities.get(level)?.props.elevation, 0) : 0;
      const baseElev = levelElev + asNum(entity.props.eave_elevation ?? entity.props.base, 0);
      const slope = asNum(entity.props.slope, 0);
      const angle = asNum(entity.props.angle, 0);
      const thickness = asNum(entity.props.thickness, 0.2);
      const cos = Math.cos(angle);
      const sin = Math.sin(angle);
      const boundary = asNumList(entity.props.boundary);
      if (boundary.length >= 2) {
        const x0 = boundary[0]!;
        const y0 = boundary[1]!;
        for (let i = 0; i + 1 < boundary.length; i += 2) {
          const bx = boundary[i]!;
          const by = boundary[i + 1]!;
          const z0 = baseElev + slope * ((bx - x0) * cos + (by - y0) * sin);
          include(bx, by, z0);
          include(bx, by, z0 + thickness);
        }
      }
    } else if (entity.kind === "Furniture") {
      const level = asRef(entity.props.level);
      const levelElev = level ? asNum(entities.get(level)?.props.elevation, 0) : 0;
      const z0 = levelElev + asNum(entity.props.z_offset, 0);
      const [w, d, h] = resolveFurnitureSize(entities, entity);
      const x = asNum(entity.props.x);
      const y = asNum(entity.props.y);
      const angle = asNum(entity.props.angle, 0);
      const ux = Math.cos(angle) * w * 0.5;
      const uy = Math.sin(angle) * w * 0.5;
      const vx = -Math.sin(angle) * d * 0.5;
      const vy = Math.cos(angle) * d * 0.5;
      for (const sx of [-1, 1]) {
        for (const sy of [-1, 1]) {
          const cx = x + sx * ux + sy * vx;
          const cy = y + sx * uy + sy * vy;
          include(cx, cy, z0);
          include(cx, cy, z0 + h);
        }
      }
    } else if (entity.kind === "Column") {
      const x = asNum(entity.props.x);
      const y = asNum(entity.props.y);
      const b = asNum(entity.props.section_b, 0.3) * 0.5;
      const h = asNum(entity.props.section_h, 0.3) * 0.5;
      const baseRef = asRef(entity.props.base);
      const topRef = asRef(entity.props.top);
      const z0 = baseRef ? asNum(entities.get(baseRef)?.props.elevation, 0) : 0;
      const z1 = topRef ? asNum(entities.get(topRef)?.props.elevation, z0 + 3) : z0 + 3;
      include(x - b, y - h, z0);
      include(x + b, y + h, z1);
    } else if (entity.kind === "Beam") {
      const level = asRef(entity.props.level);
      const top = (level ? asNum(entities.get(level)?.props.elevation, 0) : 0) - asNum(entity.props.z_offset, 0);
      const base = top - asNum(entity.props.section_h, 0.3);
      const b = asNum(entity.props.section_b, 0.2) * 0.5;
      const x1 = asNum(entity.props.x1);
      const y1 = asNum(entity.props.y1);
      const x2 = asNum(entity.props.x2);
      const y2 = asNum(entity.props.y2);
      include(Math.min(x1, x2) - b, Math.min(y1, y2) - b, base);
      include(Math.max(x1, x2) + b, Math.max(y1, y2) + b, top);
    } else if (entity.kind === "Stair" || entity.kind === "StairFlight") {
      const stairEnt = entity.kind === "StairFlight" ? entities.get(asRef(entity.props.stair) ?? "") : entity;
      if (entity.props.x === undefined && entity.kind === "Stair") continue;
      const x = asNum(entity.props.x);
      const y = asNum(entity.props.y);
      const baseRef = stairEnt ? asRef(stairEnt.props.base) : null;
      const topRef = stairEnt ? asRef(stairEnt.props.top) : null;
      const z0 = baseRef ? asNum(entities.get(baseRef)?.props.elevation, 0) : 0;
      const z1 = topRef ? asNum(entities.get(topRef)?.props.elevation, z0 + 3) : z0 + 3;
      const len = asNum(entity.props.riser_count, 1) * asNum(entity.props.tread, 0.28);
      const w = asNum(entity.props.width, 1.0) * 0.5;
      const ang = asNum(entity.props.angle, 0);
      const dx = Math.cos(ang) * len;
      const dy = Math.sin(ang) * len;
      include(Math.min(x, x + dx) - w, Math.min(y, y + dy) - w, z0);
      include(Math.max(x, x + dx) + w, Math.max(y, y + dy) + w, z1);
    } else if (entity.kind === "Grid") {
      include(asNum(entity.props.x1), asNum(entity.props.y1), 0);
      include(asNum(entity.props.x2), asNum(entity.props.y2), 0);
    } else if (entity.kind === "Space") {
      const level = asRef(entity.props.level);
      const z = level ? asNum(entities.get(level)?.props.elevation, 0) : 0;
      include(asNum(entity.props.x), asNum(entity.props.y), z);
    } else if (entity.kind === "Port") {
      include(asNum(entity.props.x), asNum(entity.props.y), asNum(entity.props.z));
    } else if (entity.kind === "Chimney") {
      const level = asRef(entity.props.level);
      const z0 = level ? asNum(entities.get(level)?.props.elevation, 0) : 0;
      const h = asNum(entity.props.height, 4.6);
      const hw = asNum(entity.props.width, 0.8) * 0.5;
      const hd = asNum(entity.props.depth, 0.8) * 0.5;
      const cx = asNum(entity.props.x);
      const cy = asNum(entity.props.y);
      include(cx - hw, cy - hd, z0);
      include(cx + hw, cy + hd, z0 + h);
    } else if (entity.kind === "CurtainWall") {
      const level = asRef(entity.props.level);
      const z0 = level ? asNum(entities.get(level)?.props.elevation, 0) : 0;
      const h = asNum(entity.props.height, DEFAULT_WALL_HEIGHT);
      include(Math.min(asNum(entity.props.x1), asNum(entity.props.x2)), Math.min(asNum(entity.props.y1), asNum(entity.props.y2)), z0);
      include(Math.max(asNum(entity.props.x1), asNum(entity.props.x2)), Math.max(asNum(entity.props.y1), asNum(entity.props.y2)), z0 + h);
    } else if (entity.kind === "Railing") {
      const path = asNumList(entity.props.path);
      const h = asNum(entity.props.height, 1.0);
      for (let i = 0; i + 2 < path.length; i += 3) {
        include(path[i]!, path[i + 1]!, path[i + 2]!);
        include(path[i]!, path[i + 1]!, path[i + 2]! + h);
      }
    }
  }

  for (const pt of collectPlacedShapeVertices(entities)) {
    include(pt[0], pt[1], pt[2]);
  }

  if (!Number.isFinite(minX)) return null;
  return {
    min: [minX, minY, minZ],
    max: [maxX, maxY, maxZ],
  };
}
