import {
  IDENTITY_MATRIX,
  type Matrix2D,
  type ParsedClipPath,
  type ParsedPattern,
  type ParsedSheet,
  type ResolvedStyle,
  type SheetNode,
  matrixScale,
  multiplyMatrix,
  parseSvgSheet,
  traceCommands,
} from "./svg";
import {
  LIGHT_VECTOR_THEME,
  type VectorDrawingIR,
  extractVectorDrawingEndpointsMm,
  isVectorDrawingJson,
  parseVectorDrawing,
  renderVectorDrawing,
} from "./ir";

export interface SheetViewOptions {
  dpr?: number;
}

export interface SheetView {
  fit?(): void;
  dispose(): void;
}

const FIT_MARGIN = 0.94;
const PAPER_MARGIN_MM = 10.0;
const SNAP_RADIUS_CSS = 12;
const SNAP_HALF_CSS = 5;
const SNAP_COLOR = "#0066ff";
const SNAP_STROKE_CSS = 2;
const URL_REF_RE = /^\s*url\(\s*['"]?#([^)'"]+)['"]?\s*\)\s*$/;

function mapTextAlign(anchor: "start" | "middle" | "end"): CanvasTextAlign {
  if (anchor === "middle") return "center";
  if (anchor === "end") return "right";
  return "left";
}

function mapTextBaseline(baseline: string): CanvasTextBaseline {
  switch (baseline) {
    case "middle":
    case "central":
      return "middle";
    case "hanging":
    case "text-before-edge":
      return "hanging";
    case "text-after-edge":
    case "ideographic":
      return "ideographic";
    default:
      return "alphabetic";
  }
}

function isVisiblePaint(paint: string): boolean {
  const p = paint.trim().toLowerCase();
  return p !== "" && p !== "none" && p !== "transparent";
}

function extractUrlId(paint: string): string | null {
  const m = URL_REF_RE.exec(paint);
  return m?.[1] ?? null;
}

