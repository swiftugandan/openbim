export type Matrix2D = readonly [number, number, number, number, number, number];

export type PathCommand =
  | { op: "M"; x: number; y: number }
  | { op: "L"; x: number; y: number }
  | { op: "C"; x1: number; y1: number; x2: number; y2: number; x: number; y: number }
  | { op: "Q"; x1: number; y1: number; x: number; y: number }
  | { op: "Z" };

export interface ResolvedStyle {
  stroke: string;
  strokeWidth: number;
  strokeDasharray: number[] | null;
  strokeDashoffset: number;
  strokeLinecap: CanvasLineCap;
  strokeLinejoin: CanvasLineJoin;
  strokeMiterlimit: number;
  strokeOpacity: number;
  fill: string;
  fillOpacity: number;
  fillRule: CanvasFillRule;
  visibility: "visible" | "hidden" | "collapse";
  vectorEffect: string;
  fontFamily: string;
  fontSize: number;
  fontWeight: string;
  fontStyle: string;
  textAnchor: "start" | "middle" | "end";
  dominantBaseline: string;
  paintOrder: string;
  clipRule: CanvasFillRule;
  dataEntity: string | null;
  layer: string | null;
}

export interface ClipShape {
  commands: PathCommand[];
  transform: Matrix2D;
}

export interface ParsedClipPath {
  units: "userSpaceOnUse" | "objectBoundingBox";
  transform: Matrix2D;
  shapes: ClipShape[];
  clipRule: CanvasFillRule;
}

export interface ParsedPattern {
  id: string;
  x: number;
  y: number;
  width: number;
  height: number;
  viewBox: readonly [number, number, number, number] | null;
  preserveAspectRatio: string;
  patternUnits: "userSpaceOnUse" | "objectBoundingBox";
  patternContentUnits: "userSpaceOnUse" | "objectBoundingBox";
  patternTransform: Matrix2D;
  children: SheetNode[];
}

export interface TextSpan {
  text: string;
  x: number;
  y: number;
  dx: number;
  dy: number;
  hasX: boolean;
  hasY: boolean;
  style: ResolvedStyle;
}

export type SheetNode =
  | {
      kind: "group";
      transform: Matrix2D;
      opacity: number;
      clipPath: ParsedClipPath | null;
      clipBox: Rect | null;
      children: SheetNode[];
    }
  | {
      kind: "shape";
      transform: Matrix2D;
      opacity: number;
      clipPath: ParsedClipPath | null;
      style: ResolvedStyle;
      commands: PathCommand[];
      path2d: Path2D | null;
    }
  | {
      kind: "text";
      transform: Matrix2D;
      opacity: number;
      clipPath: ParsedClipPath | null;
      style: ResolvedStyle;
      x: number;
      y: number;
      spans: TextSpan[];
    };

export interface Rect {
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
}

export interface ParsedSheet {
  width: number;
  height: number;
  root: SheetNode;
  patterns: Map<string, ParsedPattern>;
  endpoints: Float64Array;
}

const LAYERS = new Set(["CUT", "PROJECTION", "HIDDEN", "HATCH", "DIMENSION", "ANNOTATION", "GRID", "SYMBOL"]);

const MM_PER_UNIT: Record<string, number> = {
  mm: 1,
  cm: 10,
  in: 25.4,
  pt: 25.4 / 72,
  pc: 25.4 / 6,
  px: 25.4 / 96,
  "": 25.4 / 96,
};

const NON_RENDER_TAGS = new Set([
  "defs",
  "clipPath",
  "pattern",
  "symbol",
  "marker",
  "mask",
  "style",
  "title",
  "desc",
  "metadata",
  "linearGradient",
  "radialGradient",
  "filter",
]);

const STYLE_KEYS = new Set([
  "stroke",
  "stroke-width",
  "stroke-dasharray",
  "stroke-dashoffset",
  "stroke-linecap",
  "stroke-linejoin",
  "stroke-miterlimit",
  "stroke-opacity",
  "fill",
  "fill-opacity",
  "fill-rule",
  "opacity",
  "visibility",
  "display",
  "vector-effect",
  "clip-path",
  "clip-rule",
  "overflow",
  "font-family",
  "font-size",
  "font-weight",
  "font-style",
  "text-anchor",
  "dominant-baseline",
  "alignment-baseline",
  "paint-order",
]);

const INHERITED_KEYS = new Set([
  "stroke",
  "stroke-width",
  "stroke-dasharray",
  "stroke-dashoffset",
  "stroke-linecap",
  "stroke-linejoin",
  "stroke-miterlimit",
  "stroke-opacity",
  "fill",
  "fill-opacity",
  "fill-rule",
  "visibility",
  "clip-rule",
  "font-family",
  "font-size",
  "font-weight",
  "font-style",
  "text-anchor",
  "dominant-baseline",
  "alignment-baseline",
  "paint-order",
]);

