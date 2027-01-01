import { parseMeasurement } from "bim-wasm";
import type { StudioStore } from "../state/store";
import type { InferKind, InferResult, ToolId } from "../state/types";
import {
  type CameraLike,
  type Vec3,
  add3,
  applyLinearMat4,
  applyMat4,
  cameraBasis,
  cameraRay,
  cleanVec3,
  closestParamOnLine,
  computeFaceOffsetDistance,
  cross3,
  dist3,
  dot3,
  getActiveLevelElevation,
  getShapeEdgeData,
  getShapeFaceData,
  getShapeSelection,
  getShapeVertices,
  getShapeWorldEdge,
  len3,
  normalize3,
  parseScaleFactors,
  planeBasis,
  projectPoint,
  projectSegment,
  rayPlaneIntersect,
  resolveShapeTarget,
  scale3,
  sub3,
} from "./sketchMath";

type ParsedMeasurement =
  | { kind: "length"; value: number }
  | { kind: "lengths"; a: number; b: number }
  | { kind: "angle"; value: number }
  | { kind: "array"; count: number }
  | { kind: "divide"; count: number };

const TIP_LABELS: Readonly<Record<InferKind, string>> = {
  endpoint: "Endpoint",
  midpoint: "Midpoint",
  intersection: "Intersection",
  on_edge: "On Edge",
  guide: "Guide",
  axis_x: "On Red Axis",
  axis_y: "On Green Axis",
  axis_z: "On Blue Axis",
  parallel: "Parallel",
  perpendicular: "Perpendicular",
  on_face: "On Face",
  ground: "Ground",
  none: "",
};

const AXIS_COLORS: Readonly<Record<"axis_x" | "axis_y" | "axis_z", string>> = {
  axis_x: "#dc2626",
  axis_y: "#16a34a",
  axis_z: "#2563eb",
};

const GUIDE_MAGENTA = "#c026d3";
const COPY_TEAL = "#0f766e";

export function isDirectModelTool(tool: ToolId): boolean {
  return (
    tool === "line" ||
    tool === "rect" ||
    tool === "circle" ||
    tool === "arc" ||
    tool === "pushpull" ||
    tool === "move" ||
    tool === "rotate" ||
    tool === "scale" ||
    tool === "offset" ||
    tool === "followme" ||
    tool === "tape" ||
    tool === "eraser" ||
    tool === "paint"
  );
}

interface DrawTarget {
  readonly shapeId: string;
  readonly invTransform: readonly number[];
  readonly worldTransform: readonly number[];
  readonly existing: boolean;
}

interface ShapeSelectionPayload {
  readonly faces?: number[];
  readonly edges?: [number, number][];
  readonly vertices?: number[];
}

interface LineState {
  readonly kind: "line";
  target: DrawTarget;
  start: [number, number, number];
}

interface RectState {
  readonly kind: "rect";
  target: DrawTarget;
  corner: [number, number, number];
  uAxis: [number, number, number];
  vAxis: [number, number, number];
  normal: [number, number, number];
}

interface CircleState {
  readonly kind: "circle";
  target: DrawTarget;
  centre: [number, number, number];
  normal: [number, number, number];
}

interface ArcState {
  readonly kind: "arc";
  target: DrawTarget;
  centre: [number, number, number];
  normal: [number, number, number];
  start: [number, number, number] | null;
}

interface PushPullState {
  readonly kind: "pushpull";
  shapeId: string;
  origin: [number, number, number];
  worldNormal: [number, number, number];
  localNormal: [number, number, number];
  worldScalePerLocal: number;
  normalSign: 1 | -1;
  faceId: number;
  worldLoops: [number, number, number][][];
  newFace: boolean;
  lastHoverLocalDist: number;
}

interface MoveState {
  readonly kind: "move";
  shapeId: string;
  invTransform: readonly number[];
  selection: ShapeSelectionPayload;
  start: [number, number, number];
  copy: boolean;
}

interface RotateState {
  readonly kind: "rotate";
  shapeId: string;
  invTransform: readonly number[];
  selection: ShapeSelectionPayload;
  centre: [number, number, number];
  start: [number, number, number] | null;
  copy: boolean;
}

interface ScaleState {
  readonly kind: "scale";
  shapeId: string;
  invTransform: readonly number[];
  selection: ShapeSelectionPayload;
  origin: [number, number, number];
  refDist: number;
}

interface OffsetState {
  readonly kind: "offset";
  shapeId: string;
  worldTransform: readonly number[];
  invTransform: readonly number[];
  faceId: number;
  originWorld: [number, number, number];
  originLocal: [number, number, number];
  worldNormal: [number, number, number];
  localNormal: [number, number, number];
  localOuter: [number, number, number][];
  worldLoops: [number, number, number][][];
  lastHoverLocalDist: number;
}

interface FollowMeState {
  readonly kind: "followme";
  shapeId: string;
  invTransform: readonly number[];
  faceId: number;
  worldLoops: [number, number, number][][];
  pathWorld: [number, number, number][];
}

interface TapeState {
  readonly kind: "tape";
  start: [number, number, number];
  direction: [number, number, number] | null;
}

type LastCopyState =
  | {
      readonly kind: "move";
      readonly shapeId: string;
      readonly selection: ShapeSelectionPayload;
      readonly localVec: [number, number, number];
      readonly historyId: number;
      readonly historyIndex: number;
    }
  | {
      readonly kind: "rotate";
      readonly shapeId: string;
      readonly selection: ShapeSelectionPayload;
      readonly centreLocal: [number, number, number];
      readonly axisLocal: [number, number, number];
      readonly angle: number;
      readonly historyId: number;
      readonly historyIndex: number;
    };

type ToolState =
  | LineState
  | RectState
  | CircleState
  | ArcState
  | PushPullState
  | MoveState
  | RotateState
  | ScaleState
  | OffsetState
  | FollowMeState
  | TapeState
  | null;

export interface DirectModelCallbacks {
  readonly getCamera: () => CameraLike;
  readonly getViewportSize: () => { width: number; height: number };
  readonly onTipChange: (tip: string) => void;
  readonly onMeasurementsChange: (text: string) => void;
}

export class DirectModelController {
  private readonly overlay: HTMLCanvasElement;
  private readonly ctx: CanvasRenderingContext2D | null;
  private readonly store: StudioStore;
  private readonly cb: DirectModelCallbacks;

  private state: ToolState = null;
  private lastCopy: LastCopyState | null = null;
  private lastTool: ToolId = "select";
  private lastPointer: [number, number] | null = null;
  private lastInfer: InferResult | null = null;
  private referenceEdge: readonly [[number, number, number], [number, number, number]] | null = null;
  private measurements = "";
  private lastPushPullDist = 0;
  private modTapCandidate = false;
  private activePushPullHoverDist = 0;

  constructor(overlay: HTMLCanvasElement, store: StudioStore, cb: DirectModelCallbacks) {
    this.overlay = overlay;
    this.ctx = overlay.getContext("2d");
    this.store = store;
    this.cb = cb;
  }

  isMidOperation(): boolean {
    return this.state !== null;
  }

  getMeasurements(): string {
    return this.measurements;
  }

  syncSize(): void {
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const { width, height } = this.cb.getViewportSize();
    const tw = Math.max(1, Math.round(width * dpr));
    const th = Math.max(1, Math.round(height * dpr));
    if (this.overlay.width !== tw || this.overlay.height !== th) {
      this.overlay.width = tw;
      this.overlay.height = th;
    }
    this.render();
  }

  syncTool(tool: ToolId): void {
    if (tool !== this.lastTool) {
      this.lastTool = tool;
      this.resetState(false, true);
      if (!isDirectModelTool(tool)) {
        this.lastInfer = null;
        this.referenceEdge = null;
        this.cb.onTipChange("");
      } else if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
      this.render();
    }
  }

  cancel(): void {
    this.resetState(true, true);
    this.render();
  }

