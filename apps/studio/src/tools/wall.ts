import type { StudioStore } from "../state/store";
import type { Point2 } from "../state/types";

export class WallToolState {
  start: Point2 | null = null;
  preview: Point2 | null = null;

  reset(): void {
    this.start = null;
    this.preview = null;
  }

  onPointerMove(point: Point2): void {
    if (this.start) {
      this.preview = point;
    }
  }

  onClick(store: StudioStore, point: Point2): boolean {
    if (!this.start) {
      this.start = point;
      this.preview = point;
      return true;
    }
    const start = this.start;
    const len = Math.hypot(point.x - start.x, point.y - start.y);
    if (len < 0.05) {
      return false;
    }
    store.createWall(start, point);
    this.start = null;
    this.preview = null;
    return true;
  }
}
