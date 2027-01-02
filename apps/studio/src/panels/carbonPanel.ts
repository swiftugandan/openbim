import type { StudioStore } from "../state/store";

interface CarbonMaterialRow {
  material?: string;
  mass_kg?: number;
  kgco2e?: number;
}

interface CarbonSolveResult {
  total_kgco2e?: number;
  kgco2e_per_m2?: number;
  by_discipline?: Record<string, number>;
  by_material?: CarbonMaterialRow[];
}

function fmtNum(v: number | undefined, digits = 1): string {
  return typeof v === "number" && Number.isFinite(v) ? v.toFixed(digits) : "0.0";
}

export class CarbonPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly body: HTMLElement;
  private readonly solveBtn: HTMLButtonElement;
  private lastKey = "";
  private loading = false;
  private lastResult: { data: CarbonSolveResult | null; error: string | null } | null = null;

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section trade-section";
    section.setAttribute("aria-labelledby", "carbon-heading");

    const heading = document.createElement("h2");
    heading.id = "carbon-heading";
    heading.className = "panel-heading";
    heading.textContent = "Embodied Carbon";
    section.appendChild(heading);

    const controls = document.createElement("div");
    controls.className = "trade-controls";
    this.solveBtn = document.createElement("button");
    this.solveBtn.type = "button";
    this.solveBtn.className = "pane-btn";
    this.solveBtn.dataset.testid = "solve-carbon";
    this.solveBtn.textContent = "Solve Carbon";
    this.solveBtn.addEventListener("click", () => {
      void this.runSolve(true);
    });
    controls.appendChild(this.solveBtn);
    section.appendChild(controls);

    this.body = document.createElement("div");
    this.body.className = "panel-body trade-body";
    this.body.dataset.testid = "carbon-panel";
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
    this.body.innerHTML = '<p class="empty-hint">Computing A1–A3 embodied carbon in worker…</p>';
    try {
      const res = await this.store.solveTradeAsync<CarbonSolveResult>("carbon");
      this.lastKey = key;
      this.lastResult = res;
      this.renderResult(res);
    } finally {
      this.loading = false;
      this.solveBtn.disabled = false;
    }
  }

  private renderResult(res: { data: CarbonSolveResult | null; error: string | null }): void {
    this.body.replaceChildren();
    if (res.error || !res.data) {
      const p = document.createElement("p");
      p.className = "empty-hint";
      p.textContent = res.error ? `Carbon note: ${res.error}` : "No carbon results.";
      this.body.appendChild(p);
      return;
    }

    const d = res.data;
    const summary = document.createElement("dl");
    summary.className = "kpi-grid";
    for (const [label, val] of [
      ["Total A1–A3", `${fmtNum(d.total_kgco2e, 0)} kgCO₂e`],
      ["Intensity", `${fmtNum(d.kgco2e_per_m2)} kgCO₂e/m²`],
    ] as const) {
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

    const byMat = d.by_material ?? [];
    if (byMat.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "By Material";
      this.body.appendChild(sub);

      const wrap = document.createElement("div");
      wrap.className = "trade-table-wrap";
      const table = document.createElement("table");
      table.className = "trade-table";
      const thead = document.createElement("thead");
      const htr = document.createElement("tr");
      for (const h of ["Material", "Mass (kg)", "kgCO₂e"]) {
        const th = document.createElement("th");
        th.scope = "col";
        th.textContent = h;
        htr.appendChild(th);
      }
      thead.appendChild(htr);
      const tbody = document.createElement("tbody");
      for (const row of byMat.slice(0, 30)) {
        const tr = document.createElement("tr");
        const cells = [
          { text: row.material || "—", cls: "mono-cell" },
          { text: fmtNum(row.mass_kg, 0), cls: "num-cell" },
          { text: fmtNum(row.kgco2e, 0), cls: "num-cell" },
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
    } else {
      const note = document.createElement("p");
      note.className = "empty-hint";
      note.textContent = "Add density and embodied_carbon on Materials to break down emissions.";
      this.body.appendChild(note);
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
