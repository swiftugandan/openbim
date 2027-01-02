import {
  DARK_VECTOR_THEME,
  LIGHT_VECTOR_THEME,
  type SheetView,
  type VectorDrawingIR,
  createSheetView,
  parseVectorDrawing,
  renderVectorDrawing,
} from "web-viewport";
import type { StudioStore } from "../state/store";
import { type Point2, asNum, asNumList } from "../state/types";
import { formatLength } from "../state/units";
import { placeDoorOnPlan } from "../tools/door";
import {
  findSnapEndpoint,
  hitTestFurniture,
  hitTestOpenings,
  hitTestRoofs,
  hitTestSlabs,
  hitTestWalls,
} from "../tools/geometry";
import { SlabToolState } from "../tools/slab";
import { WallToolState } from "../tools/wall";

interface Palette {
  bg: string;
  minorGrid: string;
  majorGrid: string;
  axis: string;
  label: string;
  accent: string;
  accentFill: string;
  badgeBg: string;
  badgeText: string;
}

const LIGHT_PALETTE: Palette = {
  bg: "#fbfcfd",
  minorGrid: "#eef2f6",
  majorGrid: "#dce3ec",
  axis: "#b7c4d4",
  label: "#516071",
  accent: "#1d5bbf",
  accentFill: "rgba(29, 91, 191, 0.16)",
  badgeBg: "#18212c",
  badgeText: "#f8fafc",
};

const DARK_PALETTE: Palette = {
  bg: "#12171e",
  minorGrid: "#1a212b",
  majorGrid: "#242e3b",
  axis: "#39485c",
  label: "#95a5b9",
  accent: "#5b9bff",
  accentFill: "rgba(91, 155, 255, 0.18)",
  badgeBg: "#e4ebf5",
  badgeText: "#12171e",
};

const DEFAULT_SCALE_PX_PER_M = 40;
const SNAP_RADIUS_PX = 10;
const HIT_EXTRA_PX = 6;

