# `bim-mcp` contract

Canonical contract (`"schema": 4`). `bim-mcp <dir>` speaks the Model Context Protocol (protocol version `2025-06-18`)
over stdio, JSON-RPC 2.0, one message per line. It interoperates with the official
`@modelcontextprotocol/sdk` client (`initialize`, `tools/list`, `tools/call`, `resources/list`,
`resources/read`). Every tool declares a JSON Schema `inputSchema` and returns `structuredContent`
(plus a text rendering) matching the shapes below. Tool errors use `isError: true`, never a crash. Each tool's `inputSchema` marks every input field shown without `?` as `required` and types `clearance` as a number.

## Tools (18 total)

| Tool | Input | Output (`structuredContent`) |
|---|---|---|
| `query` | `{"program": "<datalog>", "query": "<atom>"}` | `{"rows": [[…], …]}` one value per query-atom argument in order (ids as their `_name`), sorted, deduplicated; parse error or unstratifiable program is a tool error |
| `get_entity` | `{"id"}` | as `bim show --json` |
| `propose_transaction` | `{"ops": [JSON ops]}` | `{"tx", "valid", "solver": {"status", "dof"}, "trades": {"<trade>": {"<metric>": {"before", "after"}}}, "clashes": {"before", "after"}, "violations": {"before", "after", "new": [violation]}, "conflicts": [diagnostic], "diagnostics": {"before", "after", "new": [geometry_diagnostic]}, "warnings": [{"entity", "code", "message"}]}` — enforces strict core & extension schema checks; emits non-blocking authoring hints; document unchanged |
| `commit_transaction` | `{"tx"}` | `{"hash"}`; error if stale or tx unknown |
| `render_view` | `{"view", "format": "svg"\|"png", "depth"?, "hidden"?, "auto_dims"?, "discipline"?, "phase"?, "option"?, "eye"?, "target"?, "size"?, "fov"?, "ortho"?, "sun"?, "datetime"?, "style"?, "quality"?, "section_box"?, "hide_kinds"?}` | For `"svg"`: `{"svg": "<svg…>"}` matching `bim export --format svg` (incl. `detail:…`). For `"png"`: `{"png_base64": "<b64>", "width": n, "height": n}` matching `bim render` (unified `bim-shaders` PBR `wgpu` render). |
| `compose_sheet` | `{"spec": <sheet or {"sheets": [...]} object>, "format": "svg"\|"pdf"\|"dxf"}` | For `"svg"`: `{"svg": "<svg…>"}`; for `"dxf"`: `{"dxf": "<dxf…>"}`; for `"pdf"`: `{"pdf_base64": "<b64>"}` — matches `bim sheet` (1-to-N sheets, two-pass scale resolution, bookmarks, hyperlinked callouts). |
| `route_mep` | `{"system": "<id>\|all", "chase"?, "riser"?, "dry_run"?}` | as `bim route --json` (`system: "all"` runs coordinated multi-system corridor/pipe-rack router with drainage slope enforcement; synthesizes trunk-and-branch `Segment`s + velocity sizing when `source`/`sink` `Port`s lack connecting `Segment`s). |
| `clash_matrix` | `{"clearance"?, "discipline"?, "phase"?, "option"?}` | as `bim clash --json` (`HostInterfaceGraph` exclusions + active `ModelLink`s). |
| `structural_utilization` | `{}` | `{"members": [{"id", "utilization"}], "slabs": [{"id", "utilization"}], "punching_shear": [{"column", "slab", "utilization"}], "lintels": [{"opening", "utilization"}], "walls": [{"id", "utilization"}], "foundations": [{"id", "utilization"}]}` sorted by utilization descending |
| `validate` | `{"standard"?, "phase"?, "option"?}` | as `bim validate --json` (`violations`, `dangling`, `conflicts`, `geometry_diagnostics`). |
| `geometry_diagnostics` | `{}` | as `bim diagnostics --json` (`{"diagnostics":[{"entity","code","prop","message"}]}`). |
| `solve_trade` | `{"trade": "arch"\|"struct"\|"mep"\|"energy"\|"carbon"\|"cost_schedule"\|"<pkg>"}` | as `bim solve --trade <t> --json`. |
| `catalog_list` | `{}` | as `bim catalog list --json`. |
| `catalog_use` | `{"ref": "<catalog>:<sku>"}` | installs/updates product + linked material entity atomically; returns `{"id": "<catalog>:<sku>", "material": "<catalog>:<sku>:mat"}`. |
| `sketch` | `{"commands": [<sketch command objects>]}` | executes `bim-sketch` commands atomically; returns `{"hash", "shapes": [id]}` (errors return `isError: true`). |
| `export_model` | `{"format": "ifc"\|"ifcjson"\|"gltf"\|"glb"\|"gbxml"}` | returns text payload (`ifc`, `ifcjson`, `gltf`, `gbxml`) or `{"data_base64": "<b64>"}` (`glb`). |
| `bcf_issue` | `{"action": "list"\|"create"\|"update", "id"?, "title"?, "status"?, "entities"?, "viewpoint"?}` | lists, creates, or updates BCF 3.0 issues with viewpoints/snapshots mirrored to `Issue` entities. |
| `spatial_query` | `{"kind": "within"\|"nearest"\|"raycast"\|"clearance", "origin"?, "direction"?, "min"?, "max"?, "point"?, "k"?, "radius"?, "entity"?}` | queries the live `bim-spatial` BVH/R*-tree directly; returns `{"hits":[{"entity","distance","point"?}]}`. |

