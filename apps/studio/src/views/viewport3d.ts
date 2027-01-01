import { type Viewport, createViewport } from "web-viewport";
import type { StudioStore } from "../state/store";
import type { ModelBounds, SectionBoxState } from "../state/types";

interface Camera {
  eye: [number, number, number];
  target: [number, number, number];
  fov: number;
}

function initialCamera(): Camera {
  return {
    eye: [10, -10, 8],
    target: [0, 0, 1.5],
    fov: 0.8,
  };
}

function sub3(a: readonly [number, number, number], b: readonly [number, number, number]): [number, number, number] {
  return [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
}

function add3(a: readonly [number, number, number], b: readonly [number, number, number]): [number, number, number] {
  return [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
}

function scale3(a: readonly [number, number, number], s: number): [number, number, number] {
  return [a[0] * s, a[1] * s, a[2] * s];
}

function cross3(a: readonly [number, number, number], b: readonly [number, number, number]): [number, number, number] {
  return [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ];
}

function normalize3(a: readonly [number, number, number]): [number, number, number] {
  const len = Math.hypot(a[0], a[1], a[2]);
  if (len < 1e-12) return [0, 0, 1];
  return [a[0] / len, a[1] / len, a[2] / len];
}

function roundCam(n: number): number {
  return Math.round(n * 10000) / 10000;
}

function serializeSectionBox(box: SectionBoxState): string {
  if (!box) return "null";
  return `${box.min.join(",")}|${box.max.join(",")}`;
}

export class Viewport3DController {
  readonly canvas: HTMLCanvasElement;
  private readonly store: StudioStore;
  private viewport: Viewport | null = null;
  private camera: Camera = initialCamera();
  private lastSectionKey = "null";
  private resizeObserver: ResizeObserver | null = null;
  private disposed = false;

  // Pointer drag state for orbit/pan vs click-to-pick.
  private activePointerId: number | null = null;
  private dragStartX = 0;
  private dragStartY = 0;
  private dragLastX = 0;
  private dragLastY = 0;
  private dragMoved = false;
  private dragMode: "orbit" | "pan" = "orbit";

  constructor(canvas: HTMLCanvasElement, store: StudioStore) {
    this.canvas = canvas;
    this.store = store;
    this.syncCameraAttr();
  }

  async init(): Promise<string> {
    this.syncBackingSize();
    const model = this.store.getModel();
    const viewport = await createViewport(this.canvas, model, { backend: "auto" });
    if (this.disposed) {
      viewport.dispose();
      return viewport.backend;
    }
    this.viewport = viewport;
    this.applyCamera();
    this.syncSectionBox();
    this.bindEvents();
    return viewport.backend;
  }

  getBackend(): string {
    return this.viewport?.backend ?? "init";
  }

  getCamera(): Camera {
    return {
      eye: [...this.camera.eye],
      target: [...this.camera.target],
      fov: this.camera.fov,
    };
  }

  setCamera(eye: [number, number, number], target: [number, number, number], fov: number): void {
    this.camera = { eye: [...eye], target: [...target], fov };
    this.applyCamera();
  }

  zoomExtents(bounds: ModelBounds | null): void {
    if (!bounds) {
      this.camera = initialCamera();
      this.applyCamera();
      return;
    }
    const cx = (bounds.min[0] + bounds.max[0]) * 0.5;
    const cy = (bounds.min[1] + bounds.max[1]) * 0.5;
    const cz = (bounds.min[2] + bounds.max[2]) * 0.5;
    const sx = bounds.max[0] - bounds.min[0];
    const sy = bounds.max[1] - bounds.min[1];
    const sz = bounds.max[2] - bounds.min[2];
    const radius = Math.max(2, Math.hypot(sx, sy, sz) * 0.5);
    const dist = (radius / Math.sin(this.camera.fov * 0.5)) * 1.15;
    const dir = normalize3(sub3(this.camera.eye, this.camera.target));
    const target: [number, number, number] = [cx, cy, cz];
    const eye = add3(target, scale3(dir, dist));
    this.setCamera(eye, target, this.camera.fov);
  }

  syncFromStore(): void {
    if (!this.viewport) return;
    this.syncSectionBox();
    this.viewport.refresh();
  }

  async runBenchOrbit(): Promise<{ p50: number; p95: number; rafP95: number; frames: number } | null> {
    if (!this.viewport || this.disposed) return null;
    const bounds = this.store.getModelBounds();
    if (bounds) {
      // Frame a rich 3/4 view across the loaded model so geometry fills the viewport clearly.
      const cx = (bounds.min[0] + bounds.max[0]) * 0.5;
      const cy = (bounds.min[1] + bounds.max[1]) * 0.5;
      const cz = (bounds.min[2] + bounds.max[2]) * 0.5;
      const sx = bounds.max[0] - bounds.min[0];
      const sy = bounds.max[1] - bounds.min[1];
      const sz = bounds.max[2] - bounds.min[2];
      const radius = Math.max(8, Math.hypot(sx, sy, sz) * 0.42);
      this.setCamera(
        [cx + radius * 0.72, cy - radius * 0.72, cz + Math.max(12, radius * 0.45)],
        [cx, cy, cz],
        this.camera.fov,
      );
    }

    const nextRaf = (): Promise<number> =>
      new Promise((resolve) => {
        requestAnimationFrame(resolve);
      });

    // Warm up upload + pipeline compilation before measuring.
    for (let i = 0; i < 4; i++) {
      await nextRaf();
    }

    const target: [number, number, number] = [...this.camera.target];
    const offset = sub3(this.camera.eye, target);
    const horiz = Math.max(1, Math.hypot(offset[0], offset[1]));
    const baseYaw = Math.atan2(offset[1], offset[0]);
    const elev = offset[2];
    const totalFrames = 60;
    const rafDeltas = new Float64Array(totalFrames);

    let prev = await nextRaf();
    for (let i = 0; i < totalFrames; i++) {
      if (this.disposed || !this.viewport) return null;
      const yaw = baseYaw + ((i + 1) * Math.PI * 2) / totalFrames;
      this.setCamera(
        [target[0] + horiz * Math.cos(yaw), target[1] + horiz * Math.sin(yaw), target[2] + elev],
        target,
        this.camera.fov,
      );
      const now = await nextRaf();
      rafDeltas[i] = now - prev;
      prev = now;
    }

    rafDeltas.sort();
    const rafP95 = rafDeltas[Math.floor(0.95 * (totalFrames - 1))] ?? 0;
    const stats = this.viewport.frameStats();
    return { p50: stats.p50, p95: stats.p95, rafP95, frames: stats.frames };
  }

  private syncSectionBox(): void {
    if (!this.viewport) return;
    const box = this.store.getSectionBox();
    const key = serializeSectionBox(box);
    if (key === this.lastSectionKey) return;
    this.lastSectionKey = key;
    if (box) {
      this.viewport.setSectionBox(box.min, box.max);
    } else {
      this.viewport.setSectionBox([0, 0, 0], null);
    }
  }

  private syncCameraAttr(): void {
    this.canvas.dataset.camera = JSON.stringify({
      eye: this.camera.eye.map(roundCam),
      target: this.camera.target.map(roundCam),
      fov: roundCam(this.camera.fov),
    });
  }

  private applyCamera(): void {
    this.syncCameraAttr();
    this.viewport?.setCamera(this.camera.eye, this.camera.target, this.camera.fov);
  }

  private syncBackingSize(): boolean {
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const rect = this.canvas.getBoundingClientRect();
    const cssW = rect.width > 0 ? rect.width : this.canvas.clientWidth || 640;
    const cssH = rect.height > 0 ? rect.height : this.canvas.clientHeight || 480;
    const targetW = Math.max(1, Math.round(cssW * dpr));
    const targetH = Math.max(1, Math.round(cssH * dpr));
    if (this.canvas.width !== targetW || this.canvas.height !== targetH) {
      this.canvas.width = targetW;
      this.canvas.height = targetH;
      return true;
    }
    return false;
  }

  private bindEvents(): void {
    if (typeof ResizeObserver !== "undefined") {
      this.resizeObserver = new ResizeObserver(() => {
        if (this.disposed) return;
        if (this.syncBackingSize()) {
          this.viewport?.setCamera(this.camera.eye, this.camera.target, this.camera.fov);
        }
      });
      this.resizeObserver.observe(this.canvas);
    }

    this.canvas.addEventListener("pointerdown", this.onPointerDown);
    window.addEventListener("pointermove", this.onPointerMove);
    window.addEventListener("pointerup", this.onPointerUp);
    window.addEventListener("pointercancel", this.onPointerUp);
    this.canvas.addEventListener("wheel", this.onWheel, { passive: false });
    this.canvas.addEventListener("contextmenu", this.onContextMenu);
  }

  private readonly onContextMenu = (ev: MouseEvent): void => {
    ev.preventDefault();
  };

  private readonly onPointerDown = (ev: PointerEvent): void => {
    if (this.disposed) return;
    if (ev.button !== 0 && ev.button !== 1 && ev.button !== 2) return;
    this.activePointerId = ev.pointerId;
    this.dragStartX = ev.clientX;
    this.dragStartY = ev.clientY;
    this.dragLastX = ev.clientX;
    this.dragLastY = ev.clientY;
    this.dragMoved = false;
    this.dragMode = ev.button === 2 || (ev.shiftKey && (ev.button === 0 || ev.button === 1)) ? "pan" : "orbit";
  };

  private readonly onPointerMove = (ev: PointerEvent): void => {
    if (this.disposed || this.activePointerId !== ev.pointerId) return;
    const totalDist = Math.hypot(ev.clientX - this.dragStartX, ev.clientY - this.dragStartY);
    if (!this.dragMoved && totalDist >= 4) {
      this.dragMoved = true;
    }
    if (!this.dragMoved) return;

    const dx = ev.clientX - this.dragLastX;
    const dy = ev.clientY - this.dragLastY;
    this.dragLastX = ev.clientX;
    this.dragLastY = ev.clientY;

    if (this.dragMode === "pan") {
      this.panBy(dx, dy);
    } else {
      this.orbitBy(dx, dy);
    }
  };

  private readonly onPointerUp = (ev: PointerEvent): void => {
    if (this.disposed || this.activePointerId !== ev.pointerId) return;
    const wasMoved = this.dragMoved;
    const button = ev.button;
    this.activePointerId = null;

    if (!wasMoved && button === 0 && this.viewport && this.store.getActiveTool() === "select") {
      const rect = this.canvas.getBoundingClientRect();
      const cssX = ev.clientX - rect.left;
      const cssY = ev.clientY - rect.top;
      void this.viewport.pick(cssX, cssY).then((entityId) => {
        if (!this.disposed) {
          this.store.setSelection(entityId);
        }
      });
    }
  };

  private readonly onWheel = (ev: WheelEvent): void => {
    if (this.disposed) return;
    ev.preventDefault();
    const offset = sub3(this.camera.eye, this.camera.target);
    const dist = Math.hypot(offset[0], offset[1], offset[2]);
    if (dist < 1e-6) return;
    const factor = Math.exp(Math.max(-120, Math.min(120, ev.deltaY)) * 0.0014);
    const nextDist = Math.max(0.5, Math.min(400, dist * factor));
    const dir = scale3(offset, nextDist / dist);
    this.camera.eye = add3(this.camera.target, dir);
    this.applyCamera();
  };

  private orbitBy(dx: number, dy: number): void {
    const offset = sub3(this.camera.eye, this.camera.target);
    const radius = Math.hypot(offset[0], offset[1], offset[2]);
    if (radius < 1e-6) return;
    let yaw = Math.atan2(offset[1], offset[0]);
    let pitch = Math.asin(Math.max(-1, Math.min(1, offset[2] / radius)));
    yaw -= dx * 0.0065;
    pitch = Math.max(-1.48, Math.min(1.48, pitch + dy * 0.0065));
    const cosP = Math.cos(pitch);
    this.camera.eye = [
      this.camera.target[0] + radius * cosP * Math.cos(yaw),
      this.camera.target[1] + radius * cosP * Math.sin(yaw),
      this.camera.target[2] + radius * Math.sin(pitch),
    ];
    this.applyCamera();
  }

  private panBy(dx: number, dy: number): void {
    const offset = sub3(this.camera.eye, this.camera.target);
    const dist = Math.hypot(offset[0], offset[1], offset[2]);
    const forward = normalize3(scale3(offset, -1));
    const upHint: [number, number, number] = Math.abs(forward[2]) > 0.99 ? [0, 1, 0] : [0, 0, 1];
    const right = normalize3(cross3(forward, upHint));
    const up = normalize3(cross3(right, forward));
    const rect = this.canvas.getBoundingClientRect();
    const viewH = Math.max(1, rect.height || this.canvas.height);
    const worldPerPx = (2 * dist * Math.tan(this.camera.fov * 0.5)) / viewH;
    const shift = add3(scale3(right, -dx * worldPerPx), scale3(up, dy * worldPerPx));
    this.camera.eye = add3(this.camera.eye, shift);
    this.camera.target = add3(this.camera.target, shift);
    this.applyCamera();
  }

  dispose(): void {
    this.disposed = true;
    this.resizeObserver?.disconnect();
    this.canvas.removeEventListener("pointerdown", this.onPointerDown);
    window.removeEventListener("pointermove", this.onPointerMove);
    window.removeEventListener("pointerup", this.onPointerUp);
    window.removeEventListener("pointercancel", this.onPointerUp);
    this.canvas.removeEventListener("wheel", this.onWheel);
    this.canvas.removeEventListener("contextmenu", this.onContextMenu);
    this.viewport?.dispose();
    this.viewport = null;
  }
}
