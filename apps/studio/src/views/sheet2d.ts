import { type SheetView, createSheetView } from "web-viewport";
import { getEffectiveEntityProps, resolveFurnitureSize, resolvePlanColour } from "../state/catalog";
import { wallThickness } from "../state/ops";
import type { StudioStore } from "../state/store";
import { type Entity, type Point2, asNum, asNumList, asRef, asText } from "../state/types";
import { placeDoorOnPlan } from "../tools/door";
import {
  findSnapEndpoint,
  hitTestFurniture,
  hitTestOpenings,
  hitTestRoofs,
  hitTestSlabs,
  hitTestWalls,
  wallEndpoints,
} from "../tools/geometry";
import { SlabToolState } from "../tools/slab";
import { WallToolState } from "../tools/wall";

interface Palette {
  bg: string;
  minorGrid: string;
  majorGrid: string;
  axis: string;
  label: string;
  wallCutFill: string;
  wallCutHatch: string;
  wallCutStroke: string;
  wallProjFill: string;
  wallProjStroke: string;
  slabFill: string;
  slabStroke: string;
  roofFill: string;
  roofStroke: string;
  furnFill: string;
  furnStroke: string;
  openingSwing: string;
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
  wallCutFill: "#d7e0eb",
  wallCutHatch: "#7c8fa4",
  wallCutStroke: "#18212c",
  wallProjFill: "rgba(155, 174, 196, 0.14)",
  wallProjStroke: "#6b7d93",
  slabFill: "rgba(214, 224, 236, 0.42)",
  slabStroke: "#7a8da3",
  roofFill: "rgba(186, 134, 96, 0.22)",
  roofStroke: "#8a5230",
  furnFill: "rgba(96, 128, 164, 0.28)",
  furnStroke: "#2c3e50",
  openingSwing: "#3b526b",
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
  wallCutFill: "#2a3848",
  wallCutHatch: "#5e7694",
  wallCutStroke: "#e4ebf5",
  wallProjFill: "rgba(100, 128, 160, 0.12)",
  wallProjStroke: "#7d93ad",
  slabFill: "rgba(65, 86, 112, 0.25)",
  slabStroke: "#586d87",
  roofFill: "rgba(196, 140, 96, 0.2)",
  roofStroke: "#d89c70",
  furnFill: "rgba(120, 152, 188, 0.26)",
  furnStroke: "#cbd5e1",
  openingSwing: "#a5b8d0",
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
  private resizeObserver: ResizeObserver | null = null;
  private rafId = 0;
  private disposed = false;

