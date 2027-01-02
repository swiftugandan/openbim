# `bim` command-line contract (v3)

Frozen v3 contract (clean break to `"schema": 3`; no legacy v1/v2 shims). Every capability of the GUI is reachable here. All commands take a project
directory `<dir>`. `--json` makes a command print exactly one JSON document on stdout.

Exit codes: `0` success, `1` the command ran and found a problem (violations, clashes, differences,
budget missed, sheet overlap), `2` invalid input or usage (nothing is changed), `3` internal error. Errors go to stderr.

## Project and ops

| Command | Contract |
|---|---|
| `bim init <dir>` | Creates `<dir>/doc.oplog` and `<dir>/bim.sqlite` (schema v3). |
| `bim apply <dir> <file>` | `*.json` → JSON ops (`"schema": 3`); anything else → line format. Atomic: all ops or none (exit 2). Kinds and extension props are validated against core kinds and `<dir>/plugins/` (spec/schema.md). |
| `bim hash <dir>` | 16 lowercase hex digits: content hash of the live document. |
| `bim show <dir> <id> --json` | `{"id","kind","props":{…}}` with Values in JSON encoding (spec/schema.md). |
| `bim commit <dir> -m <msg>` | Records a revision; prints its id (16 hex digits = content hash at that moment). Only `bim commit` records revisions; `bim init` records none. |
| `bim log <dir> --json` | `[{"rev","message","ops"}]` oldest first; `ops` = ids (16 hex) of the ops since the previous revision, in apply order. |
| `bim diff <dirA> <dirB>` | Reports whether live documents match (exit 0 same, 1 differ). |
| `bim plugin list <dir> --json` | `{"packages":[{"name","version","abi","kinds":[…],"engine"}],"core_kinds":[…],"trades":[…]}`: packages sorted by name, kinds sorted, `engine` relative to `<dir>` or null; `core_kinds` sorted; `trades` = `Registry::engine_names()`. |
| `bim diff <dir> <revA> <revB> --json` | `{"added":[id],"removed":[id],"changed":[{"id","keys":[…]}]}`, ids sorted. Exit 0 if empty, else 1; unknown revision exits 2. |

JSON ops file:

```json
{"schema": 3, "ops": [
  {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 0, "name": "Ground Floor"}},
  {"op": "set", "id": "L1", "key": "elevation", "value": 3.0},
  {"op": "delete", "id": "L1"}
]}
```

## Engines, routing and checks

