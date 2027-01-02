export type VectorPoint = readonly [number, number];
export interface VectorLayerDef {
    readonly name: string;
    readonly width_mm: number;
    readonly style: "solid" | "dashed" | "dashdot";
}
export type VectorPathSegment = {
    readonly type: "line";
    readonly a: VectorPoint;
    readonly b: VectorPoint;
} | {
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
export type VectorPrimitive = {
    readonly kind: "path";
    readonly layer: string;
    readonly entity: string;
    readonly closed: boolean;
    readonly dashed: boolean;
    readonly stroke_mm?: number;
    readonly segments: readonly VectorPathSegment[];
} | {
    readonly kind: "fill";
    readonly layer: string;
    readonly entity: string;
    readonly pattern: string;
    readonly color?: string;
    readonly rings: readonly (readonly VectorPoint[])[];
} | {
    readonly kind: "text";
    readonly layer: string;
    readonly entity: string;
    readonly at: VectorPoint;
    readonly text: string;
    readonly height_mm: number;
    readonly anchor: "start" | "middle" | "end";
    readonly rotation: number;
} | {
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
} | {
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
export declare const LIGHT_VECTOR_THEME: VectorRenderTheme;
export declare const DARK_VECTOR_THEME: VectorRenderTheme;
export declare function isVectorDrawingJson(input: string): boolean;
export declare function parseVectorDrawing(json: string): VectorDrawingIR;
/**
 * Extracts unique line endpoints in paper-mm coordinates (y-down, matching `bim-draw` paper frame)
 * for `createSheetView` endpoint snap glyphs.
 */
export declare function extractVectorDrawingEndpointsMm(ir: VectorDrawingIR): Float64Array;
/**
 * Renders a `VectorDrawingIR` onto any 2D canvas context using the supplied model-metre to
 * canvas-pixel mapping. Shared by both `createSheetView` (paper mm frame) and Studio's
 * interactive 2D plan viewport (world metres).
 */
export declare function renderVectorDrawing(ctx: CanvasRenderingContext2D, ir: VectorDrawingIR, mapPt: (u: number, v: number) => [number, number], pxPerMetre: number, theme?: VectorRenderTheme): void;