  private resetState(clearTip: boolean, clearLastCopy = false): void {
    this.state = null;
    if (clearLastCopy) {
      this.lastCopy = null;
    }
    this.modTapCandidate = false;
    this.activePushPullHoverDist = 0;
    this.setMeasurements("");
    if (clearTip) {
      this.cb.onTipChange("");
    }
  }

  private setMeasurements(text: string): void {
    if (this.measurements === text) return;
    this.measurements = text;
    this.cb.onMeasurementsChange(text);
  }

  onPointerMove(cssX: number, cssY: number): void {
    this.lastPointer = [cssX, cssY];
    if (!isDirectModelTool(this.store.getActiveTool())) return;
    this.updateInference(cssX, cssY);
    this.render();
  }

  onPointerLeave(): void {
    this.lastPointer = null;
    if (!this.state) {
      this.lastInfer = null;
      this.cb.onTipChange("");
    }
    this.render();
  }

  onCameraChanged(): void {
    if (this.lastPointer && isDirectModelTool(this.store.getActiveTool())) {
      this.updateInference(this.lastPointer[0], this.lastPointer[1]);
    }
    this.render();
  }

  onModifierKeyDown(ev: KeyboardEvent): void {
    if (ev.key === "Control" || ev.key === "Meta") {
      if (!ev.repeat) {
        this.modTapCandidate = true;
      }
    } else if (this.modTapCandidate) {
      this.modTapCandidate = false;
    }
  }

  onModifierKeyUp(ev: KeyboardEvent): void {
    if (ev.key !== "Control" && ev.key !== "Meta") return;
    const wasTap = this.modTapCandidate;
    this.modTapCandidate = false;
    if (!wasTap || !this.state) return;
    if (this.state.kind === "pushpull") {
      this.state.newFace = !this.state.newFace;
      this.render();
    } else if (this.state.kind === "move" || this.state.kind === "rotate") {
      this.state.copy = !this.state.copy;
      this.render();
    }
  }

  private isLastCopyValid(): boolean {
    if (!this.lastCopy) return false;
    const idx = this.store.getHistoryIndex();
    const entry = this.store.getHistory()[idx];
    return idx === this.lastCopy.historyIndex && entry?.id === this.lastCopy.historyId;
  }

  /** Handles typed characters / backspace / enter when a direct-modelling tool is mid-operation or awaiting an array count. */
  handleKeyDown(ev: KeyboardEvent): boolean {
    const mod = ev.ctrlKey || ev.metaKey;
    if (mod || ev.altKey) return false;

    if (!this.state) {
      if (!this.lastCopy) return false;
      if (!this.isLastCopyValid()) {
        this.lastCopy = null;
        return false;
      }
      if (ev.key === "Enter") {
        if (this.measurements.trim().length > 0) {
          ev.preventDefault();
          this.applyLastCopyMeasurements(this.measurements);
          return true;
        }
        return false;
      }
      if (ev.key === "Backspace") {
        if (this.measurements.length > 0) {
          ev.preventDefault();
          this.setMeasurements(this.measurements.slice(0, -1));
          return true;
        }
        return false;
      }
      if (ev.key.length === 1 && ev.key !== " ") {
        if (ev.shiftKey && ev.key.toLowerCase() === "z") {
          return false;
        }
        // Only intercept characters that begin an array/divide entry (x5, 5x, /5) when idle so tool shortcuts keep working.
        if (this.measurements.length === 0 && !/^[xX/0-9]$/.test(ev.key)) {
          return false;
        }
        ev.preventDefault();
        this.setMeasurements(this.measurements + ev.key);
        return true;
      }
      return false;
    }

    if (ev.key === "Enter") {
      if (this.measurements.trim().length > 0) {
        ev.preventDefault();
        this.applyMeasurements(this.measurements);
        return true;
      }
      if (this.state.kind === "followme") {
        ev.preventDefault();
        this.commitFollowMe(this.state);
        return true;
      }
      return false;
    }
    if (ev.key === "Backspace") {
      if (this.measurements.length > 0) {
        ev.preventDefault();
        this.setMeasurements(this.measurements.slice(0, -1));
        return true;
      }
      return false;
    }
    if (ev.key.length === 1 && ev.key !== " ") {
      // Reserve Shift+Z for zoom-extents even if a tool is waiting.
      if (ev.shiftKey && ev.key.toLowerCase() === "z") {
        return false;
      }
      ev.preventDefault();
      this.setMeasurements(this.measurements + ev.key);
      return true;
    }
    return false;
  }

  setMeasurementsFromInput(text: string): void {
    this.measurements = text;
  }

  submitMeasurementsFromInput(): void {
    if (this.state) {
      this.applyMeasurements(this.measurements);
    } else if (this.lastCopy && this.isLastCopyValid()) {
      this.applyLastCopyMeasurements(this.measurements);
    }
  }

  private currentFrom(): [number, number, number] | null {
    if (!this.state) return null;
    switch (this.state.kind) {
      case "line":
        return this.state.start;
      case "rect":
        return this.state.corner;
      case "circle":
        return this.state.centre;
      case "arc":
        return this.state.start ?? this.state.centre;
      case "pushpull":
        return this.state.origin;
      case "move":
        return this.state.start;
      case "rotate":
        return this.state.start ?? this.state.centre;
      case "scale":
        return this.state.origin;
      case "offset":
        return this.state.originWorld;
      case "followme":
        return this.state.pathWorld.length > 0
          ? this.state.pathWorld[this.state.pathWorld.length - 1]!
          : null;
      case "tape":
        return this.state.start;
    }
  }

  private updateInference(cssX: number, cssY: number): InferResult | null {
    const cam = this.cb.getCamera();
    const { width, height } = this.cb.getViewportSize();
    if (width <= 0 || height <= 0) return null;
    const levelElev = getActiveLevelElevation(this.store.getEntitiesMap(), this.store.getActiveLevelId());
    const from = this.currentFrom();
    const query: Record<string, unknown> = {
      camera: { eye: cam.eye, target: cam.target, fov: cam.fov, width, height },
      cursor: [cssX, cssY],
      level_elevation: levelElev,
    };
    if (from) query.from = from;
    if (this.referenceEdge) query.reference_edge = this.referenceEdge;

    let result: InferResult;
    try {
      result = JSON.parse(this.store.getModel().infer(JSON.stringify(query))) as InferResult;
    } catch {
      return null;
    }
    this.lastInfer = result;

    if (
      (result.kind === "on_edge" || result.kind === "endpoint" || result.kind === "midpoint") &&
      result.ref &&
      "index" in result.ref
    ) {
      const edge = getShapeWorldEdge(this.store.getEntitiesMap(), result.ref.entity, result.ref.index);
      if (edge) {
        this.referenceEdge = edge;
      }
    }

    if (this.state?.kind === "pushpull") {
      this.activePushPullHoverDist = this.computePushPullLocalDist(this.state, cssX, cssY, result);
      this.state.lastHoverLocalDist = this.activePushPullHoverDist;
    } else if (this.state?.kind === "offset") {
      this.state.lastHoverLocalDist = this.computeOffsetLocalDist(this.state, cssX, cssY);
    }

    this.cb.onTipChange(TIP_LABELS[result.kind] ?? "");
    return result;
  }

  private resolveTarget(inf: InferResult): DrawTarget {
    if (inf.ref && "entity" in inf.ref) {
      const resolved = resolveShapeTarget(this.store.getEntitiesMap(), inf.ref.entity);
      if (resolved) {
        return {
          shapeId: resolved.shapeId,
          worldTransform: resolved.worldTransform,
          invTransform: resolved.invTransform,
          existing: true,
        };
      }
    }
    const id = this.store.allocateShapeId();
    const identity = [
      1, 0, 0, 0,
      0, 1, 0, 0,
      0, 0, 1, 0,
      0, 0, 0, 1,
    ];
    return { shapeId: id, worldTransform: identity, invTransform: identity, existing: false };
  }