| Command | Contract |
|---|---|
| `bim solve <dir> --trade arch --json` | `{"rooms":[{"id","level","space","space_name","area","volume","glazing_ratio","boundary":[[x,y],…]}],"walls":[{"id","volume","side_area","u_value","layers":[{"material","volume"}]}],"slabs":[{"id","volume","area"}],"openings":[{"id","tag","host","kind","width","height","area","product","u_value"}],"stairs":[{"id","riser","tread","risers"}],"curtain_walls":[{"id","panels","mullion_length"}],"roofs":[{"id","area","volume"}],"products":[{"id","category","count","area"}],"boq":[{"material","category","unit","quantity"}]}` — `rooms[].area` and `rooms[].volume` subtract any `SlabOpening` polygons inside the room on the room's own level; `rooms[].space_name` is the linked `Space.name` (or null); **`glazing_ratio` uses exact host-wall interval projection** (clipping each `Opening` span `[offset, offset + width]` to the room's shared boundary edge along the host wall) divided by net floor area. `boq[]` aggregates all compiled elements with physical units (`m3`, `m2`, `m`, `count`): wall layers, slabs, roofs & coverings/eaves, foundations, columns/beams, chimneys, stairs/railings, openings, finishes, and MEP segments. |
| `bim solve <dir> --trade struct --json` | `{"nodes":[{"id","x","y","z","ux","uy","uz","rx","ry","rz"}],"members":[{"id","N":[min,max],"Vy":[…],"Vz":[…],"T":[…],"My":[…],"Mz":[…],"deflection":max_abs,"utilization":ratio}],"reactions":[{"node","fx","fy","fz","mx","my","mz","combination"}],"tributary":[{"member","area"}],"lintels":[{"opening","span","shear","moment","utilization"}],"walls":[{"id","axial_per_m","slenderness","utilization"}],"foundations":[{"id","host","bearing_pressure_pa","allowable_pa","utilization"}]}` — resolves `PointLoad.snap_to` and `LineLoad.host` onto member axes automatically, generates member gravity self-weight (`ρ · A · g` from `Material.density`) in dead load cases, snaps beam ends terminating within a column's cross-section footprint or within `h/2 + TOL` of column `top` cleanly to the column node (eliminating spurious stub splits), transfers `AreaLoad` to supporting beams/walls, evaluates opening lintels, and checks load-bearing masonry wall axial/slenderness utilization plus strip/pad foundation soil bearing pressure (`q_max` vs `Material.bearing_capacity`). Envelopes over all `LoadCombination`s; split member ids `<id>#1…<id>#k`. |
| `bim solve <dir> --trade <package> --json` | A trade package's engine output (spec/plugins.md, Trade packages). |
| `bim solve <dir> --trade mep --json` | `{"segments":[{"id","service","flow","velocity","dp","reynolds","friction_factor","size","length"}],"ports":[{"id","pressure"}],"continuity_residual":r,"circuits":[{"id","current","voltage_drop","voltage_drop_pct"}]}` — supports `"electrical"` alongside hydronic/air services (`MepSystem`s with `medium: "electricity"` are skipped by the hydraulic Darcy-Weisbach solver; circuits are solved by the electrical voltage-drop solver, while conduit/tray `Segment`s participate in 3D geometry, clash detection, BOQ linear metres, and `bim route`), evaluates polyline `waypoints` (total length + elbow minor losses), nominal sizing (`DN<n>` round, `<w>x<h>` mm rect), `--method newton|hardy-cross` (default newton). |
| `bim route <dir> --system <id> [--chase x,y] [--riser x,y] [--dry-run] [--json]` | Computes collision-free orthogonal 3D `waypoints` along wall cavities, ceiling voids, and optional vertical chases/risers for `<system>` avoiding rooms and structural collisions (supports `"electrical"` conduit/tray routing alongside hydronic/air systems). **When `<system>` has unconnected `source` and `sink` `Port`s without connecting `Segment`s, automatically synthesizes an orthogonal trunk-and-branch `Segment` tree with velocity-based nominal sizing** and commits both synthesized `Segment`s and `waypoints` atomically (unless `--dry-run`). When `Segment`s already exist, re-routes their `waypoints`. |
| `bim clash <dir> [--clearance <m>] [--discipline <a>,<b>] --json` | `{"hard":[{"a","b","volume"}],"soft":[{"a","b","distance"}],"matrix":{"<KindA>":{"<KindB>":count}}}`; exit 1 if any hard clash. Excludes `Site` earth volumes (preventing false clashes against embedded foundations, ground slabs, and underground utilities), joined walls, priority-trimmed wall–slab interfaces, `(Opening, Opening.host)`, flush `(Chimney, Wall)` contacts, and intra-element `SubMesh` pairs; retains real clashes against frames, glazing, railings, and routed MEP segments. |
| `bim validate <dir> [--standard <pack>] --json` | `{"violations":[{"rule","entity","message","measured","limit"}],"dangling":[…],"conflicts":[…]}`; exit 1 if any. Shipped packs: `ibc`, `eurocode`, `uk-regs`, `accessibility` (plus pack path, `rule-set` wasm path, or trade package name). |

## Rendering

