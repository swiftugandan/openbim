# Canonical document schema (schema version 3)

Frozen v3 contract (clean break replacing schema version 2 directly; no migration shims or legacy dual-reads). Builders read it; only a human edits it. Judges test against it.

## Units and frames

- SI throughout in storage and computation: metres, newtons, pascals, kelvin, seconds, watts, m³/s. Angles in radians.
- Right-handed global frame, z up. Plan views look down −z. Levels are horizontal datums at `elevation`.
- Project display units (`Site.display_units`: `"mm"` | `"m"` | `"ft-in"`, default `"mm"`) govern formatting in `bim-draw` dimensions/tags and Studio inputs only; stored props and JSON APIs remain SI.
- True North is rotated counter-clockwise from +y by `Site.true_north_angle` (radians, default `0`); feeds `--sun` solar geometry, sheet North arrows (on sheets containing a `Plan` viewport), and IFC4 `IfcGeometricRepresentationContext.TrueNorth` / `IfcMapConversion`.

## Identity and provenance

- Every entity has a 128-bit `EntityId`. In JSON an id is a string: either a 26-character
  Crockford-base32 ULID (used as-is) or any other string, a *seed*, mapped by `EntityId::derive(seed)`.
- JSON outputs always report an entity by the string it was created with (seed or ULID), stored in
  the reserved prop `_name` at create time.
- Reserved props (set by the kernel, never by users): `_name`, `_schema` (schema version `3`, Num),
  `_created_by` (peer, Num), `_stamp` (Lamport counter of the last change, Num). Op files, the CLI
  and MCP reject creates/sets of keys starting with `_` (exit 2); in-process Rust `Op`s may set them.
- `content_hash` covers kinds and props except the provenance props `_created_by` and `_stamp`.

## Values

`Num(f64)`, `Text(String)`, `Ref(EntityId)`, `Bool(bool)`, `List(Vec<Value>)`.
JSON encoding: number → Num, string → Text, `true/false` → Bool, array → List, `{"ref": "<id>"}` → Ref.

No nested map/struct value type exists in `bim-doc`. Multi-part assemblies (`Stair` → `StairFlight`/`StairLanding`, `Roof` → `RoofPlane`/`RoofOpening`, `MepRun` → `Port`/`Segment`) and shared materials (`Material`) are modelled relationally via `Ref` edges (matching IFC4 `IfcRelAggregates` and remaining per-field LWW CRDT-clean).

## Disciplines and plan representation policy

Every core and extension kind maps to a canonical `Discipline`:

- `arch`: `Level`, `WallType`, `Wall`, `Opening`, `Slab`, `SlabOpening`, `CurtainWall`, `Stair`, `StairFlight`, `StairLanding`, `Ramp`, `Railing`, `Roof`, `RoofPlane`, `RoofOpening`, `Chimney`, `Furniture`, `Product`, `Space`, `Shape`, `ComponentDefinition`, `ComponentInstance`, `Material`.
- `struct`: `Column`, `Beam`, `Foundation`, `Support`, `PointLoad`, `LineLoad`, `AreaLoad`, `LoadCombination`.
- `mep`: `MepSystem`, `Port`, `Segment`, `Circuit`.
- `site`: `Site`.
- `annotation`: `Point`, `Grid`, `Constraint`, `Dimension`, `SectionMarker`, `Guide`, `Scene`, `Issue`, `ConflictDiagnostic`.

Each buildable element exposes a `PlanRepr` policy for 2D plan generation (`bim-model::drawing`):

- `Cut3D`: section cut polygon + hatch + far-side projection (walls, columns, slabs, beams, chimneys, stairs below break line).
- `Symbolic2D`: 3D parts suppressed in plan and replaced by crisp 2D symbology (door leaves/swing arcs, room tags, fixture symbols when defined).
- `Hybrid`: 3D cut/frame geometry combined with 2D annotation overlay (windows with mullions/glazing lines, stairs with break line + `UP`/`DN` arrow + dashed overhead treads).

In **Elevation** and **Section** views, `Opening` solids participate directly in HLR using **opaque exterior HLR occlusion** (frames, sills, mullions, door panels, and exterior glazing occlude interior walls/furniture/stairs when `hidden=off`).

## Entity kinds

Props marked † are optional. A `Ref` prop is a parametric dependency edge (the dependency graph).

