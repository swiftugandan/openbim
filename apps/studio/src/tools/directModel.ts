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
  closestParamOnLine,
  cross3,
  dist3,
  dot3,
  getActiveLevelElevation,
  getShapeFaceData,
  getShapeWorldEdge,
  len3,
  normalize3,
  planeBasis,
  projectPoint,
  projectSegment,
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

export function isDirectModelTool(tool: ToolId): boolean {
  return (
    tool === "line" ||
    tool === "rect" ||
    tool === "circle" ||
    tool === "arc" ||
    tool === "pushpull"
  );
}

interface DrawTarget {
  readonly shapeId: string;
  readonly invTransform: readonly number[];
  readonly worldTransform: readonly number[];
  readonly existing: boolean;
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

type ToolState = LineState | RectState | CircleState | ArcState | PushPullState | null;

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
      this.resetState(false);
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
    this.resetState(true);
    this.render();
  }

  private resetState(clearTip: boolean): void {
    this.state = null;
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
    if (wasTap && this.state?.kind === "pushpull") {
      this.state.newFace = !this.state.newFace;
      this.render();
    }
  }

  /** Handles typed characters / backspace / enter when a direct-modelling tool is mid-operation. */
  handleKeyDown(ev: KeyboardEvent): boolean {
    if (!this.state) return false;
    const mod = ev.ctrlKey || ev.metaKey;
    if (mod || ev.altKey) return false;

    if (ev.key === "Enter") {
      if (this.measurements.trim().length > 0) {
        ev.preventDefault();
        this.applyMeasurements(this.measurements);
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
    if (!this.state) return;
    this.applyMeasurements(this.measurements);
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

  onClick(cssX: number, cssY: number): void {
    const tool = this.store.getActiveTool();
    if (!isDirectModelTool(tool)) return;
    const inf = this.updateInference(cssX, cssY);
    if (!inf) return;

    if (tool === "pushpull") {
      this.handlePushPullClick(cssX, cssY, inf);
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
    }
    this.render();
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

  private applyMeasurements(raw: string): void {
    const st = this.state;
    if (!st) return;
    const text = raw.trim();
    if (!text) return;
    const isAngle = st.kind === "arc" && st.start !== null;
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
