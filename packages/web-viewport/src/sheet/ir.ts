export type VectorPoint = readonly [number, number];

export interface VectorLayerDef {
  readonly name: string;
  readonly width_mm: number;
  readonly style: "solid" | "dashed" | "dashdot";
}

export type VectorPathSegment =
  | { readonly type: "line"; readonly a: VectorPoint; readonly b: VectorPoint }
  | {
      readonly type: "arc";
      readonly center: VectorPoint;
      readonly radius: number;
      readonly start_angle: number;
      readonly end_angle: number;
    };

export interface VectorDimensionSegment {
  readonly a: VectorPoint;
  readonly b: VectorPoint;
  readonly text: string;
}

export interface VectorSymbolText {
  readonly at: VectorPoint;
  readonly text: string;
  readonly height_mm: number;
  readonly anchor: "start" | "middle" | "end";
  readonly rotation: number;
}

export type VectorPrimitive =
  | {
      readonly kind: "path";
      readonly layer: string;
      readonly entity: string;
      readonly closed: boolean;
      readonly dashed: boolean;
      readonly stroke_mm?: number;
      readonly segments: readonly VectorPathSegment[];
    }
  | {
      readonly kind: "fill";
      readonly layer: string;
      readonly entity: string;
      readonly pattern: string;
      readonly color?: string;
      readonly rings: readonly (readonly VectorPoint[])[];
    }
  | {
      readonly kind: "text";
      readonly layer: string;
      readonly entity: string;
      readonly at: VectorPoint;
      readonly text: string;
      readonly height_mm: number;
      readonly anchor: "start" | "middle" | "end";
      readonly rotation: number;
    }
  | {
      readonly kind: "dimension";
      readonly layer: string;
      readonly entity: string;
      readonly a: VectorPoint;
      readonly b: VectorPoint;
      readonly offset: number;
      readonly text: string;
      readonly label_at?: VectorPoint;
      readonly label_rotation?: number;
      readonly chain?: readonly VectorDimensionSegment[];
    }
  | {
      readonly kind: "symbol";
      readonly layer: string;
      readonly entity: string;
      readonly symbol_type: string;
      readonly origin: VectorPoint;
      readonly rotation: number;
      readonly paths: readonly VectorPathSegment[];
      readonly fills: readonly (readonly VectorPoint[])[];
      readonly texts: readonly VectorSymbolText[];
    };

export interface VectorDrawingIR {
  readonly view: string;
  readonly scale: number;
  readonly width_mm: number;
  readonly height_mm: number;
  readonly bounds: readonly [VectorPoint, VectorPoint];
  readonly display_units: string;
  readonly layers: readonly VectorLayerDef[];
  readonly primitives: readonly VectorPrimitive[];
}

export interface VectorRenderTheme {
  readonly ink: string;
  readonly mutedInk: string;
  readonly hatchStroke: string;
  readonly hatchFill: string;
  readonly gridInk: string;
  readonly dimInk: string;
  readonly accent: string;
  readonly haloColor?: string;
  readonly selectedEntity?: string | null;
  readonly entityColors?: ReadonlyMap<string, string>;
  /** When true, stroke widths are drawn strictly at paper scale (sheet mode). */
  readonly strictPaperScale?: boolean;
}

export const LIGHT_VECTOR_THEME: VectorRenderTheme = {
  ink: "#18212c",
  mutedInk: "#5b6d82",
  hatchStroke: "#73869c",
  hatchFill: "rgba(209, 219, 232, 0.45)",
  gridInk: "#8a94a0",
  dimInk: "#334155",
  accent: "#1d5bbf",
  haloColor: "#ffffff",
};

export const DARK_VECTOR_THEME: VectorRenderTheme = {
  ink: "#e4ebf5",
  mutedInk: "#8ea4be",
  hatchStroke: "#6b829e",
  hatchFill: "rgba(48, 64, 84, 0.55)",
  gridInk: "#8a94a0",
  dimInk: "#b8c7d9",
  accent: "#5b9bff",
  haloColor: "#141920",
};

const PAPER_MARGIN_MM = 10.0;

