import type { StudioStore } from "../state/store";

export class HistoryPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly list: HTMLOListElement;
  private lastSignature = "";

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section history-section";
    section.setAttribute("aria-labelledby", "history-heading");

    const heading = document.createElement("h2");
    heading.id = "history-heading";
    heading.className = "panel-heading";
    heading.textContent = "History";
    section.appendChild(heading);

    this.list = document.createElement("ol");
    this.list.className = "history-list";
    this.list.dataset.testid = "history";
    this.list.setAttribute("aria-label", "Edit history");
    section.appendChild(this.list);

    this.element = section;
  }

  sync(): void {
    const history = this.store.getHistory();
    const activeIndex = this.store.getHistoryIndex();
    const sig = `${activeIndex}|${history.map((h) => `${h.id}:${h.label}`).join("|")}`;
    if (sig === this.lastSignature) return;
    this.lastSignature = sig;

    this.list.innerHTML = "";

    const baseLi = document.createElement("li");
    baseLi.className = `history-item${activeIndex === -1 ? " is-current" : ""}`;
    const baseBtn = document.createElement("button");
    baseBtn.type = "button";
    baseBtn.className = "history-btn";
    baseBtn.setAttribute("aria-current", activeIndex === -1 ? "step" : "false");
    baseBtn.innerHTML = '<span class="history-idx">0</span><span class="history-label">Initial project</span>';
    baseBtn.addEventListener("click", () => this.store.jumpToHistory(-1));
    baseLi.appendChild(baseBtn);
    this.list.appendChild(baseLi);

    for (let i = 0; i < history.length; i++) {
      const entry = history[i]!;
      const li = document.createElement("li");
      const isCurrent = i === activeIndex;
      const isUndone = i > activeIndex;
      li.className = `history-item${isCurrent ? " is-current" : ""}${isUndone ? " is-undone" : ""}`;

      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "history-btn";
      btn.setAttribute("aria-current", isCurrent ? "step" : "false");

      const idxSpan = document.createElement("span");
      idxSpan.className = "history-idx";
      idxSpan.textContent = String(i + 1);

      const labelSpan = document.createElement("span");
      labelSpan.className = "history-label";
      labelSpan.textContent = entry.label;

      btn.append(idxSpan, labelSpan);
      btn.addEventListener("click", () => this.store.jumpToHistory(i));
      li.appendChild(btn);
      this.list.appendChild(li);
    }

    const currentEl = this.list.querySelector(".is-current");
    currentEl?.scrollIntoView({ block: "nearest" });
  }
}
