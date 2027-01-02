# WebAssembly, viewport and Studio contracts

Canonical contract (`"schema": 4`).

## `crates/bim-wasm` → `packages/bim-wasm/` (wasm-pack, target `web` and `nodejs`)

```ts
class Model {
  static fromOps(json: string): Model;                    // JSON ops ("schema": 4, spec/cli.md)
  apply(json: string): void;                              // strict core/extension validation; throws on invalid ops; atomic
  undo(): void;                                           // compensating forward-op undo
  redo(): void;                                           // compensating forward-op redo
  hash(): string;                                         // 16 hex, equals `bim hash`
  generation(): number;                                   // bumps on every successful apply/undo/redo
  familyPositions(): Float32Array;                        // canonical instanced family mesh xyz — zero-copy view
  familyNormals(): Float32Array;                          // canonical instanced family normals — zero-copy view
  familyIndices(): Uint32Array;                           // canonical instanced family indices — zero-copy view
  familyTriangleMaterial(): Uint32Array;                  // canonical family per-triangle material index — zero-copy view
  familyRanges(): Uint32Array;                            // view, [v_off, v_cnt, i_off, i_cnt] per family mesh
  instances(): Float32Array;                              // view, 16 floats (column-major mat4) per instance
  instanceMesh(): Uint32Array;                            // view, family mesh index per instance
  instanceEntity(): Uint32Array;                          // view, entity index per instance
  materials(): Float32Array;                              // view, packed PBR table: 12 floats (3 × vec4<f32>, 48 B) per material: [r, g, b, a, roughness, metallic, transmission, hatch, texture_id, texture_scale, 0, 0]
  entityFlags(): Uint32Array;                             // view, per-entity flags (bit 0 = Site, bit 1 = PhaseDemolished, bit 2 = Selected)
  entityName(index: number): string;                      // index → id string
  setVisibility(json: string): void;                      // {disciplines?, hideKinds?, hideLevels?}
  setPhase(phaseId: string | null, optionId: string | null): void; // active Phase / DesignOption filter
  solve(trade: string): string;                           // "arch" | "struct" | "mep" | "energy" | "carbon" | "cost_schedule" | <pkg>
  routeSystem(systemId: string, optsJson?: string): string; // systemId or "all" for coordinated routing
  spatialQuery(queryJson: string): string;                // live BVH/R*-tree within/nearest/raycast/clearance
  diagnostics(): string;                                  // JSON from `bim diagnostics --json`
  exportView(view: string, format: string): string;
  exportModel(format: string): string;                    // "ifc" | "ifcjson" | "gltf" | "glb_base64" | "gbxml"
  composeSheet(specJson: string, format: "svg" | "dxf" | "pdf", fonts?: Uint8Array[]): Uint8Array; // 1-to-N sheets; UTF-8 bytes (SVG/DXF) or PDF 1.7 bytes w/ built-in TTF + optional injected fonts, bookmarks & links
  drawing2d(viewJson: string): string;                    // typed bim-draw vector IR JSON (Plan / Elevation / Section / Detail)
  catalogs(): string;                                     // Product entities & loaded catalog metadata JSON
  validate(standard: string): string;                     // JSON as `bim validate --standard <s> --json`
  issues(): string;                                       // JSON [{id, title, status, entities: [id strings]}]
  sketch(json: string): void;                             // sketch commands as `bim sketch`; atomic
  infer(json: string): string;                            // T2.12 query JSON in, result JSON out
}
export const memory: WebAssembly.Memory;
```

Zero-copy means `model.familyPositions().buffer === memory.buffer`, `model.familyTriangleMaterial().buffer === memory.buffer`, `model.instances().buffer === memory.buffer`, `model.entityFlags().buffer === memory.buffer`, and `model.materials().buffer === memory.buffer`. There are **no** duplicate flat world-space vertex/index buffers. Views stay valid until the next `apply`, `undo`, `redo`, `setVisibility`, or `setPhase` (callers re-fetch after `generation()` changes). Both `pkg-node` and `pkg-web` export `Model` and `memory`; `pkg-web`'s default export is wasm-bindgen `init`.

### Stateless compute Web Worker bridge (no COOP/COEP required)