export class Sheet2DController {
  readonly planCanvas: HTMLCanvasElement;
  readonly svgCanvas: HTMLCanvasElement;
  private readonly ctx: CanvasRenderingContext2D;
  private readonly store: StudioStore;
  private readonly onCursorMove: (point: Point2 | null) => void;
  private readonly wallTool = new WallToolState();
  private readonly slabTool = new SlabToolState();
  private readonly colorSchemeMq: MediaQueryList | null =
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-color-scheme: dark)")
      : null;

  private sheetView: SheetView | null = null;
  private lastSheetSignature = "";
  private lastViewKey = "";
  private cachedIr: VectorDrawingIR | null = null;
  private cachedIrSignature = "";
  private resizeObserver: ResizeObserver | null = null;
  private rafId = 0;
  private disposed = false;

  // Two-point and polygon tool states for v2/v3 parametric tools.
  private twoPtStart: Point2 | null = null;
  private roofVertices: Point2[] = [];
  private segmentStartPortId: string | null = null;

  // Plan camera in world metres (origin centered; +y up). Never reframed on incremental edits.
  private scale = DEFAULT_SCALE_PX_PER_M;
  private centerX = 0;
  private centerY = 0;
  private cssWidth = 600;
  private cssHeight = 500;
  private dpr = 1;

  private snapPoint: Point2 | null = null;
  private cursorWorld: Point2 | null = null;

  // Pan tracking.
  private pointerDownId: number | null = null;
  private pointerDownBtn = -1;
  private downX = 0;
  private downY = 0;
  private lastX = 0;
  private lastY = 0;
  private moved = false;
  private panning = false;

  constructor(
    planCanvas: HTMLCanvasElement,
    svgCanvas: HTMLCanvasElement,
    store: StudioStore,
    onCursorMove: (point: Point2 | null) => void,
  ) {
    this.planCanvas = planCanvas;
    this.svgCanvas = svgCanvas;
    const ctx = planCanvas.getContext("2d");
    if (!ctx) {
      throw new Error("Could not acquire 2D canvas context for plan view");
    }
    this.ctx = ctx;
    this.store = store;
    this.onCursorMove = onCursorMove;
  }

  init(): void {
    this.syncBackingSize();
    this.bindEvents();
    this.render();
  }

  cancelActiveTool(): void {
    this.wallTool.reset();
    this.slabTool.reset();
    this.twoPtStart = null;
    this.roofVertices = [];
    this.segmentStartPortId = null;
    this.snapPoint = null;
    this.scheduleRender();
  }

  finishSlabTool(): boolean {
    const tool = this.store.getActiveTool();
    if (tool === "roof" || tool === "roof-plane" || tool === "roof-opening") {
      return this.finishRoofTool();
    }
    const ok = this.slabTool.finish(this.store);
    this.scheduleRender();
    return ok;
  }

  finishRoofTool(): boolean {
    const tool = this.store.getActiveTool();
    if (tool === "roof-opening" && this.roofVertices.length === 1) {
      const c = this.roofVertices[0]!;
      this.roofVertices = [];
      const created = this.store.createRoofOpening([
        { x: c.x - 0.6, y: c.y - 0.6 },
        { x: c.x + 0.6, y: c.y - 0.6 },
        { x: c.x + 0.6, y: c.y + 0.6 },
        { x: c.x - 0.6, y: c.y + 0.6 },
      ]);
      this.scheduleRender();
      return created !== null;
    }
    if (this.roofVertices.length < 3) {
      this.roofVertices = [];
      this.scheduleRender();
      return false;
    }
    const pts = [...this.roofVertices];
    this.roofVertices = [];
    const created =
      tool === "roof-plane"
        ? this.store.createRoofPlane(pts)
        : tool === "roof-opening"
          ? this.store.createRoofOpening(pts)
          : this.store.createRoof(pts);
    this.scheduleRender();
    return created !== null;
  }

  resetView(): void {
    this.scale = DEFAULT_SCALE_PX_PER_M;
    this.centerX = 0;
    this.centerY = 0;
    this.scheduleRender();
  }

  private viewKey(): string {
    const sel = this.store.getView2DSelection();
    if (sel.kind === "plan") return `plan:${sel.levelId}`;
    if (sel.kind === "elevation") return `elevation:${sel.dir}`;
    if (sel.kind === "section") return `section:${sel.markerId}`;
    if (sel.kind === "detail") return `detail:${sel.markerId}`;
    return `sheet:${sel.sheetId}`;
  }

  fitToModel(): void {
    const sel = this.store.getView2DSelection();
    if (sel.kind === "sheet") {
      this.sheetView?.fit?.();
      return;
    }
    this.syncBackingSize();
    const ir = this.getVectorDrawing();
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;

    if (ir && ir.primitives.length > 0) {
      minX = ir.bounds[0][0];
      minY = ir.bounds[0][1];
      maxX = ir.bounds[1][0];
      maxY = ir.bounds[1][1];
    } else if (sel.kind === "plan") {
      const b = this.store.getModelBounds();
      if (b) {
        minX = b.min[0];
        minY = b.min[1];
        maxX = b.max[0];
        maxY = b.max[1];
      }
    }

    if (!Number.isFinite(minX) || !Number.isFinite(maxX)) {
      this.resetView();
      return;
    }

    const spanX = Math.max(1.0, maxX - minX);
    const spanY = Math.max(1.0, maxY - minY);
    this.centerX = (minX + maxX) * 0.5;
    this.centerY = (minY + maxY) * 0.5;
    const fitX = (this.cssWidth * 0.84) / spanX;
    const fitY = (this.cssHeight * 0.84) / spanY;
    this.scale = Math.max(4, Math.min(200, Math.min(fitX, fitY)));
    this.render();
  }

  syncFromStore(): void {
    const sel = this.store.getView2DSelection();
    const isSheet = sel.kind === "sheet";
    const key = this.viewKey();
    const viewChanged = this.lastViewKey !== "" && this.lastViewKey !== key;
    this.lastViewKey = key;

    this.planCanvas.hidden = isSheet;
    this.svgCanvas.hidden = !isSheet;
    if (isSheet) {
      delete this.planCanvas.dataset.testid;
      this.svgCanvas.dataset.testid = "sheet-2d";
    } else {
      delete this.svgCanvas.dataset.testid;
      this.planCanvas.dataset.testid = "sheet-2d";
    }

    const tool = this.store.getActiveTool();
    if (tool !== "wall" && this.wallTool.start) {
      this.wallTool.reset();
    }
    if (tool !== "slab" && this.slabTool.vertices.length > 0) {
      this.slabTool.reset();
    }
    if (
      tool !== "roof" &&
      tool !== "roof-plane" &&
      tool !== "roof-opening" &&
      this.roofVertices.length > 0
    ) {
      this.roofVertices = [];
    }
    if (
      tool !== "beam" &&
      tool !== "grid" &&
      tool !== "dimension" &&
      tool !== "stair" &&
      tool !== "railing" &&
      tool !== "curtain-wall" &&
      tool !== "section-marker" &&
      this.twoPtStart
    ) {
      this.twoPtStart = null;
    }
    if (tool !== "segment" && this.segmentStartPortId) {
      this.segmentStartPortId = null;
    }

    if (isSheet) {
      this.refreshSheetView();
      if (viewChanged) {
        this.sheetView?.fit?.();
      }
    } else {
      this.syncBackingSize();
      if (viewChanged) {
        this.fitToModel();
      } else {
        this.render();
      }
    }
  }

  private getVectorDrawing(): VectorDrawingIR | null {
    const model = this.store.getModel();
    const sel = this.store.getView2DSelection();
    const viewStr = this.store.buildView2DSpecString(sel);
    const vis = this.store.getVisibility();
    const phaseKey = `${this.store.getActivePhaseId() ?? ""}|${this.store.getActiveOptionId() ?? ""}`;
    const sig = `${model.generation()}|${model.hash()}|${viewStr}|${JSON.stringify(vis)}|${phaseKey}`;
    if (sig === this.cachedIrSignature) {
      return this.cachedIr;
    }
    this.cachedIrSignature = sig;
    try {
      const viewJson = JSON.stringify({ view: viewStr });
      const raw = model.drawing2d(viewJson);
      this.cachedIr = parseVectorDrawing(raw);
    } catch {
      this.cachedIr = null;
    }
    return this.cachedIr;
  }

  private refreshSheetView(): void {
    const model = this.store.getModel();
    const sel = this.store.getView2DSelection();
    const sheetId = sel.kind === "sheet" ? sel.sheetId : "A101";
    const levelId = this.store.getActiveLevelId();
    const cut = this.store.getCutHeight();
    const phaseKey = `${this.store.getActivePhaseId() ?? ""}|${this.store.getActiveOptionId() ?? ""}`;
    const sig = `${model.generation()}|${model.hash()}|${sheetId}|${levelId}|${cut}|${phaseKey}`;
    if (sig === this.lastSheetSignature && this.sheetView) return;
    this.lastSheetSignature = sig;
    try {
      const specJson = this.store.buildSheetSpecJson(sheetId);
      const svg = new TextDecoder().decode(model.composeSheet(specJson, "svg"));
      this.sheetView?.dispose();
      this.sheetView = createSheetView(this.svgCanvas, svg);
    } catch {
      this.sheetView?.dispose();
      this.sheetView = null;
    }
  }

  private isDark(): boolean {
    return Boolean(this.colorSchemeMq?.matches);
  }

  private getPalette(): Palette {
    return this.isDark() ? DARK_PALETTE : LIGHT_PALETTE;
  }

  private worldToCss(p: Point2): [number, number] {
    return [
      this.cssWidth * 0.5 + (p.x - this.centerX) * this.scale,
      this.cssHeight * 0.5 - (p.y - this.centerY) * this.scale,
    ];
  }

  private cssToWorld(x: number, y: number): Point2 {
    return {
      x: this.centerX + (x - this.cssWidth * 0.5) / this.scale,
      y: this.centerY - (y - this.cssHeight * 0.5) / this.scale,
    };
  }

  private syncBackingSize(): boolean {
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const rect = this.planCanvas.getBoundingClientRect();
    const w = rect.width > 0 ? rect.width : this.planCanvas.clientWidth || this.cssWidth;
    const h = rect.height > 0 ? rect.height : this.planCanvas.clientHeight || this.cssHeight;
    const targetW = Math.max(1, Math.round(w * dpr));
    const targetH = Math.max(1, Math.round(h * dpr));
    const changed =
      Math.abs(w - this.cssWidth) > 0.01 ||
      Math.abs(h - this.cssHeight) > 0.01 ||
      dpr !== this.dpr ||
      this.planCanvas.width !== targetW ||
      this.planCanvas.height !== targetH;
    this.cssWidth = w;
    this.cssHeight = h;
    this.dpr = dpr;
    if (this.planCanvas.width !== targetW) this.planCanvas.width = targetW;
    if (this.planCanvas.height !== targetH) this.planCanvas.height = targetH;
    return changed;
  }

  private scheduleRender(): void {
    if (this.disposed || this.rafId !== 0) return;
    this.rafId = requestAnimationFrame(() => {
      this.rafId = 0;
      this.render();
    });
  }

  private render(): void {
    if (this.disposed || this.planCanvas.hidden) return;
    const ctx = this.ctx;
    const pal = this.getPalette();
    const w = this.cssWidth;
    const h = this.cssHeight;
    const dpr = this.dpr;

    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = pal.bg;
    ctx.fillRect(0, 0, w, h);

    this.drawGrid(ctx, pal, w, h);

    // Unified bim-draw vector IR rendering (100% parity with exported sheets).
    const ir = this.getVectorDrawing();
    if (ir && ir.primitives.length > 0) {
      const baseTheme = this.isDark() ? DARK_VECTOR_THEME : LIGHT_VECTOR_THEME;
      renderVectorDrawing(
        ctx,
        ir,
        (u, v) => this.worldToCss({ x: u, y: v }),
        this.scale,
        {
          ...baseTheme,
          selectedEntity: this.store.getSelection(),
          entityColors: this.store.getStructHeatmapColors(),
        },
      );
    }

    this.drawSelectionHandles(ctx, pal);
    this.drawPreviews(ctx, pal);
    this.drawScaleBar(ctx, pal, w, h);
  }

  private drawSelectionHandles(ctx: CanvasRenderingContext2D, pal: Palette): void {
    const sel = this.store.getSelectedEntity();
    if (!sel) return;
    if (sel.kind === "Wall" || sel.kind === "Beam" || sel.kind === "Grid") {
      const pts: Point2[] = [
        { x: asNum(sel.props.x1), y: asNum(sel.props.y1) },
        { x: asNum(sel.props.x2), y: asNum(sel.props.y2) },
      ];
      for (const p of pts) {
        const [sx, sy] = this.worldToCss(p);
        ctx.fillStyle = pal.bg;
        ctx.strokeStyle = pal.accent;
        ctx.lineWidth = 2;
        ctx.fillRect(sx - 4, sy - 4, 8, 8);
        ctx.strokeRect(sx - 4, sy - 4, 8, 8);
      }
    }
  }

  private drawGrid(ctx: CanvasRenderingContext2D, pal: Palette, w: number, h: number): void {
    const minWorld = this.cssToWorld(0, h);
    const maxWorld = this.cssToWorld(w, 0);
    const majorStep = this.scale < 18 ? 5 : this.scale < 36 ? 2 : 1;
    const minorStep = majorStep / 2;

    if (minorStep * this.scale >= 12) {
      ctx.beginPath();
      ctx.strokeStyle = pal.minorGrid;
      ctx.lineWidth = 1;
      const xStart = Math.floor(minWorld.x / minorStep) * minorStep;
      const yStart = Math.floor(minWorld.y / minorStep) * minorStep;
      for (let x = xStart; x <= maxWorld.x; x += minorStep) {
        const [sx] = this.worldToCss({ x, y: 0 });
        ctx.moveTo(Math.round(sx) + 0.5, 0);
        ctx.lineTo(Math.round(sx) + 0.5, h);
      }
      for (let y = yStart; y <= maxWorld.y; y += minorStep) {
        const [, sy] = this.worldToCss({ x: 0, y });
        ctx.moveTo(0, Math.round(sy) + 0.5);
        ctx.lineTo(w, Math.round(sy) + 0.5);
      }
      ctx.stroke();
    }

    ctx.beginPath();
    ctx.strokeStyle = pal.majorGrid;
    ctx.lineWidth = 1;
    const xMajorStart = Math.floor(minWorld.x / majorStep) * majorStep;
    const yMajorStart = Math.floor(minWorld.y / majorStep) * majorStep;
    for (let x = xMajorStart; x <= maxWorld.x; x += majorStep) {
      const [sx] = this.worldToCss({ x, y: 0 });
      ctx.moveTo(Math.round(sx) + 0.5, 0);
      ctx.lineTo(Math.round(sx) + 0.5, h);
    }
    for (let y = yMajorStart; y <= maxWorld.y; y += majorStep) {
      const [, sy] = this.worldToCss({ x: 0, y });
      ctx.moveTo(0, Math.round(sy) + 0.5);
      ctx.lineTo(w, Math.round(sy) + 0.5);
    }
    ctx.stroke();

    // Subtle origin crosshair.
    const [ox, oy] = this.worldToCss({ x: 0, y: 0 });
    ctx.beginPath();
    ctx.strokeStyle = pal.axis;
    ctx.lineWidth = 1.25;
    ctx.moveTo(ox - 10, oy);
    ctx.lineTo(ox + 10, oy);
    ctx.moveTo(ox, oy - 10);
    ctx.lineTo(ox, oy + 10);
    ctx.stroke();
  }

  private drawPreviews(ctx: CanvasRenderingContext2D, pal: Palette): void {
    const tool = this.store.getActiveTool();
    const units = this.store.getDisplayUnits();

    if (tool === "wall" && this.wallTool.start) {
      this.drawSegmentPreview(ctx, pal, this.wallTool.start, this.wallTool.preview, units);
    }

    if (
      (tool === "beam" ||
        tool === "grid" ||
        tool === "dimension" ||
        tool === "stair" ||
        tool === "railing" ||
        tool === "curtain-wall" ||
        tool === "section-marker") &&
      this.twoPtStart
    ) {
      this.drawSegmentPreview(ctx, pal, this.twoPtStart, this.cursorWorld, units);
    }

    if (tool === "slab" && this.slabTool.vertices.length > 0) {
      this.drawPolygonPreview(ctx, pal, this.slabTool.vertices, this.slabTool.preview);
    }

    if (
      (tool === "roof" || tool === "roof-plane" || tool === "roof-opening") &&
      this.roofVertices.length > 0
    ) {
      this.drawPolygonPreview(ctx, pal, this.roofVertices, this.cursorWorld);
    }

    if (tool === "column" && this.cursorWorld) {
      const [cx, cy] = this.worldToCss(this.cursorWorld);
      const half = Math.max(4, 0.15 * this.scale);
      ctx.save();
      ctx.fillStyle = pal.accentFill;
      ctx.strokeStyle = pal.accent;
      ctx.lineWidth = 1.6;
      ctx.fillRect(cx - half, cy - half, half * 2, half * 2);
      ctx.strokeRect(cx - half, cy - half, half * 2, half * 2);
      ctx.restore();
    }

    if (tool === "space" && this.cursorWorld) {
      const [cx, cy] = this.worldToCss(this.cursorWorld);
      ctx.save();
      ctx.strokeStyle = pal.accent;
      ctx.fillStyle = pal.accentFill;
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.arc(cx, cy, 6, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
      ctx.restore();
    }

    if (tool === "furniture" && this.cursorWorld) {
      const sel = this.store.getSelectedProduct();
      if (sel && sel.product.category === "furniture") {
        const sz = asNumList(sel.product.props.size);
        const w = sz.length >= 2 && sz[0]! > 0 ? sz[0]! : 1.0;
        const d = sz.length >= 2 && sz[1]! > 0 ? sz[1]! : 1.0;
        const hw = w * 0.5;
        const hd = d * 0.5;
        const c0 = this.worldToCss({ x: this.cursorWorld.x - hw, y: this.cursorWorld.y - hd });
        const c1 = this.worldToCss({ x: this.cursorWorld.x + hw, y: this.cursorWorld.y + hd });
        ctx.save();
        ctx.setLineDash([5, 4]);
        ctx.strokeStyle = pal.accent;
        ctx.fillStyle = pal.accentFill;
        ctx.lineWidth = 1.6;
        ctx.fillRect(c0[0], c1[1], c1[0] - c0[0], c0[1] - c1[1]);
        ctx.strokeRect(c0[0], c1[1], c1[0] - c0[0], c0[1] - c1[1]);
        ctx.restore();
      }
    }

    if (tool === "port" && this.cursorWorld) {
      const [cx, cy] = this.worldToCss(this.cursorWorld);
      ctx.save();
      ctx.strokeStyle = pal.accent;
      ctx.fillStyle = pal.accentFill;
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.arc(cx, cy, 7, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
      ctx.restore();
    }

    // Draw interactive MEP Port nodes on plan so users can target them with tool-segment & select.
    const ports = this.store.getPorts();
    if (ports.length > 0 && this.store.getView2DSelection().kind === "plan") {
      const selId = this.store.getSelection();
      ctx.save();
      // Draw subtle segment centerlines for existing segments connecting visible ports.
      const portMap = new Map(ports.map((p) => [p.id, p]));
      for (const seg of this.store.getSegments()) {
        const fromId = typeof seg.props.from === "object" && seg.props.from && "ref" in seg.props.from ? (seg.props.from as { ref: string }).ref : "";
        const toId = typeof seg.props.to === "object" && seg.props.to && "ref" in seg.props.to ? (seg.props.to as { ref: string }).ref : "";
        const a = portMap.get(fromId);
        const b = portMap.get(toId);
        if (!a || !b) continue;
        const pts: Point2[] = [{ x: asNum(a.props.x), y: asNum(a.props.y) }];
        const wp = asNumList(seg.props.waypoints);
        for (let i = 0; i + 2 < wp.length; i += 3) {
          pts.push({ x: wp[i]!, y: wp[i + 1]! });
        }
        pts.push({ x: asNum(b.props.x), y: asNum(b.props.y) });
        ctx.beginPath();
        pts.forEach((p, idx) => {
          const [sx, sy] = this.worldToCss(p);
          if (idx === 0) ctx.moveTo(sx, sy);
          else ctx.lineTo(sx, sy);
        });
        ctx.strokeStyle = seg.id === selId ? pal.accent : "#0284c7";
        ctx.lineWidth = seg.id === selId ? 3 : 2;
        ctx.stroke();
      }

      for (const p of ports) {
        const [px, py] = this.worldToCss({ x: asNum(p.props.x), y: asNum(p.props.y) });
        const kind = typeof p.props.kind === "string" ? p.props.kind : "";
        const isStart = this.segmentStartPortId === p.id;
        const isSel = selId === p.id;
        const color = kind === "source" ? "#0f766e" : kind === "sink" ? "#1d4ed8" : "#64748b";
        ctx.beginPath();
        ctx.arc(px, py, isStart || isSel ? 8 : 6, 0, Math.PI * 2);
        ctx.fillStyle = isStart ? pal.accent : color;
        ctx.fill();
        ctx.lineWidth = isStart || isSel ? 2.5 : 1.5;
        ctx.strokeStyle = pal.bg;
        ctx.stroke();
        ctx.font = '600 10px ui-monospace, "SFMono-Regular", monospace';
        ctx.fillStyle = pal.badgeText;
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        const ch = kind === "source" ? "S" : kind === "sink" ? "D" : "J";
        ctx.fillText(ch, px, py + 0.5);
        if (tool === "port" || tool === "segment" || isSel || isStart) {
          this.drawBadge(ctx, pal, px, py - 16, p.id);
        }
      }
      ctx.restore();
    }

    if (tool === "segment" && this.segmentStartPortId && this.cursorWorld) {
      const startPort = this.store.getEntity(this.segmentStartPortId);
      if (startPort) {
        const [x1, y1] = this.worldToCss({ x: asNum(startPort.props.x), y: asNum(startPort.props.y) });
        const [x2, y2] = this.worldToCss(this.cursorWorld);
        ctx.save();
        ctx.setLineDash([6, 4]);
        ctx.strokeStyle = pal.accent;
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.moveTo(x1, y1);
        ctx.lineTo(x2, y2);
        ctx.stroke();
        ctx.restore();
      }
    }

    if (
      this.snapPoint &&
      (tool === "wall" ||
        tool === "slab" ||
        tool === "roof" ||
        tool === "roof-plane" ||
        tool === "roof-opening" ||
        tool === "chimney" ||
        tool === "door" ||
        tool === "window" ||
        tool === "beam" ||
        tool === "column" ||
        tool === "grid" ||
        tool === "dimension" ||
        tool === "stair" ||
        tool === "railing" ||
        tool === "curtain-wall" ||
        tool === "section-marker" ||
        tool === "detail-marker")
    ) {
      const [sx, sy] = this.worldToCss(this.snapPoint);
      ctx.strokeStyle = pal.accent;
      ctx.lineWidth = 2;
      ctx.strokeRect(sx - 5.5, sy - 5.5, 11, 11);
    }
  }

  private drawSegmentPreview(
    ctx: CanvasRenderingContext2D,
    pal: Palette,
    start: Point2,
    end: Point2 | null,
    units: ReturnType<StudioStore["getDisplayUnits"]>,
  ): void {
    const [x1, y1] = this.worldToCss(start);
    if (end) {
      const [x2, y2] = this.worldToCss(end);
      const len = Math.hypot(end.x - start.x, end.y - start.y);
      ctx.save();
      ctx.beginPath();
      ctx.setLineDash([6, 4]);
      ctx.strokeStyle = pal.accent;
      ctx.lineWidth = 2;
      ctx.moveTo(x1, y1);
      ctx.lineTo(x2, y2);
      ctx.stroke();
      ctx.restore();

      if (len >= 0.05) {
        this.drawBadge(ctx, pal, (x1 + x2) * 0.5, (y1 + y2) * 0.5 - 16, formatLength(len, units));
      }
    }
    ctx.fillStyle = pal.accent;
    ctx.fillRect(x1 - 4, y1 - 4, 8, 8);
  }

  private drawPolygonPreview(
    ctx: CanvasRenderingContext2D,
    pal: Palette,
    vertices: readonly Point2[],
    preview: Point2 | null,
  ): void {
    ctx.save();
    ctx.beginPath();
    for (let i = 0; i < vertices.length; i++) {
      const [vx, vy] = this.worldToCss(vertices[i]!);
      if (i === 0) ctx.moveTo(vx, vy);
      else ctx.lineTo(vx, vy);
    }
    if (preview) {
      const [px, py] = this.worldToCss(preview);
      ctx.lineTo(px, py);
    }
    ctx.strokeStyle = pal.accent;
    ctx.lineWidth = 2;
    ctx.setLineDash([5, 4]);
    ctx.stroke();
    ctx.restore();

    for (const v of vertices) {
      const [vx, vy] = this.worldToCss(v);
      ctx.fillStyle = pal.accent;
      ctx.fillRect(vx - 3.5, vy - 3.5, 7, 7);
    }
  }

  private drawBadge(
    ctx: CanvasRenderingContext2D,
    pal: Palette,
    cx: number,
    cy: number,
    text: string,
  ): void {
    ctx.save();
    ctx.font = '600 11px ui-monospace, "SFMono-Regular", monospace';
    const tw = ctx.measureText(text).width;
    const pw = tw + 10;
    const ph = 20;
    ctx.fillStyle = pal.badgeBg;
    ctx.beginPath();
    ctx.roundRect(cx - pw * 0.5, cy - ph * 0.5, pw, ph, 4);
    ctx.fill();
    ctx.fillStyle = pal.badgeText;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText(text, cx, cy + 0.5);
    ctx.restore();
  }

  private drawScaleBar(ctx: CanvasRenderingContext2D, pal: Palette, _w: number, h: number): void {
    const metres = this.scale < 20 ? 5 : this.scale < 45 ? 2 : 1;
    const px = metres * this.scale;
    const x0 = 14;
    const y0 = h - 16;

    ctx.save();
    ctx.strokeStyle = pal.label;
    ctx.fillStyle = pal.label;
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    ctx.moveTo(x0, y0 - 4);
    ctx.lineTo(x0, y0);
    ctx.lineTo(x0 + px, y0);
    ctx.lineTo(x0 + px, y0 - 4);
    ctx.stroke();

    ctx.font = '500 11px ui-monospace, "SFMono-Regular", monospace';
    ctx.textAlign = "left";
    ctx.textBaseline = "bottom";
    ctx.fillText(formatLength(metres, this.store.getDisplayUnits()), x0, y0 - 6);
    ctx.restore();
  }

  private resolveInteractivePoint(cssX: number, cssY: number): Point2 {
    const raw = this.cssToWorld(cssX, cssY);
    const tool = this.store.getActiveTool();
    if (
      tool === "wall" ||
      tool === "slab" ||
      tool === "roof" ||
      tool === "roof-plane" ||
      tool === "roof-opening" ||
      tool === "chimney" ||
      tool === "door" ||
      tool === "window" ||
      tool === "beam" ||
      tool === "column" ||
      tool === "grid" ||
      tool === "dimension" ||
      tool === "stair" ||
      tool === "railing" ||
      tool === "curtain-wall" ||
      tool === "section-marker" ||
      tool === "detail-marker"
    ) {
      const walls = this.store.getWallsOnLevel(this.store.getActiveLevelId());
      const snapped = findSnapEndpoint(walls, raw, SNAP_RADIUS_PX / this.scale);
      this.snapPoint = snapped;
      return snapped ?? raw;
    }
    this.snapPoint = null;
    return raw;
  }

  private bindEvents(): void {
    if (typeof ResizeObserver !== "undefined") {
      this.resizeObserver = new ResizeObserver(() => {
        if (this.disposed) return;
        if (this.syncBackingSize()) {
          this.render();
        }
      });
      this.resizeObserver.observe(this.planCanvas);
    }

    this.colorSchemeMq?.addEventListener("change", this.onThemeChange);
    this.planCanvas.addEventListener("pointerdown", this.onPointerDown);
    this.planCanvas.addEventListener("pointermove", this.onPointerMove);
    this.planCanvas.addEventListener("pointerleave", this.onPointerLeave);
    this.planCanvas.addEventListener("dblclick", this.onDblClick);
    this.planCanvas.addEventListener("wheel", this.onWheel, { passive: false });
    this.planCanvas.addEventListener("contextmenu", this.onContextMenu);
    window.addEventListener("pointermove", this.onWindowPointerMove);
    window.addEventListener("pointerup", this.onPointerUp);
    window.addEventListener("pointercancel", this.onPointerUp);
  }

  private readonly onThemeChange = (): void => {
    this.scheduleRender();
  };

  private readonly onContextMenu = (ev: MouseEvent): void => {
    ev.preventDefault();
  };

  private readonly onPointerDown = (ev: PointerEvent): void => {
    if (this.disposed) return;
    if (ev.button !== 0 && ev.button !== 1 && ev.button !== 2) return;
    this.pointerDownId = ev.pointerId;
    this.pointerDownBtn = ev.button;
    this.downX = ev.clientX;
    this.downY = ev.clientY;
    this.lastX = ev.clientX;
    this.lastY = ev.clientY;
    this.moved = false;
    this.panning = ev.button === 1 || ev.button === 2 || ev.shiftKey;
  };

  private readonly onPointerMove = (ev: PointerEvent): void => {
    if (this.disposed || this.panning) return;
    const rect = this.planCanvas.getBoundingClientRect();
    const cssX = ev.clientX - rect.left;
    const cssY = ev.clientY - rect.top;
    const pt = this.resolveInteractivePoint(cssX, cssY);
    this.cursorWorld = pt;
    this.onCursorMove(pt);

    const tool = this.store.getActiveTool();
    if (tool === "wall") {
      this.wallTool.onPointerMove(pt);
    } else if (tool === "slab") {
      this.slabTool.onPointerMove(pt);
    }
    this.scheduleRender();
  };

  private readonly onWindowPointerMove = (ev: PointerEvent): void => {
    if (this.disposed || this.pointerDownId !== ev.pointerId) return;
    const dist = Math.hypot(ev.clientX - this.downX, ev.clientY - this.downY);
    if (!this.moved && dist >= 4) {
      this.moved = true;
      if (
        this.pointerDownBtn === 0 &&
        (this.store.getActiveTool() === "select" || this.store.getView2DSelection().kind !== "plan")
      ) {
        this.panning = true;
      }
    }
    if (this.panning && this.moved) {
      const dx = ev.clientX - this.lastX;
      const dy = ev.clientY - this.lastY;
      this.centerX -= dx / this.scale;
      this.centerY += dy / this.scale;
      this.scheduleRender();
    }
    this.lastX = ev.clientX;
    this.lastY = ev.clientY;
  };

  private readonly onPointerUp = (ev: PointerEvent): void => {
    if (this.disposed || this.pointerDownId !== ev.pointerId) return;
    const wasMoved = this.moved;
    const btn = this.pointerDownBtn;
    const wasPanning = this.panning;
    this.pointerDownId = null;
    this.pointerDownBtn = -1;
    this.panning = false;

    if (wasMoved || wasPanning || btn !== 0) return;
    if (this.store.getView2DSelection().kind !== "plan") return;

    const rect = this.planCanvas.getBoundingClientRect();
    const cssX = ev.clientX - rect.left;
    const cssY = ev.clientY - rect.top;
    const pt = this.resolveInteractivePoint(cssX, cssY);
    const tool = this.store.getActiveTool();

    if (tool === "wall") {
      this.wallTool.onClick(this.store, pt);
      this.scheduleRender();
      return;
    }
    if (tool === "slab") {
      this.slabTool.onClick(this.store, pt, 12 / this.scale);
      this.scheduleRender();
      return;
    }
    if (tool === "roof" || tool === "roof-plane" || tool === "roof-opening") {
      const closeTol = 12 / this.scale;
      if (
        this.roofVertices.length >= 3 &&
        Math.hypot(pt.x - this.roofVertices[0]!.x, pt.y - this.roofVertices[0]!.y) <= closeTol
      ) {
        this.finishRoofTool();
      } else {
        this.roofVertices.push(pt);
        this.scheduleRender();
      }
      return;
    }
    if (tool === "chimney") {
      this.store.createChimney(pt);
      this.scheduleRender();
      return;
    }
    if (tool === "detail-marker") {
      this.store.createDetailMarker(pt);
      this.scheduleRender();
      return;
    }
    if (tool === "constraint") {
      const entities = this.store.getEntitiesMap();
      const walls = this.store.getWallsOnLevel(this.store.getActiveLevelId());
      const hitWall = hitTestWalls(entities, walls, pt, HIT_EXTRA_PX / this.scale);
      this.store.createConstraint(hitWall?.wall.id);
      this.scheduleRender();
      return;
    }
    if (tool === "model-link") {
      this.store.createModelLink();
      this.scheduleRender();
      return;
    }
    if (tool === "foundation") {
      const entities = this.store.getEntitiesMap();
      const walls = this.store.getWallsOnLevel(this.store.getActiveLevelId());
      const tolWorld = HIT_EXTRA_PX / this.scale;
      for (const ent of entities.values()) {
        if (ent.kind === "Column") {
          const cx = asNum(ent.props.x);
          const cy = asNum(ent.props.y);
          const r = Math.max(asNum(ent.props.section_b, 0.3), asNum(ent.props.section_h, 0.3)) * 0.5 + tolWorld;
          if (Math.hypot(pt.x - cx, pt.y - cy) <= r) {
            this.store.createFoundation(ent.id);
            this.scheduleRender();
            return;
          }
        }
      }
      const hitWall = hitTestWalls(entities, walls, pt, tolWorld);
      if (hitWall) {
        this.store.createFoundation(hitWall.wall.id);
      } else if (walls.length > 0) {
        this.store.createFoundation(walls[0]!.id);
      } else {
        this.store.setLastError("Click a Wall or Column to attach a Foundation");
      }
      this.scheduleRender();
      return;
    }
    if (tool === "door") {
      placeDoorOnPlan(this.store, pt, HIT_EXTRA_PX / this.scale);
      this.scheduleRender();
      return;
    }
    if (tool === "window") {
      const entities = this.store.getEntitiesMap();
      const walls = this.store.getWallsOnLevel(this.store.getActiveLevelId());
      const hit = hitTestWalls(entities, walls, pt, HIT_EXTRA_PX / this.scale);
      if (hit && hit.projection.length >= 0.35) {
        this.store.createWindow(hit.wall.id, hit.projection.along, hit.projection.length);
      }
      this.scheduleRender();
      return;
    }
    if (tool === "column") {
      this.store.createColumn(pt);
      this.scheduleRender();
      return;
    }
    if (tool === "space") {
      this.store.createSpace(pt);
      this.scheduleRender();
      return;
    }
    if (tool === "port") {
      this.store.createPort(pt);
      this.scheduleRender();
      return;
    }
    if (tool === "segment") {
      const tolWorld = Math.max(16 / this.scale, 0.25);
      let bestPort: { id: string; d: number } | null = null;
      for (const p of this.store.getPorts()) {
        const d = Math.hypot(pt.x - asNum(p.props.x), pt.y - asNum(p.props.y));
        if (d <= tolWorld && (!bestPort || d < bestPort.d)) {
          bestPort = { id: p.id, d };
        }
      }
      if (!bestPort) {
        this.store.setLastError("Click near an existing MEP Port to start or finish a Segment");
        this.scheduleRender();
        return;
      }
      if (!this.segmentStartPortId) {
        this.segmentStartPortId = bestPort.id;
        this.store.setSelection(bestPort.id);
      } else if (this.segmentStartPortId !== bestPort.id) {
        const fromId = this.segmentStartPortId;
        this.segmentStartPortId = null;
        this.store.createSegment(fromId, bestPort.id);
      }
      this.scheduleRender();
      return;
    }
    if (
      tool === "beam" ||
      tool === "grid" ||
      tool === "dimension" ||
      tool === "stair" ||
      tool === "railing" ||
      tool === "curtain-wall" ||
      tool === "section-marker"
    ) {
      if (!this.twoPtStart) {
        this.twoPtStart = pt;
      } else {
        const start = this.twoPtStart;
        this.twoPtStart = null;
        if (tool === "beam") this.store.createBeam(start, pt);
        else if (tool === "grid") this.store.createGrid(start, pt);
        else if (tool === "dimension") this.store.createDimension(start, pt);
        else if (tool === "stair") this.store.createStair(start, pt);
        else if (tool === "railing") this.store.createRailing(start, pt);
        else if (tool === "curtain-wall") this.store.createCurtainWall(start, pt);
        else if (tool === "section-marker") this.store.createSectionMarker(start, pt);
      }
      this.scheduleRender();
      return;
    }
    if (tool === "furniture") {
      this.store.placeFurniture(pt);
      this.scheduleRender();
      return;
    }
    if (tool === "select") {
      const entities = this.store.getEntitiesMap();
      const levelId = this.store.getActiveLevelId();
      const walls = this.store.getWallsOnLevel(levelId);
      const wallIds = new Set(walls.map((w) => w.id));
      const openings = this.store.getOpeningsForWallIds(wallIds);
      const furniture = this.store.getFurnitureOnLevel(levelId);
      const roofs = this.store.getRoofsOnLevel(levelId);
      const slabs = this.store.getSlabsOnLevel(levelId);
      const tolWorld = HIT_EXTRA_PX / this.scale;

      // Hit-test MEP ports first since they are small targets drawn above walls.
      for (const p of this.store.getPorts()) {
        if (Math.hypot(pt.x - asNum(p.props.x), pt.y - asNum(p.props.y)) <= Math.max(12 / this.scale, 0.2)) {
          this.store.setSelection(p.id);
          return;
        }
      }
      const hitOpening = hitTestOpenings(entities, openings, pt, tolWorld);
      if (hitOpening) {
        this.store.setSelection(hitOpening.id);
        return;
      }
      const hitFurn = hitTestFurniture(entities, furniture, pt, tolWorld);
      if (hitFurn) {
        this.store.setSelection(hitFurn.id);
        return;
      }
      const hitWall = hitTestWalls(entities, walls, pt, tolWorld);
      if (hitWall) {
        this.store.setSelection(hitWall.wall.id);
        return;
      }
      // Hit-test columns, spaces, beams, grids
      for (const ent of entities.values()) {
        if (ent.kind === "Column") {
          const cx = asNum(ent.props.x);
          const cy = asNum(ent.props.y);
          const r = Math.max(asNum(ent.props.section_b, 0.3), asNum(ent.props.section_h, 0.3)) * 0.5 + tolWorld;
          if (Math.hypot(pt.x - cx, pt.y - cy) <= r) {
            this.store.setSelection(ent.id);
            return;
          }
        } else if (ent.kind === "Space") {
          if (Math.hypot(pt.x - asNum(ent.props.x), pt.y - asNum(ent.props.y)) <= 0.5 + tolWorld) {
            this.store.setSelection(ent.id);
            return;
          }
        }
      }
      const hitRoof = hitTestRoofs(roofs, pt);
      if (hitRoof) {
        this.store.setSelection(hitRoof.id);
        return;
      }
      const hitSlab = hitTestSlabs(slabs, pt);
      this.store.setSelection(hitSlab ? hitSlab.id : null);
    }
  };

  private readonly onDblClick = (ev: MouseEvent): void => {
    const tool = this.store.getActiveTool();
    if (
      this.disposed ||
      (tool !== "slab" && tool !== "roof" && tool !== "roof-plane" && tool !== "roof-opening")
    ) {
      return;
    }
    ev.preventDefault();
    if (tool === "roof" || tool === "roof-plane" || tool === "roof-opening") {
      this.finishRoofTool();
    } else {
      this.slabTool.finish(this.store);
      this.scheduleRender();
    }
  };

  private readonly onPointerLeave = (): void => {
    this.snapPoint = null;
    this.cursorWorld = null;
    this.onCursorMove(null);
    this.scheduleRender();
  };

  private readonly onWheel = (ev: WheelEvent): void => {
    if (this.disposed) return;
    ev.preventDefault();
    const rect = this.planCanvas.getBoundingClientRect();
    const cssX = ev.clientX - rect.left;
    const cssY = ev.clientY - rect.top;
    const before = this.cssToWorld(cssX, cssY);
    const dy = Math.max(-120, Math.min(120, ev.deltaY));
    const nextScale = Math.max(4, Math.min(400, this.scale * Math.exp(-dy * 0.0014)));
    this.scale = nextScale;
    this.centerX = before.x - (cssX - this.cssWidth * 0.5) / this.scale;
    this.centerY = before.y + (cssY - this.cssHeight * 0.5) / this.scale;
    if (this.cursorWorld) {
      this.cursorWorld = this.cssToWorld(cssX, cssY);
      this.onCursorMove(this.cursorWorld);
    }
    this.scheduleRender();
  };

  dispose(): void {
    this.disposed = true;
    if (this.rafId !== 0) {
      cancelAnimationFrame(this.rafId);
      this.rafId = 0;
    }
    this.resizeObserver?.disconnect();
    this.colorSchemeMq?.removeEventListener("change", this.onThemeChange);
    this.planCanvas.removeEventListener("pointerdown", this.onPointerDown);
    this.planCanvas.removeEventListener("pointermove", this.onPointerMove);
    this.planCanvas.removeEventListener("pointerleave", this.onPointerLeave);
    this.planCanvas.removeEventListener("dblclick", this.onDblClick);
    this.planCanvas.removeEventListener("wheel", this.onWheel);
    this.planCanvas.removeEventListener("contextmenu", this.onContextMenu);
    window.removeEventListener("pointermove", this.onWindowPointerMove);
    window.removeEventListener("pointerup", this.onPointerUp);
    window.removeEventListener("pointercancel", this.onPointerUp);
    this.sheetView?.dispose();
    this.sheetView = null;
  }
}
