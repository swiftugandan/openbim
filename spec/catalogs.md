# Product catalogues

Canonical contract (`"schema": 4`). A catalogue is a manufacturer's or brand's product list: doors, windows, furniture,
sanitaryware, fixtures, wall finishes, floor finishes, ceiling finishes, roof coverings and materials.
Catalogues are data, so a new manufacturer needs no rebuild.

## Catalogue files

A catalogue lives in `<dir>/catalogs/<catalog>/catalog.json` (`<catalog>` matches `[a-z][a-z0-9-]*` and equals the
`catalog` field):

```json
{"catalog": "oakridge", "version": "2027.1", "manufacturer": "Oakridge Architectural Supply",
 "products": [
   {"sku": "FD30-926", "category": "door", "name": "Oak fire door 926 x 2040",
    "props": {"width": 0.926, "height": 2.04, "fire_rating": "FD30", "u_value": 1.4,
              "frame_width": 0.06, "swing": "left_in", "panel_style": "solid",
              "colour": "#6b4f35", "roughness": 0.55, "texture": "wood", "texture_scale": 1.2,
              "embodied_carbon": 0.72, "cost_rate": 420.0, "acoustic_rw": 34},
    "geometry": {"template": "door", "params": {"panels": 4, "panel_style": "solid", "glazing_ratio": 0.0}}},
   {"sku": "CW-1210", "category": "window", "name": "Casement window 1210 x 1050",
    "props": {"width": 1.21, "height": 1.05, "u_value": 1.1, "glazing": "triple", "shgc": 0.52,
              "mullions_x": 1, "casement_sash": true, "colour": "#475569", "transmission": 0.78,
              "embodied_carbon": 2.1, "cost_rate": 680.0, "acoustic_rw": 38},
    "geometry": {"template": "window", "params": {"sill_projection": 0.06, "casement_sash": true, "lintel": true}}},
   {"sku": "SOFA-3", "category": "furniture", "name": "Three-seat sofa",
    "props": {"size": [2.2, 0.92, 0.85], "colour": "#4a647c", "roughness": 0.88},
    "geometry": {"template": "sofa", "params": {"seats": 3}}},
   {"sku": "EM-WHT", "category": "wall_finish", "name": "Matt emulsion, white",
    "props": {"colour": "#f5f2eb", "roughness": 0.92, "coats": 2, "texture": "plaster", "hatch_pattern": "solid", "solar_absorptance": 0.25}},
   {"sku": "OAK-18", "category": "floor_finish", "name": "Engineered oak 18 mm",
    "props": {"thickness": 0.018, "colour": "#b58b60", "roughness": 0.45, "texture": "wood", "hatch_pattern": "wood", "cost_rate": 65.0}},
   {"sku": "SL-NAT", "category": "roof_covering", "name": "Natural slate",
    "props": {"mass_per_area": 28, "colour": "#3b424c", "roughness": 0.65, "texture": "slate", "texture_scale": 0.8, "hatch_pattern": "ansi31", "solar_absorptance": 0.82}}
 ]}
```

- Required at the top level: `catalog`, `version` and `manufacturer`.
- Required on every product: `sku` (unique in the catalogue, `[A-Za-z0-9._-]+`), `category`, `name`. `manufacturer` defaults to the catalogue's.
- `props` values are numbers, strings, booleans or lists of numbers.
- Optical, procedural PBR, drafting, sustainability, cost & performance props recognized across renderers, glTF/GLB, IFC4X3_ADD2, `gbxml`, trade engines, and `bim-draw`: `colour` (`#rrggbb` or CSS Color 4 named colour), `roughness` (`0..1`), `metallic` (`0..1`), `transmission` (`0..1`), `texture` (`none`/`brick`/`slate`/`wood`/`concrete`/`plaster`/`grass`/`tile`), `texture_scale` (metres per repeat), `hatch_pattern` (`ansi31`/`brick`/`concrete`/`insulation`/`wood`/`glass`/`steel`/`solid`), `embodied_carbon` (kgCO2e/kg, A1–A3), `cost_rate` (currency per primary BOQ unit), `acoustic_rw` (dB), `solar_absorptance` (`0..1`), `shgc` (`0..1`).
- Categories with defined behaviour: `door` and `window` (`width`, `height` required), `furniture` (`size` required: `[width, depth, height]` in metres), `wall_finish`, `floor_finish`, `ceiling_finish`, `roof_covering`, `material`. Other categories are allowed with no special behaviour.
- Malformed JSON, a missing required field, a duplicate `sku`, an invalid `geometry` template/part, or a directory name differing from `catalog` makes `bim catalog` exit 2 naming the file. Engines never read catalogue files directly; they read `Product` entities and their linked `Material` entities (synced via `BIMS`).