export function createSheetView(
  canvas: HTMLCanvasElement,
  svgOrDrawing: string,
  opts?: SheetViewOptions,
): SheetView {
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    throw new Error("Could not acquire 2D canvas context");
  }

  let svgSheet: ParsedSheet | null = null;
  let vectorIr: VectorDrawingIR | null = null;
  let sheetWidth = 100;
  let sheetHeight = 100;
  let endpoints: Float64Array;

  if (isVectorDrawingJson(svgOrDrawing)) {
    vectorIr = parseVectorDrawing(svgOrDrawing);
    sheetWidth = Math.max(1e-3, vectorIr.width_mm);
    sheetHeight = Math.max(1e-3, vectorIr.height_mm);
    endpoints = extractVectorDrawingEndpointsMm(vectorIr);
  } else {
    svgSheet = parseSvgSheet(svgOrDrawing);
    sheetWidth = svgSheet.width;
    sheetHeight = svgSheet.height;
    endpoints = svgSheet.endpoints;
  }

  const resolveDpr = (): number => {
    const raw =
      opts?.dpr ?? (typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1);
    return Number.isFinite(raw) && raw > 0 ? raw : 1;
  };

  let dpr = resolveDpr();
  let cssWidth = 0;
  let cssHeight = 0;
  let fitScale = 1;
  let scale = 1;
  let panX = 0;
  let panY = 0;
  let initialized = false;

  let snapIndex = -1;
  let lastPointerCss: [number, number] | null = null;
  let dragging = false;
  let dragButton = -1;
  let dragLastX = 0;
  let dragLastY = 0;
  let disposed = false;
  let rafId = 0;

  // Pattern cache keyed by pattern id + resolution bucket.
  const patternCanvases = new Map<string, { scaleKey: number; canvas: HTMLCanvasElement }>();

  const measureCanvasCss = (): [number, number] => {
    const rect = canvas.getBoundingClientRect();
    if (rect.width > 0 && rect.height > 0) {
      return [rect.width, rect.height];
    }
    if (canvas.clientWidth > 0 && canvas.clientHeight > 0) {
      return [canvas.clientWidth, canvas.clientHeight];
    }
    return [canvas.width / dpr || 1, canvas.height / dpr || 1];
  };

  const syncBackingStore = (): boolean => {
    const nextDpr = resolveDpr();
    const [nextW, nextH] = measureCanvasCss();
    const targetW = Math.max(1, Math.round(nextW * nextDpr));
    const targetH = Math.max(1, Math.round(nextH * nextDpr));
    const changed =
      nextDpr !== dpr ||
      Math.abs(nextW - cssWidth) > 0.01 ||
      Math.abs(nextH - cssHeight) > 0.01 ||
      canvas.width !== targetW ||
      canvas.height !== targetH;
    dpr = nextDpr;
    cssWidth = nextW;
    cssHeight = nextH;
    if (canvas.width !== targetW) canvas.width = targetW;
    if (canvas.height !== targetH) canvas.height = targetH;
    return changed;
  };

  const resetFit = (): void => {
    const sx = cssWidth / sheetWidth;
    const sy = cssHeight / sheetHeight;
    fitScale = Math.max(1e-6, Math.min(sx, sy) * FIT_MARGIN);
    scale = fitScale;
    panX = (cssWidth - sheetWidth * scale) / 2;
    panY = (cssHeight - sheetHeight * scale) / 2;
    initialized = true;
  };

  const applyClipPath = (clipPath: ParsedClipPath): void => {
    if (clipPath.units === "objectBoundingBox" || clipPath.shapes.length === 0) return;
    ctx.beginPath();
    for (const s of clipPath.shapes) {
      ctx.save();
      ctx.transform(
        clipPath.transform[0],
        clipPath.transform[1],
        clipPath.transform[2],
        clipPath.transform[3],
        clipPath.transform[4],
        clipPath.transform[5],
      );
      ctx.transform(
        s.transform[0],
        s.transform[1],
        s.transform[2],
        s.transform[3],
        s.transform[4],
        s.transform[5],
      );
      traceCommands(ctx, s.commands);
      ctx.restore();
    }
    ctx.clip(clipPath.clipRule);
  };

  const resolveFillPattern = (pat: ParsedPattern, ctm: Matrix2D): CanvasPattern | null => {
    if (!(pat.width > 0) || !(pat.height > 0)) return null;
    if (pat.patternUnits === "objectBoundingBox") return null;

    const effScale = Math.max(1e-3, matrixScale(ctm) * scale * dpr);
    const tilePxW = Math.max(4, Math.min(1024, Math.round(pat.width * effScale)));
    const tilePxH = Math.max(4, Math.min(1024, Math.round(pat.height * effScale)));
    const scaleKey = Math.max(1, Math.round(tilePxW / Math.max(pat.width, 1e-3)));

    let cached = patternCanvases.get(pat.id);
    if (!cached || cached.scaleKey !== scaleKey) {
      const off = document.createElement("canvas");
      off.width = Math.max(4, Math.min(1024, Math.round(pat.width * scaleKey)));
      off.height = Math.max(4, Math.min(1024, Math.round(pat.height * scaleKey)));
      const octx = off.getContext("2d");
      if (octx) {
        octx.save();
        octx.scale(off.width / pat.width, off.height / pat.height);
        if (pat.viewBox) {
          const [vx, vy, vw, vh] = pat.viewBox;
          const sx = pat.width / vw;
          const sy = pat.height / vh;
          octx.transform(sx, 0, 0, sy, -vx * sx, -vy * sy);
        }
        for (const ch of pat.children) {
          renderNodeToContext(octx, ch, IDENTITY_MATRIX, Math.min(sxOf(off, pat), syOf(off, pat)), 1);
        }
        octx.restore();
      }
      cached = { scaleKey, canvas: off };
      patternCanvases.set(pat.id, cached);
    }

    const pattern = ctx.createPattern(cached.canvas, "repeat");
    if (!pattern) return null;
    if (typeof DOMMatrix !== "undefined" && typeof pattern.setTransform === "function") {
      const pt = pat.patternTransform;
      const sx = pat.width / cached.canvas.width;
      const sy = pat.height / cached.canvas.height;
      const dm = new DOMMatrix([pt[0], pt[1], pt[2], pt[3], pt[4], pt[5]]);
      dm.translateSelf(pat.x, pat.y);
      dm.scaleSelf(sx, sy);
      pattern.setTransform(dm);
    }
    return pattern;
  };

  const sxOf = (c: HTMLCanvasElement, p: ParsedPattern): number => c.width / p.width;
  const syOf = (c: HTMLCanvasElement, p: ParsedPattern): number => c.height / p.height;

  const renderShapeToContext = (
    target: CanvasRenderingContext2D,
    style: ResolvedStyle,
    commands: Parameters<typeof traceCommands>[1],
    path2d: Path2D | null,
    ctm: Matrix2D,
    viewScale: number,
    viewDpr: number,
  ): void => {
    if (style.visibility !== "visible") return;

    const doPath = () => {
      target.beginPath();
      traceCommands(target, commands);
    };

    if (isVisiblePaint(style.fill) && style.fillOpacity > 0) {
      target.save();
      target.globalAlpha *= style.fillOpacity;
      const patId = extractUrlId(style.fill);
      let fillStyle: string | CanvasPattern = style.fill;
      if (patId && target === ctx && svgSheet) {
        const pat = svgSheet.patterns.get(patId);
        if (pat) {
          const cp = resolveFillPattern(pat, ctm);
          if (cp) fillStyle = cp;
        }
      }
      target.fillStyle = fillStyle;
      if (path2d) {
        target.fill(path2d, style.fillRule);
      } else {
        doPath();
        target.fill(style.fillRule);
      }
      target.restore();
    }

    if (isVisiblePaint(style.stroke) && style.strokeWidth > 0 && style.strokeOpacity > 0) {
      target.save();
      target.globalAlpha *= style.strokeOpacity;
      target.strokeStyle = style.stroke;
      target.lineCap = style.strokeLinecap;
      target.lineJoin = style.strokeLinejoin;
      target.miterLimit = style.strokeMiterlimit;

      const invScale =
        style.vectorEffect === "non-scaling-stroke"
          ? 1 / Math.max(1e-6, matrixScale(ctm) * viewScale)
          : 1;
      target.lineWidth = style.strokeWidth * invScale;
      if (style.strokeDasharray) {
        target.setLineDash(
          invScale === 1
            ? style.strokeDasharray
            : style.strokeDasharray.map((d) => d * invScale),
        );
        target.lineDashOffset = style.strokeDashoffset * invScale;
      } else {
        target.setLineDash([]);
        target.lineDashOffset = 0;
      }
      if (path2d) {
        target.stroke(path2d);
      } else {
        doPath();
        target.stroke();
      }
      target.restore();
    }
    void viewDpr;
  };

  const renderNodeToContext = (
    target: CanvasRenderingContext2D,
    node: SheetNode,
    parentCtm: Matrix2D,
    viewScale: number,
    viewDpr: number,
  ): void => {
    target.save();
    const t = node.transform;
    target.transform(t[0], t[1], t[2], t[3], t[4], t[5]);
    const ctm = multiplyMatrix(parentCtm, t);

    if (node.clipPath && target === ctx) {
      applyClipPath(node.clipPath);
    }
    if (node.opacity < 1) {
      target.globalAlpha *= node.opacity;
    }

    if (node.kind === "group") {
      for (const child of node.children) {
        renderNodeToContext(target, child, ctm, viewScale, viewDpr);
      }
    } else if (node.kind === "shape") {
      renderShapeToContext(target, node.style, node.commands, node.path2d, ctm, viewScale, viewDpr);
    } else if (node.kind === "text") {
      let curX = node.x;
      let curY = node.y;
      for (const span of node.spans) {
        if (span.hasX) curX = span.x;
        if (span.hasY) curY = span.y;
        curX += span.dx;
        curY += span.dy;
        const st = span.style;
        if (st.visibility !== "visible" || span.text.length === 0) continue;

        // Upscale font metrics locally so small mm font sizes avoid browser min-size clamps.
        const textScale = Math.max(1, 100 / Math.max(st.fontSize, 0.01));
        target.save();
        target.translate(curX, curY);
        target.scale(1 / textScale, 1 / textScale);
        target.font = `${st.fontStyle} ${st.fontWeight} ${st.fontSize * textScale}px ${st.fontFamily}`;
        target.textAlign = mapTextAlign(st.textAnchor);
        target.textBaseline = mapTextBaseline(st.dominantBaseline);

        const drawFill = () => {
          if (isVisiblePaint(st.fill) && st.fillOpacity > 0) {
            target.save();
            target.globalAlpha *= st.fillOpacity;
            target.fillStyle = st.fill;
            target.fillText(span.text, 0, 0);
            target.restore();
          }
        };
        const drawStroke = () => {
          if (isVisiblePaint(st.stroke) && st.strokeWidth > 0 && st.strokeOpacity > 0) {
            target.save();
            target.globalAlpha *= st.strokeOpacity;
            target.strokeStyle = st.stroke;
            target.lineWidth = st.strokeWidth * textScale;
            target.lineJoin = "round";
            target.miterLimit = 2;
            target.setLineDash([]);
            target.strokeText(span.text, 0, 0);
            target.restore();
          }
        };
        const po = st.paintOrder.trim().toLowerCase();
        if (po.startsWith("stroke")) {
          drawStroke();
          drawFill();
        } else {
          drawFill();
          drawStroke();
        }
        const metrics = target.measureText(span.text);
        curX += metrics.width / textScale;
        target.restore();
      }
    }

    target.restore();
  };

  const renderSnapGlyph = (): void => {
    if (snapIndex < 0) return;
    const ex = endpoints[snapIndex * 2];
    const ey = endpoints[snapIndex * 2 + 1];
    if (ex === undefined || ey === undefined) return;
    const sx = ex * scale + panX;
    const sy = ey * scale + panY;

    ctx.save();
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.globalAlpha = 1;
    ctx.setLineDash([]);
    ctx.strokeStyle = SNAP_COLOR;
    ctx.lineWidth = SNAP_STROKE_CSS;
    ctx.lineJoin = "miter";
    ctx.strokeRect(
      sx - SNAP_HALF_CSS,
      sy - SNAP_HALF_CSS,
      SNAP_HALF_CSS * 2,
      SNAP_HALF_CSS * 2,
    );
    ctx.restore();
  };

  const render = (): void => {
    if (disposed) return;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.globalAlpha = 1;
    ctx.setLineDash([]);
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, canvas.width, canvas.height);

    ctx.save();
    if (vectorIr) {
      const lo = vectorIr.bounds[0];
      const hi = vectorIr.bounds[1];
      const mmPerM = vectorIr.scale > 0 ? vectorIr.scale : 10;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      renderVectorDrawing(
        ctx,
        vectorIr,
        (u, v) => {
          const xMm = PAPER_MARGIN_MM + (u - lo[0]) * mmPerM;
          const yMm = PAPER_MARGIN_MM + (hi[1] - v) * mmPerM;
          return [xMm * scale + panX, yMm * scale + panY];
        },
        mmPerM * scale,
        { ...LIGHT_VECTOR_THEME, strictPaperScale: true },
      );
    } else if (svgSheet) {
      ctx.setTransform(scale * dpr, 0, 0, scale * dpr, panX * dpr, panY * dpr);
      renderNodeToContext(ctx, svgSheet.root, IDENTITY_MATRIX, scale, dpr);
    }
    ctx.restore();

    renderSnapGlyph();
  };

  const scheduleRender = (): void => {
    if (disposed || rafId !== 0) return;
    rafId = requestAnimationFrame(() => {
      rafId = 0;
      render();
    });
  };

  const findNearestEndpoint = (cssX: number, cssY: number): number => {
    const pts = endpoints;
    const count = pts.length / 2;
    if (count === 0) return -1;
    const maxDistSq = SNAP_RADIUS_CSS * SNAP_RADIUS_CSS;
    let bestIdx = -1;
    let bestDistSq = maxDistSq;
    for (let i = 0; i < count; i++) {
      const ex = pts[i * 2]! * scale + panX;
      const ey = pts[i * 2 + 1]! * scale + panY;
      const dx = ex - cssX;
      const dy = ey - cssY;
      const d2 = dx * dx + dy * dy;
      if (d2 <= bestDistSq) {
        bestDistSq = d2;
        bestIdx = i;
      }
    }
    return bestIdx;
  };

  const pointerToCss = (ev: PointerEvent | WheelEvent): [number, number] => {
    const rect = canvas.getBoundingClientRect();
    return [ev.clientX - rect.left, ev.clientY - rect.top];
  };

  const updateSnapAt = (cssX: number, cssY: number): void => {
    const next = findNearestEndpoint(cssX, cssY);
    if (next !== snapIndex) {
      snapIndex = next;
      scheduleRender();
    }
  };

  const updatePan = (clientX: number, clientY: number): void => {
    const dx = clientX - dragLastX;
    const dy = clientY - dragLastY;
    dragLastX = clientX;
    dragLastY = clientY;
    panX += dx;
    panY += dy;
    scheduleRender();
  };

  const onPointerMove = (ev: PointerEvent): void => {
    if (disposed || dragging) return;
    const [px, py] = pointerToCss(ev);
    lastPointerCss = [px, py];
    updateSnapAt(px, py);
  };

  const onWindowPointerMove = (ev: PointerEvent): void => {
    if (disposed || !dragging) return;
    const [px, py] = pointerToCss(ev);
    lastPointerCss = [px, py];
    updatePan(ev.clientX, ev.clientY);
  };

  const onPointerLeave = (): void => {
    if (disposed || dragging) return;
    lastPointerCss = null;
    if (snapIndex !== -1) {
      snapIndex = -1;
      scheduleRender();
    }
  };

  const onPointerDown = (ev: PointerEvent): void => {
    if (disposed) return;
    if (ev.button !== 0 && ev.button !== 1) return;
    ev.preventDefault();
    dragging = true;
    dragButton = ev.button;
    dragLastX = ev.clientX;
    dragLastY = ev.clientY;
    if (snapIndex !== -1) {
      snapIndex = -1;
      scheduleRender();
    }
    window.addEventListener("pointermove", onWindowPointerMove);
    window.addEventListener("pointerup", onPointerUp);
    window.addEventListener("pointercancel", onPointerUp);
  };

  const onPointerUp = (ev: PointerEvent): void => {
    if (!dragging) return;
    if (ev.type === "pointerup" && ev.button !== dragButton) return;
    dragging = false;
    dragButton = -1;
    window.removeEventListener("pointermove", onWindowPointerMove);
    window.removeEventListener("pointerup", onPointerUp);
    window.removeEventListener("pointercancel", onPointerUp);
    const [px, py] = pointerToCss(ev);
    if (px >= 0 && py >= 0 && px <= cssWidth && py <= cssHeight) {
      lastPointerCss = [px, py];
      updateSnapAt(px, py);
    } else {
      lastPointerCss = null;
    }
  };

  const onWheel = (ev: WheelEvent): void => {
    if (disposed) return;
    ev.preventDefault();
    const [px, py] = pointerToCss(ev);
    const dy =
      ev.deltaMode === 1
        ? ev.deltaY * 16
        : ev.deltaMode === 2
          ? ev.deltaY * cssHeight
          : ev.deltaY;
    const minScale = fitScale * 0.1;
    const maxScale = fitScale * 100;
    const nextScale = Math.min(maxScale, Math.max(minScale, scale * Math.exp(-dy * 0.0015)));
    if (nextScale === scale) return;
    const sheetX = (px - panX) / scale;
    const sheetY = (py - panY) / scale;
    scale = nextScale;
    panX = px - sheetX * scale;
    panY = py - sheetY * scale;
    if (lastPointerCss) {
      snapIndex = dragging ? -1 : findNearestEndpoint(px, py);
    }
    scheduleRender();
  };

  canvas.addEventListener("pointermove", onPointerMove);
  canvas.addEventListener("pointerleave", onPointerLeave);
  canvas.addEventListener("pointerdown", onPointerDown);
  canvas.addEventListener("wheel", onWheel, { passive: false });

  let resizeObserver: ResizeObserver | null = null;
  if (typeof ResizeObserver !== "undefined") {
    resizeObserver = new ResizeObserver(() => {
      if (disposed) return;
      const oldW = cssWidth;
      const oldH = cssHeight;
      if (syncBackingStore()) {
        if (!initialized) {
          resetFit();
        } else if (oldW > 0 && oldH > 0) {
          // Keep current sheet center pinned during container resize.
          const cx = (oldW / 2 - panX) / scale;
          const cy = (oldH / 2 - panY) / scale;
          panX = cssWidth / 2 - cx * scale;
          panY = cssHeight / 2 - cy * scale;
        }
        scheduleRender();
      }
    });
    resizeObserver.observe(canvas);
  }

  syncBackingStore();
  resetFit();
  render();

  return {
    fit(): void {
      if (disposed) return;
      syncBackingStore();
      resetFit();
      scheduleRender();
    },
    dispose(): void {
      if (disposed) return;
      disposed = true;
      if (rafId !== 0) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      resizeObserver?.disconnect();
      canvas.removeEventListener("pointermove", onPointerMove);
      canvas.removeEventListener("pointerleave", onPointerLeave);
      canvas.removeEventListener("pointerdown", onPointerDown);
      canvas.removeEventListener("wheel", onWheel);
      window.removeEventListener("pointermove", onWindowPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
      window.removeEventListener("pointercancel", onPointerUp);
      patternCanvases.clear();
    },
  };
}
