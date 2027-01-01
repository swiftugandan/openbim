import type { StudioStore } from "../state/store";

export class IssuesPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly body: HTMLDivElement;
  private lastSig = "";

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section issues-section";
    section.setAttribute("aria-labelledby", "issues-heading");

    const heading = document.createElement("h2");
    heading.id = "issues-heading";
    heading.className = "panel-heading";
    heading.textContent = "Issues";
    section.appendChild(heading);

    this.body = document.createElement("div");
    this.body.className = "panel-body issues-body";
    this.body.dataset.testid = "issues";
    section.appendChild(this.body);

    this.element = section;
  }

  sync(): void {
    const selection = this.store.getSelection();
    const allIssues = this.store.getIssues();
    const linked = selection
      ? allIssues.filter((issue) => issue.entities.includes(selection))
      : [];
    const sig = `${selection ?? ""}|${linked.map((i) => `${i.id}:${i.status}:${i.title}`).join("|")}`;
    if (sig === this.lastSig) return;
    this.lastSig = sig;

    this.body.innerHTML = "";
    if (!selection) {
      const hint = document.createElement("p");
      hint.className = "empty-hint";
      hint.textContent = "Select an element to view linked BCF issues.";
      this.body.appendChild(hint);
      return;
    }

    if (linked.length === 0) {
      const hint = document.createElement("p");
      hint.className = "empty-hint";
      hint.textContent = `No BCF issues linked to ${selection}.`;
      this.body.appendChild(hint);
      return;
    }

    const list = document.createElement("ul");
    list.className = "issue-list";
    for (const issue of linked) {
      const li = document.createElement("li");
      li.className = "issue-item";

      const title = document.createElement("div");
      title.className = "issue-title";
      title.textContent = issue.title || "(Untitled issue)";

      const meta = document.createElement("div");
      meta.className = "issue-meta";

      const status = document.createElement("span");
      status.className = "issue-status";
      status.textContent = issue.status || "Open";

      const idEl = document.createElement("span");
      idEl.className = "issue-id";
      idEl.textContent = issue.id;

      meta.append(status, idEl);
      li.append(title, meta);
      list.appendChild(li);
    }
    this.body.appendChild(list);
  }
}