| Kind | Props |
|---|---|
| `Site` | `name`† Text, `ground_elevation`† (0), `true_north_angle`† (0, rad CCW from +y), `display_units`† (`mm`/`m`/`ft-in`, default `mm`), `terrain_vertices`† List[Num] (x,y,z,…), `terrain_triangles`† List[Num] (i0,i1,i2,…), `earth_depth`† (1.5, extrudes terrain down to `min_z − earth_depth` as a watertight earth solid for 3D cutaways & 2D ground cut hatch; `0` disables skirt), `material`† Ref Material |
| `Level` | `elevation`, `name`† Text (human-readable display label, e.g. `"Ground Floor"`, falling back to `_name`) |
| `Material` | `name` Text; **physical†:** `density` (kg/m³), `conductivity` (W/m·K), `E` (Pa), `G` (Pa), `fy` (Pa); **structural†:** `fc` (Pa, compressive strength), `bearing_capacity` (Pa, allowable soil bearing capacity, default `150000`); **joins†:** `join_priority` (Num `0..1000`, defaults by class: structural steel/concrete `800`, cladding/facing brick `750`, insulation/cavity `700`, floor slabs `600`, masonry/blockwork core `500`, interior finishes/gypsum `200`, earth `100`); **optical PBR†:** `base_color` (CSS `#rrggbb`, CSS named colour, or `[r,g,b,a]` linear), `roughness` (0..1, default 0.75), `metallic` (0..1, default 0.0), `transmission` (0..1, default 0.0); **procedural PBR†:** `texture` (`none`/`brick`/`slate`/`wood`/`concrete`/`plaster`/`grass`/`tile`, auto-inferred from `name`/`hatch_pattern` when omitted), `texture_scale` (Num, metres per repeat); **drafting†:** `hatch_pattern` (`ansi31`/`brick`/`concrete`/`insulation`/`wood`/`glass`/`steel`/`solid`), `cut_color` (CSS colour) |
| `WallType` | `layer_thickness` List[Num], `layer_material` List[Ref Material], `layer_role`† List[Text] (`cladding`/`cavity`/`insulation`/`core`/`finish_int`, parallel to layers; conductivities, join priorities, PBR colours/textures, and cut hatches come from each referenced `Material`; layers ordered left-to-right looking from `(x1,y1)` to `(x2,y2)`) |
| `Wall` | `level` Ref Level, `x1 y1 x2 y2` centreline, `height`, `type` Ref WallType, `base_offset`† (0), `top_attach`† List[Ref Roof] (clips wall top to roof underside envelope), `finish_left`† `finish_right`† Ref Product |
| `Opening` | `host` Ref Wall, `kind` Text (`door`/`window`), `tag`† Text (`D01`/`W01`…, auto-numbered when omitted), `offset` (along centreline from `(x1,y1)` to near edge), `sill`, `width`, `height`, `product`† Ref Product, `swing`† (`left_in`/`right_in`/`left_out`/`right_out`/`double`/`sliding`/`fixed`), `open_angle`† (rad, 0 closed), `panel_style`† (`solid`/`half_glazed`/`full_glazed`/`french`), `glazing_ratio`† (`0..1`), `casement_sash`† Bool (default `true` for windows), `mullions_x`† (Num ≥ 0), `mullions_y`† (Num ≥ 0), `frame_width`†, `frame_depth`†, `sill_projection`†, `sill_material`† Ref Material (exterior-only projecting sill + interior window board), `lintel`† Bool, `lintel_height`† (`0.215`), `lintel_material`† Ref Material, `frame_material`† Ref Material, `leaf_material`† Ref Material, `glass_material`† Ref Material |
| `Slab` | `level` Ref Level, `boundary` List[Num] (`x0,y0,x1,y1,…` CCW), `thickness` (top at level elevation), `material`† Ref Material, `finish_top`† `finish_bottom`† Ref Product |
| `SlabOpening` | `host` Ref Slab, `boundary` List[Num] |
| `CurtainWall` | `level` Ref Level, `x1 y1 x2 y2`, `height`, `u_spacing`, `v_spacing`, `mullion_width`, `mullion_depth`, `panel_thickness`, `mullion_material`† Ref Material, `glass_material`† Ref Material |
| `Stair` | `base` Ref Level, `top` Ref Level, `structure`† (`waist_slab`/`open_riser`/`solid`, default `waist_slab`), `waist_thickness`† (0.18), `material`† Ref Material |
| `StairFlight` | `stair` Ref Stair, `x y z` (start midpoint on plan at bottom nosing; `z` defaults to `stair.base.elevation`), `angle` (run direction), `width`, `riser_count`, `riser_height`† (auto `(top − base)/Σ risers` when omitted), `tread` |
| `StairLanding` | `stair` Ref Stair, `boundary` List[Num] (CCW), `elevation` (top surface z), `thickness` (downward), `support`† (`cantilever`/`wall_enclosure`/`columns`, default `cantilever`) |
| `Railing` | `level`† Ref Level, `path`† List[Num] (`x0,y0,z0,…` 3D polyline), `stair`† Ref Stair, `side`† (`left`/`right`/`both`), `height` (default 1.0), `post_spacing`† (1.2), `rail_radius`† (0.025), `material`† Ref Material |
| `Ramp` | `base` Ref Level, `top` Ref Level, `x y`, `angle`, `width`, `length`, `material`† Ref Material |
| `Roof` | `level` Ref Level, `covering`† Ref Product, `material`† Ref Material, `fascia_depth`† (0.20), `soffit_width`† (0.0), `bargeboard_depth`† (`0.20` when fascia set), `gutter`† Bool (false), `ridge_cap`† Bool (`true`), `downpipe`† Bool (`false`), `fascia_material`† Ref Material, `soffit_material`† Ref Material, `gutter_material`† Ref Material, `framing`† (`none`/`rafters`/`trusses`, default `none`), `rafter_spacing`† (`0.60`), `rafter_depth`† (`0.15`), `framing_material`† Ref Material |
| `RoofPlane` | `roof` Ref Roof, `boundary` List[Num] (CCW footprint), `slope` (rise per run, ≥ 0), `angle` (plan direction of rise), `thickness` (vertical), `base`† (0, underside height at first boundary vertex above `roof.level`) |
| `RoofOpening` | `host` Ref (`Roof` or `RoofPlane`), `boundary` List[Num] (`x0,y0,…` CCW vertical void subtracted prior to extrusion) |
| `Chimney` | `level` Ref Level, `top`† Ref Level, `height`† (required if `top` omitted), `x y` centre, `width` (x), `depth` (y), `coping_overhang`† (`0.05`), `flue_count`† (`2`), `flashing`† Bool (`true`), `material` Ref Material, `coping_material`† Ref Material |
| `Furniture` | `level` Ref Level, `x y` centre, `angle` (plan rotation of product width axis from +x), `product` Ref Product, `z_offset`† (0), `size`† List[Num] |
| `Product` | `catalog`, `catalog_version`, `sku`, `category`, `name`, `manufacturer` (Text), `material`† Ref Material, and catalogue product's own props — spec/catalogs.md |
| `Space` | `level` Ref Level, `x y` (a point inside the room it labels), `name` Text, `use` Text† (e.g. `corridor`, `bedroom`, `bathroom`, `kitchen`, `living`, `office`) — authored label; geometry is derived |
| `Foundation` | `kind` (`strip`/`pad`), `host` Ref (`Wall` or `Column`), `width`, `depth` (embedment below level/host base), `thickness`, `material`† Ref Material |
| `Grid` | `label` Text (e.g. `A`, `1`), `x1 y1 x2 y2`, `bubbles`† (`both`/`start`/`end`, default `both`) |
| `Point` | `x y`, `z`† (0) — a sketch point that `Constraint`s and `Dimension`s act on |
| `Column` | `x y`, `base` Ref Level, `top` Ref Level, `section_b`, `section_h`, `material` Ref Material |
| `Beam` | `level` Ref Level, `x1 y1 x2 y2`, `section_b`, `section_h`, `material` Ref Material, `z_offset`† (0, below level) |
| `Support` | `x y z`, `ux uy uz rx ry rz` Bool (true = restrained) |
| `PointLoad` | `x y z`†, `snap_to`† Ref (`Beam`/`Column`/`Wall`), `t`† (0..1 param along `snap_to` when `x,y,z` omitted), `fx fy fz mx my mz`, `case` Text |
| `LineLoad` | `host`† Ref (`Beam`/`Wall`), `x1 y1 z1 x2 y2 z2`†, `fx fy fz` (N/m), `case` Text |
| `AreaLoad` | `host` Ref Slab, `pressure` (Pa, acting −z), `case` Text |
| `LoadCombination` | `name`, `cases` List[Text], `factors` List[Num] |
| `MepSystem` | `name`, `service` (`cold_water`/`hot_water`/`drainage`/`supply_air`/`return_air`/`heating`/`electrical`), `medium` Text (`water`/`air`/`electricity`), `density`† (required for `water`/`air`; omitted/ignored for `electricity`), `viscosity`† (Pa·s; required for `water`/`air`; omitted/ignored for `electricity`) |
| `Port` | `system` Ref MepSystem, `x y z`, `kind` Text (`source`/`sink`/`junction`), `flow`† (m³/s; + for sink demand), `pressure`† (Pa; fixed head at source) |
| `Segment` | `from` Ref Port, `to` Ref Port, `shape` Text (`round`/`rect`), `diameter`† or `width`†+`height`†, `waypoints`† List[Num] (flattened `x,y,z,…` interior route vertices; automatic elbow fittings generated at corners), `roughness` (m), `minor_k`† (0), `service`† Text (defaults from `from.system.service`), `material`† Ref Material |
| `Circuit` | `panel` Ref Port, `voltage`, `loads` List[Ref Port], `load_watts` List[Num], `conductor_area` (m²), `resistivity` (Ω·m), `length` |
| `Constraint` | `kind` Text (`coincident`/`parallel`/`perpendicular`/`distance`/`angle`/`datum`), `a` Ref, `b` Ref†, `value`† — between entity endpoints/datums |
| `Dimension` | `a` Ref, `b` Ref, `view` Text, `offset`† (metres perpendicular to measured chord), `chain`† List[Ref Point] (continuous chain dimension along sorted points) |
| `SectionMarker` | `label` Text (e.g. `"A"`), `x1 y1 x2 y2`, `direction`† (`left`/`right`, default `left`), `sheet_ref`† Text, `view`† Text |
| `Issue` | `title`, `status`, `entities` List[Ref] — mirrors a BCF topic |
| `Shape`, `ComponentDefinition`, `ComponentInstance`, `Guide`, `Scene` | Direct modelling: spec/sketch.md (`Shape` adds optional `face_materials` List[Ref Material] parallel to `face_ids`, overriding `face_products` optical/hatch data when set) |
| `ConflictDiagnostic` | `entity` Ref, `key` Text, `target` Ref†, `reason` Text — **materialized by the kernel**, never authored |