  private faceNormalFromInfer(inf: InferResult): [number, number, number] | null {
    if (inf.kind !== "on_face" || !inf.ref || !("id" in inf.ref)) return null;
    const target = resolveShapeTarget(this.store.getEntitiesMap(), inf.ref.entity);
    if (!target) return null;
    const data = getShapeFaceData(target, inf.ref.id);
    return data ? data.worldNormal : null;
  }

  private toLocalPoint(target: DrawTarget, p: Vec3): [number, number, number] {
    return target.existing ? applyMat4(target.invTransform, p) : [p[0], p[1], p[2]];
  }

  private toLocalVec(target: DrawTarget, v: Vec3): [number, number, number] {
    return target.existing ? applyLinearMat4(target.invTransform, v) : [v[0], v[1], v[2]];
  }

  private computePushPullLocalDist(
    st: PushPullState,
    cssX: number,
    cssY: number,
    inf: InferResult | null,
  ): number {
    let worldDist = 0;
    if (
      inf &&
      inf.point &&
      (inf.kind === "endpoint" ||
        inf.kind === "midpoint" ||
        inf.kind === "intersection" ||
        inf.kind === "on_edge" ||
        inf.kind === "guide")
    ) {
      worldDist = dot3(sub3(inf.point, st.origin), st.worldNormal);
    } else {
      const { width, height } = this.cb.getViewportSize();
      const basis = cameraBasis(this.cb.getCamera(), width, height);
      if (basis) {
        const ray = cameraRay(basis, cssX, cssY);
        worldDist = closestParamOnLine(basis.eye, ray, st.origin, st.worldNormal);
      }
    }
    return (worldDist / st.worldScalePerLocal) * st.normalSign;
  }

  private resolveTransformShape(
    inf: InferResult,
  ): { shapeId: string; invTransform: readonly number[]; selection: ShapeSelectionPayload; vertices: [number, number, number][]; worldTransform: readonly number[] } | null {
    const entities = this.store.getEntitiesMap();
    const selected = this.store.getSelectedEntity();
    let candidateId: string | null = null;
    if (selected && selected.kind === "Shape") {
      candidateId = selected.id;
    } else if (inf.ref && "entity" in inf.ref) {
      const hovered = entities.get(inf.ref.entity);
      if (hovered && hovered.kind === "Shape") {
        candidateId = hovered.id;
      }
    }
    if (!candidateId) {
      this.store.setLastError("Select a Shape before using this tool");
      return null;
    }
    const target = resolveShapeTarget(entities, candidateId);
    if (!target) {
      this.store.setLastError(`Cannot resolve transform for Shape ${candidateId}`);
      return null;
    }
    const selection = getShapeSelection(target.shape);
    if (!selection) {
      this.store.setLastError(`Shape ${candidateId} has no geometry to transform`);
      return null;
    }
    return {
      shapeId: target.shapeId,
      invTransform: target.invTransform,
      worldTransform: target.worldTransform,
      selection,
      vertices: getShapeVertices(target.shape),
    };
  }

  private computeOffsetLocalDist(st: OffsetState, cssX: number, cssY: number): number {
    const { width, height } = this.cb.getViewportSize();
    const basis = cameraBasis(this.cb.getCamera(), width, height);
    if (!basis) return 0;
    const ray = cameraRay(basis, cssX, cssY);
    const hitWorld = rayPlaneIntersect(basis.eye, ray, st.originWorld, st.worldNormal);
    if (!hitWorld) return 0;
    const hitLocal = applyMat4(st.invTransform, hitWorld);
    return computeFaceOffsetDistance(st.localOuter, st.localNormal, st.originLocal, hitLocal);
  }

  private computeRotateAngle(st: RotateState, curWorld: Vec3): number {
    if (!st.start) return 0;
    const a = normalize3([st.start[0] - st.centre[0], st.start[1] - st.centre[1], 0]);
    const b = normalize3([curWorld[0] - st.centre[0], curWorld[1] - st.centre[1], 0]);
    if (!a || !b) return 0;
    return Math.atan2(a[0] * b[1] - a[1] * b[0], a[0] * b[0] + a[1] * b[1]);
  }

  onClick(cssX: number, cssY: number): void {
    const tool = this.store.getActiveTool();
    if (!isDirectModelTool(tool)) return;
    const inf = this.updateInference(cssX, cssY);
    if (!inf) return;

    this.lastCopy = null;

    if (tool === "pushpull") {
      this.handlePushPullClick(cssX, cssY, inf);
      this.render();
      return;
    }
    if (tool === "offset") {
      this.handleOffsetClick(cssX, cssY, inf);
      this.render();
      return;
    }
    if (tool === "followme") {
      this.handleFollowMeClick(inf);
      this.render();
      return;
    }
    if (tool === "eraser") {
      this.handleEraserClick(inf);
      this.render();
      return;
    }
    if (tool === "paint") {
      this.handlePaintClick(inf);
      this.render();
      return;
    }

    if (!inf.point) return;
    const pt: [number, number, number] = [inf.point[0], inf.point[1], inf.point[2]];

    if (tool === "line") {
      if (!this.state || this.state.kind !== "line") {
        this.state = {
          kind: "line",
          target: this.resolveTarget(inf),
          start: pt,
        };
        this.setMeasurements("");
      } else {
        if (dist3(pt, this.state.start) > 1e-6) {
          this.commitLine(this.state, pt);
        }
      }
    } else if (tool === "rect") {
      if (!this.state || this.state.kind !== "rect") {
        const n = this.faceNormalFromInfer(inf) ?? [0, 0, 1];
        const basis = planeBasis(n);
        this.state = {
          kind: "rect",
          target: this.resolveTarget(inf),
          corner: pt,
          uAxis: basis.u,
          vAxis: basis.v,
          normal: basis.n,
        };
        this.setMeasurements("");
      } else {
        const d = sub3(pt, this.state.corner);
        const du = dot3(d, this.state.uAxis);
        const dv = dot3(d, this.state.vAxis);
        if (Math.abs(du) > 1e-6 && Math.abs(dv) > 1e-6) {
          this.commitRect(this.state, du, dv);
        }
      }
    } else if (tool === "circle") {
      if (!this.state || this.state.kind !== "circle") {
        const n = this.faceNormalFromInfer(inf) ?? [0, 0, 1];
        this.state = {
          kind: "circle",
          target: this.resolveTarget(inf),
          centre: pt,
          normal: n,
        };
        this.setMeasurements("");
      } else {
        const r = dist3(pt, this.state.centre);
        if (r > 1e-6) {
          this.commitCircle(this.state, r);
        }
      }
    } else if (tool === "arc") {
      if (!this.state || this.state.kind !== "arc") {
        const n = this.faceNormalFromInfer(inf) ?? [0, 0, 1];
        this.state = {
          kind: "arc",
          target: this.resolveTarget(inf),
          centre: pt,
          normal: n,
          start: null,
        };
        this.setMeasurements("");
      } else if (!this.state.start) {
        if (dist3(pt, this.state.centre) > 1e-6) {
          this.state.start = pt;
          this.setMeasurements("");
        }
      } else {
        const angle = this.computeArcAngle(this.state, pt);
        if (Math.abs(angle) > 1e-6) {
          this.commitArc(this.state, angle);
        }
      }
    } else if (tool === "move") {
      if (!this.state || this.state.kind !== "move") {
        const resolved = this.resolveTransformShape(inf);
        if (!resolved) return;
        this.store.clearError();
        this.state = {
          kind: "move",
          shapeId: resolved.shapeId,
          invTransform: resolved.invTransform,
          selection: resolved.selection,
          start: pt,
          copy: false,
        };
        this.setMeasurements("");
      } else {
        const worldVec = sub3(pt, this.state.start);
        if (len3(worldVec) > 1e-6) {
          this.commitMove(this.state, worldVec);
        }
      }
    } else if (tool === "rotate") {
      if (!this.state || this.state.kind !== "rotate") {
        const resolved = this.resolveTransformShape(inf);
        if (!resolved) return;
        this.store.clearError();
        this.state = {
          kind: "rotate",
          shapeId: resolved.shapeId,
          invTransform: resolved.invTransform,
          selection: resolved.selection,
          centre: pt,
          start: null,
          copy: false,
        };
        this.setMeasurements("");
      } else if (!this.state.start) {
        if (Math.hypot(pt[0] - this.state.centre[0], pt[1] - this.state.centre[1]) > 1e-6) {
          this.state.start = pt;
          this.setMeasurements("");
        }
      } else {
        const angle = this.computeRotateAngle(this.state, pt);
        if (Math.abs(angle) > 1e-6) {
          this.commitRotate(this.state, angle);
        }
      }
    } else if (tool === "scale") {
      if (!this.state || this.state.kind !== "scale") {
        const resolved = this.resolveTransformShape(inf);
        if (!resolved) return;
        let maxDist = 0;
        for (const lv of resolved.vertices) {
          const wv = applyMat4(resolved.worldTransform, lv);
          const d = dist3(wv, pt);
          if (d > maxDist) maxDist = d;
        }
        this.store.clearError();
        this.state = {
          kind: "scale",
          shapeId: resolved.shapeId,
          invTransform: resolved.invTransform,
          selection: resolved.selection,
          origin: pt,
          refDist: maxDist > 1e-6 ? maxDist : 1,
        };
        this.setMeasurements("");
      } else {
        const d = dist3(pt, this.state.origin);
        const factor = d / this.state.refDist;
        if (factor > 1e-6) {
          this.commitScale(this.state, [factor, factor, factor]);
        }
      }
    } else if (tool === "tape") {
      if (!this.state || this.state.kind !== "tape") {
        let direction: [number, number, number] | null = null;
        if (inf.kind === "on_edge" && inf.ref && "index" in inf.ref) {
          const edge = getShapeEdgeData(this.store.getEntitiesMap(), inf.ref.entity, inf.ref.index);
          if (edge) {
            direction = normalize3(sub3(edge.worldEdge[1], edge.worldEdge[0]));
          }
        }
        this.state = {
          kind: "tape",
          start: pt,
          direction,
        };
        this.setMeasurements("");
      } else {
        if (dist3(pt, this.state.start) > 1e-9) {
          this.commitTape(this.state, pt);
        }
      }
    }
    this.render();
  }

