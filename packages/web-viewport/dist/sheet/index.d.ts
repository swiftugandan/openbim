export interface SheetViewOptions {
    dpr?: number;
}
export interface SheetView {
    dispose?(): void;
}
export declare function createSheetView(_canvas: HTMLCanvasElement, _svgOrDrawing: string, _opts?: SheetViewOptions): SheetView;
