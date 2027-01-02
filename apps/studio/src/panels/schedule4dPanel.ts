import type { StudioStore } from "../state/store";

interface ScheduleTaskRow {
  id?: string;
  wbs?: string;
  name?: string;
  start_day?: number;
  end_day?: number;
  duration_days?: number;
  cost?: number;
  is_critical?: boolean;
}

interface PhaseCashflowRow {
  phase?: string;
  cost?: number;
}

interface CostScheduleResult {
  total_cost?: number;
  duration_days?: number;
  critical_path?: string[];
  tasks?: ScheduleTaskRow[];
  phase_cashflow?: PhaseCashflowRow[];
}

function fmtMoney(v: number | undefined): string {
  if (typeof v !== "number" || !Number.isFinite(v)) return "0";
  return v.toLocaleString(undefined, { maximumFractionDigits: 0 });
}

export class Schedule4DPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly body: HTMLElement;
  private readonly solveBtn: HTMLButtonElement;
  private readonly daySlider: HTMLInputElement;
  private readonly dayLabel: HTMLSpanElement;
  private currentDay = 0;
  private lastKey = "";
  private loading = false;
  private lastResult: { data: CostScheduleResult | null; error: string | null } | null = null;

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section trade-section";
    section.setAttribute("aria-labelledby", "schedule-4d-heading");

    const heading = document.createElement("h2");
    heading.id = "schedule-4d-heading";
    heading.className = "panel-heading";
    heading.textContent = "4D / 5D Schedule & Cost";
    section.appendChild(heading);

    const controls = document.createElement("div");
    controls.className = "trade-controls";

    this.solveBtn = document.createElement("button");
    this.solveBtn.type = "button";
    this.solveBtn.className = "pane-btn";
    this.solveBtn.dataset.testid = "solve-schedule-4d";
    this.solveBtn.textContent = "Solve 4D/5D";
    this.solveBtn.addEventListener("click", () => {
      void this.runSolve(true);
    });

    const sliderWrap = document.createElement("label");
    sliderWrap.className = "timeline-control";
    this.dayLabel = document.createElement("span");
    this.dayLabel.className = "timeline-day-label";
    this.dayLabel.textContent = "Day 0";
    this.daySlider = document.createElement("input");
    this.daySlider.type = "range";
    this.daySlider.min = "0";
    this.daySlider.max = "30";
    this.daySlider.value = "0";
    this.daySlider.setAttribute("aria-label", "4D timeline day");
    this.daySlider.addEventListener("input", () => {
      this.currentDay = Number.parseInt(this.daySlider.value, 10) || 0;
      this.dayLabel.textContent = `Day ${this.currentDay}`;
      if (this.lastResult) this.renderResult(this.lastResult);
    });
    sliderWrap.append(this.dayLabel, this.daySlider);

    controls.append(this.solveBtn, sliderWrap);
    section.appendChild(controls);

    this.body = document.createElement("div");
    this.body.className = "panel-body trade-body";
    this.body.dataset.testid = "schedule-4d-panel";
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
    this.body.innerHTML = '<p class="empty-hint">Computing CPM schedule &amp; 5D BOQ in worker…</p>';
    try {
      const res = await this.store.solveTradeAsync<CostScheduleResult>("cost_schedule");
      this.lastKey = key;
      this.lastResult = res;
      this.renderResult(res);
    } finally {
      this.loading = false;
      this.solveBtn.disabled = false;
    }
  }

  private renderResult(res: { data: CostScheduleResult | null; error: string | null }): void {
    this.body.replaceChildren();
    if (res.error || !res.data) {
      const p = document.createElement("p");
      p.className = "empty-hint";
      p.textContent = res.error ? `Schedule note: ${res.error}` : "No schedule/cost results.";
      this.body.appendChild(p);
      return;
    }

    const d = res.data;
    const totalDays = Math.max(1, Math.ceil(typeof d.duration_days === "number" ? d.duration_days : 0));
    this.daySlider.max = String(totalDays);
    if (this.currentDay > totalDays) {
      this.currentDay = totalDays;
      this.daySlider.value = String(totalDays);
      this.dayLabel.textContent = `Day ${totalDays}`;
    }

    const summary = document.createElement("dl");
    summary.className = "kpi-grid";
    for (const [label, val] of [
      ["Total Cost", fmtMoney(d.total_cost)],
      ["Duration", `${typeof d.duration_days === "number" ? d.duration_days.toFixed(0) : "0"} days`],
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

    const tasks = d.tasks ?? [];
    if (tasks.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "CPM Tasks";
      this.body.appendChild(sub);

      const list = document.createElement("ul");
      list.className = "gantt-list";
      for (const task of tasks.slice(0, 25)) {
        const s = typeof task.start_day === "number" ? task.start_day : 0;
        const dur = typeof task.duration_days === "number" ? task.duration_days : 0;
        const e = typeof task.end_day === "number" ? task.end_day : s + dur;
        const active = this.currentDay >= s && this.currentDay <= e;

        const li = document.createElement("li");
        li.className = `gantt-row${task.is_critical ? " is-critical" : ""}${active ? " is-active-day" : ""}`;

        const meta = document.createElement("div");
        meta.className = "gantt-meta";
        const nameBtn = document.createElement("button");
        nameBtn.type = "button";
        nameBtn.className = "violation-entity-btn";
        nameBtn.textContent = `${task.wbs ? `${task.wbs} ` : ""}${task.name || task.id || "Task"}`;
        nameBtn.addEventListener("click", () => {
          if (task.id && this.store.getEntity(task.id)) {
            this.store.setSelection(task.id);
          }
        });
        const spanTxt = document.createElement("span");
        spanTxt.className = "gantt-days";
        spanTxt.textContent = `d${s}–d${e} · ${fmtMoney(task.cost)}`;
        meta.append(nameBtn, spanTxt);

        const track = document.createElement("div");
        track.className = "gantt-track";
        const bar = document.createElement("div");
        bar.className = `gantt-bar${task.is_critical ? " is-critical" : ""}`;
        bar.style.left = `${Math.max(0, Math.min(100, (s / totalDays) * 100)).toFixed(1)}%`;
        bar.style.width = `${Math.max(2, Math.min(100, ((e - s) / totalDays) * 100)).toFixed(1)}%`;
        track.appendChild(bar);

        li.append(meta, track);
        list.appendChild(li);
      }
      this.body.appendChild(list);
    }

    const cashflow = d.phase_cashflow ?? [];
    if (cashflow.length > 0) {
      const sub = document.createElement("h3");
      sub.className = "trade-subheading";
      sub.textContent = "Phase Cashflow";
      this.body.appendChild(sub);

      const wrap = document.createElement("div");
      wrap.className = "trade-table-wrap";
      const table = document.createElement("table");
      table.className = "trade-table";
      const thead = document.createElement("thead");
      const htr = document.createElement("tr");
      for (const h of ["Phase", "Cost"]) {
        const th = document.createElement("th");
        th.scope = "col";
        th.textContent = h;
        htr.appendChild(th);
      }
      thead.appendChild(htr);
      const tbody = document.createElement("tbody");
      for (const row of cashflow) {
        const tr = document.createElement("tr");
        const tdP = document.createElement("td");
        tdP.className = "mono-cell";
        tdP.textContent = row.phase || "Unassigned";
        const tdC = document.createElement("td");
        tdC.className = "num-cell";
        tdC.textContent = fmtMoney(row.cost);
        tr.append(tdP, tdC);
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