  private handleOffsetClick(cssX: number, cssY: number, inf: InferResult): void {
    if (!this.state || this.state.kind !== "offset") {
      if (inf.kind !== "on_face" || !inf.point || !inf.ref || !("id" in inf.ref)) return;
      const target = resolveShapeTarget(this.store.getEntitiesMap(), inf.ref.entity);
      if (!target) return;
      const faceData = getShapeFaceData(target, inf.ref.id);
      if (!faceData || !faceData.localLoops[0]) return;
      const originWorld: [number, number, number] = [inf.point[0], inf.point[1], inf.point[2]];
      this.state = {
        kind: "offset",
        shapeId: target.shapeId,
        worldTransform: target.worldTransform,
        invTransform: target.invTransform,
        faceId: inf.ref.id,
        originWorld,
        originLocal: applyMat4(target.invTransform, originWorld),
        worldNormal: faceData.worldNormal,
        localNormal: faceData.localNormal,
        localOuter: faceData.localLoops[0],
        worldLoops: faceData.worldLoops,
        lastHoverLocalDist: 0,
      };
      this.setMeasurements("");
    } else {
      const d = this.computeOffsetLocalDist(this.state, cssX, cssY);
      if (Math.abs(d) <= 1e-6) return;
      this.commitOffset(this.state, d);
    }
  }

  private handleFollowMeClick(inf: InferResult): void {
    if (!this.state || this.state.kind !== "followme") {
      if (inf.kind !== "on_face" || !inf.ref || !("id" in inf.ref)) return;
      const target = resolveShapeTarget(this.store.getEntitiesMap(), inf.ref.entity);
      if (!target) return;
      const faceData = getShapeFaceData(target, inf.ref.id);
      if (!faceData) return;
      this.store.clearError();
      this.state = {
        kind: "followme",
        shapeId: target.shapeId,
        invTransform: target.invTransform,
        faceId: inf.ref.id,
        worldLoops: faceData.worldLoops,
        pathWorld: [],
      };
      this.setMeasurements("");
      return;
    }
    if (!inf.point) return;
    const pt: [number, number, number] = [inf.point[0], inf.point[1], inf.point[2]];
    const prev = this.state.pathWorld[this.state.pathWorld.length - 1];
    if (prev && dist3(pt, prev) <= 1e-9) return;
    this.state.pathWorld.push(pt);
    if (this.lastPointer) {
      this.updateInference(this.lastPointer[0], this.lastPointer[1]);
    }
  }

