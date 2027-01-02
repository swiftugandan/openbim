import type { StudioStore } from "../state/store";

interface StructMemberRow {
  id?: string;
  utilization?: number;
  deflection?: number;
}

interface StructLintelRow {
  opening?: string;
  id?: string;
  span?: number;
  shear?: number;
  moment?: number;
  utilization?: number;
}

interface StructWallRow {
  id?: string;
  axial_per_m?: number;
  slenderness?: number;
  utilization?: number;
}

interface StructFoundationRow {
  id?: string;
  host?: string;
  bearing_pressure_pa?: number;
  allowable_pa?: number;
  utilization?: number;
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
  lintels?: StructLintelRow[];
  walls?: StructWallRow[];
  foundations?: StructFoundationRow[];
  reactions?: StructReactionRow[];
}

function utilClass(u: number): string {
  if (u > 1.0) return "util-high";
  if (u >= 0.7) return "util-mid";
  return "util-ok";
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function makeTableWrap(headers: readonly string[]): {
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

    let hasStruct = false;
    for (const e of this.store.getAllEntities()) {
      if (
        e.kind === "Column" ||
        e.kind === "Beam" ||
        e.kind === "Support" ||
        e.kind === "Foundation" ||
        e.kind === "Wall"
      ) {
        hasStruct = true;
        break;
      }
    }

    this.body.innerHTML = "";
    if (!hasStruct) {
      this.body.innerHTML =
        '<p class="empty-hint">Add columns, beams, walls, foundations, or supports to view structural checks &amp; reactions.</p>';
      return;
    }

    if (!this.manualSolve && this.store.getElementCount() > 300) {
      this.body.innerHTML =
        '<p class="empty-hint">Large model — click Solve to run structural analysis.</p>';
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
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Members";
      this.body.appendChild(sub);

      const { wrap, tbody } = makeTableWrap(["Member", "Util", "Defl"]);
      for (const m of members.slice(0, 30)) {
        const u = typeof m.utilization === "number" ? m.utilization : 0;
        const pct = `${(u * 100).toFixed(0)}%`;
        const defl = typeof m.deflection === "number" ? `${(m.deflection * 1000).toFixed(1)} mm` : "—";
        const tr = document.createElement("tr");
        tr.innerHTML = [
          `<td class="mono-cell">${escapeHtml(m.id || "")}</td>`,
          `<td class="num-cell ${utilClass(u)}">${escapeHtml(pct)}</td>`,
          `<td class="num-cell">${escapeHtml(defl)}</td>`,
        ].join("");
        tbody.appendChild(tr);
      }
      this.body.appendChild(wrap);
    }

    const walls = data.walls ?? [];
    if (walls.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Load-Bearing Walls";
      this.body.appendChild(sub);

      const { wrap, tbody } = makeTableWrap(["Wall", "Axial (kN/m)", "Slend.", "Util"]);
      for (const w of walls.slice(0, 30)) {
        const axialKn = typeof w.axial_per_m === "number" ? (w.axial_per_m / 1000).toFixed(1) : "0.0";
        const slend = typeof w.slenderness === "number" ? w.slenderness.toFixed(1) : "—";
        const u = typeof w.utilization === "number" ? w.utilization : 0;
        const tr = document.createElement("tr");
        tr.innerHTML = [
          `<td class="mono-cell">${escapeHtml(w.id || "")}</td>`,
          `<td class="num-cell">${escapeHtml(axialKn)}</td>`,
          `<td class="num-cell">${escapeHtml(slend)}</td>`,
          `<td class="num-cell ${utilClass(u)}">${escapeHtml(`${(u * 100).toFixed(0)}%`)}</td>`,
        ].join("");
        tbody.appendChild(tr);
      }
      this.body.appendChild(wrap);
    }

    const foundations = data.foundations ?? [];
    if (foundations.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Foundations (Soil Bearing)";
      this.body.appendChild(sub);

      const { wrap, tbody } = makeTableWrap(["Foundation", "Host", "Bearing (kPa)", "Allow (kPa)", "Util"]);
      for (const f of foundations.slice(0, 30)) {
        const q = typeof f.bearing_pressure_pa === "number" ? (f.bearing_pressure_pa / 1000).toFixed(1) : "0.0";
        const allow = typeof f.allowable_pa === "number" ? (f.allowable_pa / 1000).toFixed(1) : "0.0";
        const u = typeof f.utilization === "number" ? f.utilization : 0;
        const tr = document.createElement("tr");
        tr.innerHTML = [
          `<td class="mono-cell">${escapeHtml(f.id || "")}</td>`,
          `<td class="mono-cell">${escapeHtml(f.host || "")}</td>`,
          `<td class="num-cell">${escapeHtml(q)}</td>`,
          `<td class="num-cell">${escapeHtml(allow)}</td>`,
          `<td class="num-cell ${utilClass(u)}">${escapeHtml(`${(u * 100).toFixed(0)}%`)}</td>`,
        ].join("");
        tbody.appendChild(tr);
      }
      this.body.appendChild(wrap);
    }

    const lintels = data.lintels ?? [];
    if (lintels.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Lintels";
      this.body.appendChild(sub);

      const { wrap, tbody } = makeTableWrap(["Opening", "Span (m)", "Util"]);
      for (const l of lintels.slice(0, 20)) {
        const span = typeof l.span === "number" ? l.span.toFixed(2) : "—";
        const u = typeof l.utilization === "number" ? l.utilization : 0;
        const tr = document.createElement("tr");
        tr.innerHTML = [
          `<td class="mono-cell">${escapeHtml(l.opening || l.id || "")}</td>`,
          `<td class="num-cell">${escapeHtml(span)}</td>`,
          `<td class="num-cell ${utilClass(u)}">${escapeHtml(`${(u * 100).toFixed(0)}%`)}</td>`,
        ].join("");
        tbody.appendChild(tr);
      }
      this.body.appendChild(wrap);
    }

    const reactions = data.reactions ?? [];
    if (reactions.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Support Reactions (kN)";
      this.body.appendChild(sub);

      const { wrap, tbody } = makeTableWrap(["Node", "Fx", "Fy", "Fz"]);
      for (const r of reactions.slice(0, 20)) {
        const tr = document.createElement("tr");
        const fmtKn = (n?: number) => (typeof n === "number" ? (n / 1000).toFixed(1) : "0.0");
        tr.innerHTML = [
          `<td class="mono-cell">${escapeHtml(r.node || "")}</td>`,
          `<td class="num-cell">${fmtKn(r.fx)}</td>`,
          `<td class="num-cell">${fmtKn(r.fy)}</td>`,
          `<td class="num-cell">${fmtKn(r.fz)}</td>`,
        ].join("");
        tbody.appendChild(tr);
      }
      this.body.appendChild(wrap);
    }

    if (
      members.length === 0 &&
      walls.length === 0 &&
      foundations.length === 0 &&
      lintels.length === 0 &&
      reactions.length === 0
    ) {
      this.body.innerHTML =
        '<p class="empty-hint">No solved structural members, walls, foundations, or reactions yet.</p>';
    }
  }
}
