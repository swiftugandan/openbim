import type { StudioStore } from "../state/store";

interface MepSegmentRow {
  id?: string;
  service?: string;
  flow?: number;
  velocity?: number;
  dp?: number;
  size?: string;
  length?: number;
}

interface MepPortRow {
  id?: string;
  pressure?: number;
}

interface MepSolveResult {
  segments?: MepSegmentRow[];
  ports?: MepPortRow[];
  continuity_residual?: number;
}

export class MepPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly body: HTMLElement;
  private lastKey = "";

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section trade-section";
    section.setAttribute("aria-labelledby", "mep-heading");

    const heading = document.createElement("h2");
    heading.id = "mep-heading";
    heading.className = "panel-heading";
    heading.textContent = "MEP";
    section.appendChild(heading);

    this.body = document.createElement("div");
    this.body.className = "panel-body trade-body";
    this.body.dataset.testid = "mep-panel";
    section.appendChild(this.body);

    this.element = section;
  }

  sync(): void {
    const model = this.store.getModel();
    const key = `${model.generation()}|${model.hash()}`;
    if (key === this.lastKey) return;
    this.lastKey = key;

    let hasMep = false;
    for (const e of this.store.getAllEntities()) {
      if (e.kind === "Segment" || e.kind === "Port" || e.kind === "Circuit") {
        hasMep = true;
        break;
      }
    }

    this.body.innerHTML = "";
    if (!hasMep) {
      this.body.innerHTML = '<p class="empty-hint">No MEP pipes, ducts, or circuits in this model.</p>';
      return;
    }

    const { data, error } = this.store.solveTrade<MepSolveResult>("mep");
    if (error || !data) {
      const p = document.createElement("p");
      p.className = "empty-hint";
      p.textContent = error ? `MEP note: ${error}` : "No MEP results.";
      this.body.appendChild(p);
      return;
    }

    const segments = data.segments ?? [];
    if (segments.length > 0) {
      const table = document.createElement("table");
      table.className = "trade-table";
      table.innerHTML =
        '<thead><tr><th scope="col">Seg</th><th scope="col">v (m/s)</th><th scope="col">Δp (Pa)</th><th scope="col">Size</th></tr></thead><tbody></tbody>';
      const tbody = table.querySelector("tbody")!;
      for (const seg of segments.slice(0, 30)) {
        const vel = typeof seg.velocity === "number" ? Math.abs(seg.velocity) : 0;
        const dp = typeof seg.dp === "number" ? Math.abs(seg.dp) : 0;
        const isAir = seg.service === "supply_air" || seg.service === "return_air";
        const highVel = isAir ? vel > 10.0 : vel > 2.5;
        const highDp = dp > 5000;
        const flag = highVel || highDp ? "util-high" : "";

        const tr = document.createElement("tr");
        const idTd = document.createElement("td");
        idTd.className = "mono-cell";
        idTd.textContent = seg.id || "";
        const vTd = document.createElement("td");
        vTd.className = `num-cell ${highVel ? "util-high" : ""}`;
        vTd.textContent = vel.toFixed(2);
        const dpTd = document.createElement("td");
        dpTd.className = `num-cell ${flag}`;
        dpTd.textContent = dp.toFixed(0);
        const szTd = document.createElement("td");
        szTd.className = "mono-cell";
        szTd.textContent = seg.size || "—";
        tr.append(idTd, vTd, dpTd, szTd);
        tbody.appendChild(tr);
      }
      this.body.appendChild(table);
    }

    const ports = data.ports ?? [];
    if (ports.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Port Pressures (kPa)";
      this.body.appendChild(sub);

      const pTable = document.createElement("table");
      pTable.className = "trade-table";
      pTable.innerHTML =
        '<thead><tr><th scope="col">Port</th><th scope="col">Pressure</th></tr></thead><tbody></tbody>';
      const tbody = pTable.querySelector("tbody")!;
      for (const p of ports.slice(0, 20)) {
        const tr = document.createElement("tr");
        const kpa = typeof p.pressure === "number" ? (p.pressure / 1000).toFixed(1) : "0.0";
        const idTd = document.createElement("td");
        idTd.className = "mono-cell";
        idTd.textContent = p.id || "";
        const prTd = document.createElement("td");
        prTd.className = "num-cell";
        prTd.textContent = `${kpa} kPa`;
        tr.append(idTd, prTd);
        tbody.appendChild(tr);
      }
      this.body.appendChild(pTable);
    }

    if (segments.length === 0 && ports.length === 0) {
      this.body.innerHTML = '<p class="empty-hint">No solved MEP segments or ports.</p>';
    }
  }
}
