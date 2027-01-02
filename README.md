# openbim

An open, deterministic BIM and spatial-engineering platform in Rust, for the native CLI and WebAssembly.

**Status: 89/90 tasks complete** (all v1, v2, and v3 tasks `T1.1`–`T20.1` implemented; `T7.5`'s `frame_ms_p95 < 16.6 ms` gate on 100k elements / 3M triangles awaits a hardware GPU runner, while the 100k `incremental_ms < 50 ms` gate passes). Project page: https://swiftugandan.github.io/openbim/ See `TASKS.md` for task status (`[x]` done, `[ ]` to do, `[!]` blocked).

## What it includes

- **Kernel & schema v3:** a content-addressed semantic document graph (45 core kinds, `_schema == 3`) with an op log, a CRDT with conflict diagnostics, SQLite revisions, WebSocket sync and salsa-style incremental recomputation (`incremental_ms ≈ 40 ms` at 100k elements).
- **Geometry:** 2D/3D constraint solving, exact predicates, half-edge B-Rep, Boolean CSG, exact 2D polygon booleans, priority-based wall–slab layer trimming, roof detailing/framing/swan-neck downpipes & chimneys, R*-tree/BVH, plane sectioning and exact hidden-line removal for plans, sections and elevations.
- **Rendering:** a native `wgpu` renderer and a WebGPU/WebGL2 web viewport with zero-copy Three.js interop, procedural triplanar PBR, ACES tone mapping, sky/horizon fade, and material-faithful / per-layer `WallLayer` section-box caps.
- **Drawings & sheets:** ISO 19650 sheet composer with conditional North arrow, ISO 5455 scales, 3-tier exterior & vertical `auto_dims`, room/opening/BOQ/structural/MEP schedules, and SVG/PDF/DXF export.
- **Engines and standards:** architectural (glazing attribution, opening tags, multi-element BOQ), structural (self-weight, top-of-column snapping, masonry & foundation bearing checks) and pure `bim-mep` (auto-synthesizing orthogonal routing, hydronic/air/electrical networks) engines behind a plugin boundary (WASM components), symmetric IFC4 STEP/JSON, BCF 3.0 and declarative code-rule packs (`ibc`, `eurocode`, `uk-regs`, `accessibility`).
- **Direct modelling:** SketchUp-style drawing, push/pull, follow-me, inference snapping and typed measurements.
- **Plugins and catalogues:** new trades as sandboxed WebAssembly trade packages with their own element types, and manufacturers' product catalogues (doors, windows, furniture, finishes, roof coverings) with schedules and IFC types.
- **Interfaces & reference model:** the `bim` CLI, the `bim-mcp` Model Context Protocol server, the Studio v3 web app (tabbed resizable dock, `SchedulesPanel`, MEP tools, 2D view picker, export menu), and the full [`examples/oakridge-house/`](examples/oakridge-house/README.md) reference model.

## How it is built

`loop/run.sh` works through `TASKS.md`, starting a fresh Claude Code session for each task whose dependencies are done:
SCOUT → (PLAN) → BUILD → CHECK → AUDIT, then a gate on this machine, then a PR that lands on `main`. Every task's
Verification is an external judge in `judges/`, written before any building, and most judges compare against
independent open oracles (ifcopenshell, manifold3d, PyNite, WNTR, python-solvespace, the Khronos glTF validator,
the MCP SDK, axe-core and others). The gate reruns each judge and every earlier one; a session never grades itself.

Sessions run in parallel as cloud sessions, except the tasks in `LOCAL_TASKS` (GPU and frame-time gates, the Chrome-driven
UI judges, the IFC corpus), which run here one at a time.

```
bash loop/setup.sh       # install the oracles into .oracles/
bash loop/test-run.sh    # check the loop itself, using stubs
bash loop/run.sh         # run the loop from a clean, pushed main (PARALLEL=4, RUNNER=local to stay on this machine)
bash loop/watch.sh       # dashboard for local sessions, in a second terminal; .loop/events.log covers cloud ones
```

Cloud sessions need the Claude GitHub App on this repo and a cloud environment used only for this project (`CLOUD_ENV`,
named `openbim-build`) with full network access, `BASH_DEFAULT_TIMEOUT_MS=900000`, `BASH_MAX_TIMEOUT_MS=900000` and
`loop/cloud-env-setup.sh` as its setup script.
`touch .loop/stop` stops new sessions and lets running ones finish.

Contracts live in `spec/` (schema, CLI, MCP, plugins, web).

## License

MIT, see `LICENSE`.
