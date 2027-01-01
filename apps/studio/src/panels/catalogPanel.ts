import { asciiCmp, formatCategoryLabel, productEntityId, resolvePlanColour } from "../state/catalog";
import type { StudioStore } from "../state/store";

export class CatalogPanel {
  readonly element: HTMLElement;
  private readonly store: StudioStore;
  private readonly fileInput: HTMLInputElement;
  private readonly errorEl: HTMLParagraphElement;
  private readonly selectedEl: HTMLSpanElement;
  private readonly assignBtn: HTMLButtonElement;
  private readonly listContainer: HTMLDivElement;
  private readonly productButtons = new Map<string, HTMLButtonElement>();
  private lastCatalogSig = "";

  constructor(store: StudioStore) {
    this.store = store;

    const section = document.createElement("section");
    section.className = "inspector-section catalog-section";
    section.setAttribute("aria-labelledby", "catalog-heading");

    const heading = document.createElement("h2");
    heading.id = "catalog-heading";
    heading.className = "panel-heading";
    heading.textContent = "Catalogues";
    section.appendChild(heading);

    const controls = document.createElement("div");
    controls.className = "catalog-controls";

    const importRow = document.createElement("div");
    importRow.className = "catalog-import-row";

    const importLabel = document.createElement("label");
    importLabel.className = "catalog-import-label";
    importLabel.htmlFor = "studio-catalog-import";
    importLabel.textContent = "Import catalog.json";

    this.fileInput = document.createElement("input");
    this.fileInput.id = "studio-catalog-import";
    this.fileInput.type = "file";
    this.fileInput.accept = ".json,application/json";
    this.fileInput.multiple = true;
    this.fileInput.className = "catalog-file-input";
    this.fileInput.dataset.testid = "catalog-import";
    this.fileInput.addEventListener("change", () => {
      void this.handleFiles();
    });

    importRow.append(importLabel, this.fileInput);

    const assignRow = document.createElement("div");
    assignRow.className = "catalog-assign-row";

    this.selectedEl = document.createElement("span");
    this.selectedEl.className = "catalog-selected-label";
    this.selectedEl.textContent = "No product selected";

    this.assignBtn = document.createElement("button");
    this.assignBtn.type = "button";
    this.assignBtn.className = "pane-btn validate-btn catalog-assign-btn";
    this.assignBtn.dataset.testid = "assign-product";
    this.assignBtn.textContent = "Assign";
    this.assignBtn.disabled = true;
    this.assignBtn.addEventListener("click", () => {
      this.store.assignSelectedProduct();
    });

    assignRow.append(this.selectedEl, this.assignBtn);

    this.errorEl = document.createElement("p");
    this.errorEl.className = "status-error catalog-error";
    this.errorEl.setAttribute("role", "alert");
    this.errorEl.hidden = true;

    controls.append(importRow, assignRow, this.errorEl);
    section.appendChild(controls);

    this.listContainer = document.createElement("div");
    this.listContainer.className = "panel-body catalog-products";
    this.listContainer.dataset.testid = "catalog-products";
    section.appendChild(this.listContainer);

    this.element = section;
  }

  private async handleFiles(): Promise<void> {
    const files = this.fileInput.files ? Array.from(this.fileInput.files) : [];
    this.fileInput.value = "";
    for (const file of files) {
      try {
        const text = await file.text();
        this.store.importCatalogJson(text, file.name);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        this.store.setCatalogError(`${file.name}: ${msg}`);
      }
    }
  }

