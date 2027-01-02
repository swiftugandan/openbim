import { getEffectiveEntityProps } from "../state/catalog";
import type { StudioStore } from "../state/store";
import { type Entity, type Value, asNum, isRefValue } from "../state/types";

interface PropRowSpec {
  readonly key: string;
  readonly label: string;
  readonly kind: "num" | "text" | "bool" | "ref" | "list";
  readonly unit?: string;
  readonly inherited: boolean;
}

const LENGTH_KEYS = new Set([
  "x1",
  "y1",
  "x2",
  "y2",
  "height",
  "base_offset",
  "elevation",
  "thickness",
  "offset",
  "sill",
  "width",
  "z_offset",
  "section_b",
  "section_h",
  "x",
  "y",
  "z",
  "base",
]);

function orderedPropSpecs(
  entity: Entity,
  props: Record<string, Value>,
  inherited: ReadonlySet<string>,
): PropRowSpec[] {
  const specs: PropRowSpec[] = [];
  const seen = new Set<string>();

  const pushSpec = (key: string, label: string, kind: PropRowSpec["kind"], unit?: string) => {
    if (seen.has(key)) return;
    seen.add(key);
    specs.push({ key, label, kind, unit, inherited: inherited.has(key) });
  };

  if (entity.kind === "Wall") {
    pushSpec("x1", "Start X", "num", "m");
    pushSpec("y1", "Start Y", "num", "m");
    pushSpec("x2", "End X", "num", "m");
    pushSpec("y2", "End Y", "num", "m");
    pushSpec("height", "Height", "num", "m");
    pushSpec("base_offset", "Base Offset", "num", "m");
    pushSpec("level", "Level", "ref");
    pushSpec("type", "Wall Type", "ref");
    if (props.finish_left !== undefined) pushSpec("finish_left", "Finish Left", "ref");
    if (props.finish_right !== undefined) pushSpec("finish_right", "Finish Right", "ref");
  } else if (entity.kind === "Slab") {
    pushSpec("thickness", "Thickness", "num", "m");
    pushSpec("boundary", "Boundary", "list", "m");
    pushSpec("level", "Level", "ref");
    if (props.finish_top !== undefined) pushSpec("finish_top", "Finish Top", "ref");
    if (props.finish_bottom !== undefined) pushSpec("finish_bottom", "Finish Bottom", "ref");
  } else if (entity.kind === "Opening") {
    pushSpec("kind", "Kind", "text");
    pushSpec("offset", "Offset", "num", "m");
    pushSpec("sill", "Sill", "num", "m");
    pushSpec("width", "Width", "num", "m");
    pushSpec("height", "Height", "num", "m");
    pushSpec("host", "Host Wall", "ref");
    if (props.product !== undefined) pushSpec("product", "Product", "ref");
  } else if (entity.kind === "Roof" || entity.kind === "RoofPlane") {
    pushSpec("slope", "Slope", "num");
    pushSpec("angle", "Angle", "num");
    pushSpec("thickness", "Thickness", "num", "m");
    if (props.eave_elevation !== undefined) pushSpec("eave_elevation", "Eave Elevation", "num", "m");
    else if (props.base !== undefined) pushSpec("base", "Base", "num", "m");
    pushSpec("boundary", "Boundary", "list", "m");
    if (entity.kind === "Roof") pushSpec("level", "Level", "ref");
    if (entity.kind === "RoofPlane") pushSpec("roof", "Roof", "ref");
    if (props.covering !== undefined) pushSpec("covering", "Covering", "ref");
  } else if (entity.kind === "Furniture") {
    pushSpec("x", "X", "num", "m");
    pushSpec("y", "Y", "num", "m");
    pushSpec("angle", "Angle", "num");
    if (props.z_offset !== undefined) pushSpec("z_offset", "Z Offset", "num", "m");
    pushSpec("level", "Level", "ref");
    pushSpec("product", "Product", "ref");
    if (props.size !== undefined) pushSpec("size", "Size", "list", "m");
  } else if (entity.kind === "Level") {
    pushSpec("elevation", "Elevation", "num", "m");
  }

  for (const [key, value] of Object.entries(props).sort(([a], [b]) => a.localeCompare(b))) {
    if (key.startsWith("_") || seen.has(key)) continue;
    if (typeof value === "number") {
      pushSpec(key, key, "num", LENGTH_KEYS.has(key) ? "m" : undefined);
    } else if (typeof value === "boolean") {
      pushSpec(key, key, "bool");
    } else if (isRefValue(value)) {
      pushSpec(key, key, "ref");
    } else if (Array.isArray(value)) {
      pushSpec(key, key, "list");
    } else {
      pushSpec(key, key, "text");
    }
  }

  return specs;
}

