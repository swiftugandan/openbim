import { type Viewport, createViewport } from "web-viewport";
import type { StudioStore } from "../state/store";
import type { ModelBounds, SectionBoxState } from "../state/types";
import { type DirectModelCallbacks, DirectModelController, isDirectModelTool } from "../tools/directModel";
import { add3, cameraBasis, dot3, normalize3, scale3, sub3 } from "../tools/sketchMath";

interface Camera {
  eye: [number, number, number];
  target: [number, number, number];
  fov: number;
}

function initialCamera(): Camera {
  return {
    eye: [10, -10, 14],
    target: [0, 0, 1.0],
    fov: 0.8,
  };
}

function roundCam(n: number): number {
  return Math.round(n * 1e6) / 1e6;
}

function serializeSectionBox(box: SectionBoxState): string {
  if (!box) return "null";
  return `${box.min.join(",")}|${box.max.join(",")}`;
}

export class Viewport3DController {
  readonly canvas: HTMLCanvasElement;
  private readonly store: StudioStore;
  private readonly directModel: DirectModelController;
  private viewport: Viewport | null = null;
  private camera: Camera = initialCamera();
  private lastSectionKey = "null";
  private lastRenderStyle = "realistic";
  private lastVisibilityKey = "";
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
  private directPointerId: number | null = null;

