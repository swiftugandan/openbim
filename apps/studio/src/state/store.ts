import type { Model as WasmModel } from "bim-wasm";
import { loadPersistedState, savePersistedState } from "./idb";
import {
  DEFAULT_CUT_HEIGHT,
  DEFAULT_LEVEL_ID,
  DEFAULT_WALL_TYPE_ID,
  applyOpsToMap,
  buildDoorOps,
  buildLevelOps,
  buildSlabOps,
  buildWallOps,
  cloneEntity,
  computeBounds,
  computeInverseOps,
  defaultProjectOps,
  nextEntityId,
  roundCoord,
  serializeEntitiesSnapshot,
  serializeOps,
} from "./ops";
import {
  type DocOp,
  type Entity,
  type HistoryEntry,
  type ModelBounds,
  type PersistedState,
  type Point2,
  type SectionBoxState,
  type ToolId,
  type Value,
  type ViewMode2D,
  asNum,
  asRef,
  valuesEqual,
} from "./types";

export type StoreListener = () => void;

export interface WasmModelCtor {
  fromOps(json: string): WasmModel;
}

export class StudioStore {
  private readonly modelCtor: WasmModelCtor;
  private model: WasmModel | null = null;
  private baseOps: DocOp[] = [];
  private entities = new Map<string, Entity>();
  private history: HistoryEntry[] = [];
  private historyIndex = -1;
  private nextHistoryId = 1;
  private selection: string | null = null;
  private activeTool: ToolId = "select";
  private activeLevelId = DEFAULT_LEVEL_ID;
  private cutHeight = DEFAULT_CUT_HEIGHT;
  private sectionBoxEnabled = false;
  private sectionBox: SectionBoxState = null;
  private viewMode2D: ViewMode2D = "plan";
  private listeners = new Set<StoreListener>();
  private onCommitHook: ((ops: readonly DocOp[]) => void) | null = null;
  private lastError: string | null = null;

  constructor(modelCtor: WasmModelCtor) {
    this.modelCtor = modelCtor;
  }

  async init(): Promise<void> {
    const persisted = await loadPersistedState();
    if (persisted && persisted.entities.length > 0) {
      this.baseOps = [...persisted.baseOps];
      this.entities = new Map();
      for (const e of persisted.entities) {
        this.entities.set(e.id, cloneEntity(e));
      }
      this.history = [...persisted.history];
      this.historyIndex = Math.min(persisted.historyIndex, this.history.length - 1);
      this.nextHistoryId = Math.max(1, persisted.nextHistoryId || this.history.length + 1);
      this.activeLevelId = this.entities.has(persisted.activeLevelId)
        ? persisted.activeLevelId
        : this.getLevels()[0]?.id ?? DEFAULT_LEVEL_ID;
      try {
        this.model = this.modelCtor.fromOps(serializeEntitiesSnapshot(this.entities));
      } catch {
        // Recover cleanly to a valid empty default project if stored data is malformed.
        this.seedDefault();
      }
    } else {
      this.seedDefault();
    }

    // Fresh load and reload always start with no selection (spec/web.md).
    this.selection = null;
    this.activeTool = "select";
    this.persist();
  }

  private seedDefault(): void {
    this.baseOps = defaultProjectOps();
    this.entities = new Map();
    applyOpsToMap(this.entities, this.baseOps);
    this.history = [];
    this.historyIndex = -1;
    this.nextHistoryId = 1;
    this.activeLevelId = DEFAULT_LEVEL_ID;
    this.model = this.modelCtor.fromOps(serializeOps(this.baseOps));
  }

  getModel(): WasmModel {
    if (!this.model) {
      throw new Error("StudioStore has not been initialized");
    }
    return this.model;
  }

  subscribe(listener: StoreListener): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private emit(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }

  setOnCommitHook(hook: ((ops: readonly DocOp[]) => void) | null): void {
    this.onCommitHook = hook;
  }

  getSelection(): string | null {
    return this.selection;
  }

  getSelectedEntity(): Entity | null {
    if (!this.selection) return null;
    return this.entities.get(this.selection) ?? null;
  }

  getActiveTool(): ToolId {
    return this.activeTool;
  }

  getActiveLevelId(): string {
    return this.activeLevelId;
  }

  getCutHeight(): number {
    return this.cutHeight;
  }

