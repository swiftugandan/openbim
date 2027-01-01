import type { StudioStore } from "../state/store";

interface StructMemberRow {
  id?: string;
  utilization?: number;
  deflection?: number;
}

interface StructReactionRow {
  node?: string;
  fx?: number;
  fy?: number;
  fz?: number;
  combination?: string;
}

interface StructSolveResult {
  members?: StructMemberRow[];
  reactions?: StructReactionRow[];
}

export class StructPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly body: HTMLElement;
  private readonly heatmapToggle: HTMLInputElement;
  private lastKey = "";
  private manualSolve = false;

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section trade-section";
    section.setAttribute("aria-labelledby", "struct-heading");

    const heading = document.createElement("h2");
    heading.id = "struct-heading";
    heading.className = "panel-heading";
    heading.textContent = "Structural";
    section.appendChild(heading);

    const controls = document.createElement("div");
    controls.className = "trade-controls";

    const label = document.createElement("label");
    label.className = "vis-check";
    this.heatmapToggle = document.createElement("input");
    this.heatmapToggle.type = "checkbox";
    this.heatmapToggle.checked = store.isStructHeatmapEnabled();
    this.heatmapToggle.addEventListener("change", () => {
      this.manualSolve = true;
      this.store.setStructHeatmap(this.heatmapToggle.checked);
    });
    const text = document.createElement("span");
    text.textContent = "Utilization heatmap";
    label.append(this.heatmapToggle, text);

    const solveBtn = document.createElement("button");
    solveBtn.type = "button";
    solveBtn.className = "pane-btn";
    solveBtn.textContent = "Solve";
    solveBtn.addEventListener("click", () => {
      this.manualSolve = true;
      this.lastKey = "";
      this.sync();
    });

    controls.append(label, solveBtn);
    section.appendChild(controls);

    this.body = document.createElement("div");
    this.body.className = "panel-body trade-body";
    this.body.dataset.testid = "struct-panel";
    section.appendChild(this.body);

    this.element = section;
  }

  sync(): void {
    this.heatmapToggle.checked = this.store.isStructHeatmapEnabled();

    const model = this.store.getModel();
    const key = `${model.generation()}|${model.hash()}|${this.store.isStructHeatmapEnabled() ? 1 : 0}|${this.manualSolve ? 1 : 0}`;
    if (key === this.lastKey) return;
    this.lastKey = key;

    // Check if there are any structural elements before running solver.
    let hasStruct = false;
    for (const e of this.store.getAllEntities()) {
      if (e.kind === "Column" || e.kind === "Beam" || e.kind === "Support") {
        hasStruct = true;
        break;
      }
    }

    this.body.innerHTML = "";
    if (!hasStruct) {
      this.body.innerHTML = '<p class="empty-hint">Add columns, beams, or supports to view structural utilization &amp; reactions.</p>';
      return;
    }

    if (!this.manualSolve && this.store.getElementCount() > 300) {
      this.body.innerHTML = '<p class="empty-hint">Large model — click Solve to run structural analysis.</p>';
      return;
    }

    const { data, error } = this.store.solveTrade<StructSolveResult>("struct");
    if (error || !data) {
      const p = document.createElement("p");
      p.className = "empty-hint";
      p.textContent = error ? `Analysis note: ${error}` : "No structural results.";
      this.body.appendChild(p);
      return;
    }

    const members = data.members ?? [];
    if (members.length > 0) {
      const table = document.createElement("table");
      table.className = "trade-table";
      table.innerHTML =
        '<thead><tr><th scope="col">Member</th><th scope="col">Util</th><th scope="col">Defl</th></tr></thead><tbody></tbody>';
      const tbody = table.querySelector("tbody")!;
      for (const m of members.slice(0, 30)) {
        const u = typeof m.utilization === "number" ? m.utilization : 0;
        const pct = `${(u * 100).toFixed(0)}%`;
        const cls = u > 1.0 ? "util-high" : u >= 0.7 ? "util-mid" : "util-ok";
        const defl = typeof m.deflection === "number" ? `${(m.deflection * 1000).toFixed(1)} mm` : "—";
        const tr = document.createElement("tr");
        const idTd = document.createElement("td");
        idTd.className = "mono-cell";
        idTd.textContent = m.id || "";
        const uTd = document.createElement("td");
        uTd.className = `num-cell ${cls}`;
        uTd.textContent = pct;
        const dTd = document.createElement("td");
        dTd.className = "num-cell";
        dTd.textContent = defl;
        tr.append(idTd, uTd, dTd);
        tbody.appendChild(tr);
      }
      this.body.appendChild(table);
    }

    const reactions = data.reactions ?? [];
    if (reactions.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Support Reactions (kN)";
      this.body.appendChild(sub);

      const rTable = document.createElement("table");
      rTable.className = "trade-table";
      rTable.innerHTML =
        '<thead><tr><th scope="col">Node</th><th scope="col">Fx</th><th scope="col">Fy</th><th scope="col">Fz</th></tr></thead><tbody></tbody>';
      const tbody = rTable.querySelector("tbody")!;
      for (const r of reactions.slice(0, 20)) {
        const tr = document.createElement("tr");
        const fmtKn = (n?: number) => (typeof n === "number" ? (n / 1000).toFixed(1) : "0.0");
        tr.innerHTML = `<td class="mono-cell">${r.node || ""}</td><td class="num-cell">${fmtKn(r.fx)}</td><td class="num-cell">${fmtKn(r.fy)}</td><td class="num-cell">${fmtKn(r.fz)}</td>`;
        tbody.appendChild(tr);
      }
      this.body.appendChild(rTable);
    }

    if (members.length === 0 && reactions.length === 0) {
      this.body.innerHTML = '<p class="empty-hint">No solved structural members or reactions yet.</p>';
    }
  }
}
