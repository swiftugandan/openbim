import type { StudioStore } from "../state/store";
import type { Point2 } from "../state/types";

export class SlabToolState {
  vertices: Point2[] = [];
  preview: Point2 | null = null;

  reset(): void {
    this.vertices = [];
    this.preview = null;
  }

  onPointerMove(point: Point2): void {
    if (this.vertices.length > 0) {
      this.preview = point;
    }
  }

  onClick(store: StudioStore, point: Point2, closeToleranceWorld: number): boolean {
    if (this.vertices.length >= 3) {
      const first = this.vertices[0]!;
      if (Math.hypot(point.x - first.x, point.y - first.y) <= closeToleranceWorld) {
        return this.finish(store);
      }
    }
    const last = this.vertices[this.vertices.length - 1];
    if (last && Math.hypot(point.x - last.x, point.y - last.y) < 0.05) {
      return false;
    }
    this.vertices.push(point);
    this.preview = point;
    return true;
  }

  finish(store: StudioStore): boolean {
    if (this.vertices.length < 3) {
      return false;
    }
    const created = store.createSlab(this.vertices);
    this.reset();
    return created !== null;
  }
}