## Product geometry & 2D plan symbols

Every product may supply an optional `geometry` object, compiled deterministically by `bim-model` into a multi-part `Element` with per-triangle `material_id` and 2D plan symbology:

1. **Parametric multi-part template:** `{"template": "<name>", "params": {…}}`. Closed vocabulary:
   - Architectural:
     - `door` — supports `panels`, `panel_style` (`solid`/`half_glazed`/`full_glazed`/`french`), `glazing_ratio` (`0..1`), `frame_width`, `frame_depth`
     - `window` — supports `casement_sash` (bool, default `true`), `sill_projection`, `sill_material`, `lintel` (bool), `lintel_height`, `mullions_x`, `mullions_y`
   - Living & dining: `sofa`, `armchair`, `table`, `chair`, `desk`
   - Bedroom & storage: `bed`, `wardrobe`
   - Kitchen & sanitary: `kitchen_unit`, `bathtub`, `wc`, `basin`, `shower`
   - Services: `radiator`, `luminaire`
   Each template fits strictly inside the effective `[width, depth, height]` bounding envelope (with outward-oriented closed 2-manifold parts, distinct material roles such as upholstery/timber/porcelain/chrome/glass, and matching 2D plan symbol lines/arcs).
2. **Embedded mesh & plan symbol:**
   `{"parts": [{"role": "body", "material": {"colour": "#...", "roughness": 0.5, "texture": "wood"}, "vertices": [x,y,z,…], "faces": [[i0,i1,i2,…],…]}], "plan_symbol": [{"kind": "line"|"rect"|"arc"|"circle", …}]}`.
3. When `geometry` is omitted, `furniture` falls back to its category's default template if identifiable, else a cuboid of `size`; `door` and `window` use the default parametric `door`/`window` template.

## Using and syncing products

- `bim catalog use <dir> <catalog>:<sku>` copies the product into the document as a `Product` entity whose id is `<catalog>:<sku>`, compiles all optical, procedural PBR (`texture`/`texture_scale`), drafting (`hatch_pattern`), sustainability/cost (`embodied_carbon`/`cost_rate`/`acoustic_rw`/`solar_absorptance`/`shgc`), and physical props **exclusively** onto a linked `Material` entity (`<catalog>:<sku>:mat`), attaches `material: {"ref": "<catalog>:<sku>:mat"}` on the `Product`, and prints `<catalog>:<sku>` as its last line on stdout. Unknown `<catalog>` or `<sku>` exits 2 with nothing changed. Re-running atomically replaces the entity's props so all referencing elements update.
- `bim catalog list <dir> --json` prints `{"catalogs":[{"catalog","version","manufacturer","products":[{"sku","category","name","geometry_template"?}]}]}`, catalogues sorted by name and products by `sku`.
- Over `bim-sync` (`BIMS`) `Live` sessions (`spec/cli.md`), servers advertise `<dir>/catalogs/` via `CatalogManifest` and serve requested files via `CatalogBlob`, so Studio automatically populates `catalog-products` without manual file re-upload.
- Both `catalog_list` and `catalog_use` are exposed through `bim-mcp` (spec/mcp.md).

## Elements that reference products

- `Opening.product`: door or window product. `Furniture.product`: furniture/fixture product.
- `Wall.finish_left`, `Wall.finish_right`: wall finishes per face (left looking from `(x1,y1)` to `(x2,y2)`).
- `Slab.finish_top`: floor finish. `Slab.finish_bottom`: ceiling finish. `Roof.covering`: roof covering.

**Effective props.** Where an element has a `product`, each prop the element itself lacks takes the value of the product's prop with the same key; the element's own value always wins. Geometry, renderers, glTF/GLB, engines (`arch`, `struct`, `mep`, `energy`, `carbon`, `cost_schedule`), code rule packs, IFC4X3_ADD2 export/import, `bim-draw`, and Studio all use effective props. Finishes and coverings apply optical/drafting appearance via `Product.material` with zero geometric thickness.

## Take-off

`bim solve <dir> --trade arch --json` includes `"products":[{"id","category","count","area"}]` sorted by id (one entry per `Product` referenced by any element):

- `count` = number of references (a `Wall` using the same finish on both faces counts twice).
- `area` = wall `side_area` per referencing face; slab net plan area (`slabs[].area`) per referencing face; roof total sloped area (`roofs[].area`) for coverings; `0` for doors, windows, and furniture.
