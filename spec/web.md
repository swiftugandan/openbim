# WebAssembly, viewport and Studio contracts (v3)

Frozen v3 contract (clean break to `"schema": 3`; no legacy v1/v2 shims).

## `crates/bim-wasm` → `packages/bim-wasm/` (wasm-pack, target `web` and `nodejs`)

```ts
class Model {
  static fromOps(json: string): Model;                    // JSON ops ("schema": 3, spec/cli.md)
  apply(json: string): void;                              // throws on invalid ops; atomic
  hash(): string;                                         // 16 hex, equals `bim hash`
  generation(): number;                                   // bumps on every successful apply
  positions(): Float32Array;                              // xyz per vertex — VIEW on wasm memory, no copy
  normals(): Float32Array;                                // view
  indices(): Uint32Array;                                 // view, triangles
  triangleEntity(): Uint32Array;                          // view, entity index per triangle
  triangleMaterial(): Uint32Array;                        // view, material index per triangle
  materials(): Float32Array;                              // view, packed PBR table: 12 floats (3 × vec4<f32>, 48 B) per material: [r, g, b, a, roughness, metallic, transmission, hatch, texture_id, texture_scale, 0, 0]
  entityName(index: number): string;                      // index → id string
  instances(): Float32Array;                              // view, 16 floats (column-major mat4) per instance
  instanceMesh(): Uint32Array;                            // view, family mesh index per instance
  setVisibility(json: string): void;                      // {disciplines?, hideKinds?, hideLevels?}
  solve(trade: string): string;                           // JSON as `bim solve --json`
  routeSystem(systemId: string, optsJson?: string): string; // synthesizes/routes MEP segments as `bim route --json`
  exportView(view: string, format: string): string;
  exportModel(format: string): string;                    // "ifc" | "ifcjson" | "gltf" | "glb_base64"
  composeSheet(specJson: string, format: string): string; // "svg" | "dxf" | "pdf_base64" matching `bim sheet`
  drawing2d(viewJson: string): string;                    // typed bim-draw vector IR JSON (Plan / Elevation / Section)
  catalogs(): string;                                     // Product entities & loaded catalog metadata JSON
  validate(standard: string): string;                     // JSON as `bim validate --standard <s> --json`
  issues(): string;                                       // JSON [{id, title, status, entities: [id strings]}]
  sketch(json: string): void;                             // sketch commands as `bim sketch`; atomic
  infer(json: string): string;                            // T2.12 query JSON in, result JSON out
}
export const memory: WebAssembly.Memory;
```

Zero-copy means `model.positions().buffer === memory.buffer`, `model.triangleMaterial().buffer === memory.buffer`, and `model.materials().buffer === memory.buffer`. Views stay valid until the next `apply` or `setVisibility` (callers re-fetch after `generation()` changes). Both `pkg-node` and `pkg-web` export `Model` and `memory`; `pkg-web`'s default export is wasm-bindgen `init`.

## `packages/web-viewport` (TypeScript, ESM)

```ts
createViewport(canvas: HTMLCanvasElement, model: Model, opts?: { backend?: "webgpu" | "webgl2" | "auto" }): Promise<Viewport>;
interface Viewport {
  backend: "webgpu" | "webgl2";
  setCamera(eye: [n,n,n], target: [n,n,n], fovY: number): void;
  setSectionBox(min: [n,n,n], max: [n,n,n] | null): void;   // 6-plane clip, material-faithful caps
  setQuality(mode: "interactive" | "presentation"): void;     // two-tier Render Graph
  setSun(azimuthDeg: number, elevationDeg: number): void;     // directional sun vector
  setStyle(style: "realistic" | "clay" | "technical"): void;  // shading mode
  setVisibility(mask: VisibilityMask): void;                  // disciplines / kinds / levels
  pick(x: number, y: number): Promise<string | null>;         // GPU ID buffer → entity id
  refresh(): void;                                            // after model.apply
  frameStats(): { p50: number, p95: number, frames: number };
}
mountThree(model: Model, THREE: typeof import("three")): THREE.Group;  // BufferAttributes share wasm memory + PBR materials
createSheetView(canvas: HTMLCanvasElement, svgOrDrawing: string, opts?: { dpr?: number }): SheetView;
```

Two-tier Render Graph (parity across WebGL2, WebGPU, and native `wgpu`):
- **Shared shading & tone mapping:** Both WebGL2 and WebGPU evaluate linear PBR with **ACES Filmic tone mapping + exact linear→sRGB transfer**, **horizon-to-zenith sky dome gradient + terrain horizon fade**, and **zero-asset world-space triplanar procedural PBR textures** (`texture_id`/`texture_scale`: `brick`, `slate`, `wood`, `concrete`, `plaster`, `grass`, `tile`).
- `interactive` (used during active orbit/drag and `?bench=1` 60 fps benchmark): single-pass instanced PBR + hemisphere + triplanar textures, 1× MSAA, no shadow pass.
- `presentation` (progressive refinement ~100 ms after camera settles, or explicitly selected): directional soft shadow map + 4× MSAA (or WebGL2 multisampled FBO) + sorted transmissive glass pass + subtle crease edge accent.

