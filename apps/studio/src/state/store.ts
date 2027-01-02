import type { Model as WasmModel } from "bim-wasm";
import { cleanVec3, cleanZero, collectPlacedShapeVertices } from "../tools/sketchMath";
import { loadPersistedState, savePersistedState } from "./idb";
import {
  type Catalog,
  type CatalogProduct,
  asciiCmp,
  buildUseProductOps,
  parseCatalogJson,
  productEntityId,
  resolveProductAssignmentOps,
} from "./catalog";
import {
  DEFAULT_CUT_HEIGHT,
  DEFAULT_LEVEL_ID,
  DEFAULT_MATERIAL_ID,
  DEFAULT_WALL_TYPE_ID,
  applyOpsToMap,
  buildBeamOps,
  buildChimneyOps,
  buildColumnOps,
  buildConstraintOps,
  buildCurtainWallOps,
  buildDetailMarkerOps,
  buildDimensionOps,
  buildDoorOps,
  buildFoundationOps,
  buildFurnitureOps,
  buildGridOps,
  buildLevelOps,
  buildMepSystemOps,
  buildModelLinkOps,
  buildPortOps,
  buildRailingOps,
  buildRoofOpeningOps,
  buildRoofOps,
  buildRoofPlaneOps,
  buildSectionMarkerOps,
  buildSegmentOps,
  buildSlabOps,
  buildSpaceOps,
  buildStairOps,
  buildWallOps,
  buildWindowOps,
  cloneEntity,
  computeBounds,
  computeInverseOps,
  defaultMaterialOp,
  defaultProjectOps,
  defaultStructuralMaterialOp,
  defaultWallTypeOp,
  nextEntityId,
  roundCoord,
  serializeEntitiesSnapshot,
  serializeOps,
} from "./ops";
import { StudioWorkerBridge } from "./workerBridge";
import type { PresencePeer } from "../sync/protocol";
import {
  type AuthErrorInfo,
  type BranchInfo,
  type DocOp,
  type Entity,
  type GeometryDiagnosticEntry,
  type HistoryEntry,
  type InspectorTabId,
  type IssueEntry,
  type ModelBounds,
  type PersistedState,
  type Point2,
  type RenderStyle,
  type SectionBoxState,
  type SheetId,
  type SheetLayoutState,
  type SyncAuthConfig,
  type SyncStatus,
  type ToolId,
  type ValidationResult,
  type Value,
  type View2DSelection,
  type ViewMode2D,
  type VisibilityMaskState,
  type WorkerStatus,
  asNum,
  asRef,
  asText,
  valuesEqual,
} from "./types";
import { type DisplayUnits, isDisplayUnits } from "./units";

export type StoreListener = () => void;