## Resources

`bim://doc/hash` (text), `bim://doc/entities` (JSON list of `{"id","kind"}`),
`bim://doc/schema` (JSON schema v4 kinds, typed props, extension kinds, Datalog relations, and authoring conventions),
`bim://doc/diagnostics` (JSON from `bim diagnostics --json`),
`bim://view/{view}.svg` (`image/svg+xml`), `bim://clash/matrix` (same JSON as `bim clash --json`).
Malformed tool arguments return `isError: true`, never a JSON-RPC error. `bim-mcp` re-reads `<dir>` on every call; commits persist to `<dir>`.

## Query language (Datalog)

Programs are rules `head(X, Y) :- body1(X, Z), body2(Z, Y).`; facts `name("a", 1).`; stratified
negation `not p(X)`; variables start upper-case; constants are double-quoted strings or numbers.
Evaluation is semi-naive bottom-up to a fixpoint. Built-in (extensional) relations:

| Relation | Meaning |
|---|---|
| `entity(Id, Kind)` | every live entity, extension kinds included (`Kind` is e.g. `"fire:Sprinkler"`) |
| `prop(Id, Key, Value)` | every Num/Text/Bool prop |
| `ref(Id, Key, Target)` | every Ref prop (and each Ref in a List, same key) |
| `room(Room, Level)` | rooms derived by the arch engine (`<level>/<n>` ids) |
| `adjacent(RoomA, RoomB)` | rooms sharing a wall segment, symmetric |
| `bounds(Wall, Room)` | wall bounds room |
| `material(Id, Mat)` | entity (or wall layer/face) uses `Material` `Mat` |
| `grid(Label, Axis)` | structural gridline `Label` |
| `foundation(Fnd, Host)` | foundation supports `Host` wall or column |
| `bears_on(Upper, Lower)` | load path: slab→beam/wall, beam→column/wall, column→column/foundation, wall→foundation, foundation→support |
| `feeds(A, B)` | MEP directed flow from port A to port B through one segment (from solved flow sign) |
| `opening_tag(Opening, Tag)` | resolved door/window tag (`D01`, `W01`, …) matching `bim solve --trade arch` and drawing bubbles |
| `chimney(Id)` | `Chimney` entity |
| `section_marker(Id, Label)` | `SectionMarker` entity and its section label (e.g. `"A"`) |
| `diagnostic(Entity, Code)` | materialized `GeometryDiagnostic` for an entity and diagnostic code |
| `penetrates(Penetrator, Host)` | intentional penetration edge from `HostInterfaceGraph` |
| `phase(Entity, Created, Demolished)` | entity phase lifecycle (`""` when unset) |
| `linked_entity(Link, Entity, Kind)` | entity mounted read-only from an active `ModelLink` |
| `assembly(Instance, Definition)` | `AssemblyInstance` bound to its `AssemblyDefinition` |
| `panel_feeds(Panel, Circuit)` | `Panelboard` feeding an electrical `Circuit` |
| `schedule_task(Entity, Task)` | physical entity bound to a 4D `ScheduleTask` via `wbs_task` |