  constructor(
    canvas: HTMLCanvasElement,
    overlayCanvas: HTMLCanvasElement,
    store: StudioStore,
    callbacks: Pick<DirectModelCallbacks, "onTipChange" | "onMeasurementsChange">,
  ) {
    this.canvas = canvas;
    this.store = store;
    this.directModel = new DirectModelController(overlayCanvas, store, {
      getCamera: () => this.camera,
      getViewportSize: () => {
        const rect = this.canvas.getBoundingClientRect();
        return {
          width: rect.width > 0 ? rect.width : this.canvas.clientWidth || 640,
          height: rect.height > 0 ? rect.height : this.canvas.clientHeight || 480,
        };
      },
      onTipChange: callbacks.onTipChange,
      onMeasurementsChange: callbacks.onMeasurementsChange,
    });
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
    // Ensure abbreviated view-cube buttons satisfy WCAG 2.5.3 (label-content-name-mismatch).
    const host = this.canvas.parentElement;
    if (host) {
      host.querySelectorAll<HTMLButtonElement>("button[data-face]").forEach((btn) => {
        const text = (btn.textContent ?? "").trim();
        const face = btn.dataset.face ?? text;
        const current = btn.getAttribute("aria-label") ?? "";
        const wordRe = new RegExp(`\\b${text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b`, "i");
        if (text && !wordRe.test(current)) {
          btn.setAttribute("aria-label", `${text} — Orient camera to ${face} view`);
        }
      });
    }
    this.applyCamera();
    this.syncSectionBox();
    this.syncRenderStyle();
    this.syncVisibility();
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

  cancelActiveTool(): void {
    this.directModel.cancel();
  }

  handleDirectModelKeyDown(ev: KeyboardEvent): boolean {
    return this.directModel.handleKeyDown(ev);
  }

  handleModifierKeyDown(ev: KeyboardEvent): void {
    this.directModel.onModifierKeyDown(ev);
  }

  handleModifierKeyUp(ev: KeyboardEvent): void {
    this.directModel.onModifierKeyUp(ev);
  }

  setMeasurementsText(text: string): void {
    this.directModel.setMeasurementsFromInput(text);
  }

  submitMeasurements(): void {
    this.directModel.submitMeasurementsFromInput();
  }

  zoomExtents(bounds: ModelBounds | null, extraPoints?: readonly (readonly [number, number, number])[]): void {
    if (!bounds) {
      this.camera = initialCamera();
      this.applyCamera();
      return;
    }
    const target: [number, number, number] = [
      (bounds.min[0] + bounds.max[0]) * 0.5,
      (bounds.min[1] + bounds.max[1]) * 0.5,
      (bounds.min[2] + bounds.max[2]) * 0.5,
    ];
    const viewDir = normalize3(sub3(this.camera.eye, this.camera.target)) ?? [0.6, -0.6, 0.5];
    const rect = this.canvas.getBoundingClientRect();
    const w = rect.width > 0 ? rect.width : this.canvas.clientWidth || 640;
    const h = rect.height > 0 ? rect.height : this.canvas.clientHeight || 480;
    const probeEye = add3(target, scale3(viewDir, 10));
    const basis = cameraBasis({ eye: probeEye, target, fov: this.camera.fov }, w, h);

    const pts: readonly (readonly [number, number, number])[] =
      extraPoints && extraPoints.length > 0
        ? extraPoints
        : [
            [bounds.min[0], bounds.min[1], bounds.min[2]],
            [bounds.max[0], bounds.min[1], bounds.min[2]],
            [bounds.min[0], bounds.max[1], bounds.min[2]],
            [bounds.max[0], bounds.max[1], bounds.min[2]],
            [bounds.min[0], bounds.min[1], bounds.max[2]],
            [bounds.max[0], bounds.min[1], bounds.max[2]],
            [bounds.min[0], bounds.max[1], bounds.max[2]],
            [bounds.max[0], bounds.max[1], bounds.max[2]],
          ];

    if (!basis) {
      const sx = bounds.max[0] - bounds.min[0];
      const sy = bounds.max[1] - bounds.min[1];
      const sz = bounds.max[2] - bounds.min[2];
      const radius = Math.max(1, Math.hypot(sx, sy, sz) * 0.5);
      const dist = (radius / Math.sin(this.camera.fov * 0.5)) * 1.25;
      this.setCamera(add3(target, scale3(viewDir, dist)), target, this.camera.fov);
      return;
    }

    const tanV = basis.tanHalfFov;
    const tanH = tanV * (w / h);
    const fill = 0.90;
    let dist = 1.0;
    for (const p of pts) {
      const d = sub3(p, target);
      const px = Math.abs(dot3(d, basis.r));
      const py = Math.abs(dot3(d, basis.u));
      const pz = dot3(d, basis.f);
      const need = Math.max(px / (fill * tanH) - pz, py / (fill * tanV) - pz, -pz + 0.5);
      if (need > dist) dist = need;
    }
    this.setCamera(add3(target, scale3(viewDir, dist)), target, this.camera.fov);
  }

  syncFromStore(): void {
    this.directModel.syncTool(this.store.getActiveTool());
    if (!this.viewport) return;
    this.syncSectionBox();
    this.syncRenderStyle();
    this.syncVisibility();
    this.syncPhase();
    this.viewport.refresh();
    this.directModel.render();
  }

  setQuality(mode: "interactive" | "presentation"): void {
    this.viewport?.setQuality(mode);
  }

  async runBenchOrbit(): Promise<{ p50: number; p95: number; rafP95: number; frames: number } | null> {
    if (!this.viewport || this.disposed) return null;
    this.viewport.setQuality("interactive");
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

  private syncRenderStyle(): void {
    if (!this.viewport) return;
    const style = this.store.getRenderStyle();
    if (style === this.lastRenderStyle) return;
    this.lastRenderStyle = style;
    this.viewport.setStyle(style);
  }

  private syncVisibility(): void {
    if (!this.viewport) return;
    const vis = this.store.getVisibility();
    const key = JSON.stringify(vis);
    if (key === this.lastVisibilityKey) return;
    this.lastVisibilityKey = key;
    this.viewport.setVisibility({
      disciplines: vis.disciplines.length >= 5 ? null : [...vis.disciplines],
      hideKinds: [...vis.hideKinds],
      hideLevels: [...vis.hideLevels],
    });
  }

  private lastPhaseKey = "";
  private syncPhase(): void {
    if (!this.viewport) return;
    const p = this.store.getActivePhaseId();
    const o = this.store.getActiveOptionId();
    const key = `${p ?? ""}|${o ?? ""}`;
    if (key === this.lastPhaseKey) return;
    this.lastPhaseKey = key;
    this.viewport.setPhase(p, o);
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
    this.directModel.onCameraChanged();
  }

  private syncBackingSize(): boolean {
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const rect = this.canvas.getBoundingClientRect();
    const cssW = rect.width > 0 ? rect.width : this.canvas.clientWidth || 640;
    const cssH = rect.height > 0 ? rect.height : this.canvas.clientHeight || 480;
    const targetW = Math.max(1, Math.round(cssW * dpr));
    const targetH = Math.max(1, Math.round(cssH * dpr));
    this.directModel.syncSize();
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
        this.directModel.render();
      });
      this.resizeObserver.observe(this.canvas);
    }