export const ALL_DISCIPLINES: readonly string[] = ["arch", "struct", "mep", "site", "annotation"];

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
  private view2DSelection: View2DSelection = { kind: "plan", levelId: DEFAULT_LEVEL_ID };
  private listeners = new Set<StoreListener>();
  private onCommitHook: ((ops: readonly DocOp[]) => void) | null = null;
  private lastError: string | null = null;
  private presence: PresencePeer[] = [];
  private syncStatus: SyncStatus = "off";
  private validationStandard = "ibc";
  private validationResult: ValidationResult | null = null;
  private validationError: string | null = null;
  private issuesCache: IssueEntry[] = [];
  private issuesCacheGen = -1;
  private issuesCacheHash = "";
  private persistEnabled = true;
  private deferSeed = false;
  private idTag: string | null = null;
  private idCounter = 0;
  private catalogs = new Map<string, Catalog>();
  private selectedProductId: string | null = null;
  private catalogError: string | null = null;
  private displayUnits: DisplayUnits = "mm";
  private userSetDisplayUnits = false;
  private renderStyle: RenderStyle = "realistic";
  private visibility: VisibilityMaskState = {
    disciplines: [...ALL_DISCIPLINES],
    hideKinds: [],
    hideLevels: [],
  };
  private structHeatmap = false;
  private inspectorTab: InspectorTabId = "properties";
  private inspectorCollapsed = false;
  private lastRouteSummary: string | null = null;
  private tradeCache = new Map<string, { gen: number; hash: string; data: unknown; error: string | null }>();
  private diagnosticsCache: GeometryDiagnosticEntry[] = [];
  private diagnosticsCacheGen = -1;
  private diagnosticsCacheHash = "";
  private activePhaseId: string | null = null;
  private activeOptionId: string | null = null;
  private activeBranch = "main";
  private branches: BranchInfo[] = [{ name: "main", headRev: "", opCount: 0n }];
  private onBranchSwitchRequested: ((branch: string) => void) | null = null;
  private authDialogOpen = false;
  private authError: AuthErrorInfo | null = null;
  private syncConfig: SyncAuthConfig | null = null;
  private checkpointResetNotice: string | null = null;
  private workerBridge: StudioWorkerBridge | null = null;
  private workerStatus: WorkerStatus = "idle";
  private sheetComposerOpen = false;
  private sheetLayout: SheetLayoutState | null = null;
  private onSnapshotLoaded: (() => void) | null = null;

  constructor(modelCtor: WasmModelCtor, opts?: { persist?: boolean; deferSeed?: boolean }) {
    this.modelCtor = modelCtor;
    this.persistEnabled = opts?.persist ?? true;
    this.deferSeed = opts?.deferSeed ?? false;
  }

  setIdTag(tag: string | null): void {
    this.idTag = tag;
  }

  private allocateId(prefix: string): string {
    if (!this.idTag) {
      return nextEntityId(this.entities, prefix);
    }
    let candidate: string;
    do {
      this.idCounter++;
      candidate = `${prefix}_${this.idTag}_${this.idCounter}`;
    } while (this.entities.has(candidate));
    return candidate;
  }

  async init(): Promise<void> {
    if (this.deferSeed) {
      this.baseOps = [];
      this.entities = new Map();
      this.history = [];
      this.historyIndex = -1;
      this.nextHistoryId = 1;
      this.activeLevelId = DEFAULT_LEVEL_ID;
      this.model = this.modelCtor.fromOps(serializeOps([]));
      this.selection = null;
      this.activeTool = "select";
      return;
    }

    const persisted = this.persistEnabled ? await loadPersistedState() : null;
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
    this.syncDisplayUnitsFromSite();
    this.persist();
  }

  private syncDisplayUnitsFromSite(): void {
    if (this.userSetDisplayUnits) return;
    for (const ent of this.entities.values()) {
      if (ent.kind === "Site" && isDisplayUnits(ent.props.display_units)) {
        this.displayUnits = ent.props.display_units;
        return;
      }
    }
  }

  setOnSnapshotLoaded(cb: (() => void) | null): void {
    this.onSnapshotLoaded = cb;
  }

  getDisplayUnits(): DisplayUnits {
    return this.displayUnits;
  }

  setDisplayUnits(units: DisplayUnits): void {
    if (this.displayUnits === units) return;
    this.displayUnits = units;
    this.userSetDisplayUnits = true;
    this.emit();
  }

  getRenderStyle(): RenderStyle {
    return this.renderStyle;
  }

  setRenderStyle(style: RenderStyle): void {
    if (this.renderStyle === style) return;
    this.renderStyle = style;
    this.emit();
  }

  getVisibility(): VisibilityMaskState {
    return this.visibility;
  }

  setVisibility(mask: VisibilityMaskState): void {
    this.visibility = {
      disciplines: [...mask.disciplines],
      hideKinds: [...mask.hideKinds],
      hideLevels: [...mask.hideLevels],
    };
    const payload = {
      disciplines:
        this.visibility.disciplines.length === ALL_DISCIPLINES.length
          ? null
          : this.visibility.disciplines,
      hideKinds: this.visibility.hideKinds,
      hideLevels: this.visibility.hideLevels,
    };
    try {
      this.getModel().setVisibility(JSON.stringify(payload));
    } catch {
      // Ignore visibility mask errors on uninitialized model.
    }
    this.emit();
  }

  isStructHeatmapEnabled(): boolean {
    return this.structHeatmap;
  }

  setStructHeatmap(enabled: boolean): void {
    if (this.structHeatmap === enabled) return;
    this.structHeatmap = enabled;
    this.emit();
  }

  private ensureWorkerBridge(): StudioWorkerBridge {
    if (!this.workerBridge) {
      this.workerBridge = new StudioWorkerBridge();
    }
    return this.workerBridge;
  }

  private getSnapshotKey(): string {
    const model = this.getModel();
    return `${model.generation()}|${model.hash()}|${this.activePhaseId ?? ""}|${this.activeOptionId ?? ""}`;
  }

  getWorkerStatus(): WorkerStatus {
    return this.workerStatus;
  }

  private setWorkerStatus(status: WorkerStatus): void {
    if (this.workerStatus === status) return;
    this.workerStatus = status;
    this.emit();
  }

  getActivePhaseId(): string | null {
    return this.activePhaseId;
  }

  getActiveOptionId(): string | null {
    return this.activeOptionId;
  }

  setPhase(phaseId: string | null, optionId: string | null): void {
    const nextPhase = phaseId && phaseId.length > 0 ? phaseId : null;
    const nextOption = optionId && optionId.length > 0 ? optionId : null;
    if (this.activePhaseId === nextPhase && this.activeOptionId === nextOption) return;
    this.activePhaseId = nextPhase;
    this.activeOptionId = nextOption;
    try {
      this.getModel().setPhase(nextPhase, nextOption);
    } catch {
      // Ignore on uninitialized model.
    }
    if (this.workerBridge) {
      this.workerBridge.invalidate();
      void this.workerBridge
        .syncPhase(
          this.getSnapshotKey(),
          () => serializeEntitiesSnapshot(this.entities),
          nextPhase,
          nextOption,
        )
        .catch(() => undefined);
    }
    this.tradeCache.clear();
    this.emit();
  }

  getPhases(): Entity[] {
    const out: Entity[] = [];
    for (const e of this.entities.values()) {
      if (e.kind === "Phase") out.push(e);
    }
    out.sort((a, b) => asNum(a.props.order, 0) - asNum(b.props.order, 0) || a.id.localeCompare(b.id));
    return out;
  }

  getDesignOptions(): Entity[] {
    const out: Entity[] = [];
    for (const e of this.entities.values()) {
      if (e.kind === "DesignOption") out.push(e);
    }
    out.sort((a, b) => {
      const sa = asText(a.props.set, "");
      const sb = asText(b.props.set, "");
      return sa.localeCompare(sb) || a.id.localeCompare(b.id);
    });
    return out;
  }

  getScheduleTasks(): Entity[] {
    const out: Entity[] = [];
    for (const e of this.entities.values()) {
      if (e.kind === "ScheduleTask") out.push(e);
    }
    out.sort((a, b) => asNum(a.props.start_day, 0) - asNum(b.props.start_day, 0) || a.id.localeCompare(b.id));
    return out;
  }

  getBranches(): readonly BranchInfo[] {
    return this.branches;
  }

  getActiveBranch(): string {
    return this.activeBranch;
  }

  setBranches(list: readonly BranchInfo[]): void {
    const normalized: BranchInfo[] = list.length > 0 ? [...list] : [{ name: "main", headRev: "", opCount: 0n }];
    if (!normalized.some((b) => b.name === this.activeBranch)) {
      normalized.unshift({ name: this.activeBranch, headRev: "", opCount: 0n });
    }
    this.branches = normalized;
    this.emit();
  }

  setActiveBranchState(branch: string): void {
    const name = branch.trim() || "main";
    if (this.activeBranch === name) return;
    this.activeBranch = name;
    if (!this.branches.some((b) => b.name === name)) {
      this.branches = [...this.branches, { name, headRev: "", opCount: 0n }];
    }
    this.emit();
  }

  setOnBranchSwitchRequested(cb: ((branch: string) => void) | null): void {
    this.onBranchSwitchRequested = cb;
  }

  requestBranchSwitch(branch: string): void {
    const name = branch.trim() || "main";
    this.setActiveBranchState(name);
    this.onBranchSwitchRequested?.(name);
  }

  isAuthDialogOpen(): boolean {
    return this.authDialogOpen;
  }

  setAuthDialogOpen(open: boolean): void {
    if (this.authDialogOpen === open) return;
    this.authDialogOpen = open;
    this.emit();
  }

  getAuthError(): AuthErrorInfo | null {
    return this.authError;
  }

  setAuthError(error: AuthErrorInfo | null): void {
    this.authError = error;
    this.emit();
  }

  getSyncConfig(): SyncAuthConfig | null {
    return this.syncConfig;
  }

  setSyncConfig(config: SyncAuthConfig | null): void {
    this.syncConfig = config;
    this.emit();
  }

  getCheckpointResetNotice(): string | null {
    return this.checkpointResetNotice;
  }

  setCheckpointResetNotice(notice: string | null): void {
    this.checkpointResetNotice = notice;
    this.emit();
  }

  getDiagnostics(): readonly GeometryDiagnosticEntry[] {
    const model = this.getModel();
    const gen = model.generation();
    const hash = model.hash();
    if (gen === this.diagnosticsCacheGen && hash === this.diagnosticsCacheHash) {
      return this.diagnosticsCache;
    }
    try {
      const parsed = JSON.parse(model.diagnostics()) as { diagnostics?: GeometryDiagnosticEntry[] };
      this.diagnosticsCache = Array.isArray(parsed.diagnostics) ? parsed.diagnostics : [];
    } catch {
      this.diagnosticsCache = [];
    }
    this.diagnosticsCacheGen = gen;
    this.diagnosticsCacheHash = hash;
    return this.diagnosticsCache;
  }

  solveTrade<T = Record<string, unknown>>(
    trade: "arch" | "struct" | "mep" | "energy" | "carbon" | "cost_schedule",
  ): { data: T | null; error: string | null } {
    const model = this.getModel();
    const gen = model.generation();
    const hash = model.hash();
    const cached = this.tradeCache.get(trade);
    if (cached && cached.gen === gen && cached.hash === hash) {
      return { data: cached.data as T | null, error: cached.error };
    }
    try {
      const parsed = JSON.parse(model.solve(trade)) as T;
      this.tradeCache.set(trade, { gen, hash, data: parsed, error: null });
      return { data: parsed, error: null };
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      this.tradeCache.set(trade, { gen, hash, data: null, error: msg });
      return { data: null, error: msg };
    }
  }

  async solveTradeAsync<T = Record<string, unknown>>(
    trade: "arch" | "struct" | "mep" | "energy" | "carbon" | "cost_schedule",
  ): Promise<{ data: T | null; error: string | null }> {
    const model = this.getModel();
    const gen = model.generation();
    const hash = model.hash();
    const cached = this.tradeCache.get(trade);
    if (cached && cached.gen === gen && cached.hash === hash) {
      return { data: cached.data as T | null, error: cached.error };
    }
    this.setWorkerStatus("busy");
    try {
      const data = await this.ensureWorkerBridge().solve<T>(
        trade,
        this.getSnapshotKey(),
        () => serializeEntitiesSnapshot(this.entities),
      );
      this.tradeCache.set(trade, { gen, hash, data, error: null });
      this.setWorkerStatus("ready");
      return { data, error: null };
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      this.tradeCache.set(trade, { gen, hash, data: null, error: msg });
      this.setWorkerStatus("error");
      return { data: null, error: msg };
    }
  }

  async composeSheetAsync(
    specJson: string,
    format: "svg" | "dxf" | "pdf",
    fonts?: Uint8Array[],
  ): Promise<ArrayBuffer> {
    this.setWorkerStatus("busy");
    try {
      const res = await this.ensureWorkerBridge().composeSheet(
        specJson,
        format,
        this.getSnapshotKey(),
        () => serializeEntitiesSnapshot(this.entities),
        fonts ? { fonts } : undefined,
      );
      this.setWorkerStatus("ready");
      return res.buffer;
    } catch (err) {
      this.setWorkerStatus("error");
      throw err;
    }
  }

  async exportModelAsync(
    format: "ifc" | "IFC4X3_ADD2" | "ifcjson" | "gltf" | "glb" | "glb_base64" | "gbxml",
  ): Promise<ArrayBuffer> {
    this.setWorkerStatus("busy");
    try {
      const res = await this.ensureWorkerBridge().exportModel(
        format,
        this.getSnapshotKey(),
        () => serializeEntitiesSnapshot(this.entities),
      );
      this.setWorkerStatus("ready");
      return res.buffer;
    } catch (err) {
      this.setWorkerStatus("error");
      throw err;
    }
  }

  async exportViewAsync(view: string, format: "svg" | "dxf" | "pdf"): Promise<ArrayBuffer> {
    this.setWorkerStatus("busy");
    try {
      const res = await this.ensureWorkerBridge().exportView(
        view,
        format,
        this.getSnapshotKey(),
        () => serializeEntitiesSnapshot(this.entities),
      );
      this.setWorkerStatus("ready");
      return res.buffer;
    } catch (err) {
      this.setWorkerStatus("error");
      throw err;
    }
  }

  async validateAsync(standard = this.validationStandard): Promise<ValidationResult | null> {
    this.validationStandard = standard;
    this.setWorkerStatus("busy");
    try {
      const raw = await this.ensureWorkerBridge().validate(
        standard,
        this.getSnapshotKey(),
        () => serializeEntitiesSnapshot(this.entities),
      );
      const parsed = JSON.parse(raw) as ValidationResult;
      this.validationResult = parsed;
      this.validationError = null;
      this.setWorkerStatus("ready");
      this.emit();
      return parsed;
    } catch (err) {
      this.validationResult = null;
      this.validationError = err instanceof Error ? err.message : String(err);
      this.setWorkerStatus("error");
      this.emit();
      return null;
    }
  }

  async importIfcAsync(bytes: Uint8Array | ArrayBuffer, format: "auto" | "ifc" | "ifcjson" = "auto"): Promise<boolean> {
    this.setWorkerStatus("busy");
    try {
      const res = await this.ensureWorkerBridge().importIfc(
        bytes,
        format,
        this.getSnapshotKey(),
        () => serializeEntitiesSnapshot(this.entities),
      );
      if (res.opsJson) {
        const parsed = JSON.parse(res.opsJson) as { ops: DocOp[] };
        if (parsed.ops.length > 0) {
          this.commit(`Import IFC (${parsed.ops.length} ops)`, parsed.ops);
        }
      }
      this.setWorkerStatus("ready");
      return true;
    } catch (err) {
      this.setLastError(`IFC import failed: ${err instanceof Error ? err.message : String(err)}`);
      this.setWorkerStatus("error");
      return false;
    }
  }

  async applySketchBatchAsync(sketchJson: string, dryRun = false): Promise<boolean> {
    this.setWorkerStatus("busy");
    try {
      const res = await this.ensureWorkerBridge().applySketchBatch(
        sketchJson,
        this.getSnapshotKey(),
        () => serializeEntitiesSnapshot(this.entities),
        dryRun,
      );
      if (!dryRun && res.opsJson) {
        const parsed = JSON.parse(res.opsJson) as { ops: DocOp[] };
        if (parsed.ops.length > 0) {
          this.commit("Sketch batch", parsed.ops);
        }
      }
      this.setWorkerStatus("ready");
      return true;
    } catch (err) {
      this.setLastError(`Sketch batch failed: ${err instanceof Error ? err.message : String(err)}`);
      this.setWorkerStatus("error");
      return false;
    }
  }

  disposeWorker(): void {
    this.workerBridge?.dispose();
    this.workerBridge = null;
  }

  getStructHeatmapColors(): ReadonlyMap<string, string> {
    const map = new Map<string, string>();
    if (!this.structHeatmap) return map;
    const res = this.solveTrade<{ members?: Array<{ id?: string; utilization?: number }> }>("struct");
    if (!res.data?.members) return map;
    for (const m of res.data.members) {
      if (!m.id || typeof m.utilization !== "number" || !Number.isFinite(m.utilization)) continue;
      if (m.utilization > 1.0) {
        map.set(m.id, "#dc2626");
      } else if (m.utilization >= 0.7) {
        map.set(m.id, "#d97706");
      } else {
        map.set(m.id, "#16a34a");
      }
    }
    return map;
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

  getView2DSelection(): View2DSelection {
    const sel = this.view2DSelection;
    if (sel.kind === "plan") {
      if (this.entities.has(sel.levelId)) return sel;
      return { kind: "plan", levelId: this.activeLevelId };
    }
    if (sel.kind === "section") {
      if (this.entities.has(sel.markerId)) return sel;
      return { kind: "plan", levelId: this.activeLevelId };
    }
    if (sel.kind === "detail") {
      if (this.entities.has(sel.markerId)) return sel;
      return { kind: "plan", levelId: this.activeLevelId };
    }
    return sel;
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

  getSectionMarkers(): Entity[] {
    const out: Entity[] = [];
    for (const entity of this.entities.values()) {
      if (entity.kind === "SectionMarker") out.push(entity);
    }
    out.sort((a, b) => {
      const la = asText(a.props.label, a.id);
      const lb = asText(b.props.label, b.id);
      return la.localeCompare(lb) || a.id.localeCompare(b.id);
    });
    return out;
  }

  getDetailMarkers(): Entity[] {
    const out: Entity[] = [];
    for (const entity of this.entities.values()) {
      if (entity.kind === "DetailMarker") out.push(entity);
    }
    out.sort((a, b) => {
      const la = asText(a.props.label, a.id);
      const lb = asText(b.props.label, b.id);
      return la.localeCompare(lb) || a.id.localeCompare(b.id);
    });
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

  getRoofsOnLevel(levelId: string): Entity[] {
    const out: Entity[] = [];
    for (const entity of this.entities.values()) {
      if (entity.kind === "Roof" && asRef(entity.props.level) === levelId) {
        out.push(entity);
      }
    }
    return out;
  }

  getFurnitureOnLevel(levelId: string): Entity[] {
    const out: Entity[] = [];
    for (const entity of this.entities.values()) {
      if (entity.kind === "Furniture" && asRef(entity.props.level) === levelId) {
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

  getShapeExtentsPoints(): [number, number, number][] {
    const out: [number, number, number][] = [];
    const bounds = computeBounds(this.entities);
    if (bounds) {
      let hasNonShape = false;
      for (const e of this.entities.values()) {
        if (
          e.kind === "Wall" ||
          e.kind === "Slab" ||
          e.kind === "Roof" ||
          e.kind === "Furniture" ||
          e.kind === "Column" ||
          e.kind === "Beam" ||
          e.kind === "Stair"
        ) {
          hasNonShape = true;
          break;
        }
      }
      if (!hasNonShape) {
        const verts = collectPlacedShapeVertices(this.entities);
        if (verts.length > 0 && verts.length <= 20_000) {
          return verts;
        }
      }
      const [lo, hi] = [bounds.min, bounds.max];
      for (const x of [lo[0], hi[0]]) {
        for (const y of [lo[1], hi[1]]) {
          for (const z of [lo[2], hi[2]]) {
            out.push([x, y, z]);
          }
        }
      }
    }
    return out;
  }

  setLastError(message: string | null): void {
    if (this.lastError === message) return;
    this.lastError = message;
    this.emit();
  }

  allocateShapeId(): string {
    return this.allocateId("SH");
  }

  commitSketch(label: string, commands: readonly Record<string, unknown>[]): boolean {
    return this.commitSketchWithHistory(label, commands) !== null;
  }

  commitSketchWithHistory(
    label: string,
    commands: readonly Record<string, unknown>[],
  ): { historyId: number; historyIndex: number } | null {
    if (commands.length === 0) return null;
    const model = this.getModel();
    try {
      const raw = model.planSketch(JSON.stringify({ schema: 4, commands }));
      const planned = JSON.parse(raw) as { schema: 4; ops: DocOp[] };
      if (!this.commit(label, planned.ops)) return null;
      const entry = this.history[this.historyIndex];
      return entry ? { historyId: entry.id, historyIndex: this.historyIndex } : null;
    } catch (err) {
      this.lastError = err instanceof Error ? err.message : String(err);
      this.emit();
      return null;
    }
  }

  /**
   * Re-plans sketch commands against the pre-state of the latest history entry and replaces that
   * entry atomically (used for `x5`, `5x`, `/5` array adjustments after a copy).
   */
  replaceSketchHistory(
    expectedHistoryId: number,
    expectedHistoryIndex: number,
    label: string,
    commands: readonly Record<string, unknown>[],
  ): { historyId: number; historyIndex: number } | null {
    if (commands.length === 0) return null;
    if (
      this.historyIndex !== expectedHistoryIndex ||
      this.historyIndex < 0 ||
      this.history[this.historyIndex]?.id !== expectedHistoryId
    ) {
      this.lastError = "Cannot adjust array: history changed since the last copy";
      this.emit();
      return null;
    }
    const lastEntry = this.history[this.historyIndex]!;
    const model = this.getModel();
    let rolledBack = false;
    try {
      model.apply(serializeOps(lastEntry.inverseOps));
      rolledBack = true;
      const raw = model.planSketch(JSON.stringify({ schema: 4, commands }));
      const planned = JSON.parse(raw) as { schema: 4; ops: DocOp[] };

      const preEntities = new Map<string, Entity>();
      for (const [id, ent] of this.entities) {
        preEntities.set(id, cloneEntity(ent));
      }
      applyOpsToMap(preEntities, lastEntry.inverseOps);
      const newInverseOps = computeInverseOps(preEntities, planned.ops);

      // If every previous op was a `set` overwritten by `planned.ops`, send only `planned.ops`
      // so remote peers jump directly to the final array without reverting to 1x first.
      const coveredSets = new Set<string>();
      for (const op of planned.ops) {
        if (op.op === "set") coveredSets.add(`${op.id}\0${op.key}`);
      }
      const canPatchDirectly = lastEntry.forwardOps.every(
        (op) => op.op === "set" && coveredSets.has(`${op.id}\0${op.key}`),
      );
      const syncOps: readonly DocOp[] = canPatchDirectly
        ? planned.ops
        : [...lastEntry.inverseOps, ...planned.ops];

      model.apply(serializeOps(planned.ops));
      rolledBack = false;

      if (!canPatchDirectly) {
        applyOpsToMap(this.entities, lastEntry.inverseOps);
      }
      applyOpsToMap(this.entities, planned.ops);

      const updatedEntry: HistoryEntry = {
        id: lastEntry.id,
        label,
        timestamp: Date.now(),
        forwardOps: planned.ops,
        inverseOps: newInverseOps,
      };
      this.history[this.historyIndex] = updatedEntry;
      this.issuesCacheGen = -1;
      this.lastError = null;
      if (this.sectionBoxEnabled) {
        this.recomputeSectionBox();
      }
      this.persist();
      this.emit();
      this.onCommitHook?.(syncOps);
      return { historyId: updatedEntry.id, historyIndex: this.historyIndex };
    } catch (err) {
      if (rolledBack) {
        try {
          model.apply(serializeOps(lastEntry.forwardOps));
        } catch {
          // Best-effort restore; leave error surfaced to user.
        }
      }
      this.lastError = err instanceof Error ? err.message : String(err);
      this.emit();
      return null;
    }
  }

  createGuide(
    point: readonly [number, number, number],
    direction?: readonly [number, number, number] | null,
  ): Entity | null {
    const id = this.allocateId("G");
    const props: Record<string, Value> = {
      point: cleanVec3(point),
    };
    if (direction) {
      props.direction = cleanVec3(direction);
    }
    const ok = this.commit(`Create Guide ${id}`, [{ op: "create", id, kind: "Guide", props }]);
    return ok ? this.entities.get(id) ?? null : null;
  }

  getScenes(): Entity[] {
    const out: Entity[] = [];
    for (const entity of this.entities.values()) {
      if (entity.kind === "Scene") out.push(entity);
    }
    out.sort((a, b) => a.id.localeCompare(b.id));
    return out;
  }

  createScene(cam: {
    eye: readonly [number, number, number];
    target: readonly [number, number, number];
    fov: number;
  }): Entity | null {
    const id = this.allocateId("SC");
    const existing = this.getScenes().length;
    const name = `Scene ${existing + 1}`;
    const props: Record<string, Value> = {
      name,
      eye: cleanVec3(cam.eye),
      target: cleanVec3(cam.target),
      fov: cleanZero(cam.fov),
    };
    const ok = this.commit(`Save ${name}`, [{ op: "create", id, kind: "Scene", props }]);
    return ok ? this.entities.get(id) ?? null : null;
  }

  makeComponentFromSelection(): boolean {
    const selected = this.getSelectedEntity();
    if (!selected || selected.kind !== "Shape") {
      this.setLastError("Select a Shape before making a component");
      return false;
    }
    const definition = this.allocateId("CD");
    const instance = this.allocateId("CI");
    const name = selected.id;
    const ok = this.commitSketch(`Make component ${name}`, [
      { op: "make_component", shape: selected.id, definition, instance, name },
    ]);
    if (ok) {
      this.setSelection(instance);
    }
    return ok;
  }

  paintFace(shapeId: string, faceId: number): boolean {
    const selected = this.getSelectedProduct();
    if (!selected) {
      this.setLastError("Select a product in Catalogues before painting");
      return false;
    }
    let prodOps: DocOp[];
    try {
      prodOps = buildUseProductOps(this.entities, selected.catalog, selected.product).ops;
    } catch (err) {
      this.setLastError(err instanceof Error ? err.message : String(err));
      return false;
    }
    const paintCmd = {
      op: "paint",
      shape: shapeId,
      faces: [faceId],
      product: selected.id,
    };
    if (prodOps.length === 0) {
      return this.commitSketch(`Paint ${shapeId} face ${faceId} with ${selected.id}`, [paintCmd]);
    }

    const model = this.getModel();
    const prodInv = computeInverseOps(this.entities, prodOps);
    let prodApplied = false;
    try {
      model.apply(serializeOps(prodOps));
      prodApplied = true;
      const raw = model.planSketch(JSON.stringify({ schema: 4, commands: [paintCmd] }));
      const planned = JSON.parse(raw) as { schema: 4; ops: DocOp[] };
      const forwardOps: DocOp[] = [...prodOps, ...planned.ops];
      const inverseOps = computeInverseOps(this.entities, forwardOps);

      model.apply(serializeOps(planned.ops));
      prodApplied = false;
      applyOpsToMap(this.entities, forwardOps);

      if (this.historyIndex < this.history.length - 1) {
        this.history = this.history.slice(0, this.historyIndex + 1);
      }
      this.history.push({
        id: this.nextHistoryId++,
        label: `Paint ${shapeId} face ${faceId} with ${selected.id}`,
        timestamp: Date.now(),
        forwardOps,
        inverseOps,
      });
      this.historyIndex = this.history.length - 1;
      this.issuesCacheGen = -1;
      this.catalogError = null;
      this.lastError = null;
      if (this.sectionBoxEnabled) {
        this.recomputeSectionBox();
      }
      this.persist();
      this.emit();
      this.onCommitHook?.(forwardOps);
      return true;
    } catch (err) {
      if (prodApplied) {
        try {
          model.apply(serializeOps(prodInv));
        } catch {
          // Best-effort rollback.
        }
      }
      this.lastError = err instanceof Error ? err.message : String(err);
      this.emit();
      return false;
    }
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
        entity.kind === "RoofPlane" ||
        entity.kind === "RoofOpening" ||
        entity.kind === "Chimney" ||
        entity.kind === "Stair" ||
        entity.kind === "StairFlight" ||
        entity.kind === "Railing" ||
        entity.kind === "CurtainWall" ||
        entity.kind === "Furniture" ||
        entity.kind === "Space" ||
        entity.kind === "Grid" ||
        entity.kind === "Dimension" ||
        entity.kind === "SectionMarker" ||
        entity.kind === "DetailMarker" ||
        entity.kind === "Constraint" ||
        entity.kind === "ModelLink" ||
        entity.kind === "Foundation" ||
        entity.kind === "Segment" ||
        entity.kind === "Shape" ||
        entity.kind === "ComponentInstance"
      ) {
        count++;
      }
    }
    return count;
  }

  getInspectorTab(): InspectorTabId {
    return this.inspectorTab;
  }

  setInspectorTab(tab: InspectorTabId): void {
    const changed = this.inspectorTab !== tab || this.inspectorCollapsed;
    this.inspectorTab = tab;
    this.inspectorCollapsed = false;
    if (changed) this.emit();
  }

  isInspectorCollapsed(): boolean {
    return this.inspectorCollapsed;
  }

  setInspectorCollapsed(collapsed: boolean): void {
    if (this.inspectorCollapsed === collapsed) return;
    this.inspectorCollapsed = collapsed;
    this.emit();
  }

  toggleInspectorCollapsed(): void {
    this.inspectorCollapsed = !this.inspectorCollapsed;
    this.emit();
  }

  getLastRouteSummary(): string | null {
    return this.lastRouteSummary;
  }

  setSelection(id: string | null): void {
    const validId = id && this.entities.has(id) ? id : null;
    if (this.selection === validId) {
      if (validId !== null && (this.inspectorTab !== "properties" || this.inspectorCollapsed)) {
        this.inspectorTab = "properties";
        this.inspectorCollapsed = false;
        this.emit();
      }
      return;
    }
    this.selection = validId;
    if (validId !== null) {
      this.inspectorTab = "properties";
      this.inspectorCollapsed = false;
    }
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
    if (this.view2DSelection.kind === "plan") {
      this.view2DSelection = { kind: "plan", levelId };
    }
    this.persist();
    this.emit();
  }

  setViewMode2D(mode: ViewMode2D): void {
    if (mode === "sheet") {
      this.setView2DSelection({ kind: "sheet", sheetId: "A101" });
    } else {
      this.setView2DSelection({ kind: "plan", levelId: this.activeLevelId });
    }
  }

  setView2DSelection(sel: View2DSelection): void {
    const prev = this.view2DSelection;
    const same =
      prev.kind === sel.kind &&
      ((prev.kind === "plan" && sel.kind === "plan" && prev.levelId === sel.levelId) ||
        (prev.kind === "elevation" && sel.kind === "elevation" && prev.dir === sel.dir) ||
        (prev.kind === "section" && sel.kind === "section" && prev.markerId === sel.markerId) ||
        (prev.kind === "detail" && sel.kind === "detail" && prev.markerId === sel.markerId) ||
        (prev.kind === "sheet" && sel.kind === "sheet" && prev.sheetId === sel.sheetId));
    if (same) return;
    this.view2DSelection = sel;
    this.viewMode2D = sel.kind === "sheet" ? "sheet" : "plan";
    if (sel.kind === "plan" && this.entities.has(sel.levelId)) {
      this.activeLevelId = sel.levelId;
    }
    this.emit();
  }

  /** Returns the `bim-draw` view spec string for the given 2D selection (with `auto_dims=on` per spec/cli.md). */
  buildView2DSpecString(sel: View2DSelection = this.getView2DSelection()): string {
    if (sel.kind === "elevation") {
      return `elevation:${sel.dir},auto_dims=on`;
    }
    if (sel.kind === "section") {
      const marker = this.entities.get(sel.markerId);
      if (marker) {
        const x1 = asNum(marker.props.x1, 0);
        const y1 = asNum(marker.props.y1, 0);
        const x2 = asNum(marker.props.x2, 10);
        const y2 = asNum(marker.props.y2, 0);
        return `section:${x1},${y1},${x2},${y2},auto_dims=on`;
      }
      return `section:0,0,10,0,auto_dims=on`;
    }
    if (sel.kind === "detail") {
      return `detail:${sel.markerId}`;
    }
    if (sel.kind === "plan") {
      const lid = this.entities.has(sel.levelId) ? sel.levelId : this.activeLevelId;
      return `plan:${lid}@${this.cutHeight},auto_dims=on`;
    }
    return `plan:${this.activeLevelId}@${this.cutHeight},auto_dims=on`;
  }

  isSheetComposerOpen(): boolean {
    return this.sheetComposerOpen;
  }

  setSheetComposerOpen(open: boolean): void {
    if (this.sheetComposerOpen === open) return;
    this.sheetComposerOpen = open;
    if (open && !this.sheetLayout) {
      this.sheetLayout = this.createDefaultSheetLayout(
        this.view2DSelection.kind === "sheet" ? this.view2DSelection.sheetId : "A101",
      );
    }
    this.emit();
  }

  createDefaultSheetLayout(sheetId: SheetId): SheetLayoutState {
    const levels = this.getLevels();
    const activeLvl = this.entities.get(this.activeLevelId) ?? levels[0];
    const levelId = activeLvl?.id ?? this.activeLevelId;
    const levelName = activeLvl ? asText(activeLvl.props.name, levelId) : levelId;
    if (sheetId === "A201") {
      return {
        sheetId,
        size: "A3",
        scale: "auto",
        viewports: [
          { id: "vp-s", view: "elevation:s,auto_dims=on", title: "South Elevation", scale: "auto", x: 15, y: 179, w: 190, h: 104 },
          { id: "vp-n", view: "elevation:n,auto_dims=on", title: "North Elevation", scale: "auto", x: 215, y: 179, w: 190, h: 104 },
          { id: "vp-e", view: "elevation:e,auto_dims=on", title: "East Elevation", scale: "auto", x: 15, y: 66, w: 190, h: 103 },
          { id: "vp-w", view: "elevation:w,auto_dims=on", title: "West Elevation", scale: "auto", x: 215, y: 66, w: 190, h: 103 },
        ],
        tables: [],
      };
    }
    return {
      sheetId,
      size: "A3",
      scale: "auto",
      viewports: [
        {
          id: "vp-plan",
          view: `plan:${levelId}@${this.cutHeight},auto_dims=on`,
          title: `${levelName} Plan`,
          scale: "auto",
          x: 15,
          y: 72,
          w: 235,
          h: 208,
        },
      ],
      tables: [
        { id: "tbl-rooms", source: "rooms", title: "ROOM SCHEDULE", x: 260, y: 179, w: 145, h: 101 },
        { id: "tbl-openings", source: "openings", title: "OPENING SCHEDULE", x: 260, y: 72, w: 145, h: 97 },
      ],
    };
  }

  getSheetLayout(): SheetLayoutState {
    if (!this.sheetLayout) {
      this.sheetLayout = this.createDefaultSheetLayout(
        this.view2DSelection.kind === "sheet" ? this.view2DSelection.sheetId : "A101",
      );
    }
    return this.sheetLayout;
  }

  setSheetScale(scale: string): void {
    const layout = this.getSheetLayout();
    layout.scale = scale;
    for (const vp of layout.viewports) {
      vp.scale = scale;
    }
    this.emit();
  }

  updateSheetViewport(id: string, patch: Partial<{ x: number; y: number; w: number; h: number; scale: string }>): void {
    const layout = this.getSheetLayout();
    const vp = layout.viewports.find((v) => v.id === id);
    if (!vp) return;
    if (patch.x !== undefined) vp.x = Math.max(5, Math.min(400, Math.round(patch.x)));
    if (patch.y !== undefined) vp.y = Math.max(5, Math.min(280, Math.round(patch.y)));
    if (patch.w !== undefined) vp.w = Math.max(40, Math.min(400, Math.round(patch.w)));
    if (patch.h !== undefined) vp.h = Math.max(30, Math.min(280, Math.round(patch.h)));
    if (patch.scale !== undefined) vp.scale = patch.scale;
    this.emit();
  }

  updateSheetTable(id: string, patch: Partial<{ x: number; y: number; w: number; h: number }>): void {
    const layout = this.getSheetLayout();
    const tbl = layout.tables.find((t) => t.id === id);
    if (!tbl) return;
    if (patch.x !== undefined) tbl.x = Math.max(5, Math.min(400, Math.round(patch.x)));
    if (patch.y !== undefined) tbl.y = Math.max(5, Math.min(280, Math.round(patch.y)));
    if (patch.w !== undefined) tbl.w = Math.max(40, Math.min(400, Math.round(patch.w)));
    if (patch.h !== undefined) tbl.h = Math.max(30, Math.min(280, Math.round(patch.h)));
    this.emit();
  }

  buildComposerSheetSpecJson(): string {
    const layout = this.getSheetLayout();
    const today = new Date().toISOString().slice(0, 10);
    const encodeScale = (sc: string): string | number => {
      if (!sc || sc.toLowerCase() === "auto") return "auto";
      const match = /^1\s*:\s*(\d+(?:\.\d+)?)$/.exec(sc.trim());
      if (match) return Number.parseFloat(match[1]!);
      const parsed = Number.parseFloat(sc);
      return Number.isFinite(parsed) && parsed > 0 ? parsed : "auto";
    };
    return JSON.stringify({
      size: layout.size,
      viewports: layout.viewports.map((vp) => ({
        view: vp.view,
        scale: encodeScale(vp.scale),
        x: vp.x,
        y: vp.y,
        w: vp.w,
        h: vp.h,
        title: vp.title,
      })),
      tables: layout.tables.map((t) => ({
        source: t.source,
        title: t.title,
        x: t.x,
        y: t.y,
        w: t.w,
        h: t.h,
      })),
      title: {
        project: "OpenBIM Studio",
        drawing: layout.sheetId === "A201" ? "Elevations & Sections" : "General Arrangement",
        number: layout.sheetId,
        revision: "P01",
        status: "S2",
        scale: layout.scale === "auto" ? "AUTO" : layout.scale,
        paper: layout.size,
        date: today,
      },
    });
  }

  /** Returns an ISO 19650 A3 sheet specification JSON matching `spec/cli.md` for `composeSheet`. */
  buildSheetSpecJson(sheetId: SheetId): string {
    const levels = this.getLevels();
    const activeLvl = this.entities.get(this.activeLevelId) ?? levels[0];
    const levelId = activeLvl?.id ?? this.activeLevelId;
    const levelName = activeLvl ? asText(activeLvl.props.name, levelId) : levelId;
    const today = new Date().toISOString().slice(0, 10);

    if (sheetId === "A201") {
      const markers = this.getSectionMarkers();
      const firstMarker = markers[0];
      const viewports: Array<Record<string, unknown>> = [
        { view: "elevation:s,auto_dims=on", scale: "auto", x: 15, y: 179, w: 190, h: 104, title: "South Elevation" },
        { view: "elevation:n,auto_dims=on", scale: "auto", x: 215, y: 179, w: 190, h: 104, title: "North Elevation" },
      ];
      const tables: Array<Record<string, unknown>> = [];
      if (firstMarker) {
        const x1 = asNum(firstMarker.props.x1, 0);
        const y1 = asNum(firstMarker.props.y1, 0);
        const x2 = asNum(firstMarker.props.x2, 10);
        const y2 = asNum(firstMarker.props.y2, 0);
        const label = asText(firstMarker.props.label, firstMarker.id);
        viewports.push({
          view: `section:${x1},${y1},${x2},${y2},auto_dims=on`,
          scale: "auto",
          x: 15,
          y: 66,
          w: 225,
          h: 103,
          title: `Section ${label}`,
        });
        tables.push({
          source: "boq",
          title: "BILL OF QUANTITIES",
          x: 250,
          y: 66,
          w: 155,
          h: 103,
        });
      } else {
        viewports.push(
          { view: "elevation:e,auto_dims=on", scale: "auto", x: 15, y: 66, w: 190, h: 103, title: "East Elevation" },
          { view: "elevation:w,auto_dims=on", scale: "auto", x: 215, y: 66, w: 190, h: 103, title: "West Elevation" },
        );
      }
      return JSON.stringify({
        size: "A3",
        viewports,
        tables,
        title: {
          project: "OpenBIM Studio",
          drawing: firstMarker ? "Elevations & Section" : "Elevations",
          number: "A201",
          revision: "P01",
          status: "S2",
          scale: "AUTO",
          paper: "A3",
          date: today,
        },
      });
    }

    return JSON.stringify({
      size: "A3",
      viewports: [
        {
          view: `plan:${levelId}@${this.cutHeight},auto_dims=on`,
          scale: "auto",
          x: 15,
          y: 72,
          w: 235,
          h: 208,
          title: `${levelName} Plan`,
        },
      ],
      tables: [
        {
          source: "rooms",
          title: "ROOM SCHEDULE",
          x: 260,
          y: 179,
          w: 145,
          h: 101,
        },
        {
          source: "openings",
          title: "OPENING SCHEDULE",
          x: 260,
          y: 72,
          w: 145,
          h: 97,
        },
      ],
      title: {
        project: "OpenBIM Studio",
        drawing: `${levelName} General Arrangement`,
        number: "A101",
        revision: "P01",
        status: "S2",
        scale: "AUTO",
        paper: "A3",
        date: today,
      },
    });
  }

  addLevel(): Entity | null {
    const levels = this.getLevels();
    const maxElev = levels.reduce((m, l) => Math.max(m, asNum(l.props.elevation, 0)), 0);
    const id = this.allocateId("L");
    const ops = buildLevelOps(id, roundCoord(maxElev + 3.0));
    if (this.commit(`Create Level ${id}`, ops)) {
      this.activeLevelId = id;
      this.persist();
      this.emit();
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  getPresence(): readonly PresencePeer[] {
    return this.presence;
  }

  setPresence(peers: readonly PresencePeer[]): void {
    const same =
      peers.length === this.presence.length &&
      peers.every(
        (p, i) =>
          p.peer === this.presence[i]!.peer &&
          p.label === this.presence[i]!.label &&
          p.colorIndex === this.presence[i]!.colorIndex,
      );
    if (same) return;
    this.presence = [...peers];
    this.emit();
  }

  getSyncStatus(): SyncStatus {
    return this.syncStatus;
  }

  setSyncStatus(status: SyncStatus, error?: string | null): void {
    const changed = status !== this.syncStatus || (error !== undefined && error !== this.lastError);
    this.syncStatus = status;
    if (error !== undefined) {
      this.lastError = error;
    } else if (status === "synced" && this.lastError?.startsWith("Sync error:")) {
      this.lastError = null;
    }
    if (changed) this.emit();
  }

  getValidationStandard(): string {
    return this.validationStandard;
  }

  setValidationStandard(standard: string): void {
    if (this.validationStandard === standard) return;
    this.validationStandard = standard;
    this.emit();
  }

  getValidationResult(): ValidationResult | null {
    return this.validationResult;
  }

  getValidationError(): string | null {
    return this.validationError;
  }

  runValidation(standard = this.validationStandard): ValidationResult | null {
    this.validationStandard = standard;
    const model = this.getModel();
    try {
      const parsed = JSON.parse(model.validate(standard)) as ValidationResult;
      this.validationResult = parsed;
      this.validationError = null;
      this.emit();
      return parsed;
    } catch (err) {
      this.validationResult = null;
      this.validationError = err instanceof Error ? err.message : String(err);
      this.emit();
      return null;
    }
  }

  getIssues(): readonly IssueEntry[] {
    const model = this.getModel();
    const gen = model.generation();
    const hash = model.hash();
    if (gen === this.issuesCacheGen && hash === this.issuesCacheHash) {
      return this.issuesCache;
    }
    try {
      const parsed = JSON.parse(model.issues()) as IssueEntry[];
      this.issuesCache = Array.isArray(parsed) ? parsed : [];
    } catch {
      this.issuesCache = [];
    }
    this.issuesCacheGen = gen;
    this.issuesCacheHash = hash;
    return this.issuesCache;
  }

  createWall(start: Point2, end: Point2): Entity | null {
    const len = Math.hypot(end.x - start.x, end.y - start.y);
    if (len < 0.05) return null;
    const existingTypes = this.getWallTypes();
    const ops: DocOp[] = [];
    let wallTypeId = existingTypes[0]?.id ?? DEFAULT_WALL_TYPE_ID;
    if (existingTypes.length === 0) {
      wallTypeId = this.entities.has(DEFAULT_WALL_TYPE_ID)
        ? nextEntityId(this.entities, "WT")
        : DEFAULT_WALL_TYPE_ID;
      let materialId = DEFAULT_MATERIAL_ID;
      const existingMat = this.entities.get(DEFAULT_MATERIAL_ID);
      if (!existingMat) {
        ops.push(defaultMaterialOp(materialId));
      } else if (existingMat.kind !== "Material") {
        materialId = nextEntityId(this.entities, "MAT");
        ops.push(defaultMaterialOp(materialId));
      }
      ops.push(defaultWallTypeOp(wallTypeId, materialId));
    }
    const id = this.allocateId("W");
    ops.push(...buildWallOps(id, this.activeLevelId, wallTypeId, start, end));
    if (this.commit(`Create Wall ${id} (${len.toFixed(2)} m)`, ops)) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createSlab(points: readonly Point2[]): Entity | null {
    if (points.length < 3) return null;
    const id = this.allocateId("S");
    const ops = buildSlabOps(id, this.activeLevelId, points);
    if (this.commit(`Create Slab ${id}`, ops)) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createDoor(wallId: string, clickAlongWall: number, wallLength: number): Entity | null {
    const wall = this.entities.get(wallId);
    if (!wall || wall.kind !== "Wall") return null;
    const id = this.allocateId("D");
    const ops = buildDoorOps(id, wall, clickAlongWall, wallLength);
    if (this.commit(`Add Door ${id} in ${wallId}`, ops)) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createWindow(wallId: string, clickAlongWall: number, wallLength: number): Entity | null {
    const wall = this.entities.get(wallId);
    if (!wall || wall.kind !== "Wall") return null;
    const id = this.allocateId("WIN");
    const ops = buildWindowOps(id, wall, clickAlongWall, wallLength);
    if (this.commit(`Add Window ${id} in ${wallId}`, ops)) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createRoof(points: readonly Point2[]): Entity | null {
    if (points.length < 3) return null;
    const roofId = this.allocateId("R");
    const planeId = this.allocateId("RP");
    const ops = buildRoofOps(roofId, planeId, this.activeLevelId, points);
    if (this.commit(`Create Roof ${roofId}`, ops)) {
      return this.entities.get(roofId) ?? null;
    }
    return null;
  }

  private ensureRoofEntity(): { roofId: string; ops: DocOp[] } {
    const sel = this.getSelectedEntity();
    if (sel?.kind === "Roof") return { roofId: sel.id, ops: [] };
    if (sel?.kind === "RoofPlane") {
      const r = asRef(sel.props.roof);
      if (r && this.entities.has(r)) return { roofId: r, ops: [] };
    }
    for (const e of this.entities.values()) {
      if (e.kind === "Roof") return { roofId: e.id, ops: [] };
    }
    const roofId = this.allocateId("R");
    return {
      roofId,
      ops: [
        {
          op: "create",
          id: roofId,
          kind: "Roof",
          props: {
            level: { ref: this.activeLevelId },
            fascia_depth: 0.2,
            soffit_width: 0,
            gutter: false,
          },
        },
      ],
    };
  }

  createRoofPlane(points: readonly Point2[], slope = 0.35, angle = 0): Entity | null {
    if (points.length < 3) return null;
    const { roofId, ops: roofOps } = this.ensureRoofEntity();
    const planeId = this.allocateId("RP");
    const levelElev = asNum(this.entities.get(this.activeLevelId)?.props.elevation, 0);
    const ops = [...roofOps, ...buildRoofPlaneOps(planeId, roofId, points, levelElev + 3.0, slope, angle)];
    if (this.commit(`Create RoofPlane ${planeId}`, ops)) {
      this.setSelection(planeId);
      return this.entities.get(planeId) ?? null;
    }
    return null;
  }

  createRoofOpening(points: readonly Point2[], hostId?: string): Entity | null {
    if (points.length < 3) return null;
    let resolvedHost = hostId ?? null;
    if (!resolvedHost) {
      const sel = this.getSelectedEntity();
      if (sel && (sel.kind === "RoofPlane" || sel.kind === "Roof")) {
        resolvedHost = sel.id;
      }
    }
    const extraOps: DocOp[] = [];
    if (!resolvedHost) {
      for (const e of this.entities.values()) {
        if (e.kind === "RoofPlane") {
          resolvedHost = e.id;
          break;
        }
      }
    }
    if (!resolvedHost) {
      const ensured = this.ensureRoofEntity();
      resolvedHost = ensured.roofId;
      extraOps.push(...ensured.ops);
    }
    const id = this.allocateId("RO");
    const ops = [...extraOps, ...buildRoofOpeningOps(id, resolvedHost, points)];
    if (this.commit(`Create RoofOpening ${id}`, ops)) {
      this.setSelection(id);
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  private ensureDefaultMaterial(): { materialId: string; ops: DocOp[] } {
    for (const e of this.entities.values()) {
      if (e.kind === "Material") return { materialId: e.id, ops: [] };
    }
    return { materialId: DEFAULT_MATERIAL_ID, ops: [defaultMaterialOp(DEFAULT_MATERIAL_ID)] };
  }

  createChimney(pt: Point2): Entity | null {
    const { materialId, ops: matOps } = this.ensureDefaultMaterial();
    const id = this.allocateId("CH");
    const ops = [...matOps, ...buildChimneyOps(id, this.activeLevelId, pt, materialId)];
    if (this.commit(`Create Chimney ${id}`, ops)) {
      this.setSelection(id);
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createRailing(start: Point2, end: Point2): Entity | null {
    const len = Math.hypot(end.x - start.x, end.y - start.y);
    if (len < 0.05) return null;
    const z = asNum(this.entities.get(this.activeLevelId)?.props.elevation, 0);
    const id = this.allocateId("RL");
    const ops = buildRailingOps(id, this.activeLevelId, start, end, z);
    if (this.commit(`Create Railing ${id}`, ops)) {
      this.setSelection(id);
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createFoundation(hostId: string): Entity | null {
    const host = this.entities.get(hostId);
    if (!host || (host.kind !== "Wall" && host.kind !== "Column")) {
      this.setLastError("Click a Wall or Column to attach a Foundation");
      return null;
    }
    const kind = host.kind === "Column" ? "pad" : "strip";
    const id = this.allocateId("FND");
    const ops = buildFoundationOps(id, host.id, kind);
    if (this.commit(`Create ${kind} Foundation ${id}`, ops)) {
      this.setSelection(id);
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createCurtainWall(start: Point2, end: Point2): Entity | null {
    const len = Math.hypot(end.x - start.x, end.y - start.y);
    if (len < 0.1) return null;
    const id = this.allocateId("CW");
    const ops = buildCurtainWallOps(id, this.activeLevelId, start, end);
    if (this.commit(`Create CurtainWall ${id}`, ops)) {
      this.setSelection(id);
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createSectionMarker(start: Point2, end: Point2): Entity | null {
    const len = Math.hypot(end.x - start.x, end.y - start.y);
    if (len < 0.1) return null;
    const count = this.getSectionMarkers().length;
    const label = String.fromCharCode(65 + (count % 26)) + (count >= 26 ? String(Math.floor(count / 26)) : "");
    const id = this.allocateId("SEC");
    const ops = buildSectionMarkerOps(id, label, start, end);
    if (this.commit(`Create SectionMarker ${label}`, ops)) {
      this.setSelection(id);
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createDetailMarker(center: Point2): Entity | null {
    const count = this.getDetailMarkers().length;
    const label = `D${count + 1}`;
    const id = this.allocateId("DET");
    const view = `plan:${this.activeLevelId}@${this.cutHeight}`;
    const ops = buildDetailMarkerOps(id, label, view, center);
    if (this.commit(`Create DetailMarker ${label}`, ops)) {
      this.setSelection(id);
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createConstraint(aId?: string, bId?: string | null, value?: number): Entity | null {
    let targetA = aId ?? this.selection ?? null;
    if (!targetA || !this.entities.has(targetA)) {
      for (const e of this.entities.values()) {
        if (e.kind === "Wall" || e.kind === "Column" || e.kind === "Grid" || e.kind === "Slab") {
          targetA = e.id;
          break;
        }
      }
    }
    if (!targetA) {
      targetA = this.activeLevelId;
    }
    let resolvedKind: "distance" | "datum" | "parallel" = bId ? "distance" : "datum";
    if (!bId && targetA && this.entities.get(targetA)?.kind === "Wall") {
      resolvedKind = "distance";
    }
    const id = this.allocateId("CST");
    const ops = buildConstraintOps(id, resolvedKind, targetA, bId ?? null, value ?? 3.0);
    if (this.commit(`Create Constraint ${id}`, ops)) {
      this.setSelection(id);
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createModelLink(path = "linked/context.json", discipline = "arch"): Entity | null {
    const id = this.allocateId("LNK");
    const ops = buildModelLinkOps(id, path, discipline, true);
    if (this.commit(`Create ModelLink ${id}`, ops)) {
      this.setSelection(id);
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  private ensureTopLevelFor(baseLevelId: string): { topLevelId: string; ops: DocOp[] } {
    const levels = this.getLevels();
    const baseEnt = this.entities.get(baseLevelId);
    const baseElev = asNum(baseEnt?.props.elevation, 0);
    const above = levels.find((l) => asNum(l.props.elevation, 0) > baseElev + 0.1);
    if (above) {
      return { topLevelId: above.id, ops: [] };
    }
    const newId = this.allocateId("L");
    return {
      topLevelId: newId,
      ops: buildLevelOps(newId, roundCoord(baseElev + 3.0)),
    };
  }

  private ensureStructuralMaterial(): { materialId: string; ops: DocOp[] } {
    for (const ent of this.entities.values()) {
      if (ent.kind === "Material" && typeof ent.props.E === "number" && ent.props.E > 0) {
        return { materialId: ent.id, ops: [] };
      }
    }
    const id = this.entities.has("MAT_steel") ? this.allocateId("MAT") : "MAT_steel";
    return { materialId: id, ops: [defaultStructuralMaterialOp(id)] };
  }

  createStair(start: Point2, directionPt?: Point2): Entity | null {
    const angle = directionPt
      ? Math.atan2(directionPt.y - start.y, directionPt.x - start.x)
      : 0;
    const { topLevelId, ops: levelOps } = this.ensureTopLevelFor(this.activeLevelId);
    const stairId = this.allocateId("ST");
    const flightId = this.allocateId("SF");
    const ops = [
      ...levelOps,
      ...buildStairOps(stairId, flightId, this.activeLevelId, topLevelId, start, angle),
    ];
    if (this.commit(`Create Stair ${stairId}`, ops)) {
      return this.entities.get(stairId) ?? null;
    }
    return null;
  }

  createColumn(pt: Point2): Entity | null {
    const { topLevelId, ops: levelOps } = this.ensureTopLevelFor(this.activeLevelId);
    const { materialId, ops: matOps } = this.ensureStructuralMaterial();
    const id = this.allocateId("COL");
    const ops = [
      ...levelOps,
      ...matOps,
      ...buildColumnOps(id, this.activeLevelId, topLevelId, pt, materialId),
    ];
    if (this.commit(`Create Column ${id}`, ops)) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createBeam(start: Point2, end: Point2): Entity | null {
    const len = Math.hypot(end.x - start.x, end.y - start.y);
    if (len < 0.05) return null;
    const { materialId, ops: matOps } = this.ensureStructuralMaterial();
    const id = this.allocateId("BM");
    const ops = [
      ...matOps,
      ...buildBeamOps(id, this.activeLevelId, start, end, materialId),
    ];
    if (this.commit(`Create Beam ${id} (${len.toFixed(2)} m)`, ops)) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createSpace(pt: Point2): Entity | null {
    let count = 0;
    for (const ent of this.entities.values()) {
      if (ent.kind === "Space") count++;
    }
    const id = this.allocateId("SP");
    const name = `Room ${count + 1}`;
    const ops = buildSpaceOps(id, this.activeLevelId, pt, name);
    if (this.commit(`Create Space ${name}`, ops)) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createGrid(start: Point2, end: Point2): Entity | null {
    const len = Math.hypot(end.x - start.x, end.y - start.y);
    if (len < 0.05) return null;
    let count = 0;
    for (const ent of this.entities.values()) {
      if (ent.kind === "Grid") count++;
    }
    const id = this.allocateId("GR");
    const label = String.fromCharCode(65 + (count % 26)) + (count >= 26 ? String(Math.floor(count / 26)) : "");
    const ops = buildGridOps(id, label, start, end);
    if (this.commit(`Create Grid ${label}`, ops)) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createDimension(a: Point2, b: Point2): Entity | null {
    const len = Math.hypot(b.x - a.x, b.y - a.y);
    if (len < 0.05) return null;
    const pAId = this.allocateId("PT");
    const pBId = `${pAId}_b`;
    const dimId = this.allocateId("DIM");
    const view = `plan:${this.activeLevelId}@${this.cutHeight}`;
    const ops = buildDimensionOps(pAId, pBId, dimId, a, b, view);
    if (this.commit(`Create Dimension ${dimId} (${len.toFixed(2)} m)`, ops)) {
      return this.entities.get(dimId) ?? null;
    }
    return null;
  }

  getMepSystems(): Entity[] {
    const out: Entity[] = [];
    for (const ent of this.entities.values()) {
      if (ent.kind === "MepSystem") out.push(ent);
    }
    out.sort((a, b) => a.id.localeCompare(b.id));
    return out;
  }

  getPorts(): Entity[] {
    const out: Entity[] = [];
    for (const ent of this.entities.values()) {
      if (ent.kind === "Port") out.push(ent);
    }
    out.sort((a, b) => a.id.localeCompare(b.id));
    return out;
  }

  getSegments(): Entity[] {
    const out: Entity[] = [];
    for (const ent of this.entities.values()) {
      if (ent.kind === "Segment") out.push(ent);
    }
    out.sort((a, b) => a.id.localeCompare(b.id));
    return out;
  }

  /**
   * Returns hydraulic/air `Port` entities not connected to any `Segment`.
   * Skips ports belonging to `medium === "electricity"` systems and ports referenced by a `Circuit`.
   */
  getDisconnectedPorts(): Array<{ id: string; system: string; kind: string }> {
    const connected = new Set<string>();
    const circuitPorts = new Set<string>();
    for (const ent of this.entities.values()) {
      if (ent.kind === "Segment") {
        const fromId = asRef(ent.props.from);
        const toId = asRef(ent.props.to);
        if (fromId) connected.add(fromId);
        if (toId) connected.add(toId);
      } else if (ent.kind === "Circuit") {
        const panelId = asRef(ent.props.panel);
        if (panelId) circuitPorts.add(panelId);
        if (Array.isArray(ent.props.loads)) {
          for (const item of ent.props.loads) {
            const lid = asRef(item);
            if (lid) circuitPorts.add(lid);
          }
        }
      }
    }

    const out: Array<{ id: string; system: string; kind: string }> = [];
    for (const port of this.getPorts()) {
      if (connected.has(port.id) || circuitPorts.has(port.id)) continue;
      const sysId = asRef(port.props.system) ?? "";
      const sys = sysId ? this.entities.get(sysId) : undefined;
      const medium = sys ? asText(sys.props.medium, "").toLowerCase() : "";
      if (medium === "electricity") continue;
      out.push({
        id: port.id,
        system: sysId,
        kind: asText(port.props.kind, "port"),
      });
    }
    return out;
  }

  getActiveMepSystemId(): string | null {
    const sel = this.getSelectedEntity();
    if (sel?.kind === "MepSystem") return sel.id;
    if (sel?.kind === "Port") {
      const sys = asRef(sel.props.system);
      if (sys && this.entities.has(sys)) return sys;
    }
    if (sel?.kind === "Segment") {
      const fromId = asRef(sel.props.from);
      const fromPort = fromId ? this.entities.get(fromId) : undefined;
      const sys = fromPort ? asRef(fromPort.props.system) : null;
      if (sys && this.entities.has(sys)) return sys;
    }
    const disconnected = this.getDisconnectedPorts();
    if (disconnected.length > 0 && disconnected[0]!.system && this.entities.has(disconnected[0]!.system)) {
      return disconnected[0]!.system;
    }
    const systems = this.getMepSystems();
    return systems[0]?.id ?? null;
  }

  private ensureMepSystem(): { systemId: string; medium: string; service: string; ops: DocOp[] } {
    const existingId = this.getActiveMepSystemId();
    if (existingId) {
      const sys = this.entities.get(existingId)!;
      return {
        systemId: existingId,
        medium: asText(sys.props.medium, "water"),
        service: asText(sys.props.service, "cold_water"),
        ops: [],
      };
    }
    const id = this.entities.has("SYS_CW") ? this.allocateId("SYS") : "SYS_CW";
    return {
      systemId: id,
      medium: "water",
      service: "cold_water",
      ops: buildMepSystemOps(id, "Cold Water", "cold_water", "water"),
    };
  }

  createPort(
    pt: Point2,
    kindOverride?: "source" | "sink" | "junction",
    zOverride?: number,
  ): Entity | null {
    const { systemId, medium, ops: sysOps } = this.ensureMepSystem();
    let hasSource = false;
    for (const p of this.getPorts()) {
      if (asRef(p.props.system) === systemId && asText(p.props.kind, "") === "source") {
        hasSource = true;
        break;
      }
    }
    const kind = kindOverride ?? (hasSource ? "sink" : "source");
    const levelEnt = this.entities.get(this.activeLevelId);
    const levelElev = levelEnt ? asNum(levelEnt.props.elevation, 0) : 0;
    const z = zOverride !== undefined ? zOverride : levelElev + 1.0;
    const id = this.allocateId("P");
    const ops = [...sysOps, ...buildPortOps(id, systemId, pt, z, kind, medium)];
    if (this.commit(`Create Port ${id} (${kind})`, ops)) {
      this.setSelection(id);
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  createSegment(fromPortId: string, toPortId: string): Entity | null {
    if (fromPortId === toPortId) {
      this.setLastError("Select two distinct ports to connect with a segment");
      return null;
    }
    const fromPort = this.entities.get(fromPortId);
    const toPort = this.entities.get(toPortId);
    if (!fromPort || fromPort.kind !== "Port" || !toPort || toPort.kind !== "Port") {
      this.setLastError("Segment tool requires two Port entities");
      return null;
    }
    const sysId = asRef(fromPort.props.system) ?? asRef(toPort.props.system);
    const sys = sysId ? this.entities.get(sysId) : undefined;
    const service = sys ? asText(sys.props.service, "") || null : null;
    const medium = sys ? asText(sys.props.medium, "water") : "water";
    const id = this.allocateId("SEG");
    const ops = buildSegmentOps(id, fromPortId, toPortId, service, medium);
    if (this.commit(`Create Segment ${id} (${fromPortId} → ${toPortId})`, ops)) {
      this.setSelection(id);
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  /**
   * Calls `model.routeSystem(systemId, opts)` to synthesize missing MEP `Segment` trees or
   * re-route existing `waypoints`, synchronizing exact entity state from `ifcjson` into
   * `this.entities`, `this.history`, IndexedDB, and live sync atomically.
   */
  routeMepSystem(
    systemId?: string,
    opts?: { chase?: [number, number]; riser?: [number, number] },
  ): boolean {
    const targetSysId = systemId ?? this.getActiveMepSystemId();
    if (!targetSysId || !this.entities.has(targetSysId)) {
      this.setLastError("Place MEP ports with the Port tool before routing");
      return false;
    }

    const model = this.getModel();
    const optsJson = opts ? JSON.stringify(opts) : undefined;
    let routeJson: string;
    try {
      routeJson = model.routeSystem(targetSysId, optsJson);
    } catch (err) {
      this.setLastError(`MEP route failed: ${err instanceof Error ? err.message : String(err)}`);
      return false;
    }

    interface RouteResultPayload {
      system: string;
      synthesized_ports: string[];
      synthesized_segments: string[];
      routed: Array<{ id: string; waypoints: number[]; synthesized: boolean }>;
      total_clashes: number;
    }
    const result = JSON.parse(routeJson) as RouteResultPayload;

    const touchedCreateIds = new Set<string>([
      ...(result.synthesized_ports ?? []),
      ...(result.synthesized_segments ?? []),
    ]);
    const reroutedSegs = (result.routed ?? []).filter((r) => !r.synthesized);

    if (touchedCreateIds.size === 0 && reroutedSegs.length === 0) {
      this.lastRouteSummary = `No routable changes for ${targetSysId}`;
      this.lastError = null;
      this.inspectorTab = "analysis";
      this.inspectorCollapsed = false;
      this.emit();
      return true;
    }

    const forwardOps: DocOp[] = [];
    if (touchedCreateIds.size > 0) {
      try {
        const ifcJson = JSON.parse(model.exportModel("ifcjson")) as {
          data?: Array<{
            globalId?: string;
            openbimEntity?: { kind: string; name?: string; props?: Record<string, unknown> };
          }>;
        };
        const uuidToName = new Map<string, string>();
        const byName = new Map<string, { kind: string; props: Record<string, unknown> }>();
        for (const item of ifcJson.data ?? []) {
          const ent = item.openbimEntity;
          if (!ent?.name) continue;
          if (item.globalId) uuidToName.set(item.globalId, ent.name);
          byName.set(ent.name, { kind: ent.kind, props: ent.props ?? {} });
        }
        const decodeVal = (raw: unknown): Value => {
          if (Array.isArray(raw)) return raw.map((x) => decodeVal(x));
          if (raw && typeof raw === "object" && "ref" in raw && typeof (raw as { ref: unknown }).ref === "string") {
            const refUuid = (raw as { ref: string }).ref;
            return { ref: uuidToName.get(refUuid) ?? refUuid };
          }
          return raw as Value;
        };
        // Emit Ports before Segments so references always resolve in order.
        const orderedIds = [
          ...(result.synthesized_ports ?? []),
          ...(result.synthesized_segments ?? []),
        ];
        for (const id of orderedIds) {
          if (this.entities.has(id)) continue;
          const rec = byName.get(id);
          if (!rec) continue;
          const props: Record<string, Value> = {};
          for (const [k, v] of Object.entries(rec.props)) {
            if (k.startsWith("_")) continue;
            props[k] = decodeVal(v);
          }
          forwardOps.push({ op: "create", id, kind: rec.kind, props });
        }
      } catch (err) {
        this.setLastError(`MEP route sync failed: ${err instanceof Error ? err.message : String(err)}`);
        return false;
      }
    }

    for (const seg of reroutedSegs) {
      if (this.entities.has(seg.id)) {
        forwardOps.push({ op: "set", id: seg.id, key: "waypoints", value: [...seg.waypoints] });
      }
    }

    try {
      const inverseOps = computeInverseOps(this.entities, forwardOps);
      applyOpsToMap(this.entities, forwardOps);
      if (this.historyIndex < this.history.length - 1) {
        this.history = this.history.slice(0, this.historyIndex + 1);
      }
      const segCount = result.routed.length;
      const synthCount = result.synthesized_segments.length;
      const label =
        synthCount > 0
          ? `Route MEP ${targetSysId} (${synthCount} synthesized)`
          : `Route MEP ${targetSysId} (${segCount} rerouted)`;
      this.history.push({
        id: this.nextHistoryId++,
        label,
        timestamp: Date.now(),
        forwardOps,
        inverseOps,
      });
      this.historyIndex = this.history.length - 1;
      this.issuesCacheGen = -1;
      this.lastError = null;
      this.lastRouteSummary =
        `${targetSysId}: ${result.routed.length} segment${result.routed.length === 1 ? "" : "s"} routed, ${result.total_clashes} clash${result.total_clashes === 1 ? "" : "es"}`;
      this.inspectorTab = "analysis";
      this.inspectorCollapsed = false;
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

  async routeMepSystemAsync(
    systemId = "all",
    opts?: { chase?: [number, number]; riser?: [number, number] },
  ): Promise<boolean> {
    this.setWorkerStatus("busy");
    try {
      const res = await this.ensureWorkerBridge().routeSystem(
        systemId,
        this.getSnapshotKey(),
        () => serializeEntitiesSnapshot(this.entities),
        opts ? JSON.stringify(opts) : undefined,
      );
      if (res.opsJson) {
        const parsed = JSON.parse(res.opsJson) as { ops: DocOp[] };
        if (parsed.ops.length > 0) {
          this.commit(`Route MEP ${systemId} (${parsed.ops.length} ops)`, parsed.ops);
        }
      }
      const raw = new TextDecoder().decode(res.buffer);
      try {
        const parsed = JSON.parse(raw) as { routed?: unknown[]; total_clashes?: number };
        const n = Array.isArray(parsed.routed) ? parsed.routed.length : 0;
        const c = typeof parsed.total_clashes === "number" ? parsed.total_clashes : 0;
        this.lastRouteSummary = `${systemId}: ${n} segment${n === 1 ? "" : "s"} routed, ${c} clash${c === 1 ? "" : "es"}`;
      } catch {
        this.lastRouteSummary = `${systemId}: routed`;
      }
      this.inspectorTab = "analysis";
      this.inspectorCollapsed = false;
      this.setWorkerStatus("ready");
      this.emit();
      return true;
    } catch (err) {
      this.setLastError(`MEP route failed: ${err instanceof Error ? err.message : String(err)}`);
      this.setWorkerStatus("error");
      return false;
    }
  }

  getCatalogs(): Catalog[] {
    return Array.from(this.catalogs.values()).sort((a, b) => asciiCmp(a.catalog, b.catalog));
  }

  getSelectedProductId(): string | null {
    return this.selectedProductId;
  }

  getSelectedProduct(): { catalog: Catalog; product: CatalogProduct; id: string } | null {
    if (!this.selectedProductId) return null;
    const sep = this.selectedProductId.indexOf(":");
    if (sep <= 0) return null;
    const catName = this.selectedProductId.slice(0, sep);
    const sku = this.selectedProductId.slice(sep + 1);
    const catalog = this.catalogs.get(catName);
    if (!catalog) return null;
    const product = catalog.products.find((p) => p.sku === sku);
    if (!product) return null;
    return { catalog, product, id: this.selectedProductId };
  }

  getCatalogError(): string | null {
    return this.catalogError;
  }

  setCatalogError(message: string | null): void {
    this.catalogError = message;
    this.lastError = message;
    this.emit();
  }

  importCatalogJson(text: string, sourceName?: string): boolean {
    try {
      const parsed = parseCatalogJson(text);
      this.catalogs.set(parsed.catalog, parsed);
      if (this.selectedProductId && this.selectedProductId.startsWith(`${parsed.catalog}:`)) {
        const sku = this.selectedProductId.slice(parsed.catalog.length + 1);
        if (!parsed.products.some((p) => p.sku === sku)) {
          this.selectedProductId = null;
        }
      }
      this.catalogError = null;
      this.lastError = null;
      this.emit();
      return true;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      const formatted = sourceName ? `${sourceName}: ${msg}` : msg;
      this.catalogError = formatted;
      this.lastError = formatted;
      this.emit();
      return false;
    }
  }

  setSelectedProduct(id: string | null): void {
    if (id === null) {
      if (this.selectedProductId === null) return;
      this.selectedProductId = null;
      this.catalogError = null;
      this.emit();
      return;
    }
    const sep = id.indexOf(":");
    if (sep <= 0) return;
    const cat = this.catalogs.get(id.slice(0, sep));
    if (!cat) return;
    const sku = id.slice(sep + 1);
    if (!cat.products.some((p) => p.sku === sku)) return;
    if (this.selectedProductId === id && this.catalogError === null) return;
    this.selectedProductId = id;
    this.catalogError = null;
    this.emit();
  }

  placeFurniture(point: Point2): Entity | null {
    const selected = this.getSelectedProduct();
    if (!selected) {
      this.setCatalogError("Select a furniture product before placing");
      return null;
    }
    if (selected.product.category !== "furniture") {
      this.setCatalogError(`Product ${selected.id} is category '${selected.product.category}', not 'furniture'`);
      return null;
    }
    let prodOps: DocOp[];
    try {
      prodOps = buildUseProductOps(this.entities, selected.catalog, selected.product).ops;
    } catch (err) {
      this.setCatalogError(err instanceof Error ? err.message : String(err));
      return null;
    }
    const id = this.allocateId("F");
    const furnOps = buildFurnitureOps(
      id,
      this.activeLevelId,
      productEntityId(selected.catalog.catalog, selected.product.sku),
      point,
      0,
    );
    this.catalogError = null;
    if (this.commit(`Place ${selected.id} as ${id}`, [...prodOps, ...furnOps])) {
      return this.entities.get(id) ?? null;
    }
    return null;
  }

  assignSelectedProduct(): boolean {
    const selected = this.getSelectedProduct();
    if (!selected) {
      this.setCatalogError("Select a product to assign");
      return false;
    }
    const entity = this.getSelectedEntity();
    if (!entity) {
      this.setCatalogError("Select an element to assign the product to");
      return false;
    }
    const assignment = resolveProductAssignmentOps(entity, selected.id, selected.product.category);
    if ("error" in assignment) {
      this.setCatalogError(assignment.error);
      return false;
    }
    let prodOps: DocOp[];
    try {
      prodOps = buildUseProductOps(this.entities, selected.catalog, selected.product).ops;
    } catch (err) {
      this.setCatalogError(err instanceof Error ? err.message : String(err));
      return false;
    }
    this.catalogError = null;
    const ops = [...prodOps, ...assignment.ops];
    if (ops.length === 0) {
      this.emit();
      return true;
    }
    return this.commit(`Assign ${selected.id} to ${entity.id}`, ops);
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

  /**
   * Atomically replaces the document with a full snapshot (e.g. initial ?sync= load) in one
   * wasm compile and one render notification.
   */
  replaceFromSnapshot(entities: ReadonlyMap<string, Entity>, shouldPersist = true): boolean {
    const nextMap = new Map<string, Entity>();
    const applyBatch: DocOp[] = [];
    for (const id of this.entities.keys()) {
      applyBatch.push({ op: "delete", id });
    }
    const baseOps: DocOp[] = [];
    for (const [id, entity] of entities) {
      const cloned = cloneEntity(entity);
      nextMap.set(id, cloned);
      const createOp: DocOp = { op: "create", id, kind: cloned.kind, props: cloned.props };
      applyBatch.push(createOp);
      baseOps.push(createOp);
    }
    try {
      if (applyBatch.length > 0) {
        this.getModel().apply(serializeOps(applyBatch));
      }
      this.baseOps = baseOps;
      this.entities = nextMap;
      this.history = [];
      this.historyIndex = -1;
      this.nextHistoryId = 1;
      this.issuesCacheGen = -1;
      this.issuesCacheHash = "";
      this.activeLevelId = this.entities.has(this.activeLevelId)
        ? this.activeLevelId
        : this.getLevels()[0]?.id ?? DEFAULT_LEVEL_ID;
      if (this.selection && !this.entities.has(this.selection)) {
        this.selection = null;
      }
      if (this.sectionBoxEnabled) {
        this.recomputeSectionBox();
      }
      this.lastError = null;
      this.syncDisplayUnitsFromSite();
      if (shouldPersist) {
        this.persist();
      }
      this.emit();
      this.onSnapshotLoaded?.();
      return true;
    } catch (err) {
      this.lastError = err instanceof Error ? err.message : String(err);
      this.emit();
      return false;
    }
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
      this.issuesCacheGen = -1;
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
      this.issuesCacheGen = -1;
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
      this.issuesCacheGen = -1;
      if (this.selection && !this.entities.has(this.selection)) {
        this.selection = null;
      }
      if (this.sectionBoxEnabled) {
        this.recomputeSectionBox();
      }
      this.lastError = null;
      this.persist();
      this.emit();
      this.onCommitHook?.(entry.inverseOps);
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
      this.issuesCacheGen = -1;
      if (this.selection && !this.entities.has(this.selection)) {
        this.selection = null;
      }
      if (this.sectionBoxEnabled) {
        this.recomputeSectionBox();
      }
      this.lastError = null;
      this.persist();
      this.emit();
      this.onCommitHook?.(entry.forwardOps);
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
      this.issuesCacheGen = -1;
      if (this.selection && !this.entities.has(this.selection)) {
        this.selection = null;
      }
      if (this.sectionBoxEnabled) {
        this.recomputeSectionBox();
      }
      this.lastError = null;
      this.persist();
      this.emit();
      this.onCommitHook?.(batch);
      return true;
    } catch (err) {
      this.lastError = err instanceof Error ? err.message : String(err);
      this.emit();
      return false;
    }
  }

  private persist(): void {
    if (!this.persistEnabled) return;
    const entities: Entity[] = [];
    for (const entity of this.entities.values()) {
      entities.push(cloneEntity(entity));
    }
    const payload: PersistedState = {
      schema: 4,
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
