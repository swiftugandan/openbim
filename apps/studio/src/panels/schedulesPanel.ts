import type { StudioStore } from "../state/store";
import { formatArea, formatLength } from "../state/units";

interface ArchRoomRow {
  id?: string;
  name?: string;
  level?: string;
  area?: number;
  net_area?: number;
  volume?: number;
}

interface ArchOpeningRow {
  id?: string;
  kind?: string;
  host?: string;
  width?: number;
  height?: number;
  sill?: number;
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
      this.body.innerHTML = '<p class="empty-hint">Large model — switch tabs or filter levels to compute schedules.</p>';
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
      const table = this.createTable(["Room", "Level", "Net Area"]);
      const tbody = table.querySelector("tbody")!;
      for (const r of rooms) {
        const tr = document.createElement("tr");
        const area = typeof r.net_area === "number" ? r.net_area : typeof r.area === "number" ? r.area : 0;
        const name = r.name || r.id || "Room";
        tr.innerHTML = `<td>${escapeHtml(name)}</td><td>${escapeHtml(r.level || "")}</td><td class="num-cell">${escapeHtml(formatArea(area, units))}</td>`;
        tbody.appendChild(tr);
      }
      this.body.appendChild(table);
    } else if (this.activeTab === "openings") {
      const openings = data?.openings ?? [];
      if (openings.length === 0) {
        this.body.innerHTML = '<p class="empty-hint">No doors or windows placed.</p>';
        return;
      }
      const table = this.createTable(["ID", "Kind", "W × H"]);
      const tbody = table.querySelector("tbody")!;
      for (const op of openings) {
        const tr = document.createElement("tr");
        const w = typeof op.width === "number" ? formatLength(op.width, units) : "—";
        const h = typeof op.height === "number" ? formatLength(op.height, units) : "—";
        tr.innerHTML = `<td class="mono-cell">${escapeHtml(op.id || "")}</td><td>${escapeHtml(op.kind || "")}</td><td class="num-cell">${escapeHtml(`${w} × ${h}`)}</td>`;
        tbody.appendChild(tr);
      }
      this.body.appendChild(table);
    } else {
      const boq = data?.boq ?? [];
      if (boq.length === 0) {
        this.body.innerHTML = '<p class="empty-hint">No BOQ quantities yet.</p>';
        return;
      }
      const table = this.createTable(["Material", "Qty"]);
      const tbody = table.querySelector("tbody")!;
      for (const row of boq) {
        const tr = document.createElement("tr");
        const label = row.material || row.category || "Item";
        const qty =
          typeof row.quantity === "number"
            ? `${row.quantity.toFixed(2)} ${row.unit || ""}`.trim()
            : typeof row.volume === "number"
              ? `${row.volume.toFixed(2)} m³`
              : typeof row.area === "number"
                ? formatArea(row.area, units)
                : "—";
        tr.innerHTML = `<td>${escapeHtml(label)}</td><td class="num-cell">${escapeHtml(qty)}</td>`;
        tbody.appendChild(tr);
      }
      this.body.appendChild(table);
    }
  }

  private createTable(headers: readonly string[]): HTMLTableElement {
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
    return table;
  }
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}
