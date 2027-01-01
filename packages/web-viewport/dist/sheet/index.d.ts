export interface SheetViewOptions {
    dpr?: number;
}
export interface SheetView {
    fit?(): void;
    dispose(): void;
}
export declare function createSheetView(canvas: HTMLCanvasElement, svgOrDrawing: string, opts?: SheetViewOptions): SheetView;