## Extension kinds (trade packages)

Kinds outside the table above come from trade packages (spec/plugins.md), so new trades need no change to
this schema. An extension kind is named `<package>:<Kind>` (package `[a-z][a-z0-9-]*`, Kind `[A-Z][A-Za-z0-9]*`)
and is declared in the package's `trade.json`:

```json
{"package": "fire", "version": "0.1.0", "abi": "openbim:trade@0.1.0",
 "kinds": {
   "fire:Sprinkler": {"props": {"level": "ref", "x": "num", "y": "num", "z": "num", "coverage_radius": "num"},
                      "geometry": {"box": {"centre": ["x", "y", "z"], "size": [0.1, 0.1, 0.1]}}},
   "fire:Main": {"props": {"x1": "num", "y1": "num", "z1": "num", "x2": "num", "y2": "num", "z2": "num", "diameter": "num"},
                 "geometry": {"segment": {"from": ["x1", "y1", "z1"], "to": ["x2", "y2", "z2"], "diameter": "diameter"}}}
 },
 "engine": "fire.wasm"}
```

- Prop types: `num`, `text`, `bool`, `ref`, `list`. A `trade.json` with an unknown prop type, unknown geometry template, or invalid entry is malformed. Every declared prop is optional; a present prop must have its declared type, and an extension entity may carry only declared props (plus reserved `_` props).
- Extension entities join ids, hashing, CRDT merge, diff, dangling refs, `bim show`, Datalog `entity/prop/ref`, clash detection, rendering (`bim render` via `Model::compile_with_kinds`), and IFC export (as `IfcBuildingElementProxy`).
- Op files, the CLI and MCP reject (exit 2 / tool error) unknown kinds and extension prop violations. Core kinds are not prop-type-checked on write, except reserved `_` keys.

