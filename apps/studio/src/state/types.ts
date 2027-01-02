export type RefValue = { readonly ref: string };

export type Value = number | string | boolean | RefValue | readonly Value[];

export type DocOp =
  | { readonly op: "create"; readonly id: string; readonly kind: string; readonly props?: Record<string, Value> }
  | { readonly op: "set"; readonly id: string; readonly key: string; readonly value: Value }
  | { readonly op: "delete"; readonly id: string };

export interface JsonOpsDoc {
  readonly schema: 4;
  readonly ops: readonly DocOp[];
}

export interface Entity {
  readonly id: string;
  readonly kind: string;
  readonly props: Record<string, Value>;
}

export type ToolId =
  | "select"
  | "wall"
  | "slab"
  | "door"
  | "window"
  | "roof"
  | "roof-plane"
  | "roof-opening"
  | "chimney"
  | "stair"
  | "railing"
  | "foundation"
  | "curtain-wall"
  | "column"
  | "beam"
  | "furniture"
  | "space"
  | "grid"
  | "dimension"
  | "section-marker"
  | "detail-marker"
  | "constraint"
  | "model-link"
  | "port"
  | "segment"
  | "section-box"
  | "line"
  | "rect"
  | "circle"
  | "arc"
  | "pushpull"
  | "move"
  | "rotate"
  | "scale"
  | "offset"
  | "followme"
  | "tape"
  | "eraser"
  | "paint"
  | "orbit"
  | "pan";

export type InspectorTabId =
  | "properties"
  | "visibility"
  | "schedules"
  | "analysis"
  | "catalogues"
  | "collab";

export type RenderStyle = "realistic" | "clay" | "technical";

export interface VisibilityMaskState {
  readonly disciplines: readonly string[];
  readonly hideKinds: readonly string[];
  readonly hideLevels: readonly string[];
}

export type InferKind =
  | "endpoint"
  | "midpoint"
  | "intersection"
  | "on_edge"
  | "guide"
  | "axis_x"
  | "axis_y"
  | "axis_z"
  | "parallel"
  | "perpendicular"
  | "on_face"
  | "ground"
  | "none";

export type InferRef =
  | { readonly entity: string; readonly index: number }
  | { readonly entity: string; readonly id: number }
  | { readonly entity: string };

export interface InferResult {
  readonly point: readonly [number, number, number] | null;
  readonly kind: InferKind;
  readonly ref: InferRef | null;
}

export type ViewMode2D = "plan" | "sheet";

export type ElevationDir = "n" | "s" | "e" | "w";

export type SheetId = "A101" | "A201";

export type View2DSelection =
  | { readonly kind: "plan"; readonly levelId: string }
  | { readonly kind: "elevation"; readonly dir: ElevationDir }
  | { readonly kind: "section"; readonly markerId: string }
  | { readonly kind: "detail"; readonly markerId: string }
  | { readonly kind: "sheet"; readonly sheetId: SheetId };

export type ExportFormat = "svg" | "pdf" | "dxf" | "ifc" | "glb" | "gbxml";

export interface HistoryEntry {
  readonly id: number;
  readonly label: string;
  readonly timestamp: number;
  readonly forwardOps: readonly DocOp[];
  readonly inverseOps: readonly DocOp[];
}

export interface PersistedState {
  readonly schema: 4;
  readonly baseOps: readonly DocOp[];
  readonly entities: readonly Entity[];
  readonly history: readonly HistoryEntry[];
  readonly historyIndex: number;
  readonly activeLevelId: string;
  readonly nextHistoryId: number;
  readonly updatedAt: number;
}

export interface Point2 {
  readonly x: number;
  readonly y: number;
}

export interface ModelBounds {
  readonly min: readonly [number, number, number];
  readonly max: readonly [number, number, number];
}

export type SectionBoxState =
  | {
      readonly min: readonly [number, number, number];
      readonly max: readonly [number, number, number];
    }
  | null;

export interface IssueEntry {
  readonly id: string;
  readonly title: string;
  readonly status: string;
  readonly entities: readonly string[];
}

export interface ValidationViolation {
  readonly rule: string;
  readonly entity: string;
  readonly message: string;
  readonly measured: number;
  readonly limit: number;
}

export interface ValidationDangling {
  readonly source: string;
  readonly key: string;
  readonly target: string;
}

export interface ValidationConflict {
  readonly id: string;
  readonly entity: Value | null;
  readonly key: Value | null;
  readonly target: Value | null;
  readonly reason: Value | null;
}

export interface ValidationResult {
  readonly violations: readonly ValidationViolation[];
  readonly dangling: readonly ValidationDangling[];
  readonly conflicts: readonly ValidationConflict[];
}

export type SyncStatus = "off" | "connecting" | "synced" | "error";

export type WorkerStatus = "idle" | "busy" | "ready" | "error";

export interface GeometryDiagnosticEntry {
  readonly entity: string;
  readonly code: string;
  readonly prop: string;
  readonly message: string;
}

export interface BranchInfo {
  readonly name: string;
  readonly headRev: string;
  readonly opCount: bigint;
}

export interface SyncAuthConfig {
  readonly url: string;
  readonly token?: string;
  readonly branch: string;
  readonly mode: "live" | "one-shot";
}

export interface AuthErrorInfo {
  readonly code?: number;
  readonly message: string;
}

export interface SheetViewportLayout {
  readonly id: string;
  readonly view: string;
  readonly title: string;
  scale: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface SheetTableLayout {
  readonly id: string;
  readonly source: string;
  readonly title: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface SheetLayoutState {
  sheetId: SheetId;
  size: "A3" | "A2" | "A1" | "A4";
  scale: string;
  viewports: SheetViewportLayout[];
  tables: SheetTableLayout[];
}

export function isRefValue(v: Value | undefined): v is RefValue {
  return (
    typeof v === "object" &&
    v !== null &&
    !Array.isArray(v) &&
    typeof (v as RefValue).ref === "string"
  );
}

export function asNum(v: Value | undefined, fallback = 0): number {
  return typeof v === "number" && Number.isFinite(v) ? v : fallback;
}

export function asText(v: Value | undefined, fallback = ""): string {
  return typeof v === "string" ? v : fallback;
}

export function asRef(v: Value | undefined): string | null {
  return isRefValue(v) ? v.ref : null;
}

export function asNumList(v: Value | undefined): number[] {
  if (!Array.isArray(v)) return [];
  const out: number[] = [];
  for (const item of v) {
    if (typeof item === "number" && Number.isFinite(item)) {
      out.push(item);
    }
  }
  return out;
}

export function cloneValue(v: Value): Value {
  if (Array.isArray(v)) {
    return v.map((item) => cloneValue(item));
  }
  if (isRefValue(v)) {
    return { ref: v.ref };
  }
  return v;
}

export function valuesEqual(a: Value | undefined, b: Value | undefined): boolean {
  if (a === b) return true;
  if (a === undefined || b === undefined) return false;
  if (typeof a !== typeof b) return false;
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!valuesEqual(a[i], b[i])) return false;
    }
    return true;
  }
  if (isRefValue(a) && isRefValue(b)) {
    return a.ref === b.ref;
  }
  return false;
}