function formatNum(value: number): string {
  if (!Number.isFinite(value)) return "0";
  return String(Math.round(value * 1e6) / 1e6);
}

function formatList(value: Value | undefined): string {
  if (!Array.isArray(value)) return "";
  return value
    .map((item) => {
      if (typeof item === "number") return formatNum(item);
      if (isRefValue(item)) return item.ref;
      return String(item);
    })
    .join(", ");
}

function displayValueForSpec(props: Record<string, Value>, spec: PropRowSpec): string {
  const raw = props[spec.key];
  if (spec.kind === "num") {
    return formatNum(asNum(raw, 0));
  }
  if (spec.kind === "ref") {
    return isRefValue(raw) ? raw.ref : "";
  }
  if (spec.kind === "list") {
    return formatList(raw);
  }
  if (spec.kind === "text") {
    return typeof raw === "string" ? raw : "";
  }
  return "";
}

export class PropsPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly content: HTMLElement;
  private renderedEntityId: string | null = null;
  private renderedSpecKey = "";
  private inputs = new Map<string, HTMLInputElement>();

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section props-section";
    section.setAttribute("aria-labelledby", "props-heading");

    const heading = document.createElement("h2");
    heading.id = "props-heading";
    heading.className = "panel-heading";
    heading.textContent = "Properties";
    section.appendChild(heading);

    this.content = document.createElement("div");
    this.content.className = "props-body";
    this.content.dataset.testid = "props-panel";
    section.appendChild(this.content);

    this.element = section;
  }

  sync(): void {
    const entity = this.store.getSelectedEntity();
    if (!entity) {
      if (this.renderedEntityId !== null || this.content.childElementCount === 0) {
        this.renderedEntityId = null;
        this.renderedSpecKey = "";
        this.inputs.clear();
        this.content.innerHTML =
          '<p class="empty-hint">Select an element in 3D or 2D to inspect and edit its properties.</p>';
      }
      return;
    }

    const entities = this.store.getEntitiesMap();
    const effective = getEffectiveEntityProps(entities, entity);
    const specs = orderedPropSpecs(entity, effective.props, effective.inherited);
    const specKey = `${entity.id}|${specs.map((s) => `${s.key}:${s.kind}:${s.inherited ? 1 : 0}`).join(",")}`;

    if (specKey !== this.renderedSpecKey) {
      this.renderedEntityId = entity.id;
      this.renderedSpecKey = specKey;
      this.inputs.clear();
      this.content.innerHTML = "";

      const header = document.createElement("div");
      header.className = "entity-header";

      const meta = document.createElement("div");
      meta.className = "entity-meta";
      const badge = document.createElement("span");
      badge.className = "entity-kind";
      badge.textContent = entity.kind;
      const idEl = document.createElement("span");
      idEl.className = "entity-id";
      idEl.textContent = entity.id;
      meta.append(badge, idEl);

      const deleteBtn = document.createElement("button");
      deleteBtn.type = "button";
      deleteBtn.className = "danger-btn";
      deleteBtn.title = `Delete ${entity.kind} ${entity.id}`;
      deleteBtn.textContent = "Delete";
      deleteBtn.disabled = entity.kind === "Level" || entity.kind === "WallType";
      deleteBtn.addEventListener("click", () => {
        this.store.deleteEntity(entity.id);
      });

      header.append(meta, deleteBtn);
      this.content.appendChild(header);

      const form = document.createElement("div");
      form.className = "prop-grid";

      for (const spec of specs) {
        const row = document.createElement("div");
        row.className = spec.inherited ? "prop-row prop-inherited" : "prop-row";

        const inputId = `prop-input-${entity.id}-${spec.key}`;
        const label = document.createElement("label");
        label.className = "prop-label";
        label.htmlFor = inputId;
        label.textContent = spec.label;
        if (spec.inherited) {
          label.title = `${spec.label} (inherited from linked product)`;
        }

        const fieldWrap = document.createElement("div");
        fieldWrap.className = "prop-field";

        const input = document.createElement("input");
        input.id = inputId;
        input.className = "prop-input";
        input.dataset.testid = `prop-${spec.key}`;

        if (spec.kind === "num") {
          input.type = "number";
          input.step = "any";
          input.inputMode = "decimal";
          input.value = displayValueForSpec(effective.props, spec);
        } else if (spec.kind === "bool") {
          input.type = "checkbox";
          input.checked = Boolean(effective.props[spec.key]);
        } else if (spec.kind === "ref") {
          input.type = "text";
          input.readOnly = true;
          input.value = displayValueForSpec(effective.props, spec);
        } else {
          input.type = "text";
          input.value = displayValueForSpec(effective.props, spec);
        }

        const commitInput = (): void => {
          const live = this.store.getEntity(entity.id);
          if (!live) return;
          if (spec.kind === "ref") return;
          const liveEff = getEffectiveEntityProps(this.store.getEntitiesMap(), live).props;
          if (spec.kind === "num") {
            const parsed = Number.parseFloat(input.value);
            if (!Number.isFinite(parsed)) {
              input.value = displayValueForSpec(liveEff, spec);
              return;
            }
            const ok = this.store.setEntityProp(entity.id, spec.key, parsed);
            const updated = this.store.getEntity(entity.id);
            if (!ok && updated) {
              const updEff = getEffectiveEntityProps(this.store.getEntitiesMap(), updated).props;
              input.value = displayValueForSpec(updEff, spec);
            }
          } else if (spec.kind === "bool") {
            this.store.setEntityProp(entity.id, spec.key, input.checked);
          } else if (spec.kind === "list") {
            const parts = input.value
              .split(",")
              .map((s) => Number.parseFloat(s.trim()))
              .filter((n) => Number.isFinite(n));
            if (parts.length > 0) {
              this.store.setEntityProp(entity.id, spec.key, parts);
            } else {
              input.value = displayValueForSpec(liveEff, spec);
            }
          } else {
            this.store.setEntityProp(entity.id, spec.key, input.value);
          }
        };

        input.addEventListener("keydown", (ev) => {
          if (ev.key === "Enter") {
            ev.preventDefault();
            commitInput();
          } else if (ev.key === "Escape") {
            const live = this.store.getEntity(entity.id);
            if (live) {
              const liveEff = getEffectiveEntityProps(this.store.getEntitiesMap(), live).props;
              if (spec.kind === "bool") {
                input.checked = Boolean(liveEff[spec.key]);
              } else {
                input.value = displayValueForSpec(liveEff, spec);
              }
            }
            input.blur();
          }
        });
        input.addEventListener("change", commitInput);

        fieldWrap.appendChild(input);
        if (spec.unit) {
          const unitSpan = document.createElement("span");
          unitSpan.className = "prop-unit";
          unitSpan.textContent = spec.unit;
          unitSpan.setAttribute("aria-hidden", "true");
          fieldWrap.appendChild(unitSpan);
        }

        row.append(label, fieldWrap);
        form.appendChild(row);
        this.inputs.set(spec.key, input);
      }

      this.content.appendChild(form);
      return;
    }

    // Update live values (e.g. after undo/redo or Product update) without rebuilding the DOM.
    for (const spec of specs) {
      const input = this.inputs.get(spec.key);
      if (!input || document.activeElement === input) continue;
      if (spec.kind === "bool") {
        input.checked = Boolean(effective.props[spec.key]);
      } else {
        const nextVal = displayValueForSpec(effective.props, spec);
        if (input.value !== nextVal) {
          input.value = nextVal;
        }
      }
    }
  }
}