## Derived geometry & material rules (shared by all engines and judges)

- **Single `MaterialDef` resolution order** per part/face:
  1. Explicit `Material` entity referenced directly (`frame_material`, `glass_material`, `leaf_material`, `sill_material`, `lintel_material`, `fascia_material`, `soffit_material`, `gutter_material`, `framing_material`, `coping_material`, `Shape.face_materials`, `WallType.layer_material[i]`, `Slab.material`, `Roof.material`, `Chimney.material`, `Column.material`, `Beam.material`, `Foundation.material`, `Segment.material`).
  2. Linked `Product.material` or `Product` optical/procedural props (`colour`, `roughness`, `metallic`, `transmission`, `texture`, `texture_scale`, `hatch_pattern`), or finish product on `Wall.finish_left`/`finish_right`, `Slab.finish_top`/`finish_bottom`, `Roof.covering`.
  3. Built-in deterministic default material by `kind` / `PartRole` / `MepSystem.service` (e.g., glazing `transmission: 0.75, roughness: 0.08`, cold water blue, hot water red, drainage slate, supply air cyan, electrical amber, earth soil brown).
- **Single-instance multi-material meshes:** Each compiled `Element` stores **one combined indexed mesh** with per-triangle `material_id` (plus `PartRole` ranges for opaque vs transmissive passes and IFC export). `bim-render` keeps **1 opaque GPU instance per element** (plus an optional transparent sub-range only when a material has `transmission > 0` or `base_color[3] < 1`), preserving 100k-element instancing budgets.
- **Lazy per-layer wall solids:** `Wall` compiles one combined outer-skin mesh for interactive rendering, while per-layer solids (`PartRole::WallLayer(i)`, exact mitered prism per `WallType` layer minus opening boxes and slab-intersection trims) are built lazily and memoized for 2D section cuts, per-layer section-box cap slicing, BOQ volumes, and IFC4 export—never rasterized inside unclipped opaque walls.
- **Priority-based Wall–Slab layer trimming (acyclic `bim-incr` decomposition):** Walls are authored full floor-to-floor. When a `Slab` overlaps a `Wall`'s vertical span, layers with `layer_role` ∈ `{"cladding", "cavity", "insulation"}` (or `join_priority > slab.join_priority`) run continuously past intersecting slabs (with the `Slab` subtracting those outer-leaf footprints in 2D via the same exact polygon boolean difference pipeline as `SlabOpening`, no 3D CSG booleans), while `core` and `finish_int` layers stop cleanly at the slab soffit (`z_slab_bottom`) when `slab.join_priority ≥ layer.join_priority`. To keep `bim-incr` strictly acyclic, `SlabRawFootprint` (boundary minus `SlabOpening`s, elevation, thickness, priority — no wall dependency) and `WallOuterLeafFootprint` (continuous outer-leaf 2D polygons & z-range from `Wall` + `WallJoins` — no slab dependency) are computed first; `ElementSolid(Wall)` / `WallLayers` read `SlabRawFootprint`, and `ElementSolid(Slab)` reads `WallOuterLeafFootprint`.
- **Wall joins & `top_attach`:** Walls whose endpoints coincide within `1e-6` are mitred at L-joins; at a T-join the abutting wall stops at the face of the through wall. When `Wall.top_attach` lists one or more `Roof`s, each vertical cell of `cut_prism` is clipped at `z_top(x, y) = min_k(roof_underside_k(x, y))` directly inside the exact convex cell complex (no general 3D CSG booleans), preserving closed 2-manifold geometry, layer volumes, joins, and U-values. If an `Opening` top exceeds the clipped wall envelope, emit a diagnostic without corrupting manifold topology.
- **Openings (Doors & Windows):** Every `Opening` both subtracts its full-thickness void from its host wall and compiles its own multi-material `Element`:
  - `door`: perimeter frame/jamb, threshold, recessed leaf (rotated by `open_angle` around hinge edge per `swing`) shaped by `panel_style` (`solid`, `half_glazed`, `full_glazed`, `french`) with stiles, rails, mullions, transmissive glazing panes (`glazing_ratio`), and handle hardware.
  - `window`: perimeter frame, inner `casement_sash` frame when enabled, exterior-only projecting sill (`sill_projection`, `sill_material`) + distinct interior window board, mullions (`mullions_x × mullions_y`, slim recessed depth capped at `frame_depth.min(0.08)`), optional head `lintel` (`lintel_height`, `lintel_material`), and recessed transmissive glazing pane.
  - `bim clash` excludes `(Opening, Opening.host)` and intra-element `SubMesh` pairs, while still catching clashes against foreign elements (e.g. a pipe hitting window glass or a door frame).
