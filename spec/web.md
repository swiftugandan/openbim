# WebAssembly, viewport and Studio contracts (v2)

Frozen v2 contract.

## `crates/bim-wasm` → `packages/bim-wasm/` (wasm-pack, target `web` and `nodejs`)

```ts
class Model {
  static fromOps(json: string): Model;          // JSON ops ("schema": 2, spec/cli.md)
  apply(json: string): void;                    // throws on invalid ops; atomic
  hash(): string;                               // 16 hex, equals `bim hash`
  generation(): number;                         // bumps on every successful apply
  positions(): Float32Array;                    // xyz per vertex — VIEW on wasm memory, no copy
  normals(): Float32Array;                      // view
  indices(): Uint32Array;                       // view, triangles
  triangleEntity(): Uint32Array;                // view, entity index per triangle
  triangleMaterial(): Uint32Array;              // view, material index per triangle (v2)
  materials(): Float32Array;                    // view, packed PBR table (base RGBA, roughness, metallic, transmission, hatch) (v2)
  entityName(index: number): string;            // index → id string
  instances(): Float32Array;                    // view, 16 floats (column-major mat4) per instance
  instanceMesh(): Uint32Array;                  // view, family mesh index per instance
  setVisibility(json: string): void;            // {disciplines?, hideKinds?, hideLevels?} (v2)
  solve(trade: string): string;                 // JSON as `bim solve --json`
  exportView(view: string, format: string): string;
  drawing2d(viewJson: string): string;          // typed bim-draw vector IR JSON (v2)
  catalogs(): string;                           // Product entities & loaded catalog metadata JSON (v2)
  validate(standard: string): string;           // JSON as `bim validate --standard <s> --json`
  issues(): string;                             // JSON [{id, title, status, entities: [id strings]}]
  sketch(json: string): void;                   // sketch commands as `bim sketch`; atomic
  infer(json: string): string;                  // T2.12 query JSON in, result JSON out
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
  setSectionBox(min: [n,n,n], max: [n,n,n] | null): void;   // 6-plane clip, per-material cap tints
  setQuality(mode: "interactive" | "presentation"): void;     // two-tier Render Graph (v2)
  setSun(azimuthDeg: number, elevationDeg: number): void;     // directional sun vector (v2)
  setStyle(style: "realistic" | "clay" | "technical"): void;  // shading mode (v2)
  setVisibility(mask: VisibilityMask): void;                  // disciplines / kinds / levels (v2)
  pick(x: number, y: number): Promise<string | null>;         // GPU ID buffer → entity id
  refresh(): void;                                            // after model.apply
  frameStats(): { p50: number, p95: number, frames: number };
}
mountThree(model: Model, THREE: typeof import("three")): THREE.Group;  // BufferAttributes share wasm memory + PBR materials
createSheetView(canvas: HTMLCanvasElement, svgOrDrawing: string, opts?: { dpr?: number }): SheetView;
```

Two-tier Render Graph:
- `interactive` (used during active orbit/drag and `?bench=1` 60 fps benchmark): single-pass instanced PBR + hemisphere lighting, 1× MSAA, no shadow pass.
- `presentation` (progressive refinement ~150 ms after camera settles, or explicitly selected): directional soft shadow map + 4× MSAA (or WebGL2 multisampled FBO) + sorted transmissive glass pass + subtle crease edge accent.

`npm run build -w packages/web-viewport` emits browser ESM at `packages/web-viewport/dist/index.js` whose only bare imports are `bim-wasm` and `three`. `setCamera` uses up = +z, vertical `fovY` in radians; `pick` ignores section-clipped and visibility-hidden geometry. `createSheetView` accepts either SVG or typed `bim-draw` vector IR JSON (lines, arcs, filled regions, hatches, Unicode text, dimension chains, symbols), pan/zoom, and endpoint snap glyphs.

## `apps/studio` (Vite app; `npm run build` → `apps/studio/dist`, served statically)

Stable test hooks (`data-testid`):
- **Viewports & navigation:** `viewport-3d`, `sheet-2d`, `fit-2d`, `zoom-extents`, `tool-orbit`, `tool-pan`, `tool-section-box`, `level-picker`, `units-picker`, `render-style`, `status-bar` (shows backend, fps, render tier, and `?bench=1` `p95 <ms> ms`).
- **Parametric authoring tools (complete house authoring without external scripts):** `tool-select`, `tool-wall`, `tool-slab`, `tool-door`, `tool-window`, `tool-roof`, `tool-stair`, `tool-column`, `tool-beam`, `tool-furniture`, `tool-space`, `tool-grid`, `tool-dimension`.
- **Direct modelling tools (T8.6/T8.7):** `tool-line`, `tool-rect`, `tool-circle`, `tool-arc`, `tool-pushpull`, `tool-move`, `tool-rotate`, `tool-scale`, `tool-offset`, `tool-followme`, `tool-tape`, `tool-eraser`, `tool-paint`, `make-component`, `measurements`, `inference-tip`, `scenes`.
- **Panels & collaboration:** `props-panel`, `prop-<key>`, `catalog-import`, `catalog-products`, `product-<catalog>:<sku>`, `assign-product`, `history`, `undo`, `redo`, `presence`, `issues`, `validate`, `violations`, `schedules-panel` (Arch room/opening/BOQ tables), `struct-panel` (utilization heatmap & reactions), `mep-panel` (flows/pressures/sizing), `visibility-panel` (discipline/level/kind toggles).

Direct modelling behaviour (T8.6/T8.7) stays identical (`data-camera`, `aria-pressed`, `infer`, `measurements`, keyboard shortcuts, `scenes`).

Core v2 Studio behaviour:
- **Unified 2D engine:** `sheet-2d` renders directly from `model.drawing2d(viewJson)` (`bim-draw` vector IR) with interactive selection/creation overlays layered above — 100% parity with exported SVG/PDF/DXF sheets (wall layer hatches, door swings, window sills/glass, stair break + `UP` arrow, columns/beams, room tags, grids, dimensions).
- **Auto-framing:** Loading or completing initial `?sync=` auto-fits both `viewport-3d` and `sheet-2d` (`fit-2d`); subsequent incremental edits/sync pushes never reframe the user's camera.
- **Persistent `bim-sync` v2 `Live` sessions:** Uses `SessionMode::Live` WebSocket — server pushes `OpsBroadcast` (no 1 s polling), broadcasts ephemeral `PresenceUpdate` cleared immediately when a peer disconnects (zero `OpLog` tombstones / stale avatars), and serves `CatalogManifest`/`CatalogBlob` so `catalog-products` auto-populates on connect.
- **Display units:** `units-picker` switches displayed lengths/areas between `mm`, `m`, and `ft-in` (defaulting to `Site.display_units`) while committing SI values.
- **Accessibility & responsiveness:** Light/dark (`prefers-color-scheme`), zero horizontal overflow at 390 px and 1440 px, zero serious/critical axe-core violations.
- **Trade overlays:** `struct-panel` can colour members by structural utilization; `mep-panel` displays solved pipe flows/pressures and flags high velocity/dp; `schedules-panel` lists `arch` rooms (with `SlabOpening`-subtracted net areas), glazing schedule, and BOQ.
