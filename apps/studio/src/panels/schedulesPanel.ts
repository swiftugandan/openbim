import type { StudioStore } from "../state/store";
import { formatArea, formatLength } from "../state/units";

interface ArchRoomRow {
  id?: string;
  name?: string;
  space?: string | null;
  space_name?: string | null;
  level?: string;
  area?: number;
  net_area?: number;
  volume?: number | null;
  glazing_ratio?: number | null;
}

interface ArchOpeningRow {
  id?: string;
  tag?: string;
  kind?: string;
  host?: string;
  width?: number;
  height?: number;
  area?: number;
  sill?: number;
  product?: string | null;
  u_value?: number | null;
}

interface ArchBoqRow {
  material?: string;
  category?: string;
  unit?: string;
  quantity?: number;
  volume?: number;
  area?: number;
}

interface ArchSolveResult {
  rooms?: ArchRoomRow[];
  openings?: ArchOpeningRow[];
  boq?: ArchBoqRow[];
}

type ScheduleTab = "rooms" | "openings" | "boq";

function formatGlazingRatio(ratio: number | null | undefined): string {
  if (typeof ratio !== "number" || !Number.isFinite(ratio)) return "—";
  return `${(ratio * 100).toFixed(1)}%`;
}

export class SchedulesPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly body: HTMLElement;
  private readonly tabButtons = new Map<ScheduleTab, HTMLButtonElement>();
  private activeTab: ScheduleTab = "rooms";
  private lastKey = "";

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section trade-section";
    section.setAttribute("aria-labelledby", "schedules-heading");

    const heading = document.createElement("h2");
    heading.id = "schedules-heading";
    heading.className = "panel-heading";
    heading.textContent = "Schedules";
    section.appendChild(heading);

    const tabs = document.createElement("div");
    tabs.className = "trade-tabs";
    tabs.setAttribute("role", "group");
    tabs.setAttribute("aria-label", "Schedule views");

    for (const [id, label] of [
      ["rooms", "Rooms"],
      ["openings", "Openings"],
      ["boq", "BOQ"],
    ] as const) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = id === this.activeTab ? "pane-btn is-active" : "pane-btn";
      btn.dataset.testid = `schedules-tab-${id}`;
      btn.setAttribute("aria-pressed", id === this.activeTab ? "true" : "false");
      btn.textContent = label;
      btn.addEventListener("click", () => {
        this.activeTab = id;
        this.lastKey = "";
        this.sync();
      });
      tabs.appendChild(btn);
      this.tabButtons.set(id, btn);
    }
    section.appendChild(tabs);

    this.body = document.createElement("div");
    this.body.className = "panel-body trade-body";
    this.body.dataset.testid = "schedules-panel";
    section.appendChild(this.body);

    this.element = section;
  }

  sync(): void {
    for (const [id, btn] of this.tabButtons) {
      const active = id === this.activeTab;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-pressed", active ? "true" : "false");
    }

    const model = this.store.getModel();
    const units = this.store.getDisplayUnits();
    const key = `${model.generation()}|${model.hash()}|${units}|${this.activeTab}`;
    if (key === this.lastKey) return;
    this.lastKey = key;

    if (this.store.getElementCount() > 500) {
      this.body.innerHTML =
        '<p class="empty-hint">Large model — switch tabs or filter levels to compute schedules.</p>';
      return;
    }

    const { data, error } = this.store.solveTrade<ArchSolveResult>("arch");
    if (error) {
      this.body.innerHTML = "";
      const p = document.createElement("p");
      p.className = "empty-hint";
      p.textContent = `Schedule unavailable: ${error}`;
      this.body.appendChild(p);
      return;
    }

    this.body.innerHTML = "";
    if (this.activeTab === "rooms") {
      const rooms = data?.rooms ?? [];
      if (rooms.length === 0) {
        this.body.innerHTML = '<p class="empty-hint">No enclosed rooms detected yet.</p>';
        return;
      }
      const { wrap, tbody } = this.createTable(["Room", "Level", "Net Area", "Glazing"]);
      for (const r of rooms) {
        const tr = document.createElement("tr");
        const area =
          typeof r.net_area === "number" ? r.net_area : typeof r.area === "number" ? r.area : 0;
        const name = (r.space_name || r.name || r.id || "Room").trim() || "Room";
        const glazing = formatGlazingRatio(r.glazing_ratio);
        const glazingClass =
          typeof r.glazing_ratio === "number" && r.glazing_ratio >= 1.0
            ? "num-cell util-high"
            : "num-cell";
        tr.innerHTML = [
          `<td title="${escapeHtml(name)}">${escapeHtml(name)}</td>`,
          `<td>${escapeHtml(r.level || "")}</td>`,
          `<td class="num-cell">${escapeHtml(formatArea(area, units))}</td>`,
          `<td class="${glazingClass}">${escapeHtml(glazing)}</td>`,
        ].join("");
        tbody.appendChild(tr);
      }
      this.body.appendChild(wrap);
    } else if (this.activeTab === "openings") {
      const openings = data?.openings ?? [];
      if (openings.length === 0) {
        this.body.innerHTML = '<p class="empty-hint">No doors or windows placed.</p>';
        return;
      }
      const { wrap, tbody } = this.createTable(["Tag", "Kind", "W × H", "Host"]);
      for (const op of openings) {
        const tr = document.createElement("tr");
        const tag = (op.tag || "").trim() || op.id || "—";
        const w = typeof op.width === "number" ? formatLength(op.width, units) : "—";
        const h = typeof op.height === "number" ? formatLength(op.height, units) : "—";
        const host = op.host || "";
        tr.innerHTML = [
          `<td class="mono-cell" title="${escapeHtml(op.id || tag)}">${escapeHtml(tag)}</td>`,
          `<td>${escapeHtml(op.kind || "")}</td>`,
          `<td class="num-cell">${escapeHtml(`${w} × ${h}`)}</td>`,
          `<td class="mono-cell">${escapeHtml(host)}</td>`,
        ].join("");
        tbody.appendChild(tr);
      }
      this.body.appendChild(wrap);
    } else {
      const boq = data?.boq ?? [];
      if (boq.length === 0) {
        this.body.innerHTML = '<p class="empty-hint">No BOQ quantities yet.</p>';
        return;
      }
      const { wrap, tbody } = this.createTable(["Material", "Category", "Qty", "Unit"]);
      for (const row of boq) {
        const tr = document.createElement("tr");
        const label = row.material || row.category || "Item";
        const category = row.category || "—";
        let qty = "—";
        let unit = (row.unit || "").trim();
        if (typeof row.quantity === "number" && Number.isFinite(row.quantity)) {
          qty = unit === "count" ? String(Math.round(row.quantity)) : row.quantity.toFixed(2);
        } else if (typeof row.volume === "number" && Number.isFinite(row.volume)) {
          qty = row.volume.toFixed(2);
          unit = unit || "m3";
        } else if (typeof row.area === "number" && Number.isFinite(row.area)) {
          qty = row.area.toFixed(2);
          unit = unit || "m2";
        }
        tr.innerHTML = [
          `<td>${escapeHtml(label)}</td>`,
          `<td>${escapeHtml(category)}</td>`,
          `<td class="num-cell">${escapeHtml(qty)}</td>`,
          `<td class="mono-cell unit-cell">${escapeHtml(unit || "—")}</td>`,
        ].join("");
        tbody.appendChild(tr);
      }
      this.body.appendChild(wrap);
    }
  }

  private createTable(headers: readonly string[]): {
    wrap: HTMLDivElement;
    tbody: HTMLTableSectionElement;
  } {
    const wrap = document.createElement("div");
    wrap.className = "trade-table-wrap";
    const table = document.createElement("table");
    table.className = "trade-table";
    const thead = document.createElement("thead");
    const tr = document.createElement("tr");
    for (const h of headers) {
      const th = document.createElement("th");
      th.scope = "col";
      th.textContent = h;
      tr.appendChild(th);
    }
    thead.appendChild(tr);
    const tbody = document.createElement("tbody");
    table.append(thead, tbody);
    wrap.appendChild(table);
    return { wrap, tbody };
  }
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}
