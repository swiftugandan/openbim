import type { StudioStore } from "../state/store";
import { asNum } from "../state/types";
import { TOOL_DEFS } from "../tools";
import { PresencePanel } from "./presencePanel";

function toolIconSvg(id: string): string {
  switch (id) {
    case "select":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M5 3l10 7.2-4.6.9L13 16.2l-2 .9-2.6-5.1L5 15V3z" fill="currentColor"/></svg>';
    case "wall":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3 6h14v8H3V6zm0 4h14M8 6v4M13 10v4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/></svg>';
    case "slab":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3 10l7-4 7 4-7 4-7-4zm0 0v3l7 4 7-4v-3" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/></svg>';
    case "door":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M4 16V4h9v12M4 16h12M10 10.5h.01" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>';
    case "furniture":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M4 10V7.5A2 2 0 016 5.5h8a2 2 0 012 2V10M2.5 10h15v4.5h-15V10zM4.5 14.5v2M15.5 14.5v2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>';
    case "line":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M4 16L16 4" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><circle cx="4" cy="16" r="1.6" fill="currentColor"/><circle cx="16" cy="4" r="1.6" fill="currentColor"/></svg>';
    case "rect":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><rect x="3.5" y="4.5" width="13" height="11" rx="0.8" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>';
    case "circle":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="6.5" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>';
    case "arc":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M4 14A7.5 7.5 0 0116 14" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><circle cx="4" cy="14" r="1.4" fill="currentColor"/><circle cx="16" cy="14" r="1.4" fill="currentColor"/></svg>';
    case "pushpull":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3 13l7-4 7 4-7 4-7-4z" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/><path d="M10 11V3m0 0l-3 3m3-3l3 3" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>';
    case "move":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M10 2.5v15M2.5 10h15M10 2.5l-2 2.2m2-2.2l2 2.2M10 17.5l-2-2.2m2 2.2l2-2.2M2.5 10l2.2-2m-2.2 2l2.2 2M17.5 10l-2.2-2m2.2 2l-2.2 2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>';
    case "rotate":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M15.8 8.5A6.2 6.2 0 104 12.2" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><path d="M13 8.5h3V5.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/><circle cx="10" cy="10" r="1.4" fill="currentColor"/></svg>';
    case "scale":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><rect x="3.5" y="9.5" width="7" height="7" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M3.5 9.5V3.5h13v13h-6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-dasharray="2 1.8"/><path d="M11 9l4.5-4.5m0 0h-3.2m3.2 0v3.2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>';
    case "offset":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><rect x="3" y="3" width="14" height="14" rx="1" fill="none" stroke="currentColor" stroke-width="1.5"/><rect x="6.5" y="6.5" width="7" height="7" rx="0.6" fill="none" stroke="currentColor" stroke-width="1.4"/></svg>';
    case "followme":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M4 15.5V7h11.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/><circle cx="4" cy="15.5" r="2" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M13.2 4.8L16 7l-2.8 2.2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>';
    case "tape":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><rect x="3" y="7" width="14" height="6" rx="1" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M6 7v2.8M9 7v2M12 7v2.8M15 7v2" stroke="currentColor" stroke-width="1.3"/></svg>';
    case "eraser":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M8.5 16H16M5.5 14.5l-2.2-2.2a1.4 1.4 0 010-2L11 2.8a1.4 1.4 0 012 0l3.7 3.7a1.4 1.4 0 010 2L9.5 15.7a1.4 1.4 0 01-2 0z" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>';
    case "paint":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M4.5 10.5L10 5l5 5-5.5 5.5a1.4 1.4 0 01-2 0l-3-3a1.4 1.4 0 010-2zM10 5L8 3M15.5 12c0 1.3 1.5 2 1.5 3a1.5 1.5 0 01-3 0c0-1 1.5-1.7 1.5-3z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>';
    case "orbit":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><ellipse cx="10" cy="10" rx="7" ry="3.6" fill="none" stroke="currentColor" stroke-width="1.4"/><ellipse cx="10" cy="10" rx="3.6" ry="7" fill="none" stroke="currentColor" stroke-width="1.4"/></svg>';
    case "pan":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M10 2.5v15M2.5 10h15M10 2.5L7.8 4.7M10 2.5l2.2 2.2M10 17.5l-2.2-2.2M10 17.5l2.2-2.2M2.5 10l2.2-2.2M2.5 10l2.2 2.2M17.5 10l-2.2-2.2M17.5 10l-2.2 2.2" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>';
    case "section-box":
      return '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M10 2.5L16.5 6v8L10 17.5 3.5 14V6L10 2.5zM3.5 6L10 9.5 16.5 6M10 9.5v8" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/><path d="M2.5 10h15" stroke="currentColor" stroke-width="1.4" stroke-dasharray="2 2"/></svg>';
    default:
      return "";
  }
}