  private handleEraserClick(inf: InferResult): void {
    if (
      (inf.kind === "on_edge" || inf.kind === "midpoint") &&
      inf.ref &&
      "index" in inf.ref
    ) {
      const edge = getShapeEdgeData(this.store.getEntitiesMap(), inf.ref.entity, inf.ref.index);
      if (!edge) return;
      const ok = this.store.commitSketch(
        `Erase edge ${edge.pair[0]}-${edge.pair[1]} on ${edge.shapeId}`,
        [{ op: "erase", shape: edge.shapeId, edges: [edge.pair] }],
      );
      if (ok && this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
      return;
    }
    if (inf.kind === "guide" && inf.ref && "entity" in inf.ref) {
      const ok = this.store.deleteEntity(inf.ref.entity);
      if (ok && this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  private handlePaintClick(inf: InferResult): void {
    if (inf.kind !== "on_face" || !inf.ref || !("id" in inf.ref)) return;
    const target = resolveShapeTarget(this.store.getEntitiesMap(), inf.ref.entity);
    if (!target) return;
    const ok = this.store.paintFace(target.shapeId, inf.ref.id);
    if (ok && this.lastPointer) {
      this.updateInference(this.lastPointer[0], this.lastPointer[1]);
    }
  }

  onDoubleClick(cssX: number, cssY: number): void {
    if (this.store.getActiveTool() !== "pushpull") return;
    if (Math.abs(this.lastPushPullDist) <= 1e-9) return;

    let shapeId: string;
    let faceId: number;
    let newFace = false;

    if (this.state?.kind === "pushpull") {
      shapeId = this.state.shapeId;
      faceId = this.state.faceId;
      newFace = this.state.newFace;
    } else {
      const inf = this.updateInference(cssX, cssY);
      if (!inf || inf.kind !== "on_face" || !inf.ref || !("id" in inf.ref)) return;
      const target = resolveShapeTarget(this.store.getEntitiesMap(), inf.ref.entity);
      if (!target) return;
      shapeId = target.shapeId;
      faceId = inf.ref.id;
    }

    const cmd: Record<string, unknown> = {
      op: "pushpull",
      shape: shapeId,
      face: faceId,
      distance: this.lastPushPullDist,
    };
    if (newFace) cmd.new = true;
    const ok = this.store.commitSketch(
      `Push/Pull ${shapeId} face ${faceId} (${this.lastPushPullDist.toFixed(3)} m)`,
      [cmd],
    );
    if (ok) {
      this.resetState(false);
    }
    this.render();
  }

  private handlePushPullClick(cssX: number, cssY: number, inf: InferResult): void {
    if (!this.state || this.state.kind !== "pushpull") {
      if (inf.kind !== "on_face" || !inf.point || !inf.ref || !("id" in inf.ref)) return;
      const target = resolveShapeTarget(this.store.getEntitiesMap(), inf.ref.entity);
      if (!target) return;
      const faceData = getShapeFaceData(target, inf.ref.id);
      if (!faceData) return;
      const mappedN = applyLinearMat4(target.worldTransform, faceData.localNormal);
      const worldScalePerLocal = Math.max(1e-9, len3(mappedN));
      const mappedUnit = scale3(mappedN, 1 / worldScalePerLocal);
      const normalSign: 1 | -1 = dot3(mappedUnit, faceData.worldNormal) >= 0 ? 1 : -1;
      this.state = {
        kind: "pushpull",
        shapeId: target.shapeId,
        origin: [inf.point[0], inf.point[1], inf.point[2]],
        worldNormal: faceData.worldNormal,
        localNormal: faceData.localNormal,
        worldScalePerLocal,
        normalSign,
        faceId: inf.ref.id,
        worldLoops: faceData.worldLoops,
        newFace: false,
        lastHoverLocalDist: 0,
      };
      this.activePushPullHoverDist = 0;
      this.setMeasurements("");
    } else {
      const d = this.computePushPullLocalDist(this.state, cssX, cssY, inf);
      if (Math.abs(d) <= 1e-6) {
        // Zero-distance click commits nothing and keeps state ready for a possible double-click.
        return;
      }
      this.commitPushPull(this.state, d);
    }
  }

  private computeArcAngle(st: ArcState, cur: Vec3): number {
    if (!st.start) return 0;
    const n = normalize3(st.normal) ?? [0, 0, 1];
    const v0 = sub3(st.start, st.centre);
    const a = normalize3(sub3(v0, scale3(n, dot3(v0, n))));
    const v1 = sub3(cur, st.centre);
    const b = normalize3(sub3(v1, scale3(n, dot3(v1, n))));
    if (!a || !b) return 0;
    return Math.atan2(dot3(n, cross3(a, b)), dot3(a, b));
  }

  private applyLastCopyMeasurements(raw: string): void {
    const lc = this.lastCopy;
    if (!lc) return;
    if (!this.isLastCopyValid()) {
      this.lastCopy = null;
      return;
    }
    const text = raw.trim();
    if (!text) return;
    let parsed: ParsedMeasurement;
    try {
      parsed = JSON.parse(parseMeasurement(text, "mm", false)) as ParsedMeasurement;
    } catch (err) {
      this.store.setLastError(err instanceof Error ? err.message : String(err));
      return;
    }
    if (parsed.kind !== "array" && parsed.kind !== "divide") {
      this.store.setLastError("Expected an array count such as x5, 5x or /5");
      return;
    }
    this.store.clearError();
    const count = parsed.count;
    let cmd: Record<string, unknown>;
    let label: string;
    if (lc.kind === "move") {
      const vec: [number, number, number] =
        parsed.kind === "divide"
          ? cleanVec3([lc.localVec[0] / count, lc.localVec[1] / count, lc.localVec[2] / count])
          : lc.localVec;
      cmd = {
        op: "move",
        shape: lc.shapeId,
        ...lc.selection,
        vector: vec,
        copy: true,
        array: count,
      };
      label =
        parsed.kind === "divide"
          ? `Move copy ${lc.shapeId} /${count}`
          : `Move copy ${lc.shapeId} x${count}`;
    } else {
      const ang = parsed.kind === "divide" ? lc.angle / count : lc.angle;
      cmd = {
        op: "rotate",
        shape: lc.shapeId,
        ...lc.selection,
        centre: lc.centreLocal,
        axis: lc.axisLocal,
        angle: ang,
        copy: true,
        array: count,
      };
      label =
        parsed.kind === "divide"
          ? `Rotate copy ${lc.shapeId} /${count}`
          : `Rotate copy ${lc.shapeId} x${count}`;
    }
    const res = this.store.replaceSketchHistory(lc.historyId, lc.historyIndex, label, [cmd]);
    if (res) {
      this.lastCopy = {
        ...lc,
        historyId: res.historyId,
        historyIndex: res.historyIndex,
      };
      this.setMeasurements("");
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
      this.render();
    }
  }

  private applyMeasurements(raw: string): void {
    const st = this.state;
    if (!st) {
      this.applyLastCopyMeasurements(raw);
      return;
    }
    const text = raw.trim();
    if (!text) return;

    if (st.kind === "scale") {
      const factors = parseScaleFactors(text);
      if (!factors) {
        this.store.setLastError("Expected a scale factor (e.g. 2) or x,y,z factors (e.g. 2,0.5,3)");
        return;
      }
      this.store.clearError();
      if (factors[0] === 0 || factors[1] === 0 || factors[2] === 0) {
        this.resetState(false);
        this.render();
        return;
      }
      this.commitScale(st, factors);
      this.render();
      return;
    }

    const isAngle = (st.kind === "arc" || st.kind === "rotate") && st.start !== null;
    let parsed: ParsedMeasurement;
    try {
      parsed = JSON.parse(parseMeasurement(text, "mm", isAngle)) as ParsedMeasurement;
    } catch (err) {
      this.store.setLastError(err instanceof Error ? err.message : String(err));
      return;
    }
    this.store.clearError();

    const cur = this.lastInfer?.point ?? null;
    if (st.kind === "line") {
      if (parsed.kind !== "length") {
        this.store.setLastError("Expected a length measurement for Line");
        return;
      }
      if (parsed.value === 0) {
        this.resetState(false);
        this.render();
        return;
      }
      const dir = (cur && normalize3(sub3(cur, st.start))) || [1, 0, 0];
      const end = add3(st.start, scale3(dir, parsed.value));
      this.commitLine(st, end);
    } else if (st.kind === "rect") {
      let a = 0;
      let b = 0;
      if (parsed.kind === "lengths") {
        a = parsed.a;
        b = parsed.b;
      } else if (parsed.kind === "length") {
        a = parsed.value;
        b = parsed.value;
      } else {
        this.store.setLastError("Expected length or width,depth for Rectangle");
        return;
      }
      if (a === 0 || b === 0) {
        this.resetState(false);
        this.render();
        return;
      }
      let su = 1;
      let sv = 1;
      if (cur) {
        const d = sub3(cur, st.corner);
        if (dot3(d, st.uAxis) < 0) su = -1;
        if (dot3(d, st.vAxis) < 0) sv = -1;
      }
      this.commitRect(st, su * a, sv * b);
    } else if (st.kind === "circle") {
      if (parsed.kind !== "length") {
        this.store.setLastError("Expected a radius length for Circle");
        return;
      }
      if (parsed.value === 0) {
        this.resetState(false);
        this.render();
        return;
      }
      this.commitCircle(st, parsed.value);
    } else if (st.kind === "arc") {
      if (!st.start) {
        if (parsed.kind !== "length") {
          this.store.setLastError("Expected a radius length for Arc");
          return;
        }
        if (parsed.value === 0) {
          this.resetState(false);
          this.render();
          return;
        }
        const dir = (cur && normalize3(sub3(cur, st.centre))) || planeBasis(st.normal).u;
        st.start = add3(st.centre, scale3(dir, parsed.value));
        this.setMeasurements("");
      } else {
        if (parsed.kind !== "angle") {
          this.store.setLastError("Expected an angle in degrees for Arc");
          return;
        }
        if (parsed.value === 0) {
          this.resetState(false);
          this.render();
          return;
        }
        const hoverAng = cur ? this.computeArcAngle(st, cur) : 1;
        const sign = hoverAng >= 0 ? 1 : -1;
        this.commitArc(st, sign * parsed.value);
      }
    } else if (st.kind === "pushpull") {
      if (parsed.kind !== "length") {
        this.store.setLastError("Expected a distance for Push/Pull");
        return;
      }
      if (parsed.value === 0) {
        this.resetState(false);
        this.render();
        return;
      }
      const sign = st.lastHoverLocalDist >= 0 ? 1 : -1;
      this.commitPushPull(st, sign * parsed.value);
    } else if (st.kind === "move") {
      if (parsed.kind !== "length") {
        this.store.setLastError("Expected a distance for Move");
        return;
      }
      if (parsed.value === 0) {
        this.resetState(false);
        this.render();
        return;
      }
      const dir = (cur && normalize3(sub3(cur, st.start))) || [1, 0, 0];
      this.commitMove(st, scale3(dir, parsed.value));
    } else if (st.kind === "rotate") {
      if (!st.start) {
        if (parsed.kind !== "length") {
          this.store.setLastError("Expected a reference radius or click start direction for Rotate");
          return;
        }
        if (parsed.value === 0) {
          this.resetState(false);
          this.render();
          return;
        }
        const dir =
          (cur && normalize3([cur[0] - st.centre[0], cur[1] - st.centre[1], 0])) || [1, 0, 0];
        st.start = add3(st.centre, scale3(dir, parsed.value));
        this.setMeasurements("");
      } else {
        if (parsed.kind !== "angle") {
          this.store.setLastError("Expected an angle in degrees for Rotate");
          return;
        }
        if (parsed.value === 0) {
          this.resetState(false);
          this.render();
          return;
        }
        const hoverAng = cur ? this.computeRotateAngle(st, cur) : 1;
        const sign = hoverAng >= 0 ? 1 : -1;
        this.commitRotate(st, sign * parsed.value);
      }
    } else if (st.kind === "offset") {
      if (parsed.kind !== "length") {
        this.store.setLastError("Expected a distance for Offset");
        return;
      }
      if (parsed.value === 0) {
        this.resetState(false);
        this.render();
        return;
      }
      const sign = st.lastHoverLocalDist >= 0 ? 1 : -1;
      this.commitOffset(st, sign * parsed.value);
    } else if (st.kind === "tape") {
      if (parsed.kind !== "length") {
        this.store.setLastError("Expected a length for Tape Measure");
        return;
      }
      if (parsed.value === 0) {
        this.resetState(false);
        this.render();
        return;
      }
      const dir = (cur && normalize3(sub3(cur, st.start))) || [1, 0, 0];
      this.commitTape(st, add3(st.start, scale3(dir, parsed.value)));
    } else if (st.kind === "followme") {
      this.store.setLastError("Click path points and press Enter to sweep Follow Me");
      return;
    }
    this.render();
  }

  private commitLine(st: LineState, endWorld: [number, number, number]): void {
    const cmd = {
      op: "line",
      shape: st.target.shapeId,
      from: this.toLocalPoint(st.target, st.start),
      to: this.toLocalPoint(st.target, endWorld),
    };
    const ok = this.store.commitSketch(`Line on ${st.target.shapeId}`, [cmd]);
    if (ok) {
      this.state = {
        kind: "line",
        target: { ...st.target, existing: true },
        start: endWorld,
      };
      this.setMeasurements("");
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  private commitRect(st: RectState, du: number, dv: number): void {
    const uWorld = scale3(st.uAxis, du);
    const vWorld = scale3(st.vAxis, dv);
    const cmd = {
      op: "rect",
      shape: st.target.shapeId,
      corner: this.toLocalPoint(st.target, st.corner),
      u: this.toLocalVec(st.target, uWorld),
      v: this.toLocalVec(st.target, vWorld),
    };
    const ok = this.store.commitSketch(
      `Rectangle ${Math.abs(du).toFixed(2)}×${Math.abs(dv).toFixed(2)} m`,
      [cmd],
    );
    if (ok) {
      this.resetState(false);
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  private commitCircle(st: CircleState, radius: number): void {
    const cmd = {
      op: "circle",
      shape: st.target.shapeId,
      centre: this.toLocalPoint(st.target, st.centre),
      normal: this.toLocalVec(st.target, st.normal),
      radius,
      segments: 24,
    };
    const ok = this.store.commitSketch(`Circle r=${radius.toFixed(2)} m`, [cmd]);
    if (ok) {
      this.resetState(false);
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  private commitArc(st: ArcState, angle: number): void {
    if (!st.start) return;
    const cmd = {
      op: "arc",
      shape: st.target.shapeId,
      centre: this.toLocalPoint(st.target, st.centre),
      start: this.toLocalPoint(st.target, st.start),
      normal: this.toLocalVec(st.target, st.normal),
      angle,
      segments: 12,
    };
    const ok = this.store.commitSketch(`Arc ${((angle * 180) / Math.PI).toFixed(1)}°`, [cmd]);
    if (ok) {
      this.resetState(false);
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  private commitPushPull(st: PushPullState, localDist: number): void {
    const cmd: Record<string, unknown> = {
      op: "pushpull",
      shape: st.shapeId,
      face: st.faceId,
      distance: localDist,
    };
    if (st.newFace) cmd.new = true;
    const ok = this.store.commitSketch(
      `Push/Pull ${st.shapeId} face ${st.faceId} (${localDist.toFixed(3)} m)`,
      [cmd],
    );
    if (ok) {
      this.lastPushPullDist = localDist;
      this.resetState(false);
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  private commitMove(st: MoveState, worldVec: Vec3): void {
    const localVec = cleanVec3(applyLinearMat4(st.invTransform, worldVec));
    if (len3(localVec) <= 1e-9) return;
    const cmd: Record<string, unknown> = {
      op: "move",
      shape: st.shapeId,
      ...st.selection,
      vector: localVec,
    };
    if (st.copy) cmd.copy = true;
    const label = `${st.copy ? "Copy" : "Move"} ${st.shapeId} (${len3(localVec).toFixed(3)} m)`;
    const res = this.store.commitSketchWithHistory(label, [cmd]);
    if (res) {
      this.resetState(false, true);
      if (st.copy) {
        this.lastCopy = {
          kind: "move",
          shapeId: st.shapeId,
          selection: st.selection,
          localVec,
          historyId: res.historyId,
          historyIndex: res.historyIndex,
        };
      }
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  private commitRotate(st: RotateState, angle: number): void {
    if (Math.abs(angle) <= 1e-9) return;
    const centreLocal = cleanVec3(applyMat4(st.invTransform, st.centre));
    const axisLocal = cleanVec3(applyLinearMat4(st.invTransform, [0, 0, 1]));
    if (len3(axisLocal) <= 1e-12) return;
    const cmd: Record<string, unknown> = {
      op: "rotate",
      shape: st.shapeId,
      ...st.selection,
      centre: centreLocal,
      axis: axisLocal,
      angle,
    };
    if (st.copy) cmd.copy = true;
    const label = `${st.copy ? "Rotate copy" : "Rotate"} ${st.shapeId} ${((angle * 180) / Math.PI).toFixed(1)}°`;
    const res = this.store.commitSketchWithHistory(label, [cmd]);
    if (res) {
      this.resetState(false, true);
      if (st.copy) {
        this.lastCopy = {
          kind: "rotate",
          shapeId: st.shapeId,
          selection: st.selection,
          centreLocal,
          axisLocal,
          angle,
          historyId: res.historyId,
          historyIndex: res.historyIndex,
        };
      }
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  private commitScale(st: ScaleState, factors: readonly [number, number, number]): void {
    if (factors[0] === 0 || factors[1] === 0 || factors[2] === 0) return;
    const originLocal = cleanVec3(applyMat4(st.invTransform, st.origin));
    const cmd: Record<string, unknown> = {
      op: "scale",
      shape: st.shapeId,
      ...st.selection,
      origin: originLocal,
      factors: cleanVec3(factors),
    };
    const ok = this.store.commitSketch(
      `Scale ${st.shapeId} (${factors.map((f) => f.toFixed(2)).join(", ")})`,
      [cmd],
    );
    if (ok) {
      this.resetState(false, true);
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  private commitOffset(st: OffsetState, localDist: number): void {
    if (Math.abs(localDist) <= 1e-9) return;
    const cmd: Record<string, unknown> = {
      op: "offset",
      shape: st.shapeId,
      face: st.faceId,
      distance: localDist,
    };
    const ok = this.store.commitSketch(
      `Offset ${st.shapeId} face ${st.faceId} (${localDist.toFixed(3)} m)`,
      [cmd],
    );
    if (ok) {
      this.resetState(false, true);
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  private commitFollowMe(st: FollowMeState): void {
    if (st.pathWorld.length < 2) {
      this.store.setLastError("Follow Me needs at least 2 path points");
      return;
    }
    const pathLocal = st.pathWorld.map((p) => cleanVec3(applyMat4(st.invTransform, p)));
    const cmd: Record<string, unknown> = {
      op: "followme",
      shape: st.shapeId,
      face: st.faceId,
      path: pathLocal,
    };
    const ok = this.store.commitSketch(`Follow Me ${st.shapeId} face ${st.faceId}`, [cmd]);
    if (ok) {
      this.resetState(false, true);
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  private commitTape(st: TapeState, endWorld: Vec3): void {
    if (dist3(endWorld, st.start) <= 1e-9) return;
    const created = this.store.createGuide(endWorld, st.direction);
    if (created) {
      this.resetState(false, true);
      if (this.lastPointer) {
        this.updateInference(this.lastPointer[0], this.lastPointer[1]);
      }
    }
  }

  // ------------------------------------------------------------------ Overlay Rendering

  render(): void {
    const ctx = this.ctx;
    if (!ctx) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const { width, height } = this.cb.getViewportSize();
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, this.overlay.width, this.overlay.height);
    if (!isDirectModelTool(this.store.getActiveTool())) return;

    const basis = cameraBasis(this.cb.getCamera(), width, height);
    if (!basis) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.lineCap = "round";
    ctx.lineJoin = "round";

    const drawSeg = (a: Vec3, b: Vec3, color: string, lw: number, dash: number[] = []) => {
      const seg = projectSegment(basis, a, b);
      if (!seg) return;
      ctx.save();
      ctx.strokeStyle = color;
      ctx.lineWidth = lw;
      ctx.setLineDash(dash);
      ctx.beginPath();
      ctx.moveTo(seg[0][0], seg[0][1]);
      ctx.lineTo(seg[1][0], seg[1][1]);
      ctx.stroke();
      ctx.restore();
    };

    const inf = this.lastInfer;
    const cur = inf?.point ?? null;
    const from = this.currentFrom();

    // 1. Axis & parallel/perpendicular guide lines.
    if (inf && from && cur) {
      if (inf.kind === "axis_x" || inf.kind === "axis_y" || inf.kind === "axis_z") {
        const dir: Vec3 =
          inf.kind === "axis_x" ? [1, 0, 0] : inf.kind === "axis_y" ? [0, 1, 0] : [0, 0, 1];
        const col = AXIS_COLORS[inf.kind];
        drawSeg(add3(from, scale3(dir, -100)), add3(from, scale3(dir, 100)), col, 2.5);
      } else if (inf.kind === "parallel" || inf.kind === "perpendicular") {
        const dir = normalize3(sub3(cur, from));
        if (dir) {
          drawSeg(
            add3(from, scale3(dir, -100)),
            add3(from, scale3(dir, 100)),
            GUIDE_MAGENTA,
            2,
            [6, 4],
          );
        }
        if (this.referenceEdge) {
          drawSeg(this.referenceEdge[0], this.referenceEdge[1], GUIDE_MAGENTA, 2, [4, 4]);
        }
      }
    }

    // 2. Active tool rubber-band preview.
    const previewColor =
      inf && (inf.kind === "axis_x" || inf.kind === "axis_y" || inf.kind === "axis_z")
        ? AXIS_COLORS[inf.kind]
        : inf && (inf.kind === "parallel" || inf.kind === "perpendicular")
          ? GUIDE_MAGENTA
          : "#1d5bbf";

    if (this.state?.kind === "line" && cur) {
      drawSeg(this.state.start, cur, previewColor, 2);
    } else if (this.state?.kind === "rect" && cur) {
      const d = sub3(cur, this.state.corner);
      const uVec = scale3(this.state.uAxis, dot3(d, this.state.uAxis));
      const vVec = scale3(this.state.vAxis, dot3(d, this.state.vAxis));
      const p0 = this.state.corner;
      const p1 = add3(p0, uVec);
      const p2 = add3(p1, vVec);
      const p3 = add3(p0, vVec);
      drawSeg(p0, p1, previewColor, 1.8);
      drawSeg(p1, p2, previewColor, 1.8);
      drawSeg(p2, p3, previewColor, 1.8);
      drawSeg(p3, p0, previewColor, 1.8);
    } else if (this.state?.kind === "circle" && cur) {
      const r = dist3(cur, this.state.centre);
      if (r > 1e-4) {
        const pb = planeBasis(this.state.normal);
        const segs = 24;
        for (let i = 0; i < segs; i++) {
          const a0 = (i * Math.PI * 2) / segs;
          const a1 = ((i + 1) * Math.PI * 2) / segs;
          const p0 = add3(this.state.centre, add3(scale3(pb.u, Math.cos(a0) * r), scale3(pb.v, Math.sin(a0) * r)));
          const p1 = add3(this.state.centre, add3(scale3(pb.u, Math.cos(a1) * r), scale3(pb.v, Math.sin(a1) * r)));
          drawSeg(p0, p1, previewColor, 1.8);
        }
      }
    } else if (this.state?.kind === "arc" && cur) {
      if (!this.state.start) {
        drawSeg(this.state.centre, cur, previewColor, 1.5, [5, 3]);
      } else {
        const r = dist3(this.state.start, this.state.centre);
        const n = normalize3(this.state.normal) ?? [0, 0, 1];
        const a0Vec = normalize3(sub3(this.state.start, this.state.centre));
        if (a0Vec && r > 1e-4) {
          const b0Vec = cross3(n, a0Vec);
          const angle = this.computeArcAngle(this.state, cur);
          const segs = 12;
          for (let i = 0; i < segs; i++) {
            const t0 = (angle * i) / segs;
            const t1 = (angle * (i + 1)) / segs;
            const p0 = add3(this.state.centre, add3(scale3(a0Vec, Math.cos(t0) * r), scale3(b0Vec, Math.sin(t0) * r)));
            const p1 = add3(this.state.centre, add3(scale3(a0Vec, Math.cos(t1) * r), scale3(b0Vec, Math.sin(t1) * r)));
            drawSeg(p0, p1, previewColor, 1.8);
          }
        }
      }
    } else if (this.state?.kind === "pushpull") {
      const worldShift = scale3(
        this.state.worldNormal,
        this.state.lastHoverLocalDist * this.state.normalSign * this.state.worldScalePerLocal,
      );
      const col = this.state.newFace ? "#0f766e" : "#1d5bbf";
      for (const loop of this.state.worldLoops) {
        const len = loop.length;
        for (let i = 0; i < len; i++) {
          const a = loop[i]!;
          const b = loop[(i + 1) % len]!;
          const a2 = add3(a, worldShift);
          const b2 = add3(b, worldShift);
          drawSeg(a, b, col, 1.2, [4, 3]);
          drawSeg(a2, b2, col, 2);
          drawSeg(a, a2, col, 1.2);
        }
      }
    } else if (this.state?.kind === "move" && cur) {
      const col = this.state.copy ? COPY_TEAL : previewColor;
      drawSeg(this.state.start, cur, col, 2, this.state.copy ? [5, 3] : []);
      if (this.state.copy) {
        const sp = projectPoint(basis, cur);
        if (sp) {
          ctx.save();
          ctx.strokeStyle = COPY_TEAL;
          ctx.lineWidth = 2;
          ctx.beginPath();
          ctx.moveTo(sp[0] + 10, sp[1] - 6);
          ctx.lineTo(sp[0] + 10, sp[1] - 14);
          ctx.moveTo(sp[0] + 6, sp[1] - 10);
          ctx.lineTo(sp[0] + 14, sp[1] - 10);
          ctx.stroke();
          ctx.restore();
        }
      }
    } else if (this.state?.kind === "rotate" && cur) {
      const col = this.state.copy ? COPY_TEAL : previewColor;
      if (!this.state.start) {
        drawSeg(this.state.centre, cur, col, 1.5, [5, 3]);
      } else {
        const r = Math.hypot(
          this.state.start[0] - this.state.centre[0],
          this.state.start[1] - this.state.centre[1],
        );
        const startDir = normalize3([
          this.state.start[0] - this.state.centre[0],
          this.state.start[1] - this.state.centre[1],
          0,
        ]);
        if (startDir && r > 1e-4) {
          const perp: Vec3 = [-startDir[1], startDir[0], 0];
          const segs = 32;
          for (let i = 0; i < segs; i++) {
            const a0 = (i * Math.PI * 2) / segs;
            const a1 = ((i + 1) * Math.PI * 2) / segs;
            const p0 = add3(this.state.centre, add3(scale3(startDir, Math.cos(a0) * r), scale3(perp, Math.sin(a0) * r)));
            const p1 = add3(this.state.centre, add3(scale3(startDir, Math.cos(a1) * r), scale3(perp, Math.sin(a1) * r)));
            drawSeg(p0, p1, col, 1, [3, 3]);
          }
          drawSeg(this.state.centre, this.state.start, col, 1.6);
          const angle = this.computeRotateAngle(this.state, cur);
          const endPt = add3(
            this.state.centre,
            add3(scale3(startDir, Math.cos(angle) * r), scale3(perp, Math.sin(angle) * r)),
          );
          drawSeg(this.state.centre, endPt, col, 2);
          const arcSegs = 16;
          for (let i = 0; i < arcSegs; i++) {
            const t0 = (angle * i) / arcSegs;
            const t1 = (angle * (i + 1)) / arcSegs;
            const p0 = add3(this.state.centre, add3(scale3(startDir, Math.cos(t0) * r), scale3(perp, Math.sin(t0) * r)));
            const p1 = add3(this.state.centre, add3(scale3(startDir, Math.cos(t1) * r), scale3(perp, Math.sin(t1) * r)));
            drawSeg(p0, p1, col, 2.2);
          }
        }
      }
    } else if (this.state?.kind === "scale" && cur) {
      drawSeg(this.state.origin, cur, previewColor, 1.6, [5, 3]);
    } else if (this.state?.kind === "offset") {
      for (const loop of this.state.worldLoops) {
        for (let i = 0; i < loop.length; i++) {
          drawSeg(loop[i]!, loop[(i + 1) % loop.length]!, "#1d5bbf", 1.2, [4, 3]);
        }
      }
      const d = this.state.lastHoverLocalDist;
      const outer = this.state.localOuter;
      if (Math.abs(d) > 1e-4 && outer.length >= 3) {
        const n = this.state.localNormal;
        const m = outer.length;
        const shifted: [number, number, number][] = [];
        for (let i = 0; i < m; i++) {
          const prev = outer[(i + m - 1) % m]!;
          const curr = outer[i]!;
          const next = outer[(i + 1) % m]!;
          const n1 = normalize3(cross3(n, sub3(curr, prev)));
          const n2 = normalize3(cross3(n, sub3(next, curr)));
          if (!n1 || !n2) continue;
          const bis = normalize3(add3(n1, n2));
          if (!bis) continue;
          const cosHalf = Math.max(0.2, dot3(bis, n1));
          const lp = add3(curr, scale3(bis, d / cosHalf));
          shifted.push(applyMat4(this.state.worldTransform, lp));
        }
        if (shifted.length >= 3) {
          for (let i = 0; i < shifted.length; i++) {
            drawSeg(shifted[i]!, shifted[(i + 1) % shifted.length]!, "#1d5bbf", 2);
          }
        }
      }
    } else if (this.state?.kind === "followme") {
      for (const loop of this.state.worldLoops) {
        for (let i = 0; i < loop.length; i++) {
          drawSeg(loop[i]!, loop[(i + 1) % loop.length]!, "#1d5bbf", 1.8);
        }
      }
      const path = this.state.pathWorld;
      for (let i = 0; i + 1 < path.length; i++) {
        drawSeg(path[i]!, path[i + 1]!, "#1d5bbf", 2.4);
      }
      if (path.length > 0 && cur) {
        drawSeg(path[path.length - 1]!, cur, previewColor, 1.8, [5, 3]);
      }
    } else if (this.state?.kind === "tape" && cur) {
      drawSeg(this.state.start, cur, GUIDE_MAGENTA, 1.8, [5, 4]);
      if (this.state.direction) {
        drawSeg(
          add3(cur, scale3(this.state.direction, -50)),
          add3(cur, scale3(this.state.direction, 50)),
          GUIDE_MAGENTA,
          1.4,
          [4, 4],
        );
      }
    } else if (!this.state) {
      const tool = this.store.getActiveTool();
      if (tool === "eraser" && inf && (inf.kind === "on_edge" || inf.kind === "midpoint") && inf.ref && "index" in inf.ref) {
        const edge = getShapeWorldEdge(this.store.getEntitiesMap(), inf.ref.entity, inf.ref.index);
        if (edge) {
          drawSeg(edge[0], edge[1], "#dc2626", 3.2);
        }
      } else if (tool === "paint" && inf && inf.kind === "on_face" && inf.ref && "id" in inf.ref) {
        const target = resolveShapeTarget(this.store.getEntitiesMap(), inf.ref.entity);
        const faceData = target ? getShapeFaceData(target, inf.ref.id) : null;
        if (faceData) {
          for (const loop of faceData.worldLoops) {
            for (let i = 0; i < loop.length; i++) {
              drawSeg(loop[i]!, loop[(i + 1) % loop.length]!, "#1d5bbf", 2.2);
            }
          }
        }
      }
    }

    // 3. Snap glyph at the current inference point.
    if (inf && cur && inf.kind !== "none") {
      const sp = projectPoint(basis, cur);
      if (sp) {
        const [sx, sy] = sp;
        ctx.save();
        if (inf.kind === "endpoint") {
          ctx.fillStyle = "#16a34a";
          ctx.strokeStyle = "#ffffff";
          ctx.lineWidth = 1.5;
          ctx.beginPath();
          ctx.arc(sx, sy, 4.5, 0, Math.PI * 2);
          ctx.fill();
          ctx.stroke();
        } else if (inf.kind === "midpoint") {
          ctx.fillStyle = "#0891b2";
          ctx.strokeStyle = "#ffffff";
          ctx.lineWidth = 1.5;
          ctx.beginPath();
          ctx.arc(sx, sy, 4.5, 0, Math.PI * 2);
          ctx.fill();
          ctx.stroke();
        } else if (inf.kind === "intersection" || inf.kind === "guide") {
          ctx.strokeStyle = inf.kind === "guide" ? GUIDE_MAGENTA : "#dc2626";
          ctx.lineWidth = 2;
          ctx.beginPath();
          ctx.moveTo(sx - 5, sy - 5);
          ctx.lineTo(sx + 5, sy + 5);
          ctx.moveTo(sx + 5, sy - 5);
          ctx.lineTo(sx - 5, sy + 5);
          ctx.stroke();
        } else if (inf.kind === "on_edge") {
          ctx.fillStyle = "#dc2626";
          ctx.strokeStyle = "#ffffff";
          ctx.lineWidth = 1.2;
          ctx.fillRect(sx - 3.5, sy - 3.5, 7, 7);
          ctx.strokeRect(sx - 3.5, sy - 3.5, 7, 7);
        } else if (inf.kind === "on_face") {
          ctx.fillStyle = "#2563eb";
          ctx.strokeStyle = "#ffffff";
          ctx.lineWidth = 1.2;
          ctx.beginPath();
          ctx.moveTo(sx, sy - 5);
          ctx.lineTo(sx + 5, sy);
          ctx.lineTo(sx, sy + 5);
          ctx.lineTo(sx - 5, sy);
          ctx.closePath();
          ctx.fill();
          ctx.stroke();
        } else if (inf.kind === "axis_x" || inf.kind === "axis_y" || inf.kind === "axis_z") {
          ctx.fillStyle = AXIS_COLORS[inf.kind];
          ctx.strokeStyle = "#ffffff";
          ctx.lineWidth = 1.5;
          ctx.beginPath();
          ctx.arc(sx, sy, 4, 0, Math.PI * 2);
          ctx.fill();
          ctx.stroke();
        } else if (inf.kind === "parallel" || inf.kind === "perpendicular") {
          ctx.fillStyle = GUIDE_MAGENTA;
          ctx.strokeStyle = "#ffffff";
          ctx.lineWidth = 1.5;
          ctx.beginPath();
          ctx.arc(sx, sy, 4, 0, Math.PI * 2);
          ctx.fill();
          ctx.stroke();
        }
        ctx.restore();
      }
    }
  }
}