`npm run build -w packages/web-viewport` emits browser ESM at `packages/web-viewport/dist/index.js` whose only bare imports are `bim-wasm` and `three`. `setCamera` uses up = +z, vertical `fovY` in radians; `pick` ignores section-clipped and visibility-hidden geometry. `createSheetView` accepts either SVG or typed `bim-draw` vector IR JSON (lines, arcs, filled regions, hatches, white text halos, Unicode text, dimension chains, symbols), pan/zoom, and endpoint snap glyphs.

## `apps/studio` (Vite app; `npm run build` → `apps/studio/dist`, served statically)

Stable test hooks (`data-testid`):
- **Viewports & navigation:** `viewport-3d`, `sheet-2d`, `view-2d-picker` (`Plan: <level>`, `Elevation: N/S/E/W`, `Section: <marker>`, `Sheet: <id>`), `export-menu` (`SVG`, `PDF`, `DXF`, `IFC4`, `GLB`), `fit-2d`, `zoom-extents`, `tool-orbit`, `tool-pan`, `tool-section-box`, `level-picker`, `units-picker`, `render-style`, `status-bar` (shows backend, fps, render tier, and `?bench=1` `p95 <ms> ms`).
- **Parametric authoring tools (complete house authoring without external scripts):** `tool-select`, `tool-wall`, `tool-slab`, `tool-door`, `tool-window`, `tool-roof`, `tool-stair`, `tool-column`, `tool-beam`, `tool-furniture`, `tool-space`, `tool-grid`, `tool-dimension`, `tool-port`, `tool-segment`, `route-mep`.
- **Direct modelling tools (T8.6/T8.7):** `tool-line`, `tool-rect`, `tool-circle`, `tool-arc`, `tool-pushpull`, `tool-move`, `tool-rotate`, `tool-scale`, `tool-offset`, `tool-followme`, `tool-tape`, `tool-eraser`, `tool-paint`, `make-component`, `measurements`, `inference-tip`, `scenes`.
- **Panels & collaboration:** `inspector-tabs` (tabbed, collapsible right dock with draggable pane splitters: `Properties`, `Visibility`, `Schedules`, `Analysis` [Struct + MEP + Validate], `Catalogues`, `Collab`), `props-panel`, `prop-<key>`, `catalog-import`, `catalog-products`, `product-<catalog>:<sku>`, `assign-product`, `history`, `undo`, `redo`, `presence`, `issues`, `validate`, `violations`, `schedules-panel` (Arch room/opening/BOQ tables using `space_name`, opening `tag`s, exact glazing ratios, full BOQ units), `struct-panel` (utilization heatmap, walls, foundations, & reactions), `mep-panel` (flows/pressures/sizing & disconnected warnings), `visibility-panel` (discipline/level/kind toggles).

Direct modelling behaviour (T8.6/T8.7) stays identical (`data-camera`, `aria-pressed`, `infer`, `measurements`, keyboard shortcuts, `scenes`), while `tool-paint` attaches `material: {"ref": "<catalog>:<sku>:mat"}` on created `Product` entities identically to CLI `bim catalog use`.

Core v3 Studio behaviour:
- **Unified multi-view 2D engine:** `sheet-2d` renders directly from `model.drawing2d(viewJson)` (`bim-draw` vector IR) for `Plan`, `Elevation`, and `Section` views and from `model.composeSheet(specJson, "svg")` for `Sheet` views, with interactive selection/creation overlays layered above — 100% parity with exported SVG/PDF/DXF sheets (including HLR opening occlusion, white text halos, door/window tags, and section markers).
- **Direct exports:** `export-menu` triggers browser downloads via `bim-wasm` (`composeSheet` / `exportView` / `exportModel`) for `SVG`, `PDF`, `DXF`, `IFC4`, and `GLB` with zero server round-trip.
- **Auto-framing:** Loading or completing initial `?sync=` auto-fits both `viewport-3d` and `sheet-2d` (`fit-2d`); subsequent incremental edits/sync pushes never reframe the user's camera.
- **Persistent `bim-sync` (`BIMS` v2) `Live` sessions:** Uses `SessionMode::Live` WebSocket — server pushes `OpsBroadcast` (no 1 s polling), broadcasts ephemeral `PresenceUpdate` cleared immediately when a peer disconnects (zero `OpLog` tombstones / stale avatars), and serves `CatalogManifest`/`CatalogBlob` so `catalog-products` auto-populates on connect.
- **Display units:** `units-picker` switches displayed lengths/areas between `mm`, `m`, and `ft-in` (defaulting to `Site.display_units`) while committing SI values.
- **Accessibility & responsiveness:** Light/dark (`prefers-color-scheme`), tabbed collapsible inspector + draggable pane splitters (zero text truncation at 1440 px), zero horizontal overflow at 390 px and 1440 px, zero serious/critical axe-core violations.
- **Trade overlays:** `struct-panel` can colour members by structural utilization and displays wall/foundation bearing checks; `mep-panel` displays solved pipe flows/pressures and flags high velocity/dp/disconnected ports; `schedules-panel` lists `arch` rooms (`space_name` with `SlabOpening`-subtracted net areas and exact glazing ratios), tagged opening schedule, and full-building BOQ.