- **Slabs & Rooms:** `Slab` solid = `boundary` extruded down by `thickness` from `level.elevation`, minus `SlabOpening`s and continuous outer-leaf `Wall` layer footprints. Room polygons are the bounded inner faces of the wall centreline arrangement on a level (offset inward by each wall's half-thickness, mitred at corners). **Room net floor area and volume subtract any `SlabOpening` polygons lying inside the room on the room's own level** (e.g., stairwell voids are never counted as floor area).
- **Columns & Beams:** `Column` `section_b` (x) × `section_h` (y) centred on `(x, y)` from `base` to `top` elevation. `Beam` `section_b` wide centred on axis × `section_h` deep, top at `level.elevation − z_offset`.
- **Stairs, Landings & Railings:** A `Stair` aggregates its `StairFlight` and `StairLanding` children. `waist_slab` generates stepped treads/risers atop a continuous angled soffit slab (`waist_thickness`); `open_riser` generates tread slabs + twin stringers; `solid` fills down to base. `StairLanding.support` adds `"wall_enclosure"` masonry walls down to `stair.base` or `"columns"` corner posts beneath the landing (with `"cantilever"` leaving it self-supporting). `Railing` sweeps posts (spaced ≤ `post_spacing`), infill rails/balusters, and top handrail along `path` or the attached `StairFlight` edge(s) including automatic return guards along open landing edges.
- **Ramps:** Wedge over `length × width` from `(x, y)` along `angle`, underside at `base`, top rising linearly to `top`.
- **Roofs, `RoofPlane`s & `RoofOpening`s:** A `Roof` aggregates its `RoofPlane` and `RoofOpening` children. `RoofOpening` polygons are subtracted vertically in 2D from affected `RoofPlane` footprints prior to extrusion. Each plane's underside satisfies `z(x, y) = roof.level.elevation + base + slope · ((x, y) − (x0, y0)) · (cos angle, sin angle)` extruded vertically by `thickness`. Meeting `RoofPlane`s belonging to the same `Roof` are mitred along ridge/hip/valley intersection planes. Eave `fascia` sits strictly beneath the roof covering (`z_top = thickness − cover_thickness`) honoring `fascia_material`, with horizontal `soffit_width` closures (`soffit_material`), sloped gable `bargeboard_depth` boards mitred cleanly into the eaves fascia, profiled `ridge_cap` tiles along shared ridge/hip edges, eave `gutter` channels (`gutter_material`), optional corner `downpipe`s, and optional parametric attic `framing` (`rafters` or Fink `trusses` spaced at `rafter_spacing`, `rafter_depth`, `framing_material`, inset `5 mm` inside the roof underside and gable wall inner envelope so framing never z-fights or pokes through roof covering or gable masonry).
- **Chimneys:** Vertical masonry shaft from `level.elevation` to `top.elevation` (or `level.elevation + height`), centred on `(x, y)` (`width × depth`), with overhanging stone coping (`coping_overhang`, `coping_material`), `flue_count` clay flue pots, and lead step-flashing collar where passing through a `RoofPlane` / `RoofOpening`. Flush contact against exterior walls is excluded from hard clashes.
- **Site Terrain:** When `terrain_vertices`/`terrain_triangles` are defined and `earth_depth > 0`, extrudes the terrain surface downward to `min_z − earth_depth` into a watertight earth volume (with soil side walls and flat base) for solid 3D section-box cutaways and 2D earth-cut ground hatching. The closed `Site` earth volume is excluded from `bim clash` hard/soft clashes against building substructure (foundations, ground slabs, underground utilities) and excluded from elevation HLR projection except for its dedicated earth-cut ground hatch below grade.
- **Foundations:** `strip` extrudes rectangular footing centred under host `Wall` (clipped to joined wall axes); `pad` centres rectangular block under host `Column`, top meeting host base minus `depth`.
- **MEP Segments:** Routed polyline from `from.xyz` through `waypoints` to `to.xyz`: `round` = 16-gon prism at radius `D/2`, `rect` = `width` horizontal ⟂ axis × `height` vertical, with smooth mitred/segmented elbow joints at each interior waypoint.
- **Furniture:** Parametric multi-part assembly from its `Product` template (`spec/catalogs.md`) or embedded mesh, scaled/configured to effective `size` `[width, depth, height]`, centred on `(x, y)`, rotated by `angle`, base at `level.elevation + z_offset`.
- **Effective props:** Elements referencing a `Product` inherit any missing prop from that `Product` (element's own prop always wins).
- **Extension templates:** `box` (axis-aligned cuboid at `centre` with `size`) and `segment` (16-gon round prism from `from` to `to` with `diameter`).
