import type { StudioStore } from "../state/store";

interface EnergyZoneRow {
  room?: string;
  heating_kwh_m2?: number;
  cooling_kwh_m2?: number;
  peak_heating_w?: number;
  peak_cooling_w?: number;
  solar_gain_kwh?: number;
}

interface EnergySolveResult {
  heating_kwh_m2?: number;
  cooling_kwh_m2?: number;
  peak_heating_w?: number;
  peak_cooling_w?: number;
  solar_gain_kwh?: number;
  thermal_bridges_w_k?: number;
  zones?: EnergyZoneRow[];
}

function fmtNum(v: number | undefined, digits = 1): string {
  return typeof v === "number" && Number.isFinite(v) ? v.toFixed(digits) : "0.0";
}

export class EnergyPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly body: HTMLElement;
  private readonly solveBtn: HTMLButtonElement;
  private lastKey = "";
  private loading = false;
  private lastResult: { data: EnergySolveResult | null; error: string | null } | null = null;

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section trade-section";
    section.setAttribute("aria-labelledby", "energy-heading");

    const heading = document.createElement("h2");
    heading.id = "energy-heading";
    heading.className = "panel-heading";
    heading.textContent = "Energy";
    section.appendChild(heading);

    const controls = document.createElement("div");
    controls.className = "trade-controls";
    this.solveBtn = document.createElement("button");
    this.solveBtn.type = "button";
    this.solveBtn.className = "pane-btn";
    this.solveBtn.dataset.testid = "solve-energy";
    this.solveBtn.textContent = "Solve Energy";
    this.solveBtn.addEventListener("click", () => {
      void this.runSolve(true);
    });
    controls.appendChild(this.solveBtn);
    section.appendChild(controls);

    this.body = document.createElement("div");
    this.body.className = "panel-body trade-body";
    this.body.dataset.testid = "energy-panel";
    section.appendChild(this.body);

    this.element = section;
  }

  private async runSolve(force = false): Promise<void> {
    if (this.loading) return;
    const model = this.store.getModel();
    const key = `${model.generation()}|${model.hash()}|${this.store.getActivePhaseId() ?? ""}|${this.store.getActiveOptionId() ?? ""}`;
    if (!force && key === this.lastKey && this.lastResult) return;

    this.loading = true;
    this.solveBtn.disabled = true;
    this.body.innerHTML = '<p class="empty-hint">Computing thermal balance in worker…</p>';
    try {
      const res = await this.store.solveTradeAsync<EnergySolveResult>("energy");
      this.lastKey = key;
      this.lastResult = res;
      this.renderResult(res);
    } finally {
      this.loading = false;
      this.solveBtn.disabled = false;
    }
  }

  private renderResult(res: { data: EnergySolveResult | null; error: string | null }): void {
    this.body.replaceChildren();
    if (res.error || !res.data) {
      const p = document.createElement("p");
      p.className = "empty-hint";
      p.textContent = res.error ? `Energy note: ${res.error}` : "No energy results.";
      this.body.appendChild(p);
      return;
    }

    const d = res.data;
    const summary = document.createElement("dl");
    summary.className = "kpi-grid";
    const items: ReadonlyArray<[string, string]> = [
      ["Heating", `${fmtNum(d.heating_kwh_m2)} kWh/m²`],
      ["Cooling", `${fmtNum(d.cooling_kwh_m2)} kWh/m²`],
      ["Peak Heat", `${fmtNum(d.peak_heating_w, 0)} W`],
      ["Peak Cool", `${fmtNum(d.peak_cooling_w, 0)} W`],
      ["Solar Gain", `${fmtNum(d.solar_gain_kwh)} kWh`],
      ["Bridges (ψ)", `${fmtNum(d.thermal_bridges_w_k, 2)} W/K`],
    ];
    for (const [label, val] of items) {
      const card = document.createElement("div");
      card.className = "kpi-card";
      const dt = document.createElement("dt");
      dt.className = "kpi-label";
      dt.textContent = label;
      const dd = document.createElement("dd");
      dd.className = "kpi-value";
      dd.textContent = val;
      card.append(dt, dd);
      summary.appendChild(card);
    }
    this.body.appendChild(summary);

    const zones = d.zones ?? [];
    if (zones.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Thermal Zones";
      this.body.appendChild(sub);

      const wrap = document.createElement("div");
      wrap.className = "trade-table-wrap";
      const table = document.createElement("table");
      table.className = "trade-table";
      const thead = document.createElement("thead");
      const htr = document.createElement("tr");
      for (const h of ["Zone", "Heat kWh/m²", "Cool kWh/m²", "Solar kWh"]) {
        const th = document.createElement("th");
        th.scope = "col";
        th.textContent = h;
        htr.appendChild(th);
      }
      thead.appendChild(htr);
      const tbody = document.createElement("tbody");
      for (const z of zones.slice(0, 25)) {
        const tr = document.createElement("tr");
        const cells = [
          { text: z.room || "—", cls: "mono-cell" },
          { text: fmtNum(z.heating_kwh_m2), cls: "num-cell" },
          { text: fmtNum(z.cooling_kwh_m2), cls: "num-cell" },
          { text: fmtNum(z.solar_gain_kwh), cls: "num-cell" },
        ];
        for (const c of cells) {
          const td = document.createElement("td");
          td.className = c.cls;
          td.textContent = c.text;
          tr.appendChild(td);
        }
        tbody.appendChild(tr);
      }
      table.append(thead, tbody);
      wrap.appendChild(table);
      this.body.appendChild(wrap);
    }
  }

  sync(): void {
    if (this.store.getInspectorTab() !== "analysis") return;
    const model = this.store.getModel();
    const key = `${model.generation()}|${model.hash()}|${this.store.getActivePhaseId() ?? ""}|${this.store.getActiveOptionId() ?? ""}`;
    if (key === this.lastKey && this.lastResult) return;
    if (!this.loading) {
      void this.runSolve(false);
    }
  }
}
