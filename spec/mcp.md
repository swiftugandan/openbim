# `bim-mcp` contract (v3)

Frozen v3 contract (clean break to `"schema": 3`; no legacy v1/v2 shims). `bim-mcp <dir>` speaks the Model Context Protocol (protocol version `2025-06-18`)
over stdio, JSON-RPC 2.0, one message per line. It interoperates with the official
`@modelcontextprotocol/sdk` client (`initialize`, `tools/list`, `tools/call`, `resources/list`,
`resources/read`). Every tool declares a JSON Schema `inputSchema` and returns `structuredContent`
(plus a text rendering) matching the shapes below. Tool errors use `isError: true`, never a crash. Each tool's `inputSchema` marks every input field shown without `?` as `required` and types `clearance` as a number.

## Tools

| Tool | Input | Output (`structuredContent`) |
|---|---|---|
| `query` | `{"program": "<datalog>", "query": "<atom>"}` | `{"rows": [[…], …]}` one value per query-atom argument in order (ids as their `_name`), sorted, deduplicated; parse error or unstratifiable program is a tool error |
| `get_entity` | `{"id"}` | as `bim show --json` |
| `propose_transaction` | `{"ops": [JSON ops]}` | `{"tx", "valid", "solver": {"status", "dof"}, "trades": {"<trade>": {"<metric>": {"before", "after"}}}, "clashes": {"before", "after"}, "violations": {"before", "after", "new": [violation]}, "conflicts": [diagnostic]}` — document unchanged; `trades` has one entry per `Registry::engine_names()` with metrics (spec/plugins.md) |
| `commit_transaction` | `{"tx"}` | `{"hash"}`; error if stale or tx unknown |
| `render_view` | `{"view", "format": "svg"\|"png", "depth"?, "hidden"?, "auto_dims"?, "discipline"?, "eye"?, "target"?, "size"?, "fov"?, "ortho"?, "sun"?, "style"?, "quality"?, "section_box"?, "hide_kinds"?}` | For `"svg"`: `{"svg": "<svg…>"}` matching `bim export --format svg` (`ViewSpec` options). For `"png"`: `{"png_base64": "<b64>", "width": n, "height": n}` matching `bim render` (3D PBR `wgpu` render). |
| `compose_sheet` | `{"spec": <sheet.json object>, "format": "svg"\|"pdf"\|"dxf"}` | For `"svg"`: `{"svg": "<svg…>"}`; for `"dxf"`: `{"dxf": "<dxf…>"}`; for `"pdf"`: `{"pdf_base64": "<b64>"}` — matches `bim sheet`. |
| `route_mep` | `{"system", "chase"?, "riser"?, "dry_run"?}` | as `bim route --json` (synthesizes trunk-and-branch `Segment`s + velocity sizing when `source`/`sink` `Port`s lack connecting `Segment`s) |
| `clash_matrix` | `{"clearance"?, "discipline"?}` | as `bim clash --json` |
| `structural_utilization` | `{}` | `{"members": [{"id", "utilization"}], "lintels": [{"opening", "utilization"}], "walls": [{"id", "utilization"}], "foundations": [{"id", "utilization"}]}` sorted by utilization descending |

## Resources

`bim://doc/hash` (text), `bim://doc/entities` (JSON list of `{"id","kind"}`),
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