export function isVectorDrawingJson(input: string): boolean {
  const t = input.trimStart();
  return t.startsWith("{");
}

export function parseVectorDrawing(json: string): VectorDrawingIR {
  const parsed = JSON.parse(json) as Partial<VectorDrawingIR>;
  if (!parsed || typeof parsed !== "object" || !Array.isArray(parsed.primitives)) {
    throw new Error("Invalid bim-draw vector IR JSON: missing primitives array");
  }
  const scale = typeof parsed.scale === "number" && parsed.scale > 0 ? parsed.scale : 10;
  const width_mm = typeof parsed.width_mm === "number" && parsed.width_mm > 0 ? parsed.width_mm : 100;
  const height_mm = typeof parsed.height_mm === "number" && parsed.height_mm > 0 ? parsed.height_mm : 100;
  const bounds: [VectorPoint, VectorPoint] =
    Array.isArray(parsed.bounds) && parsed.bounds.length === 2
      ? [parsed.bounds[0]!, parsed.bounds[1]!]
      : [
          [0, 0],
          [width_mm / scale, height_mm / scale],
        ];
  return {
    view: typeof parsed.view === "string" ? parsed.view : "",
    scale,
    width_mm,
    height_mm,
    bounds,
    display_units: typeof parsed.display_units === "string" ? parsed.display_units : "mm",
    layers: Array.isArray(parsed.layers) ? parsed.layers : [],
    primitives: parsed.primitives,
  };
}

/**
 * Extracts unique line endpoints in paper-mm coordinates (y-down, matching `bim-draw` paper frame)
 * for `createSheetView` endpoint snap glyphs.
 */
export function extractVectorDrawingEndpointsMm(ir: VectorDrawingIR): Float64Array {
  const lo = ir.bounds[0];
  const hi = ir.bounds[1];
  const s = ir.scale > 0 ? ir.scale : 10;
  const out: number[] = [];
  const seen = new Set<string>();

  const pushPt = (p: VectorPoint) => {
    const x = PAPER_MARGIN_MM + (p[0] - lo[0]) * s;
    const y = PAPER_MARGIN_MM + (hi[1] - p[1]) * s;
    const key = `${Math.round(x * 100)},${Math.round(y * 100)}`;
    if (!seen.has(key)) {
      seen.add(key);
      out.push(x, y);
    }
  };

  for (const prim of ir.primitives) {
    if (prim.kind === "path") {
      for (const seg of prim.segments) {
        if (seg.type === "line") {
          pushPt(seg.a);
          pushPt(seg.b);
        }
      }
    } else if (prim.kind === "symbol") {
      for (const seg of prim.paths) {
        if (seg.type === "line") {
          pushPt(seg.a);
          pushPt(seg.b);
        }
      }
    }
  }
  return new Float64Array(out);
}

function mapTextAlign(anchor: "start" | "middle" | "end"): CanvasTextAlign {
  if (anchor === "middle") return "center";
  if (anchor === "end") return "right";
  return "left";
}

function traceSegments(
  ctx: CanvasRenderingContext2D,
  segments: readonly VectorPathSegment[],
  mapPt: (u: number, v: number) => [number, number],
  pxPerMetre: number,
  closed: boolean,
): void {
  ctx.beginPath();
  for (const seg of segments) {
    if (seg.type === "line") {
      const [x0, y0] = mapPt(seg.a[0], seg.a[1]);
      const [x1, y1] = mapPt(seg.b[0], seg.b[1]);
      ctx.moveTo(x0, y0);
      ctx.lineTo(x1, y1);
    } else {
      const [cx, cy] = mapPt(seg.center[0], seg.center[1]);
      const r = Math.abs(seg.radius) * pxPerMetre;
      if (r < 1e-4) continue;
      const sweep = seg.end_angle - seg.start_angle;
      if (Math.abs(sweep) >= Math.PI * 2 - 1e-5) {
        ctx.moveTo(cx + r, cy);
        ctx.arc(cx, cy, r, 0, Math.PI * 2, false);
      } else {
        const sx = cx + r * Math.cos(seg.start_angle);
        const sy = cy - r * Math.sin(seg.start_angle);
        ctx.moveTo(sx, sy);
        // +v is up in model metres and -y is up on canvas, so CCW in model is anticlockwise on canvas.
        ctx.arc(cx, cy, r, -seg.start_angle, -seg.end_angle, sweep > 0);
      }
    }
  }
  if (closed && segments.length > 1) {
    ctx.closePath();
  }
}