export class ToolbarPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly toolButtons = new Map<string, HTMLButtonElement>();
  private readonly makeComponentBtn: HTMLButtonElement;
  private readonly zoomExtentsBtn: HTMLButtonElement;
  private readonly undoBtn: HTMLButtonElement;
  private readonly redoBtn: HTMLButtonElement;
  private readonly levelSelect: HTMLSelectElement;
  private readonly presencePanel: PresencePanel;

  constructor(store: StudioStore, onZoomExtents: () => void, onMakeComponent: () => void) {
    this.store = store;

    const header = document.createElement("header");
    header.className = "studio-header";

    const brand = document.createElement("div");
    brand.className = "brand";
    brand.innerHTML =
      '<span class="brand-mark" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M12 3l8.5 4.8v8.4L12 21l-8.5-4.8V7.8L12 3z" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linejoin="round"/><path d="M3.5 7.8L12 12.6l8.5-4.8M12 12.6V21" fill="none" stroke="currentColor" stroke-width="1.6"/></svg></span><h1 class="brand-title">OpenBIM Studio</h1>';
    header.appendChild(brand);

    const toolbar = document.createElement("div");
    toolbar.className = "toolbar-group";
    toolbar.setAttribute("role", "toolbar");
    toolbar.setAttribute("aria-label", "Modelling tools");

    for (const def of TOOL_DEFS) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "tool-btn";
      btn.dataset.testid = def.testId;
      btn.setAttribute("aria-pressed", "false");
      if (def.shortcut) {
        btn.setAttribute("aria-keyshortcuts", def.shortcut);
      }
      btn.title = def.shortcut ? `${def.label} (${def.shortcut})` : def.label;
      btn.innerHTML = `${toolIconSvg(def.id)}<span class="tool-label">${def.label}</span>${
        def.shortcut ? `<kbd class="tool-kbd" aria-hidden="true">${def.shortcut}</kbd>` : ""
      }`;
      btn.addEventListener("click", () => {
        this.store.setTool(def.id);
      });
      toolbar.appendChild(btn);
      this.toolButtons.set(def.id, btn);
    }

    this.makeComponentBtn = document.createElement("button");
    this.makeComponentBtn.type = "button";
    this.makeComponentBtn.className = "tool-btn";
    this.makeComponentBtn.dataset.testid = "make-component";
    this.makeComponentBtn.setAttribute("aria-label", "Make component from selection");
    this.makeComponentBtn.title = "Make Component from selected Shape";
    this.makeComponentBtn.disabled = true;
    this.makeComponentBtn.innerHTML =
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M10 2.5L16.5 6v8L10 17.5 3.5 14V6L10 2.5z" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/><path d="M10 7v6M7 10h6" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg><span class="tool-label">Component</span>';
    this.makeComponentBtn.addEventListener("click", onMakeComponent);
    toolbar.appendChild(this.makeComponentBtn);

    this.zoomExtentsBtn = document.createElement("button");
    this.zoomExtentsBtn.type = "button";
    this.zoomExtentsBtn.className = "tool-btn";
    this.zoomExtentsBtn.dataset.testid = "zoom-extents";
    this.zoomExtentsBtn.setAttribute("aria-label", "Zoom extents");
    this.zoomExtentsBtn.setAttribute("aria-keyshortcuts", "Shift+Z");
    this.zoomExtentsBtn.title = "Zoom Extents (Shift+Z)";
    this.zoomExtentsBtn.innerHTML =
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3 7.5V3h4.5M12.5 3H17v4.5M17 12.5V17h-4.5M7.5 17H3v-4.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/><rect x="7" y="7" width="6" height="6" fill="none" stroke="currentColor" stroke-width="1.4"/></svg><span class="tool-label">Zoom Extents</span>';
    this.zoomExtentsBtn.addEventListener("click", onZoomExtents);
    toolbar.appendChild(this.zoomExtentsBtn);

    header.appendChild(toolbar);

    const actions = document.createElement("div");
    actions.className = "header-actions";

    this.presencePanel = new PresencePanel(store);
    actions.appendChild(this.presencePanel.element);

    const historyBtns = document.createElement("div");
    historyBtns.className = "history-controls";
    historyBtns.setAttribute("role", "group");
    historyBtns.setAttribute("aria-label", "Undo and redo");

    this.undoBtn = document.createElement("button");
    this.undoBtn.type = "button";
    this.undoBtn.className = "icon-btn";
    this.undoBtn.dataset.testid = "undo";
    this.undoBtn.setAttribute("aria-label", "Undo");
    this.undoBtn.setAttribute("aria-keyshortcuts", "Control+Z Meta+Z");
    this.undoBtn.title = "Undo (Ctrl/Cmd+Z)";
    this.undoBtn.innerHTML =
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M8 5L3.5 9.5 8 14M4 9.5h8.5a4 4 0 010 8H10" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg><span class="btn-text">Undo</span>';
    this.undoBtn.addEventListener("click", () => this.store.undo());

    this.redoBtn = document.createElement("button");
    this.redoBtn.type = "button";
    this.redoBtn.className = "icon-btn";
    this.redoBtn.dataset.testid = "redo";
    this.redoBtn.setAttribute("aria-label", "Redo");
    this.redoBtn.setAttribute("aria-keyshortcuts", "Control+Shift+Z Meta+Shift+Z");
    this.redoBtn.title = "Redo (Ctrl/Cmd+Shift+Z)";
    this.redoBtn.innerHTML =
      '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M12 5l4.5 4.5L12 14M16 9.5H7.5a4 4 0 000 8H10" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg><span class="btn-text">Redo</span>';
    this.redoBtn.addEventListener("click", () => this.store.redo());

    historyBtns.append(this.undoBtn, this.redoBtn);
    actions.appendChild(historyBtns);

    const levelWrap = document.createElement("div");
    levelWrap.className = "level-control";

    const levelLabel = document.createElement("label");
    levelLabel.className = "level-label";
    levelLabel.htmlFor = "studio-level-picker";
    levelLabel.textContent = "Level";

    this.levelSelect = document.createElement("select");
    this.levelSelect.id = "studio-level-picker";
    this.levelSelect.className = "level-select";
    this.levelSelect.dataset.testid = "level-picker";
    this.levelSelect.setAttribute("aria-label", "Active level");
    this.levelSelect.addEventListener("change", () => {
      this.store.setActiveLevel(this.levelSelect.value);
    });

    const addLevelBtn = document.createElement("button");
    addLevelBtn.type = "button";
    addLevelBtn.className = "icon-btn level-add-btn";
    addLevelBtn.setAttribute("aria-label", "Add level");
    addLevelBtn.title = "Add level (+3.0 m)";
    addLevelBtn.textContent = "+";
    addLevelBtn.addEventListener("click", () => {
      this.store.addLevel();
    });

    levelWrap.append(levelLabel, this.levelSelect, addLevelBtn);
    actions.appendChild(levelWrap);

    header.appendChild(actions);
    this.element = header;
  }

  sync(): void {
    const activeTool = this.store.getActiveTool();
    const sectionActive = this.store.isSectionBoxEnabled();

    for (const def of TOOL_DEFS) {
      const btn = this.toolButtons.get(def.id);
      if (!btn) continue;
      const pressed = def.id === "section-box" ? sectionActive : activeTool === def.id;
      btn.setAttribute("aria-pressed", pressed ? "true" : "false");
      btn.classList.toggle("is-active", pressed);
    }

    this.makeComponentBtn.disabled = this.store.getSelectedEntity()?.kind !== "Shape";
    this.presencePanel.sync();
    this.undoBtn.disabled = !this.store.canUndo();
    this.redoBtn.disabled = !this.store.canRedo();

    const levels = this.store.getLevels();
    const activeLevelId = this.store.getActiveLevelId();
    const currentKey = Array.from(this.levelSelect.options)
      .map((o) => `${o.value}:${o.textContent}`)
      .join("|");
    const desiredKey = levels
      .map((l) => `${l.id}:${l.id} · ${asNum(l.props.elevation).toFixed(2)} m`)
      .join("|");

    if (currentKey !== desiredKey) {
      this.levelSelect.innerHTML = "";
      for (const lvl of levels) {
        const opt = document.createElement("option");
        opt.value = lvl.id;
        opt.textContent = `${lvl.id} · ${asNum(lvl.props.elevation).toFixed(2)} m`;
        this.levelSelect.appendChild(opt);
      }
    }
    this.levelSelect.value = activeLevelId;
  }
}
