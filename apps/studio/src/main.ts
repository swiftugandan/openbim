import initWasm, { Model } from "bim-wasm";
import { AuthDialog } from "./panels/authDialog";
import { CarbonPanel } from "./panels/carbonPanel";
import { CatalogPanel } from "./panels/catalogPanel";
import { DiagnosticsPanel } from "./panels/diagnosticsPanel";
import { EnergyPanel } from "./panels/energyPanel";
import { HistoryPanel } from "./panels/historyPanel";
import { IssuesPanel } from "./panels/issuesPanel";
import { MepPanel } from "./panels/mepPanel";
import { PropsPanel } from "./panels/propsPanel";
import { ScenesPanel } from "./panels/scenesPanel";
import { Schedule4DPanel } from "./panels/schedule4dPanel";
import { SchedulesPanel } from "./panels/schedulesPanel";
import { SheetComposer } from "./panels/sheetComposer";
import { StatusBarPanel } from "./panels/statusBar";
import { StructPanel } from "./panels/structPanel";
import { ToolbarPanel } from "./panels/toolbar";
import { ValidatePanel } from "./panels/validatePanel";
import { VisibilityPanel } from "./panels/visibilityPanel";
import { StudioStore } from "./state/store";
import {
  type ElevationDir,
  type ExportFormat,
  type InspectorTabId,
  type SheetId,
  type SyncAuthConfig,
  type View2DSelection,
  asText,
} from "./state/types";
import { formatLength } from "./state/units";
import { SyncClient } from "./sync/client";
import { Sheet2DController } from "./views/sheet2d";
import { Viewport3DController } from "./views/viewport3d";
import "./styles.css";