  // Plan camera in world metres (origin centered; +y up). Never reframed on model edits.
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
    this.snapPoint = null;
    this.scheduleRender();
  }

  finishSlabTool(): boolean {
    const ok = this.slabTool.finish(this.store);
    this.scheduleRender();
    return ok;
  }

  resetView(): void {
    this.scale = DEFAULT_SCALE_PX_PER_M;
    this.centerX = 0;
    this.centerY = 0;
    this.scheduleRender();
  }

  syncFromStore(): void {
    const mode = this.store.getViewMode2D();
    const isSheet = mode === "sheet";
    this.planCanvas.hidden = isSheet;
    this.svgCanvas.hidden = !isSheet;

    if (this.store.getActiveTool() !== "wall" && this.wallTool.start) {
      this.wallTool.reset();
    }
    if (this.store.getActiveTool() !== "slab" && this.slabTool.vertices.length > 0) {
      this.slabTool.reset();
    }

    if (isSheet) {
      this.refreshSvgSheet();
    } else {
      this.syncBackingSize();
      this.render();
    }
  }

  private refreshSvgSheet(): void {
    const model = this.store.getModel();
    const levelId = this.store.getActiveLevelId();
    const cut = this.store.getCutHeight();
    const sig = `${model.generation()}|${levelId}|${cut}`;
    if (sig === this.lastSheetSignature && this.sheetView) return;
    this.lastSheetSignature = sig;
    try {
      const svg = model.exportView(`plan:${levelId}@${cut}`, "svg");
      this.sheetView?.dispose();
      this.sheetView = createSheetView(this.svgCanvas, svg);
    } catch {
      // If view export fails on an empty/degenerate document, render a clean blank frame.
      this.sheetView?.dispose();
      this.sheetView = null;
    }
  }

  private getPalette(): Palette {
    return this.colorSchemeMq?.matches ? DARK_PALETTE : LIGHT_PALETTE;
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

    const entities = this.store.getEntitiesMap();
    const levelId = this.store.getActiveLevelId();
    const levelElev = asNum(entities.get(levelId)?.props.elevation, 0);
    const cutZ = levelElev + this.store.getCutHeight();
    const selection = this.store.getSelection();

    const minWorld = this.cssToWorld(0, h);
    const maxWorld = this.cssToWorld(w, 0);
    const pad = 2.0;
    const visMinX = minWorld.x - pad;
    const visMinY = minWorld.y - pad;
    const visMaxX = maxWorld.x + pad;
    const visMaxY = maxWorld.y + pad;

    const slabs = this.store.getSlabsOnLevel(levelId);
    for (const slab of slabs) {
      this.drawSlab(ctx, pal, slab, slab.id === selection);
    }

    const roofs = this.store.getRoofsOnLevel(levelId);
    for (const roof of roofs) {
      this.drawRoof(ctx, pal, roof, roof.id === selection);
    }

    const walls = this.store.getWallsOnLevel(levelId);
    const visibleWalls: Entity[] = [];
    for (const wall of walls) {
      const x1 = asNum(wall.props.x1);
      const y1 = asNum(wall.props.y1);
      const x2 = asNum(wall.props.x2);
      const y2 = asNum(wall.props.y2);
      if (
        Math.max(x1, x2) < visMinX ||
        Math.min(x1, x2) > visMaxX ||
        Math.max(y1, y2) < visMinY ||
        Math.min(y1, y2) > visMaxY
      ) {
        continue;
      }
      visibleWalls.push(wall);
    }
    const wallIds = new Set(visibleWalls.map((wl) => wl.id));
    const openings = this.store.getOpeningsForWallIds(wallIds);

    // Draw projection walls first, then cut walls on top for clean drafting hierarchy.
    const projWalls: Entity[] = [];
    const cutWalls: Entity[] = [];
    for (const wall of visibleWalls) {
      const base = levelElev + asNum(wall.props.base_offset, 0);
      const top = base + asNum(wall.props.height, 3.0);
      if (base <= cutZ + 1e-6 && top >= cutZ - 1e-6) {
        cutWalls.push(wall);
      } else {
        projWalls.push(wall);
      }
    }

    for (const wall of projWalls) {
      this.drawWall(ctx, pal, entities, wall, false, wall.id === selection);
    }
    for (const wall of cutWalls) {
      this.drawWall(ctx, pal, entities, wall, true, wall.id === selection);
    }
    for (const opening of openings) {
      this.drawOpening(ctx, pal, entities, opening, opening.id === selection);
    }

    const furniture = this.store.getFurnitureOnLevel(levelId);
    for (const item of furniture) {
      this.drawFurniture(ctx, pal, entities, item, item.id === selection);
    }

    this.drawPreviews(ctx, pal);
    this.drawScaleBar(ctx, pal, w, h);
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

  private drawSlab(
    ctx: CanvasRenderingContext2D,
    pal: Palette,
    slab: Entity,
    selected: boolean,
  ): void {
    const boundary = asNumList(slab.props.boundary);
    if (boundary.length < 6) return;
    ctx.beginPath();
    for (let i = 0; i + 1 < boundary.length; i += 2) {
      const [sx, sy] = this.worldToCss({ x: boundary[i]!, y: boundary[i + 1]! });
      if (i === 0) ctx.moveTo(sx, sy);
      else ctx.lineTo(sx, sy);
    }
    ctx.closePath();
    ctx.fillStyle = selected ? pal.accentFill : pal.slabFill;
    ctx.fill();
    ctx.strokeStyle = selected ? pal.accent : pal.slabStroke;
    ctx.lineWidth = selected ? 2.2 : 1.1;
    ctx.stroke();
  }

  private drawRoof(
    ctx: CanvasRenderingContext2D,
    pal: Palette,
    roof: Entity,
    selected: boolean,
  ): void {
    const boundary = asNumList(roof.props.boundary);
    if (boundary.length < 6) return;
    let cx = 0;
    let cy = 0;
    const count = Math.floor(boundary.length / 2);
    ctx.beginPath();
    for (let i = 0; i < count; i++) {
      const bx = boundary[i * 2]!;
      const by = boundary[i * 2 + 1]!;
      cx += bx;
      cy += by;
      const [sx, sy] = this.worldToCss({ x: bx, y: by });
      if (i === 0) ctx.moveTo(sx, sy);
      else ctx.lineTo(sx, sy);
    }
    ctx.closePath();
    ctx.fillStyle = selected ? pal.accentFill : pal.roofFill;
    ctx.fill();
    ctx.strokeStyle = selected ? pal.accent : pal.roofStroke;
    ctx.lineWidth = selected ? 2.4 : 1.8;
    ctx.stroke();

    const slope = asNum(roof.props.slope, 0);
    if (slope > 0 && count >= 3) {
      cx /= count;
      cy /= count;
      const angle = asNum(roof.props.angle, 0);
      const dx = Math.cos(angle);
      const dy = Math.sin(angle);
      const arrowLen = 0.65;
      const [x0, y0] = this.worldToCss({ x: cx - dx * arrowLen * 0.5, y: cy - dy * arrowLen * 0.5 });
      const [x1, y1] = this.worldToCss({ x: cx + dx * arrowLen * 0.5, y: cy + dy * arrowLen * 0.5 });
      const headAng = Math.atan2(y1 - y0, x1 - x0);
      ctx.beginPath();
      ctx.strokeStyle = selected ? pal.accent : pal.roofStroke;
      ctx.lineWidth = 1.4;
      ctx.moveTo(x0, y0);
      ctx.lineTo(x1, y1);
      ctx.lineTo(x1 - 7 * Math.cos(headAng - 0.5), y1 - 7 * Math.sin(headAng - 0.5));
      ctx.moveTo(x1, y1);
      ctx.lineTo(x1 - 7 * Math.cos(headAng + 0.5), y1 - 7 * Math.sin(headAng + 0.5));
      ctx.stroke();
    }
  }

  private drawFurniture(
    ctx: CanvasRenderingContext2D,
    pal: Palette,
    entities: ReadonlyMap<string, Entity>,
    item: Entity,
    selected: boolean,
  ): void {
    const x = asNum(item.props.x);
    const y = asNum(item.props.y);
    const angle = asNum(item.props.angle, 0);
    const [w, d] = resolveFurnitureSize(entities, item);
    const hw = w * 0.5;
    const hd = d * 0.5;
    const ux = Math.cos(angle);
    const uy = Math.sin(angle);
    const vx = -uy;
    const vy = ux;
    const c0 = this.worldToCss({ x: x - ux * hw - vx * hd, y: y - uy * hw - vy * hd });
    const c1 = this.worldToCss({ x: x + ux * hw - vx * hd, y: y + uy * hw - vy * hd });
    const c2 = this.worldToCss({ x: x + ux * hw + vx * hd, y: y + uy * hw + vy * hd });
    const c3 = this.worldToCss({ x: x - ux * hw + vx * hd, y: y - uy * hw + vy * hd });

    ctx.beginPath();
    ctx.moveTo(c0[0], c0[1]);
    ctx.lineTo(c1[0], c1[1]);
    ctx.lineTo(c2[0], c2[1]);
    ctx.lineTo(c3[0], c3[1]);
    ctx.closePath();

    const eff = getEffectiveEntityProps(entities, item).props;
    const colour = resolvePlanColour(eff.colour);
    if (selected) {
      ctx.fillStyle = pal.accentFill;
      ctx.fill();
    } else if (colour) {
      ctx.save();
      ctx.globalAlpha = 0.45;
      ctx.fillStyle = pal.furnFill;
      ctx.fillStyle = colour;
      ctx.fill();
      ctx.restore();
    } else {
      ctx.fillStyle = pal.furnFill;
      ctx.fill();
    }
    ctx.strokeStyle = selected ? pal.accent : pal.furnStroke;
    ctx.lineWidth = selected ? 2.4 : 1.6;
    ctx.stroke();

    // Small orientation mark along the +y (back) edge of the furniture footprint.
    const m0 = this.worldToCss({
      x: x - ux * hw * 0.7 + vx * hd * 0.65,
      y: y - uy * hw * 0.7 + vy * hd * 0.65,
    });
    const m1 = this.worldToCss({
      x: x + ux * hw * 0.7 + vx * hd * 0.65,
      y: y + uy * hw * 0.7 + vy * hd * 0.65,
    });
    ctx.beginPath();
    ctx.moveTo(m0[0], m0[1]);
    ctx.lineTo(m1[0], m1[1]);
    ctx.strokeStyle = selected ? pal.accent : pal.furnStroke;
    ctx.lineWidth = 1.1;
    ctx.stroke();
  }

  private drawWall(
    ctx: CanvasRenderingContext2D,
    pal: Palette,
    entities: ReadonlyMap<string, Entity>,
    wall: Entity,
    isCut: boolean,
    selected: boolean,
  ): void {
    const { a, b, length } = wallEndpoints(wall);
    if (length < 1e-6) return;
    const thickness = wallThickness(entities, wall);
    const halfT = thickness * 0.5;
    const nx = -(b.y - a.y) / length;
    const ny = (b.x - a.x) / length;

    const corners: [number, number][] = [
      this.worldToCss({ x: a.x + nx * halfT, y: a.y + ny * halfT }),
      this.worldToCss({ x: b.x + nx * halfT, y: b.y + ny * halfT }),
      this.worldToCss({ x: b.x - nx * halfT, y: b.y - ny * halfT }),
      this.worldToCss({ x: a.x - nx * halfT, y: a.y - ny * halfT }),
    ];

    const trace = (): void => {
      ctx.beginPath();
      ctx.moveTo(corners[0]![0], corners[0]![1]);
      ctx.lineTo(corners[1]![0], corners[1]![1]);
      ctx.lineTo(corners[2]![0], corners[2]![1]);
      ctx.lineTo(corners[3]![0], corners[3]![1]);
      ctx.closePath();
    };

    if (isCut) {
      trace();
      ctx.fillStyle = selected ? pal.accentFill : pal.wallCutFill;
      ctx.fill();

      // Diagonal architectural poché hatch clipped to the cut wall polygon.
      ctx.save();
      trace();
      ctx.clip();
      let minX = Infinity;
      let minY = Infinity;
      let maxX = -Infinity;
      let maxY = -Infinity;
      for (const [cx, cy] of corners) {
        if (cx < minX) minX = cx;
        if (cy < minY) minY = cy;
        if (cx > maxX) maxX = cx;
        if (cy > maxY) maxY = cy;
      }
      ctx.beginPath();
      ctx.strokeStyle = selected ? pal.accent : pal.wallCutHatch;
      ctx.lineWidth = 1;
      const spacing = 7;
      const span = maxY - minY;
      for (let d = minX - span; d <= maxX + span; d += spacing) {
        ctx.moveTo(d, maxY);
        ctx.lineTo(d + span, minY);
      }
      ctx.stroke();
      ctx.restore();

      trace();
      ctx.strokeStyle = selected ? pal.accent : pal.wallCutStroke;
      ctx.lineWidth = selected ? 2.5 : 2.1;
      ctx.lineJoin = "miter";
      ctx.stroke();
    } else {
      // Below cut height (e.g. dwarf/low wall): clean projection outline without cut hatch.
      trace();
      ctx.fillStyle = selected ? pal.accentFill : pal.wallProjFill;
      ctx.fill();
      ctx.strokeStyle = selected ? pal.accent : pal.wallProjStroke;
      ctx.lineWidth = selected ? 2.0 : 1.2;
      ctx.lineJoin = "miter";
      ctx.stroke();
    }

    if (selected) {
      for (const p of [a, b]) {
        const [sx, sy] = this.worldToCss(p);
        ctx.fillStyle = pal.bg;
        ctx.strokeStyle = pal.accent;
        ctx.lineWidth = 2;
        ctx.fillRect(sx - 4, sy - 4, 8, 8);
        ctx.strokeRect(sx - 4, sy - 4, 8, 8);
      }
    }
  }

  private drawOpening(
    ctx: CanvasRenderingContext2D,
    pal: Palette,
    entities: ReadonlyMap<string, Entity>,
    opening: Entity,
    selected: boolean,
  ): void {
    const hostId = asRef(opening.props.host);
    if (!hostId) return;
    const wall = entities.get(hostId);
    if (!wall || wall.kind !== "Wall") return;
    const { a, b, length } = wallEndpoints(wall);
    if (length < 1e-6) return;

    const eff = getEffectiveEntityProps(entities, opening).props;
    const ux = (b.x - a.x) / length;
    const uy = (b.y - a.y) / length;
    const nx = -uy;
    const ny = ux;
    const offset = asNum(eff.offset);
    const width = asNum(eff.width, 0.9);
    const halfT = wallThickness(entities, wall) * 0.5;
    const kind = asText(eff.kind, "door");

    const p0 = { x: a.x + ux * offset, y: a.y + uy * offset };
    const p1 = { x: a.x + ux * (offset + width), y: a.y + uy * (offset + width) };

    const c0 = this.worldToCss({ x: p0.x + nx * halfT, y: p0.y + ny * halfT });
    const c1 = this.worldToCss({ x: p1.x + nx * halfT, y: p1.y + ny * halfT });
    const c2 = this.worldToCss({ x: p1.x - nx * halfT, y: p1.y - ny * halfT });
    const c3 = this.worldToCss({ x: p0.x - nx * halfT, y: p0.y - ny * halfT });

    ctx.beginPath();
    ctx.moveTo(c0[0], c0[1]);
    ctx.lineTo(c1[0], c1[1]);
    ctx.lineTo(c2[0], c2[1]);
    ctx.lineTo(c3[0], c3[1]);
    ctx.closePath();
    ctx.fillStyle = pal.bg;
    ctx.fill();

    ctx.strokeStyle = selected ? pal.accent : pal.wallCutStroke;
    ctx.lineWidth = selected ? 2.2 : 1.4;
    ctx.beginPath();
    ctx.moveTo(c0[0], c0[1]);
    ctx.lineTo(c3[0], c3[1]);
    ctx.moveTo(c1[0], c1[1]);
    ctx.lineTo(c2[0], c2[1]);
    ctx.stroke();

    if (kind === "door") {
      const hinge = this.worldToCss({ x: p0.x + nx * halfT, y: p0.y + ny * halfT });
      const leafEnd = this.worldToCss({
        x: p0.x + nx * (halfT + width),
        y: p0.y + ny * (halfT + width),
      });
      const rPx = width * this.scale;
      const startAngle = Math.atan2(c1[1] - hinge[1], c1[0] - hinge[0]);
      const endAngle = Math.atan2(leafEnd[1] - hinge[1], leafEnd[0] - hinge[0]);
      ctx.beginPath();
      ctx.strokeStyle = selected ? pal.accent : pal.openingSwing;
      ctx.lineWidth = 1.6;
      ctx.moveTo(hinge[0], hinge[1]);
      ctx.lineTo(leafEnd[0], leafEnd[1]);
      ctx.stroke();

      ctx.beginPath();
      ctx.lineWidth = 1;
      ctx.arc(hinge[0], hinge[1], rPx, startAngle, endAngle, true);
      ctx.stroke();
    } else {
      const w0 = this.worldToCss(p0);
      const w1 = this.worldToCss(p1);
      ctx.beginPath();
      ctx.strokeStyle = selected ? pal.accent : pal.openingSwing;
      ctx.lineWidth = 1.5;
      ctx.moveTo(w0[0], w0[1]);
      ctx.lineTo(w1[0], w1[1]);
      ctx.stroke();
    }
  }

  private drawPreviews(ctx: CanvasRenderingContext2D, pal: Palette): void {
    const tool = this.store.getActiveTool();

    if (tool === "wall" && this.wallTool.start) {
      const [x1, y1] = this.worldToCss(this.wallTool.start);
      if (this.wallTool.preview) {
        const [x2, y2] = this.worldToCss(this.wallTool.preview);
        const len = Math.hypot(
          this.wallTool.preview.x - this.wallTool.start.x,
          this.wallTool.preview.y - this.wallTool.start.y,
        );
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
          this.drawBadge(ctx, pal, (x1 + x2) * 0.5, (y1 + y2) * 0.5 - 16, `${len.toFixed(2)} m`);
        }
      }
      ctx.fillStyle = pal.accent;
      ctx.fillRect(x1 - 4, y1 - 4, 8, 8);
    }

    if (tool === "slab" && this.slabTool.vertices.length > 0) {
      ctx.save();
      ctx.beginPath();
      for (let i = 0; i < this.slabTool.vertices.length; i++) {
        const [vx, vy] = this.worldToCss(this.slabTool.vertices[i]!);
        if (i === 0) ctx.moveTo(vx, vy);
        else ctx.lineTo(vx, vy);
      }
      if (this.slabTool.preview) {
        const [px, py] = this.worldToCss(this.slabTool.preview);
        ctx.lineTo(px, py);
      }
      ctx.strokeStyle = pal.accent;
      ctx.lineWidth = 2;
      ctx.setLineDash([5, 4]);
      ctx.stroke();
      ctx.restore();

      for (const v of this.slabTool.vertices) {
        const [vx, vy] = this.worldToCss(v);
        ctx.fillStyle = pal.accent;
        ctx.fillRect(vx - 3.5, vy - 3.5, 7, 7);
      }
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

    if (this.snapPoint && (tool === "wall" || tool === "slab" || tool === "door")) {
      const [sx, sy] = this.worldToCss(this.snapPoint);
      ctx.strokeStyle = pal.accent;
      ctx.lineWidth = 2;
      ctx.strokeRect(sx - 5.5, sy - 5.5, 11, 11);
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
    ctx.fillText(`${metres} m`, x0, y0 - 6);
    ctx.restore();
  }

  private resolveInteractivePoint(cssX: number, cssY: number): Point2 {
    const raw = this.cssToWorld(cssX, cssY);
    const tool = this.store.getActiveTool();
    if (tool === "wall" || tool === "slab" || tool === "door") {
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
      if (this.pointerDownBtn === 0 && this.store.getActiveTool() === "select") {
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
    if (tool === "door") {
      placeDoorOnPlan(this.store, pt, HIT_EXTRA_PX / this.scale);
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
    if (this.disposed || this.store.getActiveTool() !== "slab") return;
    ev.preventDefault();
    this.slabTool.finish(this.store);
    this.scheduleRender();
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
