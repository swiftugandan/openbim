import type { StudioStore } from "../state/store";

const STANDARDS = [
  { id: "ibc", label: "IBC" },
  { id: "eurocode", label: "Eurocode" },
  { id: "accessibility", label: "Accessibility" },
];

export class ValidatePanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly packSelect: HTMLSelectElement;
  private readonly listEl: HTMLDivElement;
  private lastSig = "";

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section validate-section";
    section.setAttribute("aria-labelledby", "validate-heading");

    const heading = document.createElement("h2");
    heading.id = "validate-heading";
    heading.className = "panel-heading";
    heading.textContent = "Code Check";
    section.appendChild(heading);

    const controls = document.createElement("div");
    controls.className = "validate-controls";

    this.packSelect = document.createElement("select");
    this.packSelect.id = "studio-validate-pack";
    this.packSelect.className = "level-select validate-select";
    this.packSelect.setAttribute("aria-label", "Validation standard");
    for (const s of STANDARDS) {
      const opt = document.createElement("option");
      opt.value = s.id;
      opt.textContent = s.label;
      this.packSelect.appendChild(opt);
    }
    this.packSelect.addEventListener("change", () => {
      this.store.setValidationStandard(this.packSelect.value);
    });

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "pane-btn validate-btn";
    btn.dataset.testid = "validate";
    btn.textContent = "Validate";
    btn.addEventListener("click", () => {
      void this.store.validateAsync(this.packSelect.value);
    });

    controls.append(this.packSelect, btn);
    section.appendChild(controls);

    this.listEl = document.createElement("div");
    this.listEl.className = "panel-body violations-body";
    this.listEl.dataset.testid = "violations";
    section.appendChild(this.listEl);

    this.element = section;
  }

  sync(): void {
    const standard = this.store.getValidationStandard();
    if (this.packSelect.value !== standard) {
      this.packSelect.value = standard;
    }

    const result = this.store.getValidationResult();
    const err = this.store.getValidationError();
    const sig = `${standard}|${err ?? ""}|${
      result
        ? `${result.violations.length}:${result.dangling.length}:${result.conflicts.length}:${result.violations.map((v) => `${v.rule}:${v.entity}:${v.measured}:${v.limit}`).join(",")}`
        : "none"
    }`;
    if (sig === this.lastSig) return;
    this.lastSig = sig;

    this.listEl.innerHTML = "";
    if (err) {
      const p = document.createElement("p");
      p.className = "status-error";
      p.setAttribute("role", "alert");
      p.textContent = err;
      this.listEl.appendChild(p);
      return;
    }

    if (!result) {
      const hint = document.createElement("p");
      hint.className = "empty-hint";
      hint.textContent = "Run Validate to check code rules, dangling refs, and conflicts.";
      this.listEl.appendChild(hint);
      return;
    }

    const total = result.violations.length + result.dangling.length + result.conflicts.length;
    if (total === 0) {
      const ok = document.createElement("p");
      ok.className = "empty-hint validate-ok";
      ok.textContent = `No violations found (${standard}).`;
      this.listEl.appendChild(ok);
      return;
    }

    const list = document.createElement("ul");
    list.className = "violation-list";

    for (const v of result.violations) {
      const li = document.createElement("li");
      li.className = "violation-item";

      const head = document.createElement("div");
      head.className = "violation-head";

      const rule = document.createElement("span");
      rule.className = "violation-rule";
      rule.textContent = v.rule;

      const entityBtn = document.createElement("button");
      entityBtn.type = "button";
      entityBtn.className = "violation-entity-btn";
      entityBtn.textContent = v.entity;
      entityBtn.addEventListener("click", () => {
        if (this.store.getEntity(v.entity)) {
          this.store.setSelection(v.entity);
        }
      });

      head.append(rule, entityBtn);

      const msg = document.createElement("div");
      msg.className = "violation-message";
      msg.textContent = v.message;

      const detail = document.createElement("div");
      detail.className = "violation-detail";
      detail.textContent = `measured ${Number(v.measured.toFixed(4))} vs limit ${Number(v.limit.toFixed(4))}`;

      li.append(head, msg, detail);
      list.appendChild(li);
    }

    for (const d of result.dangling) {
      const li = document.createElement("li");
      li.className = "violation-item";
      const text = document.createElement("div");
      text.className = "violation-message";
      text.textContent = `Dangling ref: ${d.source}.${d.key} -> ${d.target}`;
      li.appendChild(text);
      list.appendChild(li);
    }

    for (const c of result.conflicts) {
      const li = document.createElement("li");
      li.className = "violation-item";
      const text = document.createElement("div");
      text.className = "violation-message";
      text.textContent = `Conflict: ${c.id}`;
      li.appendChild(text);
      list.appendChild(li);
    }

    this.listEl.appendChild(list);
  }
}