  sync(): void {
    const catalogs = this.store.getCatalogs();
    const selectedProduct = this.store.getSelectedProduct();
    const selectedEntity = this.store.getSelectedEntity();
    const err = this.store.getCatalogError();

    if (err) {
      this.errorEl.hidden = false;
      this.errorEl.textContent = err;
    } else {
      this.errorEl.hidden = true;
      this.errorEl.textContent = "";
    }

    if (selectedProduct) {
      this.selectedEl.textContent = selectedProduct.product.name;
      this.selectedEl.title = `${selectedProduct.id} (${selectedProduct.product.category})`;
    } else {
      this.selectedEl.textContent = "No product selected";
      this.selectedEl.title = "";
    }
    this.assignBtn.disabled = !selectedProduct || !selectedEntity;

    const sig = catalogs
      .map(
        (c) =>
          `${c.catalog}@${c.version}:${c.products.map((p) => `${p.sku}:${p.category}:${p.name}:${p.manufacturer}`).join(",")}`,
      )
      .join("|");

    if (sig !== this.lastCatalogSig) {
      this.lastCatalogSig = sig;
      this.productButtons.clear();
      this.listContainer.innerHTML = "";

      if (catalogs.length === 0) {
        const hint = document.createElement("p");
        hint.className = "empty-hint";
        hint.textContent = "Import a catalog.json file to browse, place, and assign products.";
        this.listContainer.appendChild(hint);
        return;
      }

      // Group globally by category, then catalogue, then sku so each category's items
      // are grouped overall and consecutive within every catalogue.
      const byCategory = new Map<
        string,
        Array<{ id: string; catalogName: string; sku: string; name: string; manufacturer: string; colour: string | null }>
      >();
      for (const cat of catalogs) {
        for (const prod of cat.products) {
          let group = byCategory.get(prod.category);
          if (!group) {
            group = [];
            byCategory.set(prod.category, group);
          }
          group.push({
            id: productEntityId(cat.catalog, prod.sku),
            catalogName: cat.catalog,
            sku: prod.sku,
            name: prod.name,
            manufacturer: prod.manufacturer,
            colour: resolvePlanColour(prod.props.colour),
          });
        }
      }

      const categories = Array.from(byCategory.keys()).sort(asciiCmp);
      for (const category of categories) {
        const items = byCategory.get(category)!;
        items.sort((a, b) => asciiCmp(a.catalogName, b.catalogName) || asciiCmp(a.sku, b.sku));

        const groupEl = document.createElement("div");
        groupEl.className = "catalog-category-group";

        const catHeading = document.createElement("h3");
        catHeading.className = "catalog-category-heading";
        catHeading.textContent = formatCategoryLabel(category);
        groupEl.appendChild(catHeading);

        const ul = document.createElement("ul");
        ul.className = "catalog-product-list";
        for (const item of items) {
          const li = document.createElement("li");
          li.className = "catalog-product-item";

          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "catalog-product-btn";
          btn.dataset.testid = `product-${item.id}`;
          btn.setAttribute("aria-pressed", "false");
          btn.addEventListener("click", () => {
            this.store.setSelectedProduct(item.id);
          });

          const top = document.createElement("span");
          top.className = "catalog-product-top";
          if (item.colour) {
            const swatch = document.createElement("span");
            swatch.className = "catalog-colour-swatch";
            swatch.style.backgroundColor = item.colour;
            swatch.setAttribute("aria-hidden", "true");
            top.appendChild(swatch);
          }
          const nameEl = document.createElement("span");
          nameEl.className = "catalog-product-name";
          nameEl.textContent = item.name;
          top.appendChild(nameEl);

          const meta = document.createElement("span");
          meta.className = "catalog-product-meta";
          const mfrEl = document.createElement("span");
          mfrEl.className = "catalog-product-mfr";
          mfrEl.textContent = item.manufacturer;
          const idEl = document.createElement("span");
          idEl.className = "catalog-product-id";
          idEl.textContent = item.id;
          meta.append(mfrEl, idEl);

          btn.append(top, meta);
          li.appendChild(btn);
          ul.appendChild(li);
          this.productButtons.set(item.id, btn);
        }

        groupEl.appendChild(ul);
        this.listContainer.appendChild(groupEl);
      }
    }

    const activeId = selectedProduct?.id ?? null;
    for (const [id, btn] of this.productButtons) {
      const pressed = id === activeId;
      btn.setAttribute("aria-pressed", pressed ? "true" : "false");
      btn.classList.toggle("is-selected", pressed);
    }
  }
}