  isSectionBoxEnabled(): boolean {
    return this.sectionBoxEnabled;
  }

  getSectionBox(): SectionBoxState {
    return this.sectionBox;
  }

  getViewMode2D(): ViewMode2D {
    return this.viewMode2D;
  }

  getHistory(): readonly HistoryEntry[] {
    return this.history;
  }

  getHistoryIndex(): number {
    return this.historyIndex;
  }

  canUndo(): boolean {
    return this.historyIndex >= 0;
  }

  canRedo(): boolean {
    return this.historyIndex < this.history.length - 1;
  }

  getLastError(): string | null {
    return this.lastError;
  }

  clearError(): void {
    if (this.lastError !== null) {
      this.lastError = null;
      this.emit();
    }
  }

  getEntity(id: string): Entity | undefined {
    return this.entities.get(id);
  }

  getAllEntities(): IterableIterator<Entity> {
    return this.entities.values();
  }

  getLevels(): Entity[] {
    const out: Entity[] = [];
    for (const entity of this.entities.values()) {
      if (entity.kind === "Level") out.push(entity);
    }
    out.sort((a, b) => asNum(a.props.elevation) - asNum(b.props.elevation) || a.id.localeCompare(b.id));
    return out;
  }

  getWallTypes(): Entity[] {
    const out: Entity[] = [];
    for (const entity of this.entities.values()) {
      if (entity.kind === "WallType") out.push(entity);
    }
    out.sort((a, b) => a.id.localeCompare(b.id));
    return out;
  }

  getWallsOnLevel(levelId: string): Entity[] {
    const out: Entity[] = [];
    for (const entity of this.entities.values()) {
      if (entity.kind === "Wall" && asRef(entity.props.level) === levelId) {
        out.push(entity);
      }
    }
    return out;
  }

  getSlabsOnLevel(levelId: string): Entity[] {
    const out: Entity[] = [];
    for (const entity of this.entities.values()) {
      if (entity.kind === "Slab" && asRef(entity.props.level) === levelId) {
        out.push(entity);
      }
    }
    return out;
  }

  getOpeningsForWallIds(wallIds: ReadonlySet<string>): Entity[] {
    const out: Entity[] = [];
    for (const entity of this.entities.values()) {
      if (entity.kind === "Opening") {
        const host = asRef(entity.props.host);
        if (host && wallIds.has(host)) {
          out.push(entity);
        }
      }
    }
    return out;
  }

  getEntitiesMap(): ReadonlyMap<string, Entity> {
    return this.entities;
  }

  getModelBounds(): ModelBounds | null {
    return computeBounds(this.entities);
  }

  getElementCount(): number {
    let count = 0;
    for (const entity of this.entities.values()) {
      if (
        entity.kind === "Wall" ||
        entity.kind === "Slab" ||
        entity.kind === "Opening" ||
        entity.kind === "Column" ||
        entity.kind === "Beam" ||
        entity.kind === "Roof" ||
        entity.kind === "Furniture"
      ) {
        count++;
      }
    }
    return count;
  }

  setSelection(id: string | null): void {
    const validId = id && this.entities.has(id) ? id : null;
    if (this.selection === validId) return;
    this.selection = validId;
    this.emit();
  }

  setTool(tool: ToolId): void {
    if (tool === "section-box") {
      this.toggleSectionBox();
      return;
    }
    if (this.activeTool === tool) return;
    this.activeTool = tool;
    this.emit();
  }

  toggleSectionBox(): void {
    this.sectionBoxEnabled = !this.sectionBoxEnabled;
    this.recomputeSectionBox();
    this.emit();
  }

  private recomputeSectionBox(): void {
    if (!this.sectionBoxEnabled) {
      this.sectionBox = null;
      return;
    }
    const bounds = this.getModelBounds();
    if (!bounds) {
      this.sectionBox = { min: [-5, -5, -0.5], max: [5, 5, this.cutHeight] };
      return;
    }
    const pad = 0.75;
    const midZ = bounds.min[2] + (bounds.max[2] - bounds.min[2]) * 0.55;
    this.sectionBox = {
      min: [bounds.min[0] - pad, bounds.min[1] - pad, bounds.min[2] - 0.1],
      max: [bounds.max[0] + pad, bounds.max[1] + pad, Math.max(bounds.min[2] + 0.5, midZ)],
    };
  }

