export type Matrix2D = readonly [number, number, number, number, number, number];
export type PathCommand = {
    op: "M";
    x: number;
    y: number;
} | {
    op: "L";
    x: number;
    y: number;
} | {
    op: "C";
    x1: number;
    y1: number;
    x2: number;
    y2: number;
    x: number;
    y: number;
} | {
    op: "Q";
    x1: number;
    y1: number;
    x: number;
    y: number;
} | {
    op: "Z";
};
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
export type SheetNode = {
    kind: "group";
    transform: Matrix2D;
    opacity: number;
    clipPath: ParsedClipPath | null;
    clipBox: Rect | null;
    children: SheetNode[];
} | {
    kind: "shape";
    transform: Matrix2D;
    opacity: number;
    clipPath: ParsedClipPath | null;
    style: ResolvedStyle;
    commands: PathCommand[];
    path2d: Path2D | null;
} | {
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
export declare const IDENTITY_MATRIX: Matrix2D;
export declare function multiplyMatrix(m1: Matrix2D, m2: Matrix2D): Matrix2D;
export declare function applyMatrix(m: Matrix2D, x: number, y: number): [number, number];
export declare function matrixScale(m: Matrix2D): number;
export declare function parseTransform(s: string | null | undefined): Matrix2D;
export declare function parsePathData(d: string): {
    commands: PathCommand[];
    endpoints: Array<[number, number]>;
};
export declare function buildPath2D(commands: readonly PathCommand[]): Path2D | null;
export declare function traceCommands(ctx: CanvasRenderingContext2D, commands: readonly PathCommand[]): void;
export declare function parseSvgSheet(svgText: string): ParsedSheet;
