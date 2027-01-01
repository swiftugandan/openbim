export interface SheetViewOptions {
    dpr?: number;
}
export interface SheetView {
    dispose(): void;
}
export declare function createSheetView(canvas: HTMLCanvasElement, svgOrDrawing: string, opts?: SheetViewOptions): SheetView;