Studio requires **no `SharedArrayBuffer` or `COOP`/`COEP` headers**. A dedicated **compute Worker** hosting its own `bim-wasm` instance receives compact op deltas/snapshots from the main thread and executes heavy operations asynchronously (`composeSheet`, `exportModel`, `routeSystem`, `solve`, `validate`, `sketch` batches, and `IFC4X3_ADD2` import), returning **transferable `ArrayBuffer`** results. Meanwhile, the main-thread `Model` keeps synchronous zero-copy family/instance views for 60 fps `viewport-3d` rendering.

## `packages/web-viewport` (TypeScript, ESM)

```ts
createViewport(canvas: HTMLCanvasElement, model: Model, opts?: { backend?: "webgpu" | "webgl2" | "auto" }): Promise<Viewport>;
interface Viewport {
  backend: "webgpu" | "webgl2";
  setCamera(eye: [n,n,n], target: [n,n,n], fovY: number): void;
  setSectionBox(min: [n,n,n], max: [n,n,n] | null): void;   // 6-plane clip, material-faithful caps
  setQuality(mode: "interactive" | "presentation"): void;     // two-tier Render Graph
  setSun(azimuthDeg: number, elevationDeg: number): void;     // directional sun vector
  setDateTime(iso: string): void;                             // physical sun-path from Site lat/lon/north
  setPhase(phaseId: string | null, optionId: string | null): void; // Phase & DesignOption filter
  setStyle(style: "realistic" | "clay" | "technical"): void;  // shading mode
  setVisibility(mask: VisibilityMask): void;                  // disciplines / kinds / levels
  pick(x: number, y: number): Promise<string | null>;         // GPU ID buffer → entity id
  refresh(): void;                                            // after model.apply / undo / redo
  frameStats(): { p50: number, p95: number, frames: number };
}
mountThree(model: Model, THREE: typeof import("three")): THREE.Group;  // THREE.InstancedMesh over canonical family*()/instances() views + PBR materials
createSheetView(canvas: HTMLCanvasElement, svgOrDrawing: string, opts?: { dpr?: number }): SheetView;
```

Unified shading (`bim-shaders` shared across native `wgpu`, WebGPU, and WebGL2):
- **Shared shading & tone mapping:** Single WGSL source in `crates/bim-shaders` compiled to native `wgpu`, WebGPU, and WebGL2 (GLSL via `naga` build step) guaranteeing exact visual parity: ACES Filmic tone mapping + linear→sRGB transfer, physical sun-path sky dome gradient, **horizon-clipped/faded `Site` solid skirt** (sharp only inside `--section-box`), and **zero-asset world-space triplanar procedural PBR textures with `fwidth` screen-space derivative anti-aliasing** (zero oblique moiré).
- **Interactive 3D gizmos & progressive LOD:** Orientation view cube, draggable 6-face section-box handles, live constraint dimension handles, and spatial-chunk LOD streaming for 100k+ element models directly from canonical instanced family buffers.
- `interactive` (active orbit/drag & `?bench=1` 60 fps gate): single-pass instanced PBR + hemisphere + derivative-AA triplanar textures, 1× MSAA, no shadow pass.
- `presentation` (~100 ms after orbit settles, or explicitly selected): directional soft shadow map + 4× MSAA (or WebGL2 multisampled FBO) + sorted transmissive glass pass + subtle crease edge accent.

`npm run build -w packages/web-viewport` emits browser ESM at `packages/web-viewport/dist/index.js` whose only bare imports are `bim-wasm` and `three`. `setCamera` uses up = +z, vertical `fovY` in radians; `pick` ignores section-clipped, phase-filtered, and visibility-hidden geometry. `createSheetView` accepts SVG or typed `bim-draw` vector IR JSON (including 90° CCW vertical ISO 129-1 dims, white text halos, Unicode text, hatches, and hyperlinked callout symbols).

## `apps/studio` (Vite app; `npm run build` → `apps/studio/dist`, served statically)