| Command | Contract |
|---|---|
| `bim render <dir> --eye x,y,z --target x,y,z --size WxH [--out f.png] [--ids ids.png] [--pick px,py] [--section-box x0,y0,z0,x1,y1,z1] [--fov <deg>] [--ortho <height_m>] [--sun <az_deg>,<el_deg>] [--style realistic|clay|technical] [--quality interactive|presentation] [--discipline <list>] [--hide-kinds <list>] [--no-ssao]` | Compiles via `Model::compile_with_kinds` (includes trade-package extension geometry). Two-tier `wgpu` Render Graph: `interactive` = single-pass PBR + hemisphere, 1× MSAA, no shadow pass; `presentation` (default for CLI stills) = 2048² PCF soft shadow map + 4× MSAA + Cook-Torrance PBR with zero-asset world-space triplanar procedural textures (`brick`, `slate`, `wood`, `concrete`, `plaster`, `grass`, `tile`; disabled with `texture_id = 0` in `Clay` and `Technical` styles) + ACES Filmic tone mapping + SSAO + indirect sky/ground bounce + subtle luminaire interior fills + sorted transmissive glass pass + subtle crease edge accent + sky gradient and terrain horizon fade. Section-box caps are **material-faithful** (`Material.cut_color` or darkened albedo of each material — never forced terracotta on neutral solids), build/upload lazy per-layer `WallLayer(i)` closed cap solids **only** for walls actively intersected by `--section-box` (preserving `T7.5`'s 1-instance-per-element 100k budget), and render earth-brown soil caps on `Site` solid skirts. `--ids` writes packed 24-bit entity ID RGB8 PNG; `--pick px,py` prints picked entity `_name`. |

## Export, import, drawings and sheets

| Command | Contract |
|---|---|
| `bim export <dir> --format ifc --out f.ifc` | Complete IFC4 (ISO 10303-21) readable by `ifcopenshell`: `IfcSite` (with `TrueNorth` / solid-skirt terrain), `IfcGrid`, `IfcBuildingStorey` (with `Level.name`), `IfcWall` (per-layer `IfcMaterialLayerSetUsage`, priority-trimmed wall–slab layers, and clipped gable shapes), `IfcDoor` / `IfcWindow` (3D multi-part `IfcFacetedBrep` + `IfcStyledItem` frame/glass, `panel_style`, `tag`, and `IfcOpeningElement`), `IfcSlab` (with `SlabOpening` and outer-leaf voids), `IfcRoof` + `IfcRoofPlane` + `RoofOpening` (`IfcOpeningElement` voiding `IfcSlab.ROOF`), `IfcChimney`, `IfcStair` + `IfcStairFlight` + `IfcStairLanding` + `IfcRailing`, `IfcRamp`, `IfcCurtainWall`, `IfcFooting`, `IfcColumn`, `IfcBeam`, `IfcFurniture`, `IfcCovering` (with geometry), `IfcSpace` (3D `IfcExtrudedAreaSolid` + `Qto_SpaceBaseQuantities`), `IfcMaterial` (with `join_priority` / `texture` pset properties), `SectionMarker` annotation export, `IfcDistributionSystem` (incl. `"electrical"`) / `IfcPipeSegment` / `IfcDuctSegment` / `IfcDistributionPort` / `IfcRelConnectsPorts` / `IfcElectricalCircuit`, and `Product` type objects. |
| `bim export <dir> --format ifcjson --out f.json` | ifcJSON 0.0.x representation matching the IFC4 export graph. |
| `bim export <dir> --format gltf\|glb --out f` | glTF 2.0 passing Khronos glTF-Validator with zero errors. `--format glb` (or `.glb` suffix) emits genuine binary GLB (magic `glTF`). Emits PBR `pbrMetallicRoughness` materials + `KHR_materials_transmission` for glazing, splits multi-material elements into primitives, preserves `extras.id` + `extras.kind`, organises nodes hierarchically `Site → Building → Level → Elements`, metres, y-up `(x, z, −y)`. |
| `bim export <dir> --format svg\|pdf\|dxf --view <view> [--depth <m>] [--hidden on\|off] [--auto-dims on\|off] [--discipline <list>] [--scale <n>] --out f` | 2D drawing via the typed `bim-draw` vector IR (`Path` lines/arcs, `Fill`, `Text` with halos and WinAnsi/Unicode PDF encoding, `Dimension` offset/chain, `Symbol`). |
| `bim sheet <dir> <sheet.json> --format svg\|pdf\|dxf --out f` | Multi-viewport ISO 216 / custom sheet composition with viewport title bars, graphic scale bar, **conditional True North arrow** (emitted only when the sheet includes at least one `Plan` viewport), **ISO 5455 auto-fit scales** (`1:1, 1:2, 1:5, 1:10, 1:20, 1:25, 1:50, 1:100, 1:200, 1:250, 1:500, 1:1000` — no `1:150`), **resolved `"AUTO"` scale string** in the title block (`"1:100 @ A3"` or `"As Shown @ A3"`), full ISO 19650 title block fields (`project`, `project_no`, `client`, `drawing`, `number`, `revision`, `status`, `date`, `drawn_by`, `checked_by`, `scale`, `paper`), embedded `tables[]` schedule viewports (`rooms`, `openings`, `boq`, `struct`, `mep`, `keynotes`), and safe-area collision checks (exits 1 if a viewport or table overlaps another viewport, table, or the title block). Supports `"scale": "auto"`. |
| `bim import <dir> <file.ifc\|file.json>` | Symmetric IFC4/IFC2X3 & ifcJSON import restoring parametric `Site`, `Level` (`name`), `Grid`, `Material` (`join_priority`/`texture`), `Wall`, `Opening` (`tag`, `panel_style`, dimensions & swing), `Slab`, `SlabOpening`, `Roof`/`RoofPlane`/`RoofOpening`, `Chimney`, `Stair`/`StairFlight`/`StairLanding`, `Railing`, `Column`, `Beam`, `Foundation`, `Space`, `SectionMarker`, and `MepSystem` (incl. `"electrical"`)/`Port`/`Segment` (waypoints preserved) rather than degrading them to raw `Shape`s where parametric parameters exist. Invalid/truncated input exits 2 with nothing applied. |
| `bim sketch <dir> <file.json>` | Direct-modelling commands, applied atomically (spec/sketch.md). |
| `bim catalog list <dir> --json` / `bim catalog use <dir> <catalog>:<sku>` | Product catalogues (spec/catalogs.md). |
| `bim bcf <dir> create --title <t> --entity <id>…` / `export` / `import` | BCF 3.0. |

`SheetSpec.tables[]` JSON contract (paper mm; `"columns"`/`"rows"` supply `"keynotes"` content or optional column overrides, while trade sources pull live engine output):
`[{"source": "rooms"|"openings"|"boq"|"struct"|"mep"|"keynotes", "title"?, "x", "y", "w", "h", "columns"?, "rows"?}]`

### Drawing layers, `ViewSpec`, symbology & annotations

Layers (SVG `<g id>`, DXF layer names, PDF optional-content groups): `CUT` (0.50 mm),
`PROJECTION` (0.25 mm), `HIDDEN` (0.18 mm, ISO 128 dashed), `HATCH` (0.13 mm), `DIMENSION` (0.18 mm),
`ANNOTATION` (0.18 mm), `GRID` (0.13 mm, light drafting grey `#8a94a0`, dash-dot), `SYMBOL` (0.18 mm). Drawing units: paper millimetres at the viewport scale (default `1:100`). Every authored element carries `data-entity="<id>"` in SVG and XDATA `OPENBIM` id in DXF (synthesized non-entity annotations omit empty entity attributes).

`ViewSpec` rules:
- `plan:<level>@<h>`: cuts at `level.elevation + h`; default view depth is `[level.elevation − 0.05, level.elevation + h]` so lower storeys do **not** bleed through as hidden lines. Optional `underlay=<level>`, `overhead=on`, or `auto_dims=on|off` (defaults to **`off`** on raw `ViewSpec`; opt in via `--auto-dims on` / `auto_dims=on` in sheet viewports and Studio's default 2D view).
- `elevation:<n|s|e|w>` and `section:<x0>,<y0>,<x1>,<y1>`: optional `depth=<m>` clips far geometry and `auto_dims=on|off` (default **`off`**) enables vertical storey/sill/ridge chains; `hidden=on|off` defaults to **`off`** for architectural elevations (no X-raying interior furniture/pipes through masonry). **v3 `Opening` solids participate in Elevation/Section HLR with opaque exterior glazing occlusion**, rendering crisp frames, sills, mullions, door panels, glazing reflection ticks, subtle facade/roof material hatching, and ISO diagonal earth-cut ground hatch beneath `Site`. (`Site` earth volumes are excluded from elevation projection HLR except for that earth-cut hatch below grade.)
- **Per-layer wall hatches:** Cut walls emit one closed ring per `WallType` layer with that layer's `Material.hatch_pattern` (`brick`, `insulation`, `concrete`, `wood`, `ansi31`, `solid`).
- **Symbology:** Doors draw frame + leaf + 90° swing arc (or sliding arrow), suppressing the 3D leaf in plan per `PlanRepr::Symbolic2D`; windows draw frame + mullion + glazing lines; lower stairs draw diagonal break line + `UP` arrow + solid lower / dashed overhead treads; upper-floor stairwells draw descending treads + **`DN` arrow** + stairwell void cross; fixtures draw template `plan_symbol`s; `SectionMarker` entities render cut lines, arrows, and callout bubbles (`A / A201`) on plans.
- **Smart annotation layout & halos:** A collision-avoidance layout solver sizes every `Space` tag, `Opening` tag (`D01`/`W01`), `Dimension` value, and `Stair` `UP`/`DN` label in exact paper millimetres, placing room labels via pole-of-inaccessibility / clearance scoring away from walls, furniture, stairs, and grid lines (falling back to clean elbow leader lines for tight spaces), emitting **white text background halos/masks** across SVG, PDF, and Canvas2D.
- **Annotations:** Automatic `Space` tags (`name` + formatted net area in `Site.display_units`), auto-numbered `D01`/`W01` `Opening` tag bubbles, light-grey dual-bubble `Grid` lines (`Grid.bubbles`), elevation/section `Level` datum markers using **`Level.name`** (`Ground Floor +0.000`, `First Floor +3.000`, …), `SectionMarker` callouts, and `Dimension` chains (3-tier exterior plan chains + vertical storey/sill/ridge chains when `auto_dims=on`) offset strictly outside maximum exterior projections (chimneys, porch footings, eaves).

## Sync (v2), bench and servers

| Command | Contract |
|---|---|
| `bim sync serve <dir> --port <p>` | WebSocket server speaking **`BIMS` v2** (port 0 → prints `listening <port>` first). `Hello` declares `SessionMode::OneShot` (CLI: `Hello → Delta → Push → Ack → Close`) or `SessionMode::Live` (Studio: persistent connection with server-pushed `OpsBroadcast`, connection-scoped ephemeral `PresenceUpdate` cleared immediately on disconnect with zero `OpLog` tombstones, and `CatalogManifest`/`CatalogBlob` project catalogue sync). |
| `bim sync <dir> <ws-url>` | `OneShot` exchange until both sides converge, then exits 0. |
| `bim bench --elements <n> --json` | Synthetic stress corpus (T7.5): prints `{"elements","triangles","build_ms","incremental_ms","frame_ms_p50","frame_ms_p95","raycast_us"}`; exit 1 if `incremental_ms ≥ 50` or `frame_ms_p95 ≥ 16.6`. Benchmarks `Interactive` render tier (1× MSAA, no shadow pass). |
| `bim-mcp <dir>` | MCP server over stdio (spec/mcp.md). |
