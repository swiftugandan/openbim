export interface SheetViewOptions {
  dpr?: number;
}

export interface SheetView {
  dispose?(): void;
}

export function createSheetView(
  _canvas: HTMLCanvasElement,
  _svgOrDrawing: string,
  _opts?: SheetViewOptions,
): SheetView {
  throw new Error("not implemented until T8.2");
}