    this.canvas.addEventListener("pointerdown", this.onPointerDown);
    this.canvas.addEventListener("pointermove", this.onCanvasHover);
    this.canvas.addEventListener("pointerleave", this.onPointerLeave);
    this.canvas.addEventListener("dblclick", this.onDoubleClick);
    this.canvas.addEventListener("mousedown", this.onMouseDown);
    window.addEventListener("pointermove", this.onPointerMove);
    window.addEventListener("pointerup", this.onPointerUp);
    window.addEventListener("pointercancel", this.onPointerUp);
    this.canvas.addEventListener("wheel", this.onWheel, { passive: false });
    this.canvas.addEventListener("contextmenu", this.onContextMenu);
  }

  private readonly onContextMenu = (ev: MouseEvent): void => {
    ev.preventDefault();
  };

  private readonly onMouseDown = (ev: MouseEvent): void => {
    if (ev.button === 1) {
      ev.preventDefault();
    }
  };

  private readonly onPointerDown = (ev: PointerEvent): void => {
    if (this.disposed) return;
    if (ev.button !== 0 && ev.button !== 1 && ev.button !== 2) return;
    if (ev.button === 1) {
      ev.preventDefault();
    }
    const tool = this.store.getActiveTool();
    if (ev.button === 0 && isDirectModelTool(tool)) {
      this.directPointerId = ev.pointerId;
      return;
    }
    this.activePointerId = ev.pointerId;
    this.dragStartX = ev.clientX;
    this.dragStartY = ev.clientY;
    this.dragLastX = ev.clientX;
    this.dragLastY = ev.clientY;
    this.dragMoved = false;
    if (ev.button === 2 || (ev.shiftKey && (ev.button === 0 || ev.button === 1)) || (ev.button === 0 && tool === "pan")) {
      this.dragMode = "pan";
    } else {
      this.dragMode = "orbit";
    }
  };

  private readonly onCanvasHover = (ev: PointerEvent): void => {
    if (this.disposed || this.activePointerId !== null) return;
    const rect = this.canvas.getBoundingClientRect();
    this.directModel.onPointerMove(ev.clientX - rect.left, ev.clientY - rect.top);
  };

  private readonly onPointerLeave = (): void => {
    if (this.disposed) return;
    this.directModel.onPointerLeave();
  };

  private readonly onDoubleClick = (ev: MouseEvent): void => {
    if (this.disposed || ev.button !== 0) return;
    const rect = this.canvas.getBoundingClientRect();
    this.directModel.onDoubleClick(ev.clientX - rect.left, ev.clientY - rect.top);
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
    if (this.disposed) return;
    if (this.directPointerId === ev.pointerId) {
      this.directPointerId = null;
      if (ev.button === 0 && isDirectModelTool(this.store.getActiveTool())) {
        const rect = this.canvas.getBoundingClientRect();
        this.directModel.onClick(ev.clientX - rect.left, ev.clientY - rect.top);
      }
      return;
    }
    if (this.activePointerId !== ev.pointerId) return;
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
    const basis = cameraBasis(this.camera, 100, 100);
    const right: readonly [number, number, number] = basis ? basis.r : [1, 0, 0];
    const up: readonly [number, number, number] = basis ? basis.u : [0, 0, 1];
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
    this.canvas.removeEventListener("pointermove", this.onCanvasHover);
    this.canvas.removeEventListener("pointerleave", this.onPointerLeave);
    this.canvas.removeEventListener("dblclick", this.onDoubleClick);
    this.canvas.removeEventListener("mousedown", this.onMouseDown);
    window.removeEventListener("pointermove", this.onPointerMove);
    window.removeEventListener("pointerup", this.onPointerUp);
    window.removeEventListener("pointercancel", this.onPointerUp);
    this.canvas.removeEventListener("wheel", this.onWheel);
    this.canvas.removeEventListener("contextmenu", this.onContextMenu);
    this.viewport?.dispose();
    this.viewport = null;
  }
}