const NUM_RE = /[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/g;
const NUM_ONE_RE = /^\s*([-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?)\s*([a-zA-Z%]*)\s*$/;
const URL_REF_RE = /^\s*url\(\s*['"]?#([^)'"]+)['"]?\s*\)\s*$/;

export const IDENTITY_MATRIX: Matrix2D = [1, 0, 0, 1, 0, 0];

export function multiplyMatrix(m1: Matrix2D, m2: Matrix2D): Matrix2D {
  return [
    m1[0] * m2[0] + m1[2] * m2[1],
    m1[1] * m2[0] + m1[3] * m2[1],
    m1[0] * m2[2] + m1[2] * m2[3],
    m1[1] * m2[2] + m1[3] * m2[3],
    m1[0] * m2[4] + m1[2] * m2[5] + m1[4],
    m1[1] * m2[4] + m1[3] * m2[5] + m1[5],
  ];
}

export function applyMatrix(m: Matrix2D, x: number, y: number): [number, number] {
  return [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
}

export function matrixScale(m: Matrix2D): number {
  const det = Math.abs(m[0] * m[3] - m[1] * m[2]);
  return Math.sqrt(det);
}

function parseNums(s: string | null | undefined): number[] {
  if (!s) return [];
  const out: number[] = [];
  NUM_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = NUM_RE.exec(s)) !== null) {
    const v = Number(match[0]);
    if (Number.isFinite(v)) out.push(v);
  }
  return out;
}

function parseUnitLengthMm(s: string | null | undefined, fallback: number | null): number | null {
  if (!s) return fallback;
  const m = NUM_ONE_RE.exec(s);
  if (!m || !m[1]) return fallback;
  const v = Number(m[1]);
  const unit = (m[2] ?? "").toLowerCase();
  if (!Number.isFinite(v)) return fallback;
  const factor = MM_PER_UNIT[unit];
  if (factor === undefined) return fallback;
  return v * factor;
}

function parseUserLength(s: string | null | undefined, fallback: number, unitScale = 1): number {
  if (!s) return fallback;
  const m = NUM_ONE_RE.exec(s);
  if (!m || !m[1]) return fallback;
  const v = Number(m[1]);
  if (!Number.isFinite(v)) return fallback;
  const unit = (m[2] ?? "").toLowerCase();
  if (unit === "") return v;
  const mm = MM_PER_UNIT[unit];
  if (mm !== undefined) {
    return v * mm * unitScale;
  }
  if (unit === "%") {
    return (v / 100) * fallback;
  }
  return v;
}

function parseFloatAttr(el: Element, name: string, fallback = 0): number {
  const raw = el.getAttribute(name);
  if (!raw) return fallback;
  const nums = parseNums(raw);
  return nums[0] ?? fallback;
}

function parseClampedUnit(raw: string | undefined, fallback: number): number {
  if (!raw) return fallback;
  const v = Number(raw.trim());
  if (!Number.isFinite(v)) return fallback;
  return Math.max(0, Math.min(1, v));
}

function parseViewBox(s: string | null | undefined): readonly [number, number, number, number] | null {
  const v = parseNums(s);
  if (v.length !== 4) return null;
  const [x, y, w, h] = v;
  if (x === undefined || y === undefined || w === undefined || h === undefined) return null;
  if (!(w > 0) || !(h > 0)) return null;
  return [x, y, w, h];
}

function computeViewportMatrix(
  vb: readonly [number, number, number, number] | null,
  preserveAspectRatio: string | null | undefined,
  w: number,
  h: number,
): Matrix2D {
  if (!vb) return IDENTITY_MATRIX;
  const [vx, vy, vw, vh] = vb;
  const sx = w / vw;
  const sy = h / vh;
  const parts = (preserveAspectRatio ?? "xMidYMid meet").trim().split(/\s+/);
  const align = parts[0] === "defer" ? (parts[1] ?? "xMidYMid") : (parts[0] ?? "xMidYMid");
  const mode = parts[0] === "defer" ? (parts[2] ?? "meet") : (parts[1] ?? "meet");
  if (align === "none") {
    return [sx, 0, 0, sy, -vx * sx, -vy * sy];
  }
  const s = mode === "slice" ? Math.max(sx, sy) : Math.min(sx, sy);
  const xPart = align.slice(0, 4);
  const yPart = align.slice(4);
  const ax = xPart === "xMin" ? 0 : xPart === "xMax" ? 1 : 0.5;
  const ay = yPart === "YMin" ? 0 : yPart === "YMax" ? 1 : 0.5;
  const tx = ax * (w - vw * s);
  const ty = ay * (h - vh * s);
  return [s, 0, 0, s, tx - vx * s, ty - vy * s];
}

export function parseTransform(s: string | null | undefined): Matrix2D {
  if (!s) return IDENTITY_MATRIX;
  let m: Matrix2D = IDENTITY_MATRIX;
  const fnRe = /([a-zA-Z]+)\s*\(([^)]*)\)/g;
  let match: RegExpExecArray | null;
  while ((match = fnRe.exec(s)) !== null) {
    const name = match[1];
    const v = parseNums(match[2]);
    let t: Matrix2D = IDENTITY_MATRIX;
    switch (name) {
      case "matrix":
        if (v.length >= 6) {
          t = [v[0]!, v[1]!, v[2]!, v[3]!, v[4]!, v[5]!];
        }
        break;
      case "translate":
        if (v.length >= 1) {
          t = [1, 0, 0, 1, v[0]!, v[1] ?? 0];
        }
        break;
      case "scale":
        if (v.length >= 1) {
          t = [v[0]!, 0, 0, v[1] ?? v[0]!, 0, 0];
        }
        break;
      case "rotate":
        if (v.length >= 1) {
          const rad = (v[0]! * Math.PI) / 180;
          const c = Math.cos(rad);
          const sn = Math.sin(rad);
          const rot: Matrix2D = [c, sn, -sn, c, 0, 0];
          if (v.length >= 3) {
            const cx = v[1]!;
            const cy = v[2]!;
            t = multiplyMatrix(multiplyMatrix([1, 0, 0, 1, cx, cy], rot), [1, 0, 0, 1, -cx, -cy]);
          } else {
            t = rot;
          }
        }
        break;
      case "skewX":
        if (v.length >= 1) {
          t = [1, 0, Math.tan((v[0]! * Math.PI) / 180), 1, 0, 0];
        }
        break;
      case "skewY":
        if (v.length >= 1) {
          t = [1, Math.tan((v[0]! * Math.PI) / 180), 0, 1, 0, 0];
        }
        break;
      default:
        break;
    }
    m = multiplyMatrix(m, t);
  }
  return m;
}

interface CssRule {
  selectors: string[];
  decls: Record<string, string>;
}

function parseStyleDecl(raw: string | null | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  if (!raw) return out;
  for (const part of raw.split(";")) {
    const colon = part.indexOf(":");
    if (colon < 0) continue;
    const key = part.slice(0, colon).trim().toLowerCase();
    const val = part.slice(colon + 1).trim();
    if (key && val) out[key] = val;
  }
  return out;
}

function parseCssRules(cssText: string): CssRule[] {
  const cleaned = cssText.replace(/\/\*[\s\S]*?\*\//g, "");
  const rules: CssRule[] = [];
  const blockRe = /([^{}]+)\{([^}]*)\}/g;
  let match: RegExpExecArray | null;
  while ((match = blockRe.exec(cleaned)) !== null) {
    const selList = match[1] ?? "";
    const decls = parseStyleDecl(match[2]);
    for (const sel of selList.split(",")) {
      const parts = sel.trim().split(/\s+/).filter(Boolean);
      if (parts.length > 0) rules.push({ selectors: parts, decls });
    }
  }
  return rules;
}