function triggerDownload(blob: Blob, filename: string): void {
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

function encodeView2DValue(sel: View2DSelection): string {
  if (sel.kind === "plan") return `plan:${sel.levelId}`;
  if (sel.kind === "elevation") return `elevation:${sel.dir}`;
  if (sel.kind === "section") return `section:${sel.markerId}`;
  if (sel.kind === "detail") return `detail:${sel.markerId}`;
  return `sheet:${sel.sheetId}`;
}

function decodeView2DValue(raw: string): View2DSelection | null {
  if (raw.startsWith("plan:")) return { kind: "plan", levelId: raw.slice(5) };
  if (raw.startsWith("elevation:")) {
    const dir = raw.slice(10) as ElevationDir;
    if (dir === "n" || dir === "s" || dir === "e" || dir === "w") {
      return { kind: "elevation", dir };
    }
  }
  if (raw.startsWith("section:")) return { kind: "section", markerId: raw.slice(8) };
  if (raw.startsWith("detail:")) return { kind: "detail", markerId: raw.slice(7) };
  if (raw.startsWith("sheet:")) {
    const sheetId = raw.slice(6) as SheetId;
    if (sheetId === "A101" || sheetId === "A201") {
      return { kind: "sheet", sheetId };
    }
  }
  return null;
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return (
    tag === "INPUT" ||
    tag === "TEXTAREA" ||
    tag === "SELECT" ||
    target.isContentEditable
  );
}

async function bootstrap(): Promise<void> {
  const root = document.getElementById("app");
  if (!root) {
    throw new Error("Missing #app container");
  }

  const params = new URLSearchParams(window.location.search);
  const syncUrl = params.get("sync");
  const benchMode = params.get("bench") === "1";

  await initWasm();
  const store = new StudioStore(Model, {
    persist: !benchMode && !syncUrl,
    deferSeed: Boolean(syncUrl),
  });
  await store.init();

  const shell = document.createElement("div");
  shell.className = "studio-shell";

  let viewport3D!: Viewport3DController;
  const doZoomExtents = (): void => {
    viewport3D.zoomExtents(store.getModelBounds(), store.getShapeExtentsPoints());
  };
  const doMakeComponent = (): void => {
    store.makeComponentFromSelection();
  };

  const toolbar = new ToolbarPanel(store, doZoomExtents, doMakeComponent);
  const propsPanel = new PropsPanel(store);
  const visibilityPanel = new VisibilityPanel(store);
  const schedulesPanel = new SchedulesPanel(store);
  const structPanel = new StructPanel(store);
  const mepPanel = new MepPanel(store);
  const energyPanel = new EnergyPanel(store);
  const carbonPanel = new CarbonPanel(store);
  const schedule4DPanel = new Schedule4DPanel(store);
  const diagnosticsPanel = new DiagnosticsPanel(store);
  const sheetComposer = new SheetComposer(store);
  const catalogPanel = new CatalogPanel(store);

  let syncClient: SyncClient | null = null;
  const connectSync = (cfg: SyncAuthConfig): void => {
    syncClient?.dispose();
    syncClient = new SyncClient(cfg, store, benchMode);
    syncClient.start();
  };
  const disconnectSync = (): void => {
    syncClient?.dispose();
    syncClient = null;
    store.setSyncStatus("off");
    store.setAuthError(null);
    store.setCheckpointResetNotice(null);
  };
  store.setOnBranchSwitchRequested((branch) => {
    const cfg = store.getSyncConfig();
    if (!cfg) return;
    connectSync({ ...cfg, branch });
  });
  const authDialog = new AuthDialog(store, {
    onConnect: (cfg) => {
      connectSync(cfg);
    },
    onDisconnect: () => {
      disconnectSync();
    },
  });
  const scenesPanel = new ScenesPanel(store, {
    onSaveScene: () => {
      const cam = viewport3D.getCamera();
      const roundCam = (n: number) => Math.round(n * 1e6) / 1e6;
      store.createScene({
        eye: [roundCam(cam.eye[0]), roundCam(cam.eye[1]), roundCam(cam.eye[2])],
        target: [roundCam(cam.target[0]), roundCam(cam.target[1]), roundCam(cam.target[2])],
        fov: roundCam(cam.fov),
      });
    },
    onRestoreScene: (cam) => {
      viewport3D.setCamera(cam.eye, cam.target, cam.fov);
    },
  });
  const issuesPanel = new IssuesPanel(store);
  const validatePanel = new ValidatePanel(store);
  const historyPanel = new HistoryPanel(store);
  const statusBar = new StatusBarPanel(store, {
    onInput: (text) => viewport3D.setMeasurementsText(text),
    onSubmit: () => viewport3D.submitMeasurements(),
    onCancel: () => {
      viewport3D.cancelActiveTool();
      if (store.getActiveTool() !== "select") store.setTool("select");
      store.clearError();
    },
  });

  const workspace = document.createElement("main");
  workspace.className = "studio-workspace";

  // ------------------------------------------------------------------ 3D Viewport pane
  const pane3D = document.createElement("section");
  pane3D.className = "view-pane";
  pane3D.setAttribute("aria-label", "3D viewport");

  const bar3D = document.createElement("div");
  bar3D.className = "pane-bar";
  const title3DGroup = document.createElement("div");
  title3DGroup.className = "pane-title-group";
  const title3D = document.createElement("h2");
  title3D.className = "pane-title";
  title3D.textContent = "3D View";
  const inferenceTip = document.createElement("span");
  inferenceTip.className = "inference-tip";
  inferenceTip.dataset.testid = "inference-tip";
  inferenceTip.setAttribute("aria-live", "polite");
  inferenceTip.textContent = "";
  title3DGroup.append(title3D, inferenceTip);

  const actions3D = document.createElement("div");
  actions3D.className = "pane-actions";
  const fitBtn = document.createElement("button");
  fitBtn.type = "button";
  fitBtn.className = "pane-btn";
  fitBtn.setAttribute("aria-label", "Fit 3D view to model");
  fitBtn.textContent = "Fit";
  actions3D.appendChild(fitBtn);
  bar3D.append(title3DGroup, actions3D);

  const host3D = document.createElement("div");
  host3D.className = "canvas-host";
  const canvas3D = document.createElement("canvas");
  canvas3D.className = "viewport-canvas";
  canvas3D.dataset.testid = "viewport-3d";
  canvas3D.tabIndex = 0;
  canvas3D.setAttribute("role", "img");
  canvas3D.setAttribute("aria-label", "3D model viewport");

  const overlay3D = document.createElement("canvas");
  overlay3D.className = "viewport-overlay";
  overlay3D.setAttribute("aria-hidden", "true");

  host3D.append(canvas3D, overlay3D);
  pane3D.append(bar3D, host3D);

  // ------------------------------------------------------------------ 2D Plan / Sheet pane
  const pane2D = document.createElement("section");
  pane2D.className = "view-pane";
  pane2D.setAttribute("aria-label", "2D plan and sheet view");

  const bar2D = document.createElement("div");
  bar2D.className = "pane-bar";
  const title2DGroup = document.createElement("div");
  title2DGroup.className = "pane-title-group";
  const title2D = document.createElement("h2");
  title2D.className = "pane-title";
  title2D.textContent = "2D Plan";
  const cutBadge = document.createElement("span");
  cutBadge.className = "pane-badge";
  cutBadge.textContent = `Cut ${formatLength(store.getCutHeight(), store.getDisplayUnits())}`;
  title2DGroup.append(title2D, cutBadge);

  const actions2D = document.createElement("div");
  actions2D.className = "pane-actions";

  const view2DPicker = document.createElement("select");
  view2DPicker.className = "pane-select";
  view2DPicker.dataset.testid = "view-2d-picker";
  view2DPicker.setAttribute("aria-label", "2D view");
  view2DPicker.title = "Switch 2D view";
  view2DPicker.addEventListener("change", () => {
    const parsed = decodeView2DValue(view2DPicker.value);
    if (parsed) {
      store.setView2DSelection(parsed);
    }
  });

  const exportMenu = document.createElement("select");
  exportMenu.className = "pane-select export-select";
  exportMenu.dataset.testid = "export-menu";
  exportMenu.setAttribute("aria-label", "Export model or drawing");
  exportMenu.title = "Export SVG, PDF, DXF, IFC4, or GLB";
  const exportPlaceholder = document.createElement("option");
  exportPlaceholder.value = "";
  exportPlaceholder.textContent = "Export…";
  exportMenu.appendChild(exportPlaceholder);
  for (const [val, label] of [
    ["svg", "SVG"],
    ["pdf", "PDF"],
    ["dxf", "DXF"],
    ["ifc", "IFC4X3_ADD2"],
    ["glb", "GLB"],
    ["gbxml", "gbXML"],
  ] as const) {
    const opt = document.createElement("option");
    opt.value = val;
    opt.textContent = label;
    exportMenu.appendChild(opt);
  }
  const runClientExport = async (fmt: ExportFormat): Promise<void> => {
    const sel = store.getView2DSelection();
    const stem =
      sel.kind === "sheet"
        ? sel.sheetId
        : sel.kind === "elevation"
          ? `elevation-${sel.dir}`
          : sel.kind === "section"
            ? `section-${sel.markerId}`
            : sel.kind === "detail"
              ? `detail-${sel.markerId}`
              : `plan-${sel.levelId}`;
    try {
      if (fmt === "svg") {
        const buf =
          sel.kind === "sheet"
            ? await store.composeSheetAsync(store.buildSheetSpecJson(sel.sheetId), "svg")
            : await store.exportViewAsync(store.buildView2DSpecString(sel), "svg");
        triggerDownload(new Blob([buf], { type: "image/svg+xml" }), `${stem}.svg`);
      } else if (fmt === "dxf") {
        const buf =
          sel.kind === "sheet"
            ? await store.composeSheetAsync(store.buildSheetSpecJson(sel.sheetId), "dxf")
            : await store.exportViewAsync(store.buildView2DSpecString(sel), "dxf");
        triggerDownload(new Blob([buf], { type: "application/dxf" }), `${stem}.dxf`);
      } else if (fmt === "pdf") {
        const buf =
          sel.kind === "sheet"
            ? await store.composeSheetAsync(store.buildSheetSpecJson(sel.sheetId), "pdf")
            : await store.exportViewAsync(store.buildView2DSpecString(sel), "pdf");
        triggerDownload(new Blob([buf], { type: "application/pdf" }), `${stem}.pdf`);
      } else if (fmt === "ifc") {
        const buf = await store.exportModelAsync("IFC4X3_ADD2");
        triggerDownload(new Blob([buf], { type: "application/x-step" }), "model.ifc");
      } else if (fmt === "glb") {
        const buf = await store.exportModelAsync("glb");
        triggerDownload(new Blob([buf], { type: "model/gltf-binary" }), "model.glb");
      } else if (fmt === "gbxml") {
        const buf = await store.exportModelAsync("gbxml");
        triggerDownload(new Blob([buf], { type: "application/xml" }), "model.xml");
      }
      store.clearError();
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      store.setLastError(`Export ${fmt} failed: ${msg}`);
    }
  };
  exportMenu.addEventListener("change", () => {
    const val = exportMenu.value as ExportFormat | "";
    exportMenu.value = "";
    if (!val) return;
    void runClientExport(val);
  });

  const composerToggleBtn = document.createElement("button");
  composerToggleBtn.type = "button";
  composerToggleBtn.className = "pane-btn";
  composerToggleBtn.dataset.testid = "toggle-sheet-composer";
  composerToggleBtn.setAttribute("aria-label", "Toggle Sheet Composer");
  composerToggleBtn.title = "Open interactive Sheet Composer";
  composerToggleBtn.textContent = "Composer";
  composerToggleBtn.addEventListener("click", () => {
    store.setSheetComposerOpen(!store.isSheetComposerOpen());
  });

  const fit2DBtn = document.createElement("button");
  fit2DBtn.type = "button";
  fit2DBtn.className = "pane-btn";
  fit2DBtn.dataset.testid = "fit-2d";
  fit2DBtn.setAttribute("aria-label", "Fit 2D view to model");
  fit2DBtn.title = "Fit 2D view to model";
  fit2DBtn.textContent = "Fit";

  actions2D.append(view2DPicker, composerToggleBtn, exportMenu, fit2DBtn);
  bar2D.append(title2DGroup, actions2D);

  const host2D = document.createElement("div");
  host2D.className = "canvas-host";
  const canvas2D = document.createElement("canvas");
  canvas2D.className = "viewport-canvas";
  canvas2D.dataset.testid = "sheet-2d";
  canvas2D.tabIndex = 0;
  canvas2D.setAttribute("role", "img");
  canvas2D.setAttribute("aria-label", "2D architectural plan drafting canvas");

  const svgSheetCanvas = document.createElement("canvas");
  svgSheetCanvas.className = "viewport-canvas";
  svgSheetCanvas.hidden = true;
  svgSheetCanvas.setAttribute("role", "img");
  svgSheetCanvas.setAttribute("aria-label", "2D exported SVG sheet canvas");

  host2D.append(canvas2D, svgSheetCanvas);
  pane2D.append(bar2D, host2D);

  // ------------------------------------------------------------------ Splitters & Inspector Dock
  const INSPECTOR_DEFAULT_WIDTH = 400;
  const INSPECTOR_MIN_WIDTH = 280;
  const INSPECTOR_MAX_WIDTH = 720;
  const DEFAULT_SPLIT_RATIO = 0.58;
  let splitRatio = DEFAULT_SPLIT_RATIO;
  let inspectorWidth = INSPECTOR_DEFAULT_WIDTH;

  const splitterViews = document.createElement("div");
  splitterViews.className = "pane-splitter";
  splitterViews.dataset.testid = "splitter-views";
  splitterViews.tabIndex = 0;
  splitterViews.setAttribute("role", "separator");
  splitterViews.setAttribute("aria-orientation", "vertical");
  splitterViews.setAttribute("aria-label", "Resize 3D and 2D viewports");
  splitterViews.setAttribute("aria-valuemin", "25");
  splitterViews.setAttribute("aria-valuemax", "80");

  const splitterInspector = document.createElement("div");
  splitterInspector.className = "pane-splitter";
  splitterInspector.dataset.testid = "splitter-inspector";
  splitterInspector.tabIndex = 0;
  splitterInspector.setAttribute("role", "separator");
  splitterInspector.setAttribute("aria-orientation", "vertical");
  splitterInspector.setAttribute("aria-label", "Resize inspector dock");
  splitterInspector.setAttribute("aria-valuemin", String(INSPECTOR_MIN_WIDTH));
  splitterInspector.setAttribute("aria-valuemax", String(INSPECTOR_MAX_WIDTH));

  const applyLayoutVars = (): void => {
    const collapsed = store.isInspectorCollapsed();
    const clampedRatio = Math.max(0.25, Math.min(0.8, splitRatio));
    const clampedWidth = Math.max(INSPECTOR_MIN_WIDTH, Math.min(INSPECTOR_MAX_WIDTH, Math.round(inspectorWidth)));
    splitRatio = clampedRatio;
    inspectorWidth = clampedWidth;
    workspace.style.setProperty("--split-3d", `${(clampedRatio * 100).toFixed(2)}fr`);
    workspace.style.setProperty("--split-2d", `${((1 - clampedRatio) * 100).toFixed(2)}fr`);
    workspace.style.setProperty("--inspector-width", collapsed ? "38px" : `${clampedWidth}px`);
    workspace.dataset.inspectorCollapsed = collapsed ? "true" : "false";
    splitterViews.setAttribute("aria-valuenow", String(Math.round(clampedRatio * 100)));
    splitterInspector.setAttribute("aria-valuenow", String(clampedWidth));
    splitterInspector.hidden = collapsed;
  };

  // Pointer dragging for view splitter
  splitterViews.addEventListener("pointerdown", (ev) => {
    if (ev.button !== 0) return;
    ev.preventDefault();
    splitterViews.setPointerCapture(ev.pointerId);
    splitterViews.classList.add("is-dragging");
    const onMove = (moveEv: PointerEvent): void => {
      const rect = workspace.getBoundingClientRect();
      const dockW = store.isInspectorCollapsed() ? 38 : inspectorWidth;
      const avail = Math.max(200, rect.width - dockW - 12);
      const relX = moveEv.clientX - rect.left;
      splitRatio = Math.max(0.25, Math.min(0.8, relX / avail));
      applyLayoutVars();
    };
    const onUp = (): void => {
      splitterViews.classList.remove("is-dragging");
      splitterViews.removeEventListener("pointermove", onMove);
      splitterViews.removeEventListener("pointerup", onUp);
      splitterViews.removeEventListener("pointercancel", onUp);
    };
    splitterViews.addEventListener("pointermove", onMove);
    splitterViews.addEventListener("pointerup", onUp);
    splitterViews.addEventListener("pointercancel", onUp);
  });
  splitterViews.addEventListener("dblclick", () => {
    splitRatio = DEFAULT_SPLIT_RATIO;
    applyLayoutVars();
  });
  splitterViews.addEventListener("keydown", (ev) => {
    const step = ev.shiftKey ? 0.08 : 0.03;
    if (ev.key === "ArrowLeft") {
      ev.preventDefault();
      splitRatio = Math.max(0.25, splitRatio - step);
      applyLayoutVars();
    } else if (ev.key === "ArrowRight") {
      ev.preventDefault();
      splitRatio = Math.min(0.8, splitRatio + step);
      applyLayoutVars();
    }
  });

  // Pointer dragging for inspector splitter
  splitterInspector.addEventListener("pointerdown", (ev) => {
    if (ev.button !== 0 || store.isInspectorCollapsed()) return;
    ev.preventDefault();
    splitterInspector.setPointerCapture(ev.pointerId);
    splitterInspector.classList.add("is-dragging");
    const onMove = (moveEv: PointerEvent): void => {
      const rect = workspace.getBoundingClientRect();
      const desired = rect.right - moveEv.clientX;
      inspectorWidth = Math.max(INSPECTOR_MIN_WIDTH, Math.min(INSPECTOR_MAX_WIDTH, desired));
      applyLayoutVars();
    };
    const onUp = (): void => {
      splitterInspector.classList.remove("is-dragging");
      splitterInspector.removeEventListener("pointermove", onMove);
      splitterInspector.removeEventListener("pointerup", onUp);
      splitterInspector.removeEventListener("pointercancel", onUp);
    };
    splitterInspector.addEventListener("pointermove", onMove);
    splitterInspector.addEventListener("pointerup", onUp);
    splitterInspector.addEventListener("pointercancel", onUp);
  });
  splitterInspector.addEventListener("dblclick", () => {
    inspectorWidth = INSPECTOR_DEFAULT_WIDTH;
    applyLayoutVars();
  });
  splitterInspector.addEventListener("keydown", (ev) => {
    if (store.isInspectorCollapsed()) return;
    const step = ev.shiftKey ? 40 : 16;
    if (ev.key === "ArrowLeft") {
      ev.preventDefault();
      inspectorWidth = Math.min(INSPECTOR_MAX_WIDTH, inspectorWidth + step);
      applyLayoutVars();
    } else if (ev.key === "ArrowRight") {
      ev.preventDefault();
      inspectorWidth = Math.max(INSPECTOR_MIN_WIDTH, inspectorWidth - step);
      applyLayoutVars();
    }
  });

  // Collapsible tabbed right dock (spec/web.md: Properties, Visibility, Schedules, Analysis, Catalogues, Collab)
  const inspector = document.createElement("aside");
  inspector.className = "studio-inspector";
  inspector.setAttribute("aria-label", "Inspector");

  const dockHeader = document.createElement("div");
  dockHeader.className = "inspector-dock-header";

  const tabList = document.createElement("div");
  tabList.className = "inspector-tabs";
  tabList.dataset.testid = "inspector-tabs";
  tabList.setAttribute("role", "tablist");
  tabList.setAttribute("aria-label", "Inspector panels");

  const collapseBtn = document.createElement("button");
  collapseBtn.type = "button";
  collapseBtn.className = "inspector-collapse-btn";
  collapseBtn.dataset.testid = "inspector-collapse";
  collapseBtn.setAttribute("aria-expanded", "true");
  collapseBtn.setAttribute("aria-label", "Collapse inspector");
  collapseBtn.title = "Collapse inspector";
  collapseBtn.innerHTML =
    '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3l5 5-5 5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>';
  collapseBtn.addEventListener("click", () => {
    store.toggleInspectorCollapsed();
  });

  dockHeader.append(tabList, collapseBtn);

  const dockBody = document.createElement("div");
  dockBody.className = "inspector-dock-body";

  // Collab tab presence summary (mirrors header presence without duplicating data-testid="presence").
  const collabPresenceSection = document.createElement("section");
  collabPresenceSection.className = "inspector-section collab-presence-section";
  collabPresenceSection.setAttribute("aria-labelledby", "collab-presence-heading");
  const collabPresenceHeading = document.createElement("h2");
  collabPresenceHeading.id = "collab-presence-heading";
  collabPresenceHeading.className = "panel-heading";
  collabPresenceHeading.textContent = "Session & Presence";
  const collabPresenceBody = document.createElement("div");
  collabPresenceBody.className = "panel-body";
  const collabPresenceText = document.createElement("p");
  collabPresenceText.className = "empty-hint";
  collabPresenceBody.appendChild(collabPresenceText);
  collabPresenceSection.append(collabPresenceHeading, collabPresenceBody);

  const TAB_DEFS: ReadonlyArray<{ id: InspectorTabId; label: string; nodes: HTMLElement[] }> = [
    { id: "properties", label: "Properties", nodes: [propsPanel.element] },
    { id: "visibility", label: "Visibility", nodes: [visibilityPanel.element] },
    { id: "schedules", label: "Schedules", nodes: [schedulesPanel.element] },
    {
      id: "analysis",
      label: "Analysis",
      nodes: [
        structPanel.element,
        mepPanel.element,
        energyPanel.element,
        carbonPanel.element,
        schedule4DPanel.element,
        validatePanel.element,
        diagnosticsPanel.element,
      ],
    },
    { id: "catalogues", label: "Catalogues", nodes: [catalogPanel.element, scenesPanel.element] },
    { id: "collab", label: "Collab", nodes: [collabPresenceSection, issuesPanel.element, historyPanel.element] },
  ];

  const tabButtons = new Map<InspectorTabId, HTMLButtonElement>();
  const tabPanels = new Map<InspectorTabId, HTMLDivElement>();

  for (let i = 0; i < TAB_DEFS.length; i++) {
    const def = TAB_DEFS[i]!;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "inspector-tab";
    btn.id = `inspector-tab-${def.id}`;
    btn.dataset.testid = `tab-${def.id}`;
    btn.setAttribute("role", "tab");
    btn.setAttribute("aria-controls", `inspector-panel-${def.id}`);
    btn.setAttribute("aria-selected", "false");
    btn.tabIndex = -1;
    btn.textContent = def.label;
    btn.addEventListener("click", () => {
      store.setInspectorTab(def.id);
    });
    btn.addEventListener("keydown", (ev) => {
      let nextIdx = -1;
      if (ev.key === "ArrowRight") nextIdx = (i + 1) % TAB_DEFS.length;
      else if (ev.key === "ArrowLeft") nextIdx = (i - 1 + TAB_DEFS.length) % TAB_DEFS.length;
      else if (ev.key === "Home") nextIdx = 0;
      else if (ev.key === "End") nextIdx = TAB_DEFS.length - 1;
      if (nextIdx >= 0) {
        ev.preventDefault();
        const nextDef = TAB_DEFS[nextIdx]!;
        store.setInspectorTab(nextDef.id);
        tabButtons.get(nextDef.id)?.focus();
      }
    });
    tabList.appendChild(btn);
    tabButtons.set(def.id, btn);

    const panel = document.createElement("div");
    panel.className = "inspector-tabpanel";
    panel.id = `inspector-panel-${def.id}`;
    panel.setAttribute("role", "tabpanel");
    panel.setAttribute("aria-labelledby", btn.id);
    panel.tabIndex = 0;
    for (const node of def.nodes) {
      panel.appendChild(node);
    }
    dockBody.appendChild(panel);
    tabPanels.set(def.id, panel);
  }

  inspector.append(dockHeader, dockBody);

  const syncInspectorDock = (): void => {
    const activeTab = store.getInspectorTab();
    const collapsed = store.isInspectorCollapsed();
    inspector.dataset.collapsed = collapsed ? "true" : "false";
    tabList.hidden = collapsed;
    dockBody.hidden = collapsed;
    collapseBtn.setAttribute("aria-expanded", collapsed ? "false" : "true");
    collapseBtn.setAttribute("aria-label", collapsed ? "Expand inspector" : "Collapse inspector");
    collapseBtn.title = collapsed ? "Expand inspector" : "Collapse inspector";

    for (const def of TAB_DEFS) {
      const active = def.id === activeTab;
      const btn = tabButtons.get(def.id)!;
      const panel = tabPanels.get(def.id)!;
      btn.setAttribute("aria-selected", active ? "true" : "false");
      btn.tabIndex = active ? 0 : -1;
      btn.classList.toggle("is-active", active);
      panel.hidden = collapsed || !active;
    }

    const status = store.getSyncStatus();
    const peers = store.getPresence();
    if (status === "off") {
      collabPresenceText.textContent = "Local session (offline) — changes persist to IndexedDB.";
    } else if (peers.length === 0) {
      collabPresenceText.textContent = `Sync status: ${status} · Only you in this session.`;
    } else {
      collabPresenceText.textContent = `Sync status: ${status} · ${peers.length} peer${peers.length === 1 ? "" : "s"} online: ${peers.map((p) => p.label).join(", ")}`;
    }
    applyLayoutVars();
  };

  workspace.append(pane3D, splitterViews, pane2D, splitterInspector, inspector, sheetComposer.element);
  shell.append(toolbar.element, workspace, statusBar.element, authDialog.element);
  root.replaceChildren(shell);
  applyLayoutVars();

  viewport3D = new Viewport3DController(canvas3D, overlay3D, store, {
    onTipChange: (tip) => {
      inferenceTip.textContent = tip;
    },
    onMeasurementsChange: (text) => {
      statusBar.setMeasurements(text);
    },
  });
  const sheet2D = new Sheet2DController(canvas2D, svgSheetCanvas, store, (pt) => {
    statusBar.setCursor(pt);
  });

  const autoFrameBoth = (): void => {
    const bounds = store.getModelBounds();
    if (!bounds) return;
    viewport3D.zoomExtents(bounds, store.getShapeExtentsPoints());
    sheet2D.fitToModel();
  };

  fitBtn.addEventListener("click", doZoomExtents);
  fit2DBtn.addEventListener("click", () => sheet2D.fitToModel());

  let viewportReady = false;
  let pendingInitialSyncAutoFit = false;
  let benchStarted = false;
  let benchCompleted = false;

  store.setOnSnapshotLoaded(() => {
    if (benchMode) return;
    if (viewportReady) {
      autoFrameBoth();
    } else {
      pendingInitialSyncAutoFit = true;
    }
  });

  const maybeStartBench = (): void => {
    if (!benchMode || benchStarted || benchCompleted || !viewportReady) return;
    if (store.getElementCount() === 0) return;
    benchStarted = true;
    void viewport3D.runBenchOrbit().then((res) => {
      benchCompleted = true;
      if (!res) return;
      statusBar.setBenchP95(res.p95);
      console.info(
        `[openbim-bench] backend=${viewport3D.getBackend()} frames=${res.frames} renderP50=${res.p50.toFixed(2)}ms renderP95=${res.p95.toFixed(2)}ms rafP95=${res.rafP95.toFixed(2)}ms`,
      );
    });
  };

  let lastPickerSig = "";
  const syncView2DPicker = (): void => {
    const levels = store.getLevels();
    const markers = store.getSectionMarkers();
    const details = store.getDetailMarkers();
    const sig = [
      ...levels.map((l) => `${l.id}=${asText(l.props.name, l.id)}`),
      "|",
      ...markers.map((m) => `${m.id}=${asText(m.props.label, m.id)}`),
      "|",
      ...details.map((d) => `${d.id}=${asText(d.props.label, d.id)}`),
    ].join(";");
    if (sig !== lastPickerSig) {
      lastPickerSig = sig;
      const frag = document.createDocumentFragment();

      const plansGroup = document.createElement("optgroup");
      plansGroup.label = "Plans";
      for (const lvl of levels) {
        const opt = document.createElement("option");
        opt.value = `plan:${lvl.id}`;
        const label = asText(lvl.props.name, "").trim() || lvl.id;
        opt.textContent = `Plan: ${label}`;
        plansGroup.appendChild(opt);
      }
      frag.appendChild(plansGroup);

      const elevGroup = document.createElement("optgroup");
      elevGroup.label = "Elevations";
      for (const [dir, label] of [
        ["n", "Elevation: N"],
        ["s", "Elevation: S"],
        ["e", "Elevation: E"],
        ["w", "Elevation: W"],
      ] as const) {
        const opt = document.createElement("option");
        opt.value = `elevation:${dir}`;
        opt.textContent = label;
        elevGroup.appendChild(opt);
      }
      frag.appendChild(elevGroup);

      if (markers.length > 0) {
        const secGroup = document.createElement("optgroup");
        secGroup.label = "Sections";
        for (const marker of markers) {
          const opt = document.createElement("option");
          opt.value = `section:${marker.id}`;
          const label = asText(marker.props.label, "").trim() || marker.id;
          opt.textContent = `Section: ${label}`;
          secGroup.appendChild(opt);
        }
        frag.appendChild(secGroup);
      }

      if (details.length > 0) {
        const detGroup = document.createElement("optgroup");
        detGroup.label = "Details";
        for (const det of details) {
          const opt = document.createElement("option");
          opt.value = `detail:${det.id}`;
          const label = asText(det.props.label, "").trim() || det.id;
          opt.textContent = `Detail: ${label}`;
          detGroup.appendChild(opt);
        }
        frag.appendChild(detGroup);
      }

      const sheetGroup = document.createElement("optgroup");
      sheetGroup.label = "Sheets";
      for (const sheetId of ["A101", "A201"] as const) {
        const opt = document.createElement("option");
        opt.value = `sheet:${sheetId}`;
        opt.textContent = `Sheet: ${sheetId}`;
        sheetGroup.appendChild(opt);
      }
      frag.appendChild(sheetGroup);

      view2DPicker.replaceChildren(frag);
    }

    const sel = store.getView2DSelection();
    const encoded = encodeView2DValue(sel);
    if (view2DPicker.value !== encoded) {
      view2DPicker.value = encoded;
    }

    if (sel.kind === "sheet") {
      title2D.textContent = `Sheet ${sel.sheetId}`;
      cutBadge.hidden = true;
    } else if (sel.kind === "elevation") {
      title2D.textContent = `Elevation ${sel.dir.toUpperCase()}`;
      cutBadge.hidden = true;
    } else if (sel.kind === "section") {
      const m = store.getEntity(sel.markerId);
      const label = m ? asText(m.props.label, "").trim() || m.id : sel.markerId;
      title2D.textContent = `Section ${label}`;
      cutBadge.hidden = true;
    } else if (sel.kind === "detail") {
      const d = store.getEntity(sel.markerId);
      const label = d ? asText(d.props.label, "").trim() || d.id : sel.markerId;
      title2D.textContent = `Detail ${label}`;
      cutBadge.hidden = true;
    } else {
      title2D.textContent = "2D Plan";
      cutBadge.hidden = false;
      cutBadge.textContent = `Cut ${formatLength(store.getCutHeight(), store.getDisplayUnits())}`;
    }
  };

  const syncAll = (): void => {
    const tool = store.getActiveTool();
    canvas2D.dataset.tool = tool;
    canvas3D.dataset.tool = tool;

    syncView2DPicker();

    toolbar.sync();
    syncInspectorDock();
    propsPanel.sync();
    visibilityPanel.sync();
    if (!benchMode) {
      schedulesPanel.sync();
      structPanel.sync();
      mepPanel.sync();
      energyPanel.sync();
      carbonPanel.sync();
      schedule4DPanel.sync();
      diagnosticsPanel.sync();
      sheetComposer.sync();
    }
    composerToggleBtn.classList.toggle("is-active", store.isSheetComposerOpen());
    catalogPanel.sync();
    scenesPanel.sync();
    issuesPanel.sync();
    validatePanel.sync();
    historyPanel.sync();
    authDialog.sync();
    statusBar.sync();
    viewport3D.syncFromStore();
    if (!benchMode) {
      sheet2D.syncFromStore();
    }
    maybeStartBench();
  };

  store.subscribe(syncAll);
  sheet2D.init();
  syncAll();

  const backend = await viewport3D.init();
  viewportReady = true;
  if (benchMode) {
    viewport3D.setQuality("interactive");
  }
  statusBar.setBackend(backend);

  // Auto-fit both 3D and 2D on initial local load if geometry already exists (e.g. persisted project),
  // or if an initial sync snapshot arrived before the 3D viewport finished initializing.
  if (!benchMode && (pendingInitialSyncAutoFit || (!syncUrl && store.getModelBounds() !== null))) {
    pendingInitialSyncAutoFit = false;
    autoFrameBoth();
  }

  if (syncUrl) {
    connectSync({
      url: syncUrl,
      token: params.get("token") || undefined,
      branch: params.get("branch")?.trim() || "main",
      mode: params.get("mode") === "one-shot" ? "one-shot" : "live",
    });
  }
  maybeStartBench();

  // Keyboard shortcuts (spec/web.md):
  // W wall, S/Space select, L line, R rect, C circle, A arc, P push/pull,
  // M move, Q rotate, Shift+S scale, F offset, T tape, E eraser, B paint,
  // Shift+Z zoom extents, Ctrl/Cmd+Z undo, Ctrl/Cmd+Shift+Z redo, Esc cancels a tool.
  const onKeyDown = (ev: KeyboardEvent): void => {
    viewport3D.handleModifierKeyDown(ev);

    if (ev.key === "Escape") {
      viewport3D.cancelActiveTool();
      sheet2D.cancelActiveTool();
      if (store.getActiveTool() !== "select") {
        store.setTool("select");
      }
      store.clearError();
      return;
    }

    if (isEditableElement(ev.target)) {
      return;
    }

    const mod = ev.ctrlKey || ev.metaKey;
    const key = ev.key.toLowerCase();

    if (mod && key === "z") {
      ev.preventDefault();
      if (ev.shiftKey) {
        store.redo();
      } else {
        store.undo();
      }
      return;
    }
    if (mod && key === "y") {
      ev.preventDefault();
      store.redo();
      return;
    }

    if (mod || ev.altKey) return;

    if (ev.shiftKey && key === "z") {
      ev.preventDefault();
      doZoomExtents();
      return;
    }

    if (viewport3D.handleDirectModelKeyDown(ev)) {
      return;
    }

    if (ev.key === " " || ev.code === "Space") {
      ev.preventDefault();
      store.setTool("select");
    } else if (ev.shiftKey && key === "s") {
      ev.preventDefault();
      store.setTool("scale");
    } else if (key === "w") {
      ev.preventDefault();
      store.setTool("wall");
    } else if (key === "s") {
      ev.preventDefault();
      store.setTool("select");
    } else if (key === "l") {
      ev.preventDefault();
      store.setTool("line");
    } else if (key === "r") {
      ev.preventDefault();
      store.setTool("rect");
    } else if (key === "c") {
      ev.preventDefault();
      store.setTool("circle");
    } else if (key === "a") {
      ev.preventDefault();
      store.setTool("arc");
    } else if (key === "p") {
      ev.preventDefault();
      store.setTool("pushpull");
    } else if (key === "m") {
      ev.preventDefault();
      store.setTool("move");
    } else if (key === "q") {
      ev.preventDefault();
      store.setTool("rotate");
    } else if (key === "f") {
      ev.preventDefault();
      store.setTool("offset");
    } else if (key === "t") {
      ev.preventDefault();
      store.setTool("tape");
    } else if (key === "e") {
      ev.preventDefault();
      store.setTool("eraser");
    } else if (key === "b") {
      ev.preventDefault();
      store.setTool("paint");
    } else if (
      key === "enter" &&
      (store.getActiveTool() === "slab" ||
        store.getActiveTool() === "roof" ||
        store.getActiveTool() === "roof-plane" ||
        store.getActiveTool() === "roof-opening")
    ) {
      ev.preventDefault();
      sheet2D.finishSlabTool();
    } else if ((key === "delete" || key === "backspace") && store.getSelection()) {
      const sel = store.getSelectedEntity();
      if (sel && sel.kind !== "Level" && sel.kind !== "WallType") {
        ev.preventDefault();
        store.deleteEntity(sel.id);
      }
    }
  };

  const onKeyUp = (ev: KeyboardEvent): void => {
    viewport3D.handleModifierKeyUp(ev);
  };

  window.addEventListener("keydown", onKeyDown);
  window.addEventListener("keyup", onKeyUp);

  window.addEventListener("beforeunload", () => {
    window.removeEventListener("keydown", onKeyDown);
    window.removeEventListener("keyup", onKeyUp);
    syncClient?.dispose();
    store.disposeWorker();
    statusBar.dispose();
    viewport3D.dispose();
    sheet2D.dispose();
  });
}

void bootstrap().catch((err) => {
  const root = document.getElementById("app");
  if (root) {
    const msg = err instanceof Error ? err.message : String(err);
    const box = document.createElement("div");
    box.style.padding = "24px";
    box.style.fontFamily = "system-ui, sans-serif";
    box.textContent = `OpenBIM Studio failed to start: ${msg}`;
    root.replaceChildren(box);
  }
});
