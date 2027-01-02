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

interface MepCircuitRow {
  id?: string;
  current?: number;
  voltage_drop?: number;
  voltage_drop_pct?: number;
}

interface MepSolveResult {
  segments?: MepSegmentRow[];
  ports?: MepPortRow[];
  continuity_residual?: number;
  circuits?: MepCircuitRow[];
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

function formatFlow(flow: number | undefined, isAir: boolean): string {
  if (typeof flow !== "number" || !Number.isFinite(flow)) return "—";
  if (isAir) return `${Math.abs(flow).toFixed(3)} m³/s`;
  return `${(Math.abs(flow) * 1000).toFixed(2)} L/s`;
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
    const routeSummary = this.store.getLastRouteSummary() ?? "";
    const disconnected = this.store.getDisconnectedPorts();
    const discKey = disconnected.map((d) => `${d.id}:${d.system}`).join(",");
    const key = `${model.generation()}|${model.hash()}|${discKey}|${routeSummary}`;
    if (key === this.lastKey) return;
    this.lastKey = key;

    let hasMep = false;
    for (const e of this.store.getAllEntities()) {
      if (e.kind === "Segment" || e.kind === "Port" || e.kind === "Circuit" || e.kind === "MepSystem") {
        hasMep = true;
        break;
      }
    }

    this.body.innerHTML = "";
    if (!hasMep) {
      this.body.innerHTML =
        '<p class="empty-hint">No MEP pipes, ducts, or circuits in this model. Use Port, Segment, and Route MEP tools to author networks.</p>';
      return;
    }

    if (routeSummary) {
      const note = document.createElement("p");
      note.className = "mep-route-note";
      note.textContent = routeSummary;
      this.body.appendChild(note);
    }

    // Disconnected Port warnings (skips medium === "electricity" and Circuit ports).
    if (disconnected.length > 0) {
      const warn = document.createElement("div");
      warn.className = "mep-warning-box";
      warn.dataset.testid = "mep-disconnected-warnings";
      warn.setAttribute("role", "status");
      const title = document.createElement("strong");
      title.textContent = `Disconnected port${disconnected.length === 1 ? "" : "s"} (${disconnected.length}): `;
      const list = document.createElement("span");
      list.textContent = disconnected
        .map((d) => (d.system ? `${d.id} (${d.system})` : d.id))
        .join(", ");
      const hint = document.createElement("div");
      hint.className = "mep-warning-hint";
      hint.textContent = "Connect with Segment or click Route MEP to synthesize routing.";
      warn.append(title, list, hint);
      this.body.appendChild(warn);
    }

    const { data, error } = this.store.solveTrade<MepSolveResult>("mep");
    if (error || !data) {
      const p = document.createElement("p");
      p.className = "empty-hint";
      p.textContent = error ? `MEP note: ${error}` : "No MEP results.";
      this.body.appendChild(p);
      return;
    }

    if (typeof data.continuity_residual === "number" && Number.isFinite(data.continuity_residual)) {
      const resEl = document.createElement("p");
      resEl.className = "mep-residual";
      const val = Math.abs(data.continuity_residual);
      resEl.textContent = `Continuity residual: ${val === 0 ? "0.0" : val.toExponential(2)}`;
      if (val > 1e-4) resEl.classList.add("util-high");
      this.body.appendChild(resEl);
    }

    const segments = data.segments ?? [];
    if (segments.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Segments (Flow / Velocity / Δp)";
      this.body.appendChild(sub);

      const { wrap, tbody } = makeTableWrap(["Seg", "Flow", "v (m/s)", "Δp (Pa)", "Size"]);
      for (const seg of segments.slice(0, 40)) {
        const vel = typeof seg.velocity === "number" ? Math.abs(seg.velocity) : 0;
        const dp = typeof seg.dp === "number" ? Math.abs(seg.dp) : 0;
        const isAir = seg.service === "supply_air" || seg.service === "return_air";
        const highVel = isAir ? vel > 10.0 : vel > 2.5;
        const highDp = dp > 5000;
        const vCls = highVel ? "num-cell util-high" : "num-cell";
        const dpCls = highDp ? "num-cell util-high" : "num-cell";
        const vTxt = highVel ? `${vel.toFixed(2)} !` : vel.toFixed(2);
        const dpTxt = highDp ? `${dp.toFixed(0)} !` : dp.toFixed(0);

        const tr = document.createElement("tr");
        tr.innerHTML = [
          `<td class="mono-cell">${escapeHtml(seg.id || "")}</td>`,
          `<td class="num-cell">${escapeHtml(formatFlow(seg.flow, isAir))}</td>`,
          `<td class="${vCls}"${highVel ? ' title="High velocity"' : ""}>${escapeHtml(vTxt)}</td>`,
          `<td class="${dpCls}"${highDp ? ' title="High pressure drop"' : ""}>${escapeHtml(dpTxt)}</td>`,
          `<td class="mono-cell">${escapeHtml(seg.size || "—")}</td>`,
        ].join("");
        tbody.appendChild(tr);
      }
      this.body.appendChild(wrap);
    }

    const ports = data.ports ?? [];
    if (ports.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Port Pressures (kPa)";
      this.body.appendChild(sub);

      const { wrap, tbody } = makeTableWrap(["Port", "Pressure"]);
      for (const p of ports.slice(0, 30)) {
        const pressurePa = typeof p.pressure === "number" ? p.pressure : 0;
        const kpa = (pressurePa / 1000).toFixed(1);
        const cls = pressurePa < 0 ? "num-cell util-high" : "num-cell";
        const tr = document.createElement("tr");
        tr.innerHTML = [
          `<td class="mono-cell">${escapeHtml(p.id || "")}</td>`,
          `<td class="${cls}">${escapeHtml(`${kpa} kPa`)}</td>`,
        ].join("");
        tbody.appendChild(tr);
      }
      this.body.appendChild(wrap);
    }

    const circuits = data.circuits ?? [];
    if (circuits.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Electrical Circuits";
      this.body.appendChild(sub);

      const { wrap, tbody } = makeTableWrap(["Circuit", "I (A)", "ΔV (V)", "ΔV (%)"]);
      for (const c of circuits.slice(0, 20)) {
        const pct = typeof c.voltage_drop_pct === "number" ? c.voltage_drop_pct : 0;
        const pctCls = pct > 5.0 ? "num-cell util-high" : pct > 3.0 ? "num-cell util-mid" : "num-cell";
        const tr = document.createElement("tr");
        tr.innerHTML = [
          `<td class="mono-cell">${escapeHtml(c.id || "")}</td>`,
          `<td class="num-cell">${typeof c.current === "number" ? c.current.toFixed(2) : "—"}</td>`,
          `<td class="num-cell">${typeof c.voltage_drop === "number" ? c.voltage_drop.toFixed(2) : "—"}</td>`,
          `<td class="${pctCls}">${pct.toFixed(2)}%</td>`,
        ].join("");
        tbody.appendChild(tr);
      }
      this.body.appendChild(wrap);
    }

    if (segments.length === 0 && ports.length === 0 && circuits.length === 0 && disconnected.length === 0) {
      this.body.innerHTML = '<p class="empty-hint">No solved MEP segments, ports, or circuits.</p>';
    }
  }
}