function matchSimpleSelector(sel: string, el: Element): boolean {
  const m = /^([A-Za-z][\w-]*|\*)?((?:[#.][\w-]+)*)$/.exec(sel);
  if (!m) return false;
  const tagName = el.localName || el.tagName;
  if (m[1] && m[1] !== "*" && m[1] !== tagName) return false;
  const qualifiers = m[2] ?? "";
  const classes = (el.getAttribute("class") ?? "").split(/\s+/).filter(Boolean);
  const qRe = /([#.])([\w-]+)/g;
  let q: RegExpExecArray | null;
  while ((q = qRe.exec(qualifiers)) !== null) {
    const kind = q[1];
    const name = q[2] ?? "";
    if (kind === "#" && el.getAttribute("id") !== name) return false;
    if (kind === "." && !classes.includes(name)) return false;
  }
  return true;
}

function layerFromAttr(raw: string | null): string | null {
  if (!raw) return null;
  const parts = raw.split(/[^A-Za-z0-9]+/);
  for (const tok of parts) {
    if (LAYERS.has(tok)) return tok;
  }
  return null;
}

function parseUrlRef(raw: string | undefined): string | null {
  if (!raw) return null;
  const m = URL_REF_RE.exec(raw);
  return m?.[1] ?? null;
}

function parseDashArray(raw: string | undefined, mmToUser: number): number[] | null {
  if (!raw) return null;
  const trimmed = raw.trim().toLowerCase();
  if (trimmed === "" || trimmed === "none") return null;
  const tokens = raw.trim().split(/[\s,]+/).filter(Boolean);
  const nums: number[] = [];
  for (const tok of tokens) {
    const v = parseUserLength(tok, -1, mmToUser);
    if (Number.isFinite(v) && v >= 0) nums.push(v);
  }
  if (nums.length === 0 || nums.every((n) => n === 0)) return null;
  return nums.length % 2 === 1 ? [...nums, ...nums] : nums;
}

function normalizeLineCap(raw: string | undefined): CanvasLineCap {
  if (raw === "round" || raw === "square") return raw;
  return "butt";
}

function normalizeLineJoin(raw: string | undefined): CanvasLineJoin {
  if (raw === "round" || raw === "bevel") return raw;
  return "miter";
}

function normalizeTextAnchor(raw: string | undefined): "start" | "middle" | "end" {
  if (raw === "middle" || raw === "end") return raw;
  return "start";
}

function normalizeFillRule(raw: string | undefined): CanvasFillRule {
  return raw === "evenodd" ? "evenodd" : "nonzero";
}

function normalizeVisibility(raw: string | undefined): "visible" | "hidden" | "collapse" {
  if (raw === "hidden" || raw === "collapse") return raw;
  return "visible";
}

function resolveStyleProps(
  props: Record<string, string>,
  dataEntity: string | null,
  layer: string | null,
  mmToUser: number,
): ResolvedStyle {
  const strokeWidthRaw = parseUserLength(props["stroke-width"], 1, mmToUser);
  const miterRaw = Number((props["stroke-miterlimit"] ?? "4").trim());
  const fontSizeRaw = parseUserLength(props["font-size"], 16, mmToUser);
  return {
    stroke: props["stroke"] ?? "none",
    strokeWidth: Number.isFinite(strokeWidthRaw) && strokeWidthRaw >= 0 ? strokeWidthRaw : 1,
    strokeDasharray: parseDashArray(props["stroke-dasharray"], mmToUser),
    strokeDashoffset: parseUserLength(props["stroke-dashoffset"], 0, mmToUser),
    strokeLinecap: normalizeLineCap(props["stroke-linecap"]),
    strokeLinejoin: normalizeLineJoin(props["stroke-linejoin"]),
    strokeMiterlimit: Number.isFinite(miterRaw) && miterRaw >= 1 ? miterRaw : 4,
    strokeOpacity: parseClampedUnit(props["stroke-opacity"], 1),
    fill: props["fill"] ?? "#000000",
    fillOpacity: parseClampedUnit(props["fill-opacity"], 1),
    fillRule: normalizeFillRule(props["fill-rule"]),
    visibility: normalizeVisibility(props["visibility"]),
    vectorEffect: props["vector-effect"] ?? "none",
    fontFamily: props["font-family"] ?? "sans-serif",
    fontSize: Number.isFinite(fontSizeRaw) && fontSizeRaw > 0 ? fontSizeRaw : 16,
    fontWeight: props["font-weight"] ?? "normal",
    fontStyle: props["font-style"] ?? "normal",
    textAnchor: normalizeTextAnchor(props["text-anchor"]),
    dominantBaseline: props["dominant-baseline"] ?? props["alignment-baseline"] ?? "alphabetic",
    paintOrder: props["paint-order"] ?? "normal",
    clipRule: normalizeFillRule(props["clip-rule"]),
    dataEntity,
    layer,
  };
}

// ------------------------------------------------------------------ path parser

function angleBetween(ux: number, uy: number, vx: number, vy: number): number {
  return Math.atan2(ux * vy - uy * vx, ux * vx + uy * vy);
}

/**
 * Converts an SVG elliptical arc (Appendix F.6.5) into cubic Bézier curves
 * spanning at most 90° per segment.
 */
function arcToCubics(
  x0: number,
  y0: number,
  rxIn: number,
  ryIn: number,
  phiDeg: number,
  largeArc: boolean,
  sweep: boolean,
  x1: number,
  y1: number,
): PathCommand[] {
  if (Math.hypot(x1 - x0, y1 - y0) < 1e-12) return [];
  let rx = Math.abs(rxIn);
  let ry = Math.abs(ryIn);
  if (rx < 1e-12 || ry < 1e-12) {
    return [{ op: "L", x: x1, y: y1 }];
  }

  const phi = (phiDeg * Math.PI) / 180;
  const cosPhi = Math.cos(phi);
  const sinPhi = Math.sin(phi);
  const dx = (x0 - x1) / 2;
  const dy = (y0 - y1) / 2;
  const xp = cosPhi * dx + sinPhi * dy;
  const yp = -sinPhi * dx + cosPhi * dy;

  const lam = (xp * xp) / (rx * rx) + (yp * yp) / (ry * ry);
  if (lam > 1) {
    const s = Math.sqrt(lam);
    rx *= s;
    ry *= s;
  }

  const rx2 = rx * rx;
  const ry2 = ry * ry;
  const xp2 = xp * xp;
  const yp2 = yp * yp;
  const num = Math.max(0, rx2 * ry2 - rx2 * yp2 - ry2 * xp2);
  const den = rx2 * yp2 + ry2 * xp2;
  let k = den > 0 ? Math.sqrt(num / den) : 0;
  if (largeArc === sweep) k = -k;

  const cxp = (k * rx * yp) / ry;
  const cyp = (-k * ry * xp) / rx;
  const cx = cosPhi * cxp - sinPhi * cyp + (x0 + x1) / 2;
  const cy = sinPhi * cxp + cosPhi * cyp + (y0 + y1) / 2;

  const theta1 = angleBetween(1, 0, (xp - cxp) / rx, (yp - cyp) / ry);
  let dTheta = angleBetween(
    (xp - cxp) / rx,
    (yp - cyp) / ry,
    (-xp - cxp) / rx,
    (-yp - cyp) / ry,
  );
  if (!sweep && dTheta > 0) dTheta -= Math.PI * 2;
  else if (sweep && dTheta < 0) dTheta += Math.PI * 2;

  const segs = Math.max(1, Math.ceil(Math.abs(dTheta) / (Math.PI / 2)));
  const step = dTheta / segs;
  const alpha = (4 / 3) * Math.tan(step / 4);
  const out: PathCommand[] = [];

  for (let i = 0; i < segs; i++) {
    const t0 = theta1 + step * i;
    const t1 = t0 + step;
    const ct0 = Math.cos(t0);
    const st0 = Math.sin(t0);
    const ct1 = Math.cos(t1);
    const st1 = Math.sin(t1);

    const p1x = cx + rx * ct0 * cosPhi - ry * st0 * sinPhi;
    const p1y = cy + rx * ct0 * sinPhi + ry * st0 * cosPhi;
    const d1x = -rx * st0 * cosPhi - ry * ct0 * sinPhi;
    const d1y = -rx * st0 * sinPhi + ry * ct0 * cosPhi;

    const p2x = cx + rx * ct1 * cosPhi - ry * st1 * sinPhi;
    const p2y = cy + rx * ct1 * sinPhi + ry * st1 * cosPhi;
    const d2x = -rx * st1 * cosPhi - ry * ct1 * sinPhi;
    const d2y = -rx * st1 * sinPhi + ry * ct1 * cosPhi;

    out.push({
      op: "C",
      x1: p1x + alpha * d1x,
      y1: p1y + alpha * d1y,
      x2: p2x - alpha * d2x,
      y2: p2y - alpha * d2y,
      x: i === segs - 1 ? x1 : p2x,
      y: i === segs - 1 ? y1 : p2y,
    });
  }
  return out;
}

class PathScanner {
  private i = 0;
  constructor(private readonly s: string) {}

  private skipWsComma(): void {
    while (this.i < this.s.length) {
      const ch = this.s.charCodeAt(this.i);
      if (ch === 32 || ch === 9 || ch === 10 || ch === 13 || ch === 44) {
        this.i++;
      } else {
        break;
      }
    }
  }

  peekCommand(): string | null {
    this.skipWsComma();
    if (this.i >= this.s.length) return null;
    const ch = this.s[this.i]!;
    if ((ch >= "A" && ch <= "Z") || (ch >= "a" && ch <= "z")) {
      return ch;
    }
    return null;
  }

  readCommand(): string {
    this.skipWsComma();
    return this.s[this.i++]!;
  }

  hasValue(): boolean {
    this.skipWsComma();
    return this.i < this.s.length && this.peekCommand() === null;
  }

  readNumber(): number | null {
    this.skipWsComma();
    const start = this.i;
    const len = this.s.length;
    if (start >= len) return null;

    if (this.s[this.i] === "+" || this.s[this.i] === "-") this.i++;
    let hasDigits = false;
    while (this.i < len && this.s[this.i]! >= "0" && this.s[this.i]! <= "9") {
      hasDigits = true;
      this.i++;
    }
    if (this.i < len && this.s[this.i] === ".") {
      this.i++;
      while (this.i < len && this.s[this.i]! >= "0" && this.s[this.i]! <= "9") {
        hasDigits = true;
        this.i++;
      }
    }
    if (!hasDigits) {
      this.i = start;
      return null;
    }
    if (this.i < len && (this.s[this.i] === "e" || this.s[this.i] === "E")) {
      const expStart = this.i;
      this.i++;
      if (this.i < len && (this.s[this.i] === "+" || this.s[this.i] === "-")) this.i++;
      let hasExp = false;
      while (this.i < len && this.s[this.i]! >= "0" && this.s[this.i]! <= "9") {
        hasExp = true;
        this.i++;
      }
      if (!hasExp) this.i = expStart;
    }
    const v = Number(this.s.slice(start, this.i));
    return Number.isFinite(v) ? v : null;
  }

  readFlag(): boolean | null {
    this.skipWsComma();
    const ch = this.s[this.i];
    if (ch === "0") {
      this.i++;
      return false;
    }
    if (ch === "1") {
      this.i++;
      return true;
    }
    return null;
  }
}

export function parsePathData(d: string): { commands: PathCommand[]; endpoints: Array<[number, number]> } {
  const scanner = new PathScanner(d);
  const commands: PathCommand[] = [];
  const endpoints: Array<[number, number]> = [];
  let cmd = "";
  let cx = 0;
  let cy = 0;
  let sx = 0;
  let sy = 0;
  let lastCmd = "";
  let lastCtrlX = 0;
  let lastCtrlY = 0;

  while (true) {
    const nextCmd = scanner.peekCommand();
    if (nextCmd !== null) {
      cmd = scanner.readCommand();
    } else if (!cmd || !scanner.hasValue()) {
      break;
    }

    const rel = cmd >= "a" && cmd <= "z";
    const C = cmd.toUpperCase();
    const ox = rel ? cx : 0;
    const oy = rel ? cy : 0;

    if (C === "Z") {
      commands.push({ op: "Z" });
      cx = sx;
      cy = sy;
      lastCmd = "Z";
      cmd = "";
      continue;
    }

    if (C === "M") {
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x === null || y === null) break;
      cx = ox + x;
      cy = oy + y;
      sx = cx;
      sy = cy;
      commands.push({ op: "M", x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCmd = "M";
      cmd = rel ? "l" : "L";
      continue;
    }

    if (C === "L") {
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x === null || y === null) break;
      cx = ox + x;
      cy = oy + y;
      commands.push({ op: "L", x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCmd = "L";
      continue;
    }

    if (C === "H") {
      const x = scanner.readNumber();
      if (x === null) break;
      cx = ox + x;
      commands.push({ op: "L", x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCmd = "H";
      continue;
    }

    if (C === "V") {
      const y = scanner.readNumber();
      if (y === null) break;
      cy = oy + y;
      commands.push({ op: "L", x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCmd = "V";
      continue;
    }

    if (C === "C") {
      const x1 = scanner.readNumber();
      const y1 = scanner.readNumber();
      const x2 = scanner.readNumber();
      const y2 = scanner.readNumber();
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x1 === null || y1 === null || x2 === null || y2 === null || x === null || y === null) break;
      const ax2 = ox + x2;
      const ay2 = oy + y2;
      cx = ox + x;
      cy = oy + y;
      commands.push({ op: "C", x1: ox + x1, y1: oy + y1, x2: ax2, y2: ay2, x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCtrlX = ax2;
      lastCtrlY = ay2;
      lastCmd = "C";
      continue;
    }

    if (C === "S") {
      const x2 = scanner.readNumber();
      const y2 = scanner.readNumber();
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x2 === null || y2 === null || x === null || y === null) break;
      const ax1 = lastCmd === "C" || lastCmd === "S" ? 2 * cx - lastCtrlX : cx;
      const ay1 = lastCmd === "C" || lastCmd === "S" ? 2 * cy - lastCtrlY : cy;
      const ax2 = ox + x2;
      const ay2 = oy + y2;
      cx = ox + x;
      cy = oy + y;
      commands.push({ op: "C", x1: ax1, y1: ay1, x2: ax2, y2: ay2, x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCtrlX = ax2;
      lastCtrlY = ay2;
      lastCmd = "S";
      continue;
    }

    if (C === "Q") {
      const x1 = scanner.readNumber();
      const y1 = scanner.readNumber();
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x1 === null || y1 === null || x === null || y === null) break;
      const ax1 = ox + x1;
      const ay1 = oy + y1;
      cx = ox + x;
      cy = oy + y;
      commands.push({ op: "Q", x1: ax1, y1: ay1, x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCtrlX = ax1;
      lastCtrlY = ay1;
      lastCmd = "Q";
      continue;
    }

    if (C === "T") {
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (x === null || y === null) break;
      const ax1 = lastCmd === "Q" || lastCmd === "T" ? 2 * cx - lastCtrlX : cx;
      const ay1 = lastCmd === "Q" || lastCmd === "T" ? 2 * cy - lastCtrlY : cy;
      cx = ox + x;
      cy = oy + y;
      commands.push({ op: "Q", x1: ax1, y1: ay1, x: cx, y: cy });
      endpoints.push([cx, cy]);
      lastCtrlX = ax1;
      lastCtrlY = ay1;
      lastCmd = "T";
      continue;
    }

    if (C === "A") {
      const rx = scanner.readNumber();
      const ry = scanner.readNumber();
      const phi = scanner.readNumber();
      const large = scanner.readFlag();
      const sweep = scanner.readFlag();
      const x = scanner.readNumber();
      const y = scanner.readNumber();
      if (rx === null || ry === null || phi === null || large === null || sweep === null || x === null || y === null) {
        break;
      }
      const nx = ox + x;
      const ny = oy + y;
      const arcCmds = arcToCubics(cx, cy, rx, ry, phi, large, sweep, nx, ny);
      for (const ac of arcCmds) commands.push(ac);
      cx = nx;
      cy = ny;
      endpoints.push([cx, cy]);
      lastCmd = "A";
      continue;
    }

    break;
  }

  return { commands, endpoints };
}

function shapeToCommands(
  el: Element,
): { commands: PathCommand[]; endpoints: Array<[number, number]> } | null {
  const tag = el.localName || el.tagName;
  if (tag === "path") {
    const d = el.getAttribute("d") ?? "";
    if (!d.trim()) return null;
    const parsed = parsePathData(d);
    return parsed.commands.length > 0 ? parsed : null;
  }
  if (tag === "line") {
    const x1 = parseFloatAttr(el, "x1");
    const y1 = parseFloatAttr(el, "y1");
    const x2 = parseFloatAttr(el, "x2");
    const y2 = parseFloatAttr(el, "y2");
    return {
      commands: [
        { op: "M", x: x1, y: y1 },
        { op: "L", x: x2, y: y2 },
      ],
      endpoints: [
        [x1, y1],
        [x2, y2],
      ],
    };
  }
  if (tag === "polyline" || tag === "polygon") {
    const nums = parseNums(el.getAttribute("points"));
    if (nums.length < 2) return null;
    const commands: PathCommand[] = [];
    const endpoints: Array<[number, number]> = [];
    for (let i = 0; i + 1 < nums.length; i += 2) {
      const x = nums[i]!;
      const y = nums[i + 1]!;
      commands.push({ op: i === 0 ? "M" : "L", x, y });
      endpoints.push([x, y]);
    }
    if (tag === "polygon") commands.push({ op: "Z" });
    return { commands, endpoints };
  }
  if (tag === "rect") {
    const x = parseFloatAttr(el, "x");
    const y = parseFloatAttr(el, "y");
    const w = parseFloatAttr(el, "width");
    const h = parseFloatAttr(el, "height");
    if (!(w > 0) || !(h > 0)) return null;
    const rawRx = el.getAttribute("rx");
    const rawRy = el.getAttribute("ry");
    let rx = rawRx !== null ? parseFloatAttr(el, "rx") : 0;
    let ry = rawRy !== null ? parseFloatAttr(el, "ry") : 0;
    if (rawRx !== null && rawRy === null) ry = rx;
    if (rawRy !== null && rawRx === null) rx = ry;
    rx = Math.max(0, Math.min(rx, w / 2));
    ry = Math.max(0, Math.min(ry, h / 2));
    if (rx === 0 || ry === 0) {
      return {
        commands: [
          { op: "M", x, y },
          { op: "L", x: x + w, y },
          { op: "L", x: x + w, y: y + h },
          { op: "L", x, y: y + h },
          { op: "Z" },
        ],
        endpoints: [
          [x, y],
          [x + w, y],
          [x + w, y + h],
          [x, y + h],
        ],
      };
    }
    const commands: PathCommand[] = [{ op: "M", x: x + rx, y }];
    commands.push({ op: "L", x: x + w - rx, y });
    commands.push(...arcToCubics(x + w - rx, y, rx, ry, 0, false, true, x + w, y + ry));
    commands.push({ op: "L", x: x + w, y: y + h - ry });
    commands.push(...arcToCubics(x + w, y + h - ry, rx, ry, 0, false, true, x + w - rx, y + h));
    commands.push({ op: "L", x: x + rx, y: y + h });
    commands.push(...arcToCubics(x + rx, y + h, rx, ry, 0, false, true, x, y + h - ry));
    commands.push({ op: "L", x, y: y + ry });
    commands.push(...arcToCubics(x, y + ry, rx, ry, 0, false, true, x + rx, y));
    commands.push({ op: "Z" });
    return {
      commands,
      endpoints: [
        [x, y],
        [x + w, y],
        [x + w, y + h],
        [x, y + h],
      ],
    };
  }
  if (tag === "circle") {
    const cx = parseFloatAttr(el, "cx");
    const cy = parseFloatAttr(el, "cy");
    const r = parseFloatAttr(el, "r");
    if (!(r > 0)) return null;
    return ellipseCommands(cx, cy, r, r);
  }
  if (tag === "ellipse") {
    const cx = parseFloatAttr(el, "cx");
    const cy = parseFloatAttr(el, "cy");
    const rx = parseFloatAttr(el, "rx");
    const ry = parseFloatAttr(el, "ry");
    if (!(rx > 0) || !(ry > 0)) return null;
    return ellipseCommands(cx, cy, rx, ry);
  }
  return null;
}

function ellipseCommands(
  cx: number,
  cy: number,
  rx: number,
  ry: number,
): { commands: PathCommand[]; endpoints: Array<[number, number]> } {
  const k = 0.5522847498307936;
  const kx = rx * k;
  const ky = ry * k;
  return {
    commands: [
      { op: "M", x: cx + rx, y: cy },
      { op: "C", x1: cx + rx, y1: cy + ky, x2: cx + kx, y2: cy + ry, x: cx, y: cy + ry },
      { op: "C", x1: cx - kx, y1: cy + ry, x2: cx - rx, y2: cy + ky, x: cx - rx, y: cy },
      { op: "C", x1: cx - rx, y1: cy - ky, x2: cx - kx, y2: cy - ry, x: cx, y: cy - ry },
      { op: "C", x1: cx + kx, y1: cy - ry, x2: cx + rx, y2: cy - ky, x: cx + rx, y: cy },
      { op: "Z" },
    ],
    endpoints: [],
  };
}

export function buildPath2D(commands: readonly PathCommand[]): Path2D | null {
  if (typeof Path2D === "undefined") return null;
  const p = new Path2D();
  for (const c of commands) {
    switch (c.op) {
      case "M":
        p.moveTo(c.x, c.y);
        break;
      case "L":
        p.lineTo(c.x, c.y);
        break;
      case "C":
        p.bezierCurveTo(c.x1, c.y1, c.x2, c.y2, c.x, c.y);
        break;
      case "Q":
        p.quadraticCurveTo(c.x1, c.y1, c.x, c.y);
        break;
      case "Z":
        p.closePath();
        break;
    }
  }
  return p;
}

export function traceCommands(ctx: CanvasRenderingContext2D, commands: readonly PathCommand[]): void {
  for (const c of commands) {
    switch (c.op) {
      case "M":
        ctx.moveTo(c.x, c.y);
        break;
      case "L":
        ctx.lineTo(c.x, c.y);
        break;
      case "C":
        ctx.bezierCurveTo(c.x1, c.y1, c.x2, c.y2, c.x, c.y);
        break;
      case "Q":
        ctx.quadraticCurveTo(c.x1, c.y1, c.x, c.y);
        break;
      case "Z":
        ctx.closePath();
        break;
    }
  }
}

function commandsBounds(commands: readonly PathCommand[], m: Matrix2D): Rect | null {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  const push = (x: number, y: number) => {
    const [tx, ty] = applyMatrix(m, x, y);
    if (tx < minX) minX = tx;
    if (tx > maxX) maxX = tx;
    if (ty < minY) minY = ty;
    if (ty > maxY) maxY = ty;
  };
  for (const c of commands) {
    switch (c.op) {
      case "M":
      case "L":
        push(c.x, c.y);
        break;
      case "Q":
        push(c.x1, c.y1);
        push(c.x, c.y);
        break;
      case "C":
        push(c.x1, c.y1);
        push(c.x2, c.y2);
        push(c.x, c.y);
        break;
      case "Z":
        break;
    }
  }
  return Number.isFinite(minX) ? { minX, minY, maxX, maxY } : null;
}

function intersectRect(a: Rect | null, b: Rect | null): Rect | null {
  if (!a) return b;
  if (!b) return a;
  return {
    minX: Math.max(a.minX, b.minX),
    minY: Math.max(a.minY, b.minY),
    maxX: Math.min(a.maxX, b.maxX),
    maxY: Math.min(a.maxY, b.maxY),
  };
}

function rectContains(r: Rect | null, x: number, y: number): boolean {
  if (!r) return true;
  const eps = 1e-4;
  return x >= r.minX - eps && x <= r.maxX + eps && y >= r.minY - eps && y <= r.maxY + eps;
}

function collectById(root: Element): Map<string, Element> {
  const map = new Map<string, Element>();
  const stack: Element[] = [root];
  while (stack.length > 0) {
    const el = stack.pop()!;
    const id = el.getAttribute("id");
    if (id && !map.has(id)) map.set(id, el);
    for (let i = el.children.length - 1; i >= 0; i--) {
      const child = el.children[i];
      if (child) stack.push(child);
    }
  }
  return map;
}

function collectCssRules(root: Element): CssRule[] {
  const rules: CssRule[] = [];
  const styles = root.getElementsByTagName("style");
  for (let i = 0; i < styles.length; i++) {
    const s = styles[i];
    if (s?.textContent) rules.push(...parseCssRules(s.textContent));
  }
  return rules;
}

function computeElementProps(
  el: Element,
  ancestors: Element[],
  inherited: Record<string, string>,
  cssRules: CssRule[],
): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(inherited)) {
    if (INHERITED_KEYS.has(k)) out[k] = v;
  }
  for (const k of STYLE_KEYS) {
    const attr = el.getAttribute(k);
    if (attr !== null) out[k] = attr;
  }
  const chain = [...ancestors, el];
  for (const rule of cssRules) {
    const lastSel = rule.selectors[rule.selectors.length - 1];
    if (!lastSel || !matchSimpleSelector(lastSel, el)) continue;
    let idx = chain.length - 2;
    let matched = true;
    for (let s = rule.selectors.length - 2; s >= 0; s--) {
      const sel = rule.selectors[s]!;
      while (idx >= 0 && !matchSimpleSelector(sel, chain[idx]!)) idx--;
      if (idx < 0) {
        matched = false;
        break;
      }
      idx--;
    }
    if (matched) {
      for (const [k, v] of Object.entries(rule.decls)) {
        if (STYLE_KEYS.has(k)) out[k] = v;
      }
    }
  }
  const inlineStyle = parseStyleDecl(el.getAttribute("style"));
  for (const [k, v] of Object.entries(inlineStyle)) {
    if (STYLE_KEYS.has(k)) out[k] = v;
  }
  return out;
}

export function parseSvgSheet(svgText: string): ParsedSheet {
  const parser = new DOMParser();
  const doc = parser.parseFromString(svgText, "image/svg+xml");
  const parseErr = doc.getElementsByTagName("parsererror")[0];
  if (parseErr) {
    throw new Error(`Invalid SVG: ${parseErr.textContent?.trim() || "parse error"}`);
  }
  const rootEl = doc.documentElement;
  if (!rootEl || (rootEl.localName || rootEl.tagName) !== "svg") {
    throw new Error("Invalid SVG: root element is not <svg>");
  }

  const ids = collectById(rootEl);
  const cssRules = collectCssRules(rootEl);
  const rootVb = parseViewBox(rootEl.getAttribute("viewBox"));
  const widthAttr = parseUnitLengthMm(rootEl.getAttribute("width"), null);
  const heightAttr = parseUnitLengthMm(rootEl.getAttribute("height"), null);
  const width = widthAttr ?? (rootVb ? rootVb[2] : 100);
  const height = heightAttr ?? (rootVb ? rootVb[3] : 100);
  if (!(width > 0) || !(height > 0)) {
    throw new Error("Invalid SVG: sheet dimensions must be positive");
  }
  const mmToUser = rootVb ? Math.min(rootVb[2] / width, rootVb[3] / height) : 96 / 25.4;

  const clipCache = new Map<string, ParsedClipPath | null>();
  const patternCache = new Map<string, ParsedPattern>();
  const activeUseIds = new Set<string>();
  const rawEndpoints: Array<[number, number]> = [];

  function resolveClipPath(refId: string | null): ParsedClipPath | null {
    if (!refId) return null;
    if (clipCache.has(refId)) return clipCache.get(refId) ?? null;
    const el = ids.get(refId);
    if (!el || (el.localName || el.tagName) !== "clipPath") {
      clipCache.set(refId, null);
      return null;
    }
    const units =
      el.getAttribute("clipPathUnits") === "objectBoundingBox"
        ? "objectBoundingBox"
        : "userSpaceOnUse";
    const transform = parseTransform(el.getAttribute("transform"));
    const clipRule = normalizeFillRule(el.getAttribute("clip-rule") ?? undefined);
    const shapes: ClipShape[] = [];
    const visitClip = (parent: Element, parentTransform: Matrix2D) => {
      for (let i = 0; i < parent.children.length; i++) {
        const ch = parent.children[i]!;
        const chTag = ch.localName || ch.tagName;
        const chTransform = multiplyMatrix(parentTransform, parseTransform(ch.getAttribute("transform")));
        if (chTag === "use") {
          const href = ch.getAttribute("href") ?? ch.getAttribute("xlink:href") ?? "";
          const target = ids.get(href.replace(/^#/, ""));
          if (target) {
            const x = parseFloatAttr(ch, "x");
            const y = parseFloatAttr(ch, "y");
            const um = multiplyMatrix(chTransform, [1, 0, 0, 1, x, y]);
            const parsed = shapeToCommands(target);
            if (parsed) shapes.push({ commands: parsed.commands, transform: um });
          }
          continue;
        }
        const parsed = shapeToCommands(ch);
        if (parsed) {
          shapes.push({ commands: parsed.commands, transform: chTransform });
        } else if (chTag === "g") {
          visitClip(ch, chTransform);
        }
      }
    };
    visitClip(el, IDENTITY_MATRIX);
    const result: ParsedClipPath = { units, transform, shapes, clipRule };
    clipCache.set(refId, result);
    return result;
  }

  function clipPathBounds(cp: ParsedClipPath, ctm: Matrix2D): Rect | null {
    if (cp.units === "objectBoundingBox" || cp.shapes.length === 0) return null;
    const base = multiplyMatrix(ctm, cp.transform);
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const s of cp.shapes) {
      const b = commandsBounds(s.commands, multiplyMatrix(base, s.transform));
      if (!b) continue;
      if (b.minX < minX) minX = b.minX;
      if (b.minY < minY) minY = b.minY;
      if (b.maxX > maxX) maxX = b.maxX;
      if (b.maxY > maxY) maxY = b.maxY;
    }
    return Number.isFinite(minX) ? { minX, minY, maxX, maxY } : null;
  }

  function parsePattern(el: Element, id: string): ParsedPattern {
    const pw = parseFloatAttr(el, "width", 0);
    const ph = parseFloatAttr(el, "height", 0);
    const px = parseFloatAttr(el, "x", 0);
    const py = parseFloatAttr(el, "y", 0);
    const viewBox = parseViewBox(el.getAttribute("viewBox"));
    const preserveAspectRatio = el.getAttribute("preserveAspectRatio") ?? "xMidYMid meet";
    const patternUnits =
      el.getAttribute("patternUnits") === "userSpaceOnUse" ? "userSpaceOnUse" : "objectBoundingBox";
    const patternContentUnits =
      el.getAttribute("patternContentUnits") === "objectBoundingBox"
        ? "objectBoundingBox"
        : "userSpaceOnUse";
    const patternTransform = parseTransform(el.getAttribute("patternTransform"));
    const children: SheetNode[] = [];
    for (let i = 0; i < el.children.length; i++) {
      const ch = el.children[i]!;
      const node = walk(ch, IDENTITY_MATRIX, null, {}, [], null, null, false);
      if (node) children.push(node);
    }
    return {
      id,
      x: px,
      y: py,
      width: pw,
      height: ph,
      viewBox,
      preserveAspectRatio,
      patternUnits,
      patternContentUnits,
      patternTransform,
      children,
    };
  }

  for (const [id, el] of ids) {
    if ((el.localName || el.tagName) === "pattern") {
      patternCache.set(id, parsePattern(el, id));
    }
  }

  function walkTextSpans(
    el: Element,
    parentProps: Record<string, string>,
    ancestors: Element[],
    dataEntity: string | null,
    layer: string | null,
    baseX: number,
    baseY: number,
    spans: TextSpan[],
  ): void {
    for (let i = 0; i < el.childNodes.length; i++) {
      const child = el.childNodes[i]!;
      if (child.nodeType === 3 || child.nodeType === 4) {
        const text = child.nodeValue ?? "";
        if (text.length > 0) {
          spans.push({
            text,
            x: baseX,
            y: baseY,
            dx: 0,
            dy: 0,
            hasX: false,
            hasY: false,
            style: resolveStyleProps(parentProps, dataEntity, layer, mmToUser),
          });
        }
      } else if (child.nodeType === 1) {
        const childEl = child as Element;
        const cTag = childEl.localName || childEl.tagName;
        if (cTag === "tspan") {
          const props = computeElementProps(childEl, ancestors, parentProps, cssRules);
          if (props["display"] === "none") continue;
          const xs = parseNums(childEl.getAttribute("x"));
          const ys = parseNums(childEl.getAttribute("y"));
          const dxs = parseNums(childEl.getAttribute("dx"));
          const dys = parseNums(childEl.getAttribute("dy"));
          const before = spans.length;
          walkTextSpans(
            childEl,
            props,
            [...ancestors, childEl],
            childEl.getAttribute("data-entity") ?? dataEntity,
            layerFromAttr(childEl.getAttribute("id")) ??
              layerFromAttr(childEl.getAttribute("data-layer")) ??
              layerFromAttr(childEl.getAttribute("class")) ??
              layer,
            xs[0] ?? baseX,
            ys[0] ?? baseY,
            spans,
          );
          if (spans.length > before) {
            const first = spans[before]!;
            first.hasX = xs.length > 0;
            first.hasY = ys.length > 0;
            first.dx = dxs[0] ?? 0;
            first.dy = dys[0] ?? 0;
          }
        }
      }
    }
  }

  function walk(
    el: Element,
    parentCtm: Matrix2D,
    parentClipBox: Rect | null,
    inherited: Record<string, string>,
    ancestors: Element[],
    parentLayer: string | null,
    parentEntity: string | null,
    collectSnaps: boolean,
  ): SheetNode | null {
    const tag = el.localName || el.tagName;
    if (el !== rootEl && NON_RENDER_TAGS.has(tag)) return null;

    const props = computeElementProps(el, ancestors, inherited, cssRules);
    if (props["display"] === "none") return null;

    const opacityRaw = props["opacity"] !== undefined ? Number(props["opacity"]) : 1;
    const opacity = Number.isFinite(opacityRaw) ? Math.max(0, Math.min(1, opacityRaw)) : 1;

    const layer =
      layerFromAttr(el.getAttribute("id")) ??
      layerFromAttr(el.getAttribute("data-layer")) ??
      layerFromAttr(el.getAttribute("class")) ??
      parentLayer;
    const dataEntity = el.getAttribute("data-entity") ?? parentEntity;

    let localTransform = parseTransform(el.getAttribute("transform"));
    let clipPath = resolveClipPath(parseUrlRef(props["clip-path"]));
    let nextClipBox = parentClipBox;

    if (el === rootEl) {
      localTransform = multiplyMatrix(
        localTransform,
        computeViewportMatrix(rootVb, el.getAttribute("preserveAspectRatio"), width, height),
      );
    } else if (tag === "svg") {
      const x = parseFloatAttr(el, "x");
      const y = parseFloatAttr(el, "y");
      const sw = parseFloatAttr(el, "width", width);
      const sh = parseFloatAttr(el, "height", height);
      const vb = parseViewBox(el.getAttribute("viewBox"));
      if (props["overflow"] !== "visible" && props["overflow"] !== "auto") {
        const overflowClip: ParsedClipPath = {
          units: "userSpaceOnUse",
          transform: IDENTITY_MATRIX,
          clipRule: "nonzero",
          shapes: [
            {
              transform: IDENTITY_MATRIX,
              commands: [
                { op: "M", x, y },
                { op: "L", x: x + sw, y },
                { op: "L", x: x + sw, y: y + sh },
                { op: "L", x, y: y + sh },
                { op: "Z" },
              ],
            },
          ],
        };
        if (!clipPath) clipPath = overflowClip;
      }
      localTransform = multiplyMatrix(
        multiplyMatrix(localTransform, [1, 0, 0, 1, x, y]),
        computeViewportMatrix(vb, el.getAttribute("preserveAspectRatio"), sw, sh),
      );
    }

    const ctm = multiplyMatrix(parentCtm, localTransform);
    if (clipPath) {
      nextClipBox = intersectRect(nextClipBox, clipPathBounds(clipPath, ctm));
    }

    if (tag === "use") {
      const href = el.getAttribute("href") ?? el.getAttribute("xlink:href") ?? "";
      const refId = href.replace(/^#/, "");
      const target = ids.get(refId);
      if (!target || activeUseIds.has(refId)) return null;
      activeUseIds.add(refId);
      const x = parseFloatAttr(el, "x");
      const y = parseFloatAttr(el, "y");
      const useTransform = multiplyMatrix(localTransform, [1, 0, 0, 1, x, y]);
      const child = walk(
        target,
        multiplyMatrix(parentCtm, useTransform),
        nextClipBox,
        props,
        [...ancestors, el],
        layer,
        dataEntity,
        collectSnaps,
      );
      activeUseIds.delete(refId);
      if (!child) return null;
      return {
        kind: "group",
        transform: useTransform,
        opacity,
        clipPath,
        clipBox: nextClipBox,
        children: [child],
      };
    }

    if (tag === "text") {
      const xs = parseNums(el.getAttribute("x"));
      const ys = parseNums(el.getAttribute("y"));
      const x = xs[0] ?? 0;
      const y = ys[0] ?? 0;
      const spans: TextSpan[] = [];
      walkTextSpans(el, props, [...ancestors, el], dataEntity, layer, x, y, spans);
      if (spans.length === 0) return null;
      return {
        kind: "text",
        transform: localTransform,
        opacity,
        clipPath,
        style: resolveStyleProps(props, dataEntity, layer, mmToUser),
        x,
        y,
        spans,
      };
    }

    const shape = shapeToCommands(el);
    if (shape) {
      const style = resolveStyleProps(props, dataEntity, layer, mmToUser);
      const hasStroke = style.stroke !== "none" && style.stroke !== "transparent" && style.strokeWidth > 0;
      const hasFill = style.fill !== "none" && style.fill !== "transparent";
      if (!hasStroke && !hasFill) return null;
      if (collectSnaps && style.visibility === "visible" && layer !== "HATCH") {
        for (const [ex, ey] of shape.endpoints) {
          const [sx, sy] = applyMatrix(ctm, ex, ey);
          if (rectContains(nextClipBox, sx, sy)) {
            rawEndpoints.push([sx, sy]);
          }
        }
      }
      return {
        kind: "shape",
        transform: localTransform,
        opacity,
        clipPath,
        style,
        commands: shape.commands,
        path2d: buildPath2D(shape.commands),
      };
    }

    const children: SheetNode[] = [];
    for (let i = 0; i < el.children.length; i++) {
      const ch = el.children[i]!;
      const node = walk(ch, ctm, nextClipBox, props, [...ancestors, el], layer, dataEntity, collectSnaps);
      if (node) children.push(node);
    }
    return {
      kind: "group",
      transform: localTransform,
      opacity,
      clipPath,
      clipBox: nextClipBox,
      children,
    };
  }

  const root =
    walk(rootEl, IDENTITY_MATRIX, null, {}, [], null, null, true) ?? {
      kind: "group",
      transform: IDENTITY_MATRIX,
      opacity: 1,
      clipPath: null,
      clipBox: null,
      children: [],
    };

  const deduped = dedupeEndpoints(rawEndpoints, 1e-3);
  return {
    width,
    height,
    root,
    patterns: patternCache,
    endpoints: deduped,
  };
}

function dedupeEndpoints(points: Array<[number, number]>, tol: number): Float64Array {
  if (points.length === 0) return new Float64Array(0);
  const cell = tol * 2;
  const grid = new Map<string, Array<[number, number]>>();
  const out: number[] = [];
  const tolSq = tol * tol;

  for (const [x, y] of points) {
    if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
    const gx = Math.floor(x / cell);
    const gy = Math.floor(y / cell);
    let found = false;
    for (let dx = -1; dx <= 1 && !found; dx++) {
      for (let dy = -1; dy <= 1 && !found; dy++) {
        const bucket = grid.get(`${gx + dx},${gy + dy}`);
        if (!bucket) continue;
        for (const [bx, by] of bucket) {
          const ddx = x - bx;
          const ddy = y - by;
          if (ddx * ddx + ddy * ddy <= tolSq) {
            found = true;
            break;
          }
        }
      }
    }
    if (!found) {
      const key = `${gx},${gy}`;
      let bucket = grid.get(key);
      if (!bucket) {
        bucket = [];
        grid.set(key, bucket);
      }
      bucket.push([x, y]);
      out.push(x, y);
    }
  }
  return new Float64Array(out);
}
