import type { StudioStore } from "../state/store";
import type { SheetTableLayout, SheetViewportLayout } from "../state/types";

const SHEET_W_MM = 420;
const SHEET_H_MM = 297;
const ISO_SCALES = ["auto", "1:10", "1:20", "1:25", "1:50", "1:100", "1:200", "1:500"] as const;

function triggerPdfDownload(buffer: ArrayBuffer, filename: string): void {
  const blob = new Blob([buffer], { type: "application/pdf" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  link.style.display = "none";
  document.body.appendChild(link);
  link.click();
  document.body.removeChild(link);
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export class SheetComposer {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly scaleSelect: HTMLSelectElement;
  private readonly exportPdfBtn: HTMLButtonElement;
  private readonly board: HTMLDivElement;
  private readonly previewEl: HTMLDivElement;
  private readonly overlayEl: HTMLDivElement;
  private readonly statusEl: HTMLSpanElement;
  private readonly inspectorEl: HTMLDivElement;
  private selectedId: string | null = null;
  private previewSeq = 0;
  private lastPreviewSig = "";
  private isDragging = false;

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "sheet-composer";
    section.dataset.testid = "sheet-composer";
    section.setAttribute("aria-label", "Interactive Sheet Composer");
    section.hidden = true;

    const bar = document.createElement("div");
    bar.className = "composer-bar";

    const title = document.createElement("h2");
    title.className = "pane-title";
    title.textContent = "Sheet Composer (A3 · 420 × 297 mm)";

    const controls = document.createElement("div");
    controls.className = "composer-controls";

    const scaleLabel = document.createElement("label");
    scaleLabel.className = "level-label";
    scaleLabel.htmlFor = "sheet-composer-scale";
    scaleLabel.textContent = "Scale";
    this.scaleSelect = document.createElement("select");
    this.scaleSelect.id = "sheet-composer-scale";
    this.scaleSelect.className = "pane-select";
    this.scaleSelect.dataset.testid = "sheet-scale-select";
    this.scaleSelect.setAttribute("aria-label", "ISO 5455 sheet scale");
    for (const sc of ISO_SCALES) {
      const opt = document.createElement("option");
      opt.value = sc;
      opt.textContent = sc === "auto" ? "Auto" : sc;
      this.scaleSelect.appendChild(opt);
    }
    this.scaleSelect.addEventListener("change", () => {
      this.store.setSheetScale(this.scaleSelect.value);
      void this.refreshPreview(true);
    });

    this.exportPdfBtn = document.createElement("button");
    this.exportPdfBtn.type = "button";
    this.exportPdfBtn.className = "pane-btn dialog-primary-btn";
    this.exportPdfBtn.dataset.testid = "export-pdf";
    this.exportPdfBtn.textContent = "Export PDF";
    this.exportPdfBtn.addEventListener("click", () => {
      void this.exportPdf();
    });

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "pane-btn";
    closeBtn.setAttribute("aria-label", "Close Sheet Composer");
    closeBtn.textContent = "Close";
    closeBtn.addEventListener("click", () => {
      this.store.setSheetComposerOpen(false);
    });

    this.statusEl = document.createElement("span");
    this.statusEl.className = "composer-status";
    this.statusEl.setAttribute("aria-live", "polite");
    this.statusEl.textContent = "";

    controls.append(scaleLabel, this.scaleSelect, this.exportPdfBtn, closeBtn);
    bar.append(title, this.statusEl, controls);

    const workspace = document.createElement("div");
    workspace.className = "composer-workspace";

    this.board = document.createElement("div");
    this.board.className = "composer-board";
    this.board.setAttribute("aria-label", "Draggable sheet layout canvas");

    this.previewEl = document.createElement("div");
    this.previewEl.className = "composer-svg-preview";
    this.previewEl.setAttribute("aria-hidden", "true");

    this.overlayEl = document.createElement("div");
    this.overlayEl.className = "composer-items-overlay";

    this.board.append(this.previewEl, this.overlayEl);

    this.inspectorEl = document.createElement("div");
    this.inspectorEl.className = "composer-inspector";
    this.inspectorEl.setAttribute("aria-label", "Selected sheet item coordinates");

    workspace.append(this.board, this.inspectorEl);
    section.append(bar, workspace);
    this.element = section;
  }

  private async refreshPreview(force = false): Promise<void> {
    if (!this.store.isSheetComposerOpen()) return;
    const spec = this.store.buildComposerSheetSpecJson();
    const model = this.store.getModel();
    const sig = `${model.generation()}|${model.hash()}|${this.store.getActivePhaseId() ?? ""}|${this.store.getActiveOptionId() ?? ""}|${spec}`;
    if (!force && sig === this.lastPreviewSig) return;
    this.lastPreviewSig = sig;
    const seq = ++this.previewSeq;
    this.statusEl.textContent = "Rendering preview in worker…";
    try {
      const buf = await this.store.composeSheetAsync(spec, "svg");
      if (seq !== this.previewSeq) return;
      const svgText = new TextDecoder().decode(buf);
      this.previewEl.innerHTML = svgText;
      const svg = this.previewEl.querySelector("svg");
      if (svg) {
        svg.setAttribute("width", "100%");
        svg.setAttribute("height", "100%");
        svg.style.display = "block";
      }
      this.statusEl.textContent = "Preview synced";
    } catch (err) {
      if (seq !== this.previewSeq) return;
      const msg = err instanceof Error ? err.message : String(err);
      this.statusEl.textContent = `Preview error: ${msg}`;
    }
  }

  private async exportPdf(): Promise<void> {
    this.exportPdfBtn.disabled = true;
    this.statusEl.textContent = "Generating PDF in worker…";
    try {
      const spec = this.store.buildComposerSheetSpecJson();
      const layout = this.store.getSheetLayout();
      const buf = await this.store.composeSheetAsync(spec, "pdf");
      triggerPdfDownload(buf, `${layout.sheetId}.pdf`);
      this.statusEl.textContent = `Exported ${layout.sheetId}.pdf (${(buf.byteLength / 1024).toFixed(1)} KB)`;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      this.statusEl.textContent = `PDF export failed: ${msg}`;
    } finally {
      this.exportPdfBtn.disabled = false;
    }
  }

  private renderItemCard(
    item: SheetViewportLayout | SheetTableLayout,
    kind: "viewport" | "table",
  ): HTMLDivElement {
    const card = document.createElement("div");
    card.className = `composer-item composer-${kind}${this.selectedId === item.id ? " is-selected" : ""}`;
    card.dataset.testid = `composer-item-${item.id}`;
    card.tabIndex = 0;
    card.setAttribute("role", "group");
    card.setAttribute(
      "aria-label",
      `${kind === "viewport" ? "Viewport" : "Table"} ${item.title}`,
    );

    const applyRect = (): void => {
      card.style.left = `${(item.x / SHEET_W_MM) * 100}%`;
      card.style.top = `${((SHEET_H_MM - item.y - item.h) / SHEET_H_MM) * 100}%`;
      card.style.width = `${(item.w / SHEET_W_MM) * 100}%`;
      card.style.height = `${(item.h / SHEET_H_MM) * 100}%`;
    };
    applyRect();

    const label = document.createElement("span");
    label.className = "composer-item-label";
    label.textContent =
      kind === "viewport"
        ? `${item.title} (${(item as SheetViewportLayout).scale})`
        : item.title;

    const handle = document.createElement("button");
    handle.type = "button";
    handle.className = "composer-resize-handle";
    handle.dataset.testid = `composer-resize-${item.id}`;
    handle.setAttribute("aria-label", `Resize ${item.title}`);

    card.append(label, handle);

    const updateLayout = (x: number, y: number, w: number, h: number): void => {
      if (kind === "viewport") {
        this.store.updateSheetViewport(item.id, { x, y, w, h });
      } else {
        this.store.updateSheetTable(item.id, { x, y, w, h });
      }
    };

    card.addEventListener("pointerdown", (ev) => {
      if (ev.target === handle || ev.button !== 0) return;
      ev.preventDefault();
      this.selectedId = item.id;
      this.isDragging = true;
      const rect = this.board.getBoundingClientRect();
      const startX = ev.clientX;
      const startY = ev.clientY;
      const origX = item.x;
      const origY = item.y;
      const onMove = (m: PointerEvent): void => {
        const dxMm = ((m.clientX - startX) / Math.max(1, rect.width)) * SHEET_W_MM;
        const dyMm = -((m.clientY - startY) / Math.max(1, rect.height)) * SHEET_H_MM;
        updateLayout(origX + dxMm, origY + dyMm, item.w, item.h);
      };
      const onUp = (): void => {
        this.isDragging = false;
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onUp);
        void this.refreshPreview(true);
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onUp);
    });

    handle.addEventListener("pointerdown", (ev) => {
      if (ev.button !== 0) return;
      ev.preventDefault();
      ev.stopPropagation();
      this.selectedId = item.id;
      this.isDragging = true;
      const rect = this.board.getBoundingClientRect();
      const startX = ev.clientX;
      const startY = ev.clientY;
      const origW = item.w;
      const origH = item.h;
      const origY = item.y;
      const onMove = (m: PointerEvent): void => {
        const dxMm = ((m.clientX - startX) / Math.max(1, rect.width)) * SHEET_W_MM;
        const dyMm = ((m.clientY - startY) / Math.max(1, rect.height)) * SHEET_H_MM;
        const nextW = Math.max(40, origW + dxMm);
        const nextH = Math.max(30, origH + dyMm);
        updateLayout(item.x, origY - (nextH - origH), nextW, nextH);
      };
      const onUp = (): void => {
        this.isDragging = false;
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onUp);
        void this.refreshPreview(true);
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onUp);
    });

    card.addEventListener("keydown", (ev) => {
      const step = ev.shiftKey ? 10 : 2;
      if (ev.key === "ArrowLeft") {
        ev.preventDefault();
        updateLayout(item.x - step, item.y, item.w, item.h);
      } else if (ev.key === "ArrowRight") {
        ev.preventDefault();
        updateLayout(item.x + step, item.y, item.w, item.h);
      } else if (ev.key === "ArrowUp") {
        ev.preventDefault();
        updateLayout(item.x, item.y + step, item.w, item.h);
      } else if (ev.key === "ArrowDown") {
        ev.preventDefault();
        updateLayout(item.x, item.y - step, item.w, item.h);
      }
    });

    return card;
  }

  private renderInspector(): void {
    const layout = this.store.getSheetLayout();
    const vp = layout.viewports.find((v) => v.id === this.selectedId);
    const tbl = layout.tables.find((t) => t.id === this.selectedId);
    const item = vp ?? tbl ?? layout.viewports[0] ?? layout.tables[0];
    this.inspectorEl.replaceChildren();
    if (!item) return;
    const isVp = layout.viewports.some((v) => v.id === item.id);

    const heading = document.createElement("h3");
    heading.className = "trade-subheading";
    heading.textContent = `${item.title} (mm)`;
    this.inspectorEl.appendChild(heading);

    const row = document.createElement("div");
    row.className = "composer-coord-grid";
    for (const [key, label] of [
      ["x", "X"],
      ["y", "Y"],
      ["w", "W"],
      ["h", "H"],
    ] as const) {
      const lbl = document.createElement("label");
      lbl.className = "composer-coord-field";
      const sp = document.createElement("span");
      sp.textContent = label;
      const inp = document.createElement("input");
      inp.type = "number";
      inp.value = String(item[key]);
      inp.setAttribute("aria-label", `${item.title} ${label} (mm)`);
      inp.addEventListener("change", () => {
        const val = Number.parseFloat(inp.value);
        if (!Number.isFinite(val)) return;
        if (isVp) {
          this.store.updateSheetViewport(item.id, { [key]: val });
        } else {
          this.store.updateSheetTable(item.id, { [key]: val });
        }
        void this.refreshPreview(true);
      });
      lbl.append(sp, inp);
      row.appendChild(lbl);
    }
    this.inspectorEl.appendChild(row);
  }

  sync(): void {
    const open = this.store.isSheetComposerOpen();
    this.element.hidden = !open;
    if (!open) return;

    const layout = this.store.getSheetLayout();
    if (this.scaleSelect.value !== layout.scale) {
      this.scaleSelect.value = layout.scale;
    }

    this.overlayEl.replaceChildren();
    for (const vp of layout.viewports) {
      this.overlayEl.appendChild(this.renderItemCard(vp, "viewport"));
    }
    for (const tbl of layout.tables) {
      this.overlayEl.appendChild(this.renderItemCard(tbl, "table"));
    }
    this.renderInspector();

    if (!this.isDragging) {
      void this.refreshPreview(false);
    }
  }
}