Stable test hooks (`data-testid`):
- **Viewports, navigation & publishing:** `viewport-3d`, `sheet-2d`, `sheet-composer` (interactive drag/resize viewports & schedule tables with live ISO 5455 scale selector), `view-2d-picker` (`Plan: <level>`, `Elevation: N/S/E/W`, `Section: <marker>`, `Detail: <marker>`, `Sheet: <id>`), `export-menu` (`SVG`, `PDF`, `DXF`, `IFC4X3_ADD2`, `GLB`, `gbXML`), `export-pdf-set`, `fit-2d`, `zoom-extents`, `tool-orbit`, `tool-pan`, `tool-section-box`, `level-picker`, `phase-picker`, `option-picker`, `branch-picker`, `units-picker`, `render-style`, `auth-dialog` (`wss://` in-protocol `Hello { token?, branch, mode }` auth), `status-bar` (shows backend, fps, render tier, worker status, and `?bench=1` `p95 <ms> ms`).
- **Parametric authoring tools (complete authoring without external scripts):** `tool-select`, `tool-wall`, `tool-slab`, `tool-door`, `tool-window`, `tool-roof`, `tool-roof-plane`, `tool-roof-opening`, `tool-chimney`, `tool-stair`, `tool-railing`, `tool-foundation`, `tool-curtain-wall`, `tool-column`, `tool-beam`, `tool-furniture`, `tool-space`, `tool-grid`, `tool-dimension`, `tool-section-marker`, `tool-detail-marker`, `tool-constraint`, `tool-model-link`, `tool-port`, `tool-segment`, `route-mep`.
- **Direct modelling tools (T8.6/T8.7):** `tool-line`, `tool-rect`, `tool-circle`, `tool-arc`, `tool-pushpull`, `tool-move`, `tool-rotate`, `tool-scale`, `tool-offset`, `tool-followme`, `tool-tape`, `tool-eraser`, `tool-paint`, `make-component`, `measurements`, `inference-tip`, `scenes`.
- **Panels & collaboration:** `inspector-tabs` (collapsible tabbed right dock with draggable pane splitters: `Properties`, `Visibility`, `Schedules`, `Analysis` [Struct + MEP + Energy + Carbon + 4D/5D + Validate + Diagnostics], `Catalogues`, `Collab`), `props-panel`, `prop-<key>`, `catalog-import`, `catalog-products`, `product-<catalog>:<sku>`, `assign-product`, `history`, `undo`, `redo`, `presence`, `issues`, `validate`, `violations`, `diagnostics-panel`, `schedules-panel`, `struct-panel` (utilization heatmap, slab FEM, punching shear, walls, foundations, reactions), `mep-panel` (flows/pressures/sizing, panelboards, drainage slopes, disconnected warnings), `energy-panel`, `carbon-panel`, `schedule-4d-panel`, `visibility-panel`.

Core Studio behaviour:
- **Unified multi-view 2D engine & Sheet Composer:** `sheet-2d` renders directly from `model.drawing2d(viewJson)` for `Plan`, `Elevation`, `Section`, and `Detail` views and from `model.composeSheet(specJson, "svg")` for `Sheet` views. `sheet-composer` lets users drag/resize viewports & schedule tables, toggle ISO 5455 scales, and export single- or multi-page hyperlinked PDF booklets (`export-pdf-set`).
- **Stateless compute Web Worker:** All solves, routing, exports, sheet generation, and `IFC4X3_ADD2` imports run off the main thread in the compute Web Worker returning transferable `ArrayBuffer`s (no `SharedArrayBuffer` / COOP-COEP needed).
- **Persistent `bim-sync` (`BIMS`) `Live` sessions:** Authenticates over `wss://` via the single in-protocol **`Hello { token?, branch, mode }`** frame (surfacing `AuthError` `401`/`403` in `auth-dialog`), handles `CheckpointReset(snapshot, VV_c)` cleanly when behind the server's compaction horizon, supports branch switching via `branch-picker`, server-pushed `OpsBroadcast`, ephemeral `PresenceUpdate`, and `CatalogManifest`/`CatalogBlob`.
- **Display units:** `units-picker` switches displayed lengths/areas between `mm`, `m`, and `ft-in` (defaulting to `Site.display_units`) while committing SI values.
- **Accessibility & responsiveness:** Light/dark (`prefers-color-scheme`), zero text truncation at 1440 px, zero horizontal overflow at 390 px and 1440 px, zero serious/critical axe-core violations.
