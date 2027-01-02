import type { StudioStore } from "../state/store";

export class DiagnosticsPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly body: HTMLElement;
  private lastKey = "";

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section trade-section";
    section.setAttribute("aria-labelledby", "diagnostics-heading");

    const heading = document.createElement("h2");
    heading.id = "diagnostics-heading";
    heading.className = "panel-heading";
    heading.textContent = "Geometry Diagnostics";
    section.appendChild(heading);

    this.body = document.createElement("div");
    this.body.className = "panel-body violations-body";
    this.body.dataset.testid = "diagnostics-panel";
    section.appendChild(this.body);

    this.element = section;
  }

  sync(): void {
    const model = this.store.getModel();
    const key = `${model.generation()}|${model.hash()}`;
    if (key === this.lastKey) return;
    this.lastKey = key;

    const diags = this.store.getDiagnostics();
    this.body.replaceChildren();

    if (diags.length === 0) {
      const ok = document.createElement("p");
      ok.className = "empty-hint validate-ok";
      ok.textContent = "0 geometry diagnostics — model is clean.";
      this.body.appendChild(ok);
      return;
    }

    const list = document.createElement("ul");
    list.className = "violation-list";
    for (const d of diags) {
      const li = document.createElement("li");
      li.className = "violation-item";

      const head = document.createElement("div");
      head.className = "violation-head";

      const code = document.createElement("span");
      code.className = "violation-rule";
      code.textContent = d.code;

      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "violation-entity-btn";
      btn.textContent = d.entity;
      btn.addEventListener("click", () => {
        if (this.store.getEntity(d.entity)) {
          this.store.setSelection(d.entity);
        }
      });

      head.append(code, btn);

      const msg = document.createElement("div");
      msg.className = "violation-message";
      msg.textContent = d.prop ? `${d.prop}: ${d.message}` : d.message;

      li.append(head, msg);
      list.appendChild(li);
    }
    this.body.appendChild(list);
  }
}