  setActiveLevel(levelId: string): void {
    if (!this.entities.has(levelId) || this.activeLevelId === levelId) return;
    this.activeLevelId = levelId;
    this.persist();
    this.emit();
  }

  setViewMode2D(mode: ViewMode2D): void {
    if (this.viewMode2D === mode) return;
    this.viewMode2D = mode;
    this.emit();
  }

  addLevel(): Entity | null {
    const levels = this.getLevels();
    const maxElev = levels.reduce((m, l) => Math.max(m, asNum(l.props.elevation, 0)), 0);
    const id = nextEntityId(this.entities, "L");
    const ops = buildLevelOps(id, roundCoord(maxElev + 3.0));
    if (this.commit(`Create Level ${id}`, ops)) {
      this.activeLevelId = id;
      this.persist();
      this.emit();
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createWall(start: Point2, end: Point2): Entity | null {
    const len = Math.hypot(end.x - start.x, end.y - start.y);
    if (len < 0.05) return null;
    const wallTypeId = this.getWallTypes()[0]?.id ?? DEFAULT_WALL_TYPE_ID;
    const id = nextEntityId(this.entities, "W");
    const ops = buildWallOps(id, this.activeLevelId, wallTypeId, start, end);
    if (this.commit(`Create Wall ${id} (${len.toFixed(2)} m)`, ops)) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createSlab(points: readonly Point2[]): Entity | null {
    if (points.length < 3) return null;
    const id = nextEntityId(this.entities, "S");
    const ops = buildSlabOps(id, this.activeLevelId, points);
    if (this.commit(`Create Slab ${id}`, ops)) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createDoor(wallId: string, clickAlongWall: number, wallLength: number): Entity | null {
    const wall = this.entities.get(wallId);
    if (!wall || wall.kind !== "Wall") return null;
    const id = nextEntityId(this.entities, "D");
    const ops = buildDoorOps(id, wall, clickAlongWall, wallLength);
    if (this.commit(`Add Door ${id} in ${wallId}`, ops)) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  setEntityProp(id: string, key: string, value: Value): boolean {
    const entity = this.entities.get(id);
    if (!entity) return false;
    if (valuesEqual(entity.props[key], value)) {
      return true;
    }
    if (entity.kind === "Wall" && key === "height" && typeof value === "number" && value <= 0) {
      this.lastError = "Wall height must be greater than 0 m";
      this.emit();
      return false;
    }
    const labelValue =
      typeof value === "number"
        ? `${Number(value.toFixed(3))}`
        : typeof value === "string"
          ? value
          : JSON.stringify(value);
    const unit =
      key === "height" ||
      key === "base_offset" ||
      key === "thickness" ||
      key === "elevation" ||
      key === "offset" ||
      key === "sill" ||
      key === "width" ||
      key === "x1" ||
      key === "y1" ||
      key === "x2" ||
      key === "y2"
        ? " m"
        : "";
    return this.commit(`Set ${id}.${key} = ${labelValue}${unit}`, [
      { op: "set", id, key, value },
    ]);
  }

  deleteEntity(id: string): boolean {
    const entity = this.entities.get(id);
    if (!entity) return false;
    const ops: DocOp[] = [];
    // Also remove hosted openings so no orphaned holes remain.
    for (const candidate of this.entities.values()) {
      if (candidate.kind === "Opening" && asRef(candidate.props.host) === id) {
        ops.push({ op: "delete", id: candidate.id });
      }
    }
    ops.push({ op: "delete", id });
    const ok = this.commit(`Delete ${entity.kind} ${id}`, ops);
    if (ok && this.selection === id) {
      this.selection = null;
      this.emit();
    }
    return ok;
  }

  commit(label: string, forwardOps: readonly DocOp[]): boolean {
    if (forwardOps.length === 0) return true;
    const model = this.getModel();
    try {
      const inverseOps = computeInverseOps(this.entities, forwardOps);
      model.apply(serializeOps(forwardOps));
      applyOpsToMap(this.entities, forwardOps);

      // Truncate redo tail after branching with a new edit.
      if (this.historyIndex < this.history.length - 1) {
        this.history = this.history.slice(0, this.historyIndex + 1);
      }
      this.history.push({
        id: this.nextHistoryId++,
        label,
        timestamp: Date.now(),
        forwardOps,
        inverseOps,
      });
      this.historyIndex = this.history.length - 1;
      this.lastError = null;
      if (this.sectionBoxEnabled) {
        this.recomputeSectionBox();
      }
      this.persist();
      this.emit();
      this.onCommitHook?.(forwardOps);
      return true;
    } catch (err) {
      this.lastError = err instanceof Error ? err.message : String(err);
      this.emit();
      return false;
    }
  }

  /**
   * Applies externally sourced ops (e.g. from sync in T8.4) without altering tool state or camera.
   */
  applyExternalOps(ops: readonly DocOp[], label = "Remote sync"): boolean {
    if (ops.length === 0) return true;
    const model = this.getModel();
    try {
      const inverseOps = computeInverseOps(this.entities, ops);
      model.apply(serializeOps(ops));
      applyOpsToMap(this.entities, ops);
      this.history.push({
        id: this.nextHistoryId++,
        label,
        timestamp: Date.now(),
        forwardOps: ops,
        inverseOps,
      });
      this.historyIndex = this.history.length - 1;
      if (this.selection && !this.entities.has(this.selection)) {
        this.selection = null;
      }
      this.lastError = null;
      if (this.sectionBoxEnabled) {
        this.recomputeSectionBox();
      }
      this.persist();
      this.emit();
      return true;
    } catch (err) {
      this.lastError = err instanceof Error ? err.message : String(err);
      this.emit();
      return false;
    }
  }

  undo(): boolean {
    if (!this.canUndo()) return false;
    const entry = this.history[this.historyIndex]!;
    const model = this.getModel();
    try {
      model.apply(serializeOps(entry.inverseOps));
      applyOpsToMap(this.entities, entry.inverseOps);
      this.historyIndex--;
      if (this.selection && !this.entities.has(this.selection)) {
        this.selection = null;
      }
      if (this.sectionBoxEnabled) {
        this.recomputeSectionBox();
      }
      this.lastError = null;
      this.persist();
      this.emit();
      return true;
    } catch (err) {
      this.lastError = err instanceof Error ? err.message : String(err);
      this.emit();
      return false;
    }
  }

  redo(): boolean {
    if (!this.canRedo()) return false;
    const entry = this.history[this.historyIndex + 1]!;
    const model = this.getModel();
    try {
      model.apply(serializeOps(entry.forwardOps));
      applyOpsToMap(this.entities, entry.forwardOps);
      this.historyIndex++;
      if (this.selection && !this.entities.has(this.selection)) {
        this.selection = null;
      }
      if (this.sectionBoxEnabled) {
        this.recomputeSectionBox();
      }
      this.lastError = null;
      this.persist();
      this.emit();
      return true;
    } catch (err) {
      this.lastError = err instanceof Error ? err.message : String(err);
      this.emit();
      return false;
    }
  }

  jumpToHistory(targetIndex: number): boolean {
    const clamped = Math.max(-1, Math.min(this.history.length - 1, targetIndex));
    if (clamped === this.historyIndex) return true;
    const batch: DocOp[] = [];
    if (clamped < this.historyIndex) {
      for (let i = this.historyIndex; i > clamped; i--) {
        batch.push(...this.history[i]!.inverseOps);
      }
    } else {
      for (let i = this.historyIndex + 1; i <= clamped; i++) {
        batch.push(...this.history[i]!.forwardOps);
      }
    }
    const model = this.getModel();
    try {
      model.apply(serializeOps(batch));
      applyOpsToMap(this.entities, batch);
      this.historyIndex = clamped;
      if (this.selection && !this.entities.has(this.selection)) {
        this.selection = null;
      }
      if (this.sectionBoxEnabled) {
        this.recomputeSectionBox();
      }
      this.lastError = null;
      this.persist();
      this.emit();
      return true;
    } catch (err) {
      this.lastError = err instanceof Error ? err.message : String(err);
      this.emit();
      return false;
    }
  }

  private persist(): void {
    const entities: Entity[] = [];
    for (const entity of this.entities.values()) {
      entities.push(cloneEntity(entity));
    }
    const payload: PersistedState = {
      schema: 1,
      baseOps: this.baseOps,
      entities,
      history: this.history,
      historyIndex: this.historyIndex,
      activeLevelId: this.activeLevelId,
      nextHistoryId: this.nextHistoryId,
      updatedAt: Date.now(),
    };
    void savePersistedState(payload);
  }
}