function traceRings(
  ctx: CanvasRenderingContext2D,
  rings: readonly (readonly VectorPoint[])[],
  mapPt: (u: number, v: number) => [number, number],
): { minX: number; minY: number; maxX: number; maxY: number } | null {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  ctx.beginPath();
  for (const ring of rings) {
    if (ring.length < 3) continue;
    for (let i = 0; i < ring.length; i++) {
      const [sx, sy] = mapPt(ring[i]![0], ring[i]![1]);
      if (sx < minX) minX = sx;
      if (sy < minY) minY = sy;
      if (sx > maxX) maxX = sx;
      if (sy > maxY) maxY = sy;
      if (i === 0) ctx.moveTo(sx, sy);
      else ctx.lineTo(sx, sy);
    }
    ctx.closePath();
  }
  return Number.isFinite(minX) ? { minX, minY, maxX, maxY } : null;
}

function drawHatchPattern(
  ctx: CanvasRenderingContext2D,
  pattern: string,
  bounds: { minX: number; minY: number; maxX: number; maxY: number },
  strokeColor: string,
  lineWidth: number,
  spacingPx: number,
): void {
  const { minX, minY, maxX, maxY } = bounds;
  const spanY = maxY - minY;
  const spanX = maxX - minX;
  if (spanX < 0.5 || spanY < 0.5) return;

  const step = Math.max(4, Math.min(28, spacingPx));
  ctx.strokeStyle = strokeColor;
  ctx.lineWidth = lineWidth;
  ctx.setLineDash([]);

  switch (pattern) {
    case "solid":
      return;
    case "brick": {
      ctx.beginPath();
      let row = 0;
      for (let y = minY; y <= maxY + step; y += step) {
        ctx.moveTo(minX, y);
        ctx.lineTo(maxX, y);
        const offset = (row % 2) * step;
        for (let x = minX + offset; x <= maxX; x += step * 2) {
          ctx.moveTo(x, y);
          ctx.lineTo(x, Math.min(maxY, y + step));
        }
        row++;
      }
      ctx.stroke();
      return;
    }
    case "wood": {
      ctx.beginPath();
      for (let y = minY; y <= maxY; y += step * 0.85) {
        ctx.moveTo(minX, y);
        ctx.lineTo(maxX, y);
      }
      ctx.stroke();
      return;
    }
    case "insulation": {
      ctx.beginPath();
      for (let d = minX - spanY; d <= maxX + spanY; d += step) {
        ctx.moveTo(d, maxY);
        ctx.lineTo(d + spanY, minY);
        ctx.moveTo(d, minY);
        ctx.lineTo(d + spanY, maxY);
      }
      ctx.stroke();
      return;
    }
    case "steel": {
      ctx.beginPath();
      for (let d = minX - spanY; d <= maxX + spanY; d += step * 1.4) {
        ctx.moveTo(d, maxY);
        ctx.lineTo(d + spanY, minY);
        ctx.moveTo(d + 2.5, maxY);
        ctx.lineTo(d + 2.5 + spanY, minY);
      }
      ctx.stroke();
      return;
    }
    case "glass": {
      ctx.beginPath();
      for (let d = minX - spanY; d <= maxX + spanY; d += step * 2.2) {
        ctx.moveTo(d, maxY);
        ctx.lineTo(d + spanY, minY);
      }
      ctx.stroke();
      return;
    }
    case "concrete": {
      ctx.beginPath();
      for (let d = minX - spanY; d <= maxX + spanY; d += step * 1.25) {
        ctx.moveTo(d, maxY);
        ctx.lineTo(d + spanY, minY);
      }
      ctx.stroke();
      ctx.fillStyle = strokeColor;
      for (let y = minY + step * 0.5; y < maxY; y += step * 1.5) {
        for (let x = minX + step * 0.5; x < maxX; x += step * 1.5) {
          ctx.fillRect(x, y, 1.2, 1.2);
        }
      }
      return;
    }
    default: {
      // ansi31 and fallback: 45-degree diagonal lines.
      ctx.beginPath();
      for (let d = minX - spanY; d <= maxX + spanY; d += step) {
        ctx.moveTo(d, maxY);
        ctx.lineTo(d + spanY, minY);
      }
      ctx.stroke();
    }
  }
}

