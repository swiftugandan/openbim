import { ALL_DISCIPLINES, type StudioStore } from "../state/store";

const TOGGLE_KINDS: readonly string[] = [
  "Wall",
  "Slab",
  "Opening",
  "Roof",
  "Stair",
  "Column",
  "Beam",
  "Furniture",
  "Space",
  "Grid",
  "Dimension",
];

export class VisibilityPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly body: HTMLElement;
  private lastKey = "";

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section trade-section";
    section.setAttribute("aria-labelledby", "visibility-heading");

    const heading = document.createElement("h2");
    heading.id = "visibility-heading";
    heading.className = "panel-heading";
    heading.textContent = "Visibility";
    section.appendChild(heading);

    this.body = document.createElement("div");
    this.body.className = "panel-body trade-body";
    this.body.dataset.testid = "visibility-panel";
    section.appendChild(this.body);

    this.element = section;
  }

  sync(): void {
    const vis = this.store.getVisibility();
    const levels = this.store.getLevels();
    const key = `${JSON.stringify(vis)}|${levels.map((l) => l.id).join(",")}`;
    if (key === this.lastKey) return;
    this.lastKey = key;

    this.body.innerHTML = "";

    const discSet = new Set(vis.disciplines);
    const hideKindSet = new Set(vis.hideKinds);
    const hideLevelSet = new Set(vis.hideLevels);

    // Disciplines
    const discHead = document.createElement("h3");
    discHead.className = "trade-subheading";
    discHead.textContent = "Disciplines";
    const discGrid = document.createElement("div");
    discGrid.className = "vis-grid";
    for (const d of ALL_DISCIPLINES) {
      const label = document.createElement("label");
      label.className = "vis-check";
      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.checked = discSet.has(d);
      cb.addEventListener("change", () => {
        const next = new Set(this.store.getVisibility().disciplines);
        if (cb.checked) next.add(d);
        else next.delete(d);
        this.store.setVisibility({
          ...this.store.getVisibility(),
          disciplines: ALL_DISCIPLINES.filter((x) => next.has(x)),
        });
      });
      const span = document.createElement("span");
      span.textContent = d;
      label.append(cb, span);
      discGrid.appendChild(label);
    }
    this.body.append(discHead, discGrid);

    // Levels
    if (levels.length > 0) {
      const lvlHead = document.createElement("h3");
      lvlHead.className = "trade-subheading";
      lvlHead.textContent = "Levels";
      const lvlGrid = document.createElement("div");
      lvlGrid.className = "vis-grid";
      for (const lvl of levels) {
        const label = document.createElement("label");
        label.className = "vis-check";
        const cb = document.createElement("input");
        cb.type = "checkbox";
        cb.checked = !hideLevelSet.has(lvl.id);
        cb.addEventListener("change", () => {
          const next = new Set(this.store.getVisibility().hideLevels);
          if (cb.checked) next.delete(lvl.id);
          else next.add(lvl.id);
          this.store.setVisibility({
            ...this.store.getVisibility(),
            hideLevels: Array.from(next),
          });
        });
        const span = document.createElement("span");
        span.textContent = lvl.id;
        label.append(cb, span);
        lvlGrid.appendChild(label);
      }
      this.body.append(lvlHead, lvlGrid);
    }

    // Kinds
    const kindHead = document.createElement("h3");
    kindHead.className = "trade-subheading";
    kindHead.textContent = "Kinds";
    const kindGrid = document.createElement("div");
    kindGrid.className = "vis-grid";
    for (const k of TOGGLE_KINDS) {
      const label = document.createElement("label");
      label.className = "vis-check";
      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.checked = !hideKindSet.has(k);
      cb.addEventListener("change", () => {
        const next = new Set(this.store.getVisibility().hideKinds);
        if (cb.checked) next.delete(k);
        else next.add(k);
        this.store.setVisibility({
          ...this.store.getVisibility(),
          hideKinds: Array.from(next),
        });
      });
      const span = document.createElement("span");
      span.textContent = k;
      label.append(cb, span);
      kindGrid.appendChild(label);
    }
    this.body.append(kindHead, kindGrid);
  }
}
