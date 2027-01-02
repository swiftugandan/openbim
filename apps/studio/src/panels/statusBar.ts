import type { StudioStore } from "../state/store";
import type { Point2 } from "../state/types";
import { formatCoords } from "../state/units";
import { getToolDef } from "../tools";

export class StatusBarPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly backendEl: HTMLSpanElement;
  private readonly fpsEl: HTMLSpanElement;
  private readonly tierEl: HTMLSpanElement;
  private readonly workerEl: HTMLSpanElement;
  private readonly p95El: HTMLSpanElement;
  private readonly countEl: HTMLSpanElement;
  private readonly hintEl: HTMLSpanElement;
  private readonly cursorEl: HTMLSpanElement;
  private readonly errorEl: HTMLSpanElement;
  private readonly measureInput: HTMLInputElement;

  private backend = "init";
  private fps = 0;
  private rafId = 0;
  private frames = 0;
  private windowStart = 0;
  private disposed = false;
  private lastCursor: Point2 | null = null;

  constructor(
    store: StudioStore,
    measureHandlers?: {
      onInput: (text: string) => void;
      onSubmit: () => void;
      onCancel: () => void;
    },
  ) {
    this.store = store;

    const footer = document.createElement("footer");
    footer.className = "status-bar";
    footer.dataset.testid = "status-bar";
    footer.setAttribute("aria-label", "Status bar");

    const left = document.createElement("div");
    left.className = "status-group";

    const backendWrap = document.createElement("span");
    backendWrap.className = "status-pill";
    const dot = document.createElement("span");
    dot.className = "status-dot";
    dot.setAttribute("aria-hidden", "true");
    this.backendEl = document.createElement("span");
    this.backendEl.textContent = "initializing";
    backendWrap.append(dot, this.backendEl);

    this.fpsEl = document.createElement("span");
    this.fpsEl.className = "status-metric";
    this.fpsEl.textContent = "-- fps";

    this.tierEl = document.createElement("span");
    this.tierEl.className = "status-metric status-tier";
    this.tierEl.textContent = "realistic";

    this.workerEl = document.createElement("span");
    this.workerEl.className = "status-metric";
    this.workerEl.dataset.testid = "worker-status";
    this.workerEl.textContent = "worker: idle";

    this.p95El = document.createElement("span");
    this.p95El.className = "status-metric";
    this.p95El.hidden = true;

    this.countEl = document.createElement("span");
    this.countEl.className = "status-metric status-count";
    this.countEl.textContent = "0 elements";

    left.append(backendWrap, this.fpsEl, this.tierEl, this.workerEl, this.p95El, this.countEl);

    this.hintEl = document.createElement("span");
    this.hintEl.className = "status-hint";

    this.errorEl = document.createElement("span");
    this.errorEl.className = "status-error";
    this.errorEl.setAttribute("role", "alert");
    this.errorEl.hidden = true;

    const right = document.createElement("div");
    right.className = "status-group status-right";

    const measureWrap = document.createElement("div");
    measureWrap.className = "measurements-wrap";
    const measureLabel = document.createElement("label");
    measureLabel.className = "measurements-label";
    measureLabel.htmlFor = "studio-measurements";
    measureLabel.textContent = "Measure";
    this.measureInput = document.createElement("input");
    this.measureInput.id = "studio-measurements";
    this.measureInput.type = "text";
    this.measureInput.className = "measurements-input";
    this.measureInput.dataset.testid = "measurements";
    this.measureInput.setAttribute("aria-label", "Measurements");
    this.measureInput.placeholder = "mm";
    this.measureInput.autocomplete = "off";
    this.measureInput.spellcheck = false;
    this.measureInput.addEventListener("input", () => {
      measureHandlers?.onInput(this.measureInput.value);
    });
    this.measureInput.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        measureHandlers?.onSubmit();
        this.measureInput.blur();
      } else if (ev.key === "Escape") {
        ev.preventDefault();
        this.measureInput.blur();
        measureHandlers?.onCancel();
      }
    });
    measureWrap.append(measureLabel, this.measureInput);

    this.cursorEl = document.createElement("span");
    this.cursorEl.className = "status-coords";
    this.cursorEl.textContent = "x 0 mm  y 0 mm";

    right.append(measureWrap, this.cursorEl);

    footer.append(left, this.hintEl, this.errorEl, right);
    this.element = footer;
  }

  setMeasurements(text: string): void {
    if (this.measureInput.value !== text) {
      this.measureInput.value = text;
    }
  }

  setBackend(backend: string): void {
    this.backend = backend;
    this.backendEl.textContent = backend;
    this.startFpsLoop();
  }

  setBenchP95(p95Ms: number | null): void {
    if (p95Ms === null) {
      this.p95El.hidden = true;
      this.p95El.textContent = "";
      return;
    }
    this.p95El.hidden = false;
    this.p95El.textContent = `p95 ${p95Ms.toFixed(2)} ms`;
  }

  setCursor(point: Point2 | null): void {
    this.lastCursor = point;
    if (!point) {
      this.cursorEl.textContent = "x —  y —";
      return;
    }
    this.cursorEl.textContent = formatCoords(point.x, point.y, this.store.getDisplayUnits());
  }

  sync(): void {
    const count = this.store.getElementCount();
    this.countEl.textContent = `${count} element${count === 1 ? "" : "s"}`;
    this.tierEl.textContent = this.store.getRenderStyle();
    this.workerEl.textContent = `worker: ${this.store.getWorkerStatus()}`;
    this.measureInput.placeholder = this.store.getDisplayUnits();
    if (this.lastCursor) {
      this.cursorEl.textContent = formatCoords(
        this.lastCursor.x,
        this.lastCursor.y,
        this.store.getDisplayUnits(),
      );
    }

    const def = getToolDef(this.store.getActiveTool());
    this.hintEl.textContent = def.hint;

    const err = this.store.getLastError();
    if (err) {
      this.errorEl.hidden = false;
      this.errorEl.textContent = err;
    } else {
      this.errorEl.hidden = true;
      this.errorEl.textContent = "";
    }

    if (this.backend !== "init") {
      this.backendEl.textContent = this.backend;
    }
  }

  private startFpsLoop(): void {
    if (this.rafId !== 0 || this.disposed) return;
    this.windowStart = performance.now();
    this.frames = 0;

    const tick = (now: number): void => {
      if (this.disposed) return;
      this.frames++;
      const elapsed = now - this.windowStart;
      // Report an early initial reading quickly, then smooth over ~400 ms windows.
      if ((this.fps === 0 && elapsed >= 120) || elapsed >= 400) {
        this.fps = Math.max(1, Math.round((this.frames * 1000) / Math.max(1, elapsed)));
        this.fpsEl.textContent = `${this.fps} fps`;
        this.windowStart = now;
        this.frames = 0;
      }
      this.rafId = requestAnimationFrame(tick);
    };
    this.rafId = requestAnimationFrame(tick);
  }

  dispose(): void {
    this.disposed = true;
    if (this.rafId !== 0) {
      cancelAnimationFrame(this.rafId);
      this.rafId = 0;
    }
  }
}