function drawTextLabel(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  text: string,
  fontPx: number,
  anchor: "start" | "middle" | "end",
  rotationRad: number,
  color: string,
  haloColor = "#ffffff",
): void {
  if (!text || fontPx < 2) return;
  const clampedPx = Math.max(7, Math.min(48, fontPx));
  ctx.save();
  ctx.translate(x, y);
  if (Math.abs(rotationRad) > 1e-4) {
    // +rotation is CCW in model space -> negative angle on y-down canvas.
    ctx.rotate(-rotationRad);
  }
  ctx.font = `500 ${clampedPx}px "Inter", "SF Pro Text", system-ui, sans-serif`;
  ctx.textAlign = mapTextAlign(anchor);
  ctx.textBaseline = "middle";
  if (haloColor && haloColor !== "none") {
    ctx.strokeStyle = haloColor;
    ctx.lineWidth = Math.max(2, clampedPx * 0.32);
    ctx.lineJoin = "round";
    ctx.miterLimit = 2;
    ctx.setLineDash([]);
    ctx.strokeText(text, 0, 0);
  }
  ctx.fillStyle = color;
  ctx.fillText(text, 0, 0);
  ctx.restore();
}

function drawDimensionSegment(
  ctx: CanvasRenderingContext2D,
  a: VectorPoint,
  b: VectorPoint,
  offset: number,
  text: string,
  mapPt: (u: number, v: number) => [number, number],
  fontPx: number,
  strokeWidth: number,
  color: string,
  haloColor: string,
  labelAt?: VectorPoint,
  labelRotation?: number,
): void {
  const dx = b[0] - a[0];
  const dy = b[1] - a[1];
  const len = Math.hypot(dx, dy);
  if (len < 1e-6) return;
  const nx = -dy / len;
  const ny = dx / len;
  const ao: VectorPoint = [a[0] + nx * offset, a[1] + ny * offset];
  const bo: VectorPoint = [b[0] + nx * offset, b[1] + ny * offset];

  const [ax, ay] = mapPt(a[0], a[1]);
  const [bx, by] = mapPt(b[0], b[1]);
  const [aox, aoy] = mapPt(ao[0], ao[1]);
  const [box, boy] = mapPt(bo[0], bo[1]);

  ctx.save();
  ctx.strokeStyle = color;
  ctx.lineWidth = strokeWidth;
  ctx.setLineDash([]);

  // Witness lines
  ctx.beginPath();
  if (Math.abs(offset) > 1e-4) {
    ctx.moveTo(ax, ay);
    ctx.lineTo(aox, aoy);
    ctx.moveTo(bx, by);
    ctx.lineTo(box, boy);
  }
  // Main dimension line
  ctx.moveTo(aox, aoy);
  ctx.lineTo(box, boy);
  ctx.stroke();

  // Architectural 45-degree ticks
  const ang = Math.atan2(boy - aoy, box - aox);
  const tickR = Math.max(3, Math.min(7, fontPx * 0.45));
  const ta = ang + Math.PI * 0.25;
  const tx = Math.cos(ta) * tickR;
  const ty = Math.sin(ta) * tickR;
  ctx.beginPath();
  ctx.lineWidth = strokeWidth * 1.4;
  ctx.moveTo(aox - tx, aoy - ty);
  ctx.lineTo(aox + tx, aoy + ty);
  ctx.moveTo(box - tx, boy - ty);
  ctx.lineTo(box + tx, boy + ty);
  ctx.stroke();

  if (labelAt) {
    const [lx, ly] = mapPt(labelAt[0], labelAt[1]);
    drawTextLabel(ctx, lx, ly, text, fontPx, "middle", labelRotation ?? 0, color, haloColor);
  } else {
    // Text label centered slightly above dimension line
    const mx = (aox + box) * 0.5;
    const my = (aoy + boy) * 0.5;
    let textRot = -ang;
    // Keep label upright (between -90 and +90 deg)
    while (textRot > Math.PI * 0.5) textRot -= Math.PI;
    while (textRot < -Math.PI * 0.5) textRot += Math.PI;
    const perpX = Math.sin(ang) * (fontPx * 0.72);
    const perpY = -Math.cos(ang) * (fontPx * 0.72);
    drawTextLabel(ctx, mx + perpX, my + perpY, text, fontPx, "middle", textRot, color, haloColor);
  }
  ctx.restore();
}

/**
 * Renders a `VectorDrawingIR` onto any 2D canvas context using the supplied model-metre to
 * canvas-pixel mapping. Shared by both `createSheetView` (paper mm frame) and Studio's
 * interactive 2D plan viewport (world metres).
 */
export function renderVectorDrawing(
  ctx: CanvasRenderingContext2D,
  ir: VectorDrawingIR,
  mapPt: (u: number, v: number) => [number, number],
  pxPerMetre: number,
  theme: VectorRenderTheme = LIGHT_VECTOR_THEME,
): void {
  const layerMap = new Map<string, VectorLayerDef>();
  for (const l of ir.layers) {
    layerMap.set(l.name, l);
  }

  const mmScale = ir.scale > 0 ? ir.scale : 10;
  const pxPerMm = pxPerMetre / mmScale;

  const strokePx = (layerName: string, overrideMm?: number): number => {
    const def = layerMap.get(layerName);
    const wMm = overrideMm ?? def?.width_mm ?? 0.25;
    if (theme.strictPaperScale) {
      return Math.max(0.25, wMm * pxPerMm);
    }
    const raw = wMm * pxPerMm;
    if (layerName === "CUT") return Math.max(1.6, Math.min(4.5, raw * 1.4));
    if (layerName === "HATCH" || layerName === "GRID") return Math.max(0.75, Math.min(1.6, raw));
    return Math.max(0.95, Math.min(3.0, raw * 1.15));
  };

  const colorFor = (layerName: string, entity: string): string => {
    if (theme.selectedEntity && entity === theme.selectedEntity) {
      return theme.accent;
    }
    const custom = theme.entityColors?.get(entity);
    if (custom) return custom;
    if (layerName === "GRID") return theme.gridInk;
    if (layerName === "DIMENSION" || layerName === "ANNOTATION") return theme.dimInk;
    if (layerName === "PROJECTION" || layerName === "HIDDEN" || layerName === "OVERHEAD") {
      return theme.mutedInk;
    }
    return theme.ink;
  };

  const dashFor = (layerName: string, dashed: boolean): number[] => {
    const def = layerMap.get(layerName);
    const style = def?.style ?? (dashed ? "dashed" : "solid");
    if (style === "dashed" || dashed) {
      const d = Math.max(4, 2.16 * pxPerMm);
      const g = Math.max(2, 0.54 * pxPerMm);
      return [d, g];
    }
    if (style === "dashdot") {
      const d = Math.max(6, 3.0 * pxPerMm);
      const g = Math.max(2, 1.0 * pxPerMm);
      return [d, g, 1.5, g];
    }
    return [];
  };

  // Pass 1: Fills & hatches (underneath strokes for crisp line hierarchy).
  for (const prim of ir.primitives) {
    if (prim.kind !== "fill") continue;
    const isSel = Boolean(theme.selectedEntity && prim.entity === theme.selectedEntity);
    const customCol = theme.entityColors?.get(prim.entity);
    ctx.save();
    const bounds = traceRings(ctx, prim.rings, mapPt);
    if (bounds) {
      ctx.fillStyle = isSel
        ? "rgba(29, 91, 191, 0.18)"
        : customCol
          ? customCol
          : prim.color || theme.hatchFill;
      if (customCol) {
        ctx.globalAlpha = 0.32;
      }
      ctx.fill("evenodd");
      ctx.globalAlpha = 1;
      if (prim.pattern && prim.pattern !== "solid") {
        ctx.clip("evenodd");
        drawHatchPattern(
          ctx,
          prim.pattern,
          bounds,
          isSel ? theme.accent : theme.hatchStroke,
          Math.max(0.7, strokePx("HATCH")),
          Math.max(5, 1.8 * pxPerMm),
        );
      }
    }
    ctx.restore();
  }

  // Pass 2: Paths, symbols, dimensions, and text.
  for (const prim of ir.primitives) {
    if (prim.kind === "fill") continue;

    if (prim.kind === "path") {
      const col = colorFor(prim.layer, prim.entity);
      const sw = strokePx(prim.layer, prim.stroke_mm);
      const isSel = Boolean(theme.selectedEntity && prim.entity === theme.selectedEntity);
      ctx.save();
      ctx.strokeStyle = col;
      ctx.lineWidth = isSel ? Math.max(sw, 2.4) : sw;
      ctx.lineCap = "round";
      ctx.lineJoin = "round";
      ctx.setLineDash(dashFor(prim.layer, prim.dashed));
      traceSegments(ctx, prim.segments, mapPt, pxPerMetre, prim.closed);
      ctx.stroke();
      ctx.restore();
    } else if (prim.kind === "symbol") {
      const col = colorFor(prim.layer, prim.entity);
      const sw = strokePx(prim.layer);
      const isSel = Boolean(theme.selectedEntity && prim.entity === theme.selectedEntity);
      ctx.save();
      if (prim.fills.length > 0) {
        const b = traceRings(ctx, prim.fills, mapPt);
        if (b) {
          ctx.fillStyle = isSel ? theme.accent : col;
          ctx.globalAlpha = isSel ? 0.35 : 0.16;
          ctx.fill("evenodd");
          ctx.globalAlpha = 1;
        }
      }
      if (prim.paths.length > 0) {
        ctx.strokeStyle = col;
        ctx.lineWidth = isSel ? Math.max(sw, 2.2) : sw;
        ctx.lineCap = "round";
        ctx.lineJoin = "round";
        ctx.setLineDash(dashFor(prim.layer, false));
        traceSegments(ctx, prim.paths, mapPt, pxPerMetre, false);
        ctx.stroke();
      }
      for (const t of prim.texts) {
        const [tx, ty] = mapPt(t.at[0], t.at[1]);
        const fontPx = t.height_mm * pxPerMm;
        drawTextLabel(ctx, tx, ty, t.text, fontPx, t.anchor, t.rotation, col, theme.haloColor ?? "#ffffff");
      }
      ctx.restore();
    } else if (prim.kind === "dimension") {
      const col = colorFor(prim.layer, prim.entity);
      const sw = Math.max(0.85, strokePx(prim.layer));
      const fontPx = Math.max(9, 2.5 * pxPerMm);
      const halo = theme.haloColor ?? "#ffffff";
      if (prim.chain && prim.chain.length > 0) {
        for (const seg of prim.chain) {
          drawDimensionSegment(ctx, seg.a, seg.b, prim.offset, seg.text, mapPt, fontPx, sw, col, halo);
        }
      } else {
        drawDimensionSegment(
          ctx,
          prim.a,
          prim.b,
          prim.offset,
          prim.text,
          mapPt,
          fontPx,
          sw,
          col,
          halo,
          prim.label_at,
          prim.label_rotation,
        );
      }
    } else if (prim.kind === "text") {
      const col = colorFor(prim.layer, prim.entity);
      const [tx, ty] = mapPt(prim.at[0], prim.at[1]);
      const fontPx = prim.height_mm * pxPerMm;
      drawTextLabel(ctx, tx, ty, prim.text, fontPx, prim.anchor, prim.rotation, col, theme.haloColor ?? "#ffffff");
    }
  }
}
