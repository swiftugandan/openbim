# Plugin boundary and standards packs

Canonical contract (`"schema": 4`).

## Rust traits (`crates/bim-plugin`)

```rust
pub trait TradeEngine: Send + Sync {
    fn name(&self) -> &str;                       // "arch" | "struct" | "mep" | "energy" | "carbon" | "cost_schedule" | …
    fn solve(&self, ctx: &EngineContext) -> Result<serde_json::Value, EngineError>;
    fn metrics(&self, result: &serde_json::Value) -> Vec<Metric> { Vec::new() }
}
pub trait StandardRuleSet: Send + Sync {
    fn id(&self) -> &str;                         // "ibc" | "eurocode" | "uk-regs" | "accessibility" | …
    fn check(&self, ctx: &EngineContext) -> Vec<Violation>;
}
pub struct Metric { pub key: String, pub value: f64 }
pub struct Violation { pub rule: String, pub entity: String, pub message: String, pub measured: f64, pub limit: f64 }
```

Built-in metrics:
- `arch` → `total_area` = Σ `rooms[].area`
- `struct` → `max_utilization` = max of `members[].utilization`, `slabs[].utilization`, `punching_shear[].utilization`, `shear_walls[].utilization`, `lintels[].utilization`, `walls[].utilization`, and `foundations[].utilization`
- `mep` → `max_dp` = max |`segments[].dp`|
- `energy` → `heating_kwh_m2`
- `carbon` → `kgco2e_per_m2`
- `cost_schedule` → `total_cost`, `duration_days`
Each metric is `0` when its source list is empty. `Registry::engine_names()` returns every registered engine name, sorted.

`EngineContext` gives read-only access to the document and memoized derived data (multi-material solids, lazy priority-trimmed wall layers, `HostInterfaceGraph`, `GeometryDiagnostic`s, rooms with `SlabOpening`/auto-void subtraction and exact host-wall opening intervals, analytical structural model with slab FEM, solved MEP network and panelboards, phase/option masks, and active `ModelLink`s). Engines are pure projections: they never mutate the document. A `Registry` maps names to engines and rule sets; CLI, MCP, and WASM resolve through it only.

## WASM Component Model plugins

Plugins are WebAssembly components (target `wasm32-wasip2`) loaded at run time by the host (wasmtime) with no filesystem, environment, or network capabilities, 512 MiB memory cap, and 10 s fuel budget. Traps/fuel exhaustion/OOM exit 3; invalid arguments, failed signature verification, incompatible semver ABI, or invalid component exit 2.

### `openbim:plugin@1.0.0` (`rule-set` world)

```wit
package openbim:plugin@1.0.0;

interface types {
  record entity { id: string, kind: string, props-json: string }
  record violation { rule: string, entity: string, message: string, measured: f64, limit: f64 }
}

world rule-set {
  use types.{entity, violation};
  export id: func() -> string;
  export check: func(entities: list<entity>) -> list<violation>;
}
```

### `openbim:trade@1.0.0` (`trade-engine`, `geometry-provider`, and `generator` worlds)

```wit
package openbim:trade@1.0.0;

interface types {
  record entity { id: string, kind: string, props-json: string }
  record room { id: string, level: string, area: f64, boundary: list<f64> }
  record solid { id: string, volume: f64, min: list<f64>, max: list<f64> }
  record mesh-data { positions: list<f32>, normals: list<f32>, indices: list<u32>, material-ids: list<u32> }
  record metric { key: string, value: f64 }
  record violation { rule: string, entity: string, message: string, measured: f64, limit: f64 }
  record output { json: string, metrics: list<metric>, violations: list<violation> }
}

world trade-engine {
  use types.{entity, room, solid, output};
  export name: func() -> string;
  export solve: func(entities: list<entity>, rooms: list<room>, solids: list<solid>) -> result<output, string>;
}

world geometry-provider {
  use types.{entity, mesh-data};
  export build-mesh: func(entity: entity) -> result<mesh-data, string>;
  export draw2d: func(entity: entity, view-kind: string) -> result<string, string>; // typed bim-draw vector IR JSON (WIT identifiers disallow segments starting with digits)
}

world generator {
  use types.{entity};
  export generate: func(entities: list<entity>, params-json: string) -> result<string, string>; // JSON ops batch
}
```

- **`geometry-provider`** lets third-party trade packages supply custom parametric 3D multi-material meshes and custom 2D drafting/symbology (`bim-draw` IR JSON) for their extension kinds.
- **`generator`** lets plugins propose atomic `Op` batches (never bypassing `bim-schema` strict validation).

## Trade packages, signing & semver ABI

A directory `<dir>/plugins/<package>/` holds `trade.json` (spec/schema.md, Extension kinds) and optional WebAssembly component `engine`. The directory name equals `package`, must not collide with built-in trades (`arch`, `struct`, `mep`, `energy`, `carbon`, `cost_schedule`) or shipped packs (`ibc`, `eurocode`, `uk-regs`, `accessibility`), and kinds use the package namespace.

- **Semver ABI checks:** `abi` specifies a semver range (e.g. `"openbim:trade@^1.0"`). Incompatible major/minor ranges exit 2 with a clear diagnostic.
- **Ed25519 manifest signing:** Optional (required when host policy enforces signed plugins) `public_key` and `signature` fields in `trade.json` sign the canonical manifest bytes and SHA-256 digest of the `.wasm` component using Ed25519. Tampered manifests or binaries fail verification (exit 2).
- `bim solve --trade <package> --json` prints `output.json`; `bim validate --standard <package> --json` emits `output.violations`; `metrics` feed `TradeEngine::metrics`.

## Declarative packs (`crates/standards/codes/packs/*.json`, or any path)

```json
{"pack": "uk-regs", "version": "2027", "rules": [
  {"id": "UK-K-headroom", "applies_to": "Stair", "check": "headroom_min", "limit": 2.0},
  {"id": "UK-K-guard", "applies_to": "Railing", "check": "guard_height_min", "limit": 0.9},
  {"id": "UK-L-wall-u", "applies_to": "Wall", "check": "u_value_max", "limit": 0.26},
  {"id": "UK-H-drain-slope", "applies_to": "Segment", "where": {"service": "drainage"}, "check": "drainage_slope_min", "limit": 0.0125},
  {"id": "UK-MEP-connected", "applies_to": "Port", "check": "mep_disconnected_port", "limit": 0}
]}
```

Packs are data, reloaded on every run (hot-swappable). `where` matches when every listed prop equals the entity's effective prop; `Violation.entity` is the entity's `_name`; for `blondel` the reported `limit` is the bound crossed. Unknown pack, malformed JSON, or unknown `check` exits 2.

Check vocabulary (closed set):

| `check` | Measured quantity | Violation when |
|---|---|---|
| `min_width` | `Space`: shorter side of room minimum-area bounding rectangle; `Opening`: effective `width` | measured < limit |
| `min_area` | `Space`: net room floor area (after `SlabOpening`/auto-void subtraction) | measured < limit |
| `min_clear_height` | `Space`: floor-to-underside of slab/roof above | measured < limit |
| `riser_max` / `riser_min` | `Stair` / `StairFlight`: riser height `(top − base) / riser_count` | > / < limit |
| `tread_min` | `Stair` / `StairFlight`: `tread` | < limit |
| `stair_width_min` | `Stair` / `StairFlight`: clear `width` | < limit |
| `headroom_min` | `Stair` / `StairFlight`: minimum vertical clearance above pitch line of every tread nosing to any overlying `Slab` (minus voids), `Beam`, or `RoofPlane` | < limit |
| `guard_height_min` | `Railing`: `height` above attached stair pitch line or floor datum | < limit |
| `blondel` | `Stair` / `StairFlight`: `2·riser + tread`; `limit` is `[lo, hi]` | outside `[lo, hi]` |
| `egress_clear_area_min` | `Space`: max clear opening area (`width × height`) of an exterior window whose host-wall interval overlaps the room's boundary edge | < limit |
| `egress_sill_max` | `Space`: sill height of the qualifying egress window above room floor | > limit |
| `daylight_ratio_min` | `Space`: total exterior window glazing area projected onto the room's shared host-wall boundary edges / net room floor area | < limit |
| `u_value_max` | `Wall` (external only): `U = 1 / (0.13 + Σ tᵢ/λᵢ + 0.04)` W/m²K using referenced `Material.conductivity` | > limit |
| `opening_u_value_max` | `Opening`: effective `u_value` prop from `Opening` or `Product` | > limit |
| `roof_u_value_max` | `Roof` / `RoofPlane`: effective `U` from `Material.conductivity` / thickness | > limit |
| `slope_max` | `Ramp`: `(top − base elevation) / length` | > limit |
| `egress_distance_max` | `Space`: longest shortest path inside the single room polygon from any vertex to nearest bounding door midpoint | > limit |
| `navigable_egress_max` | `Space`: shortest **multi-room navigable graph** travel distance across bounding doors, corridors, landings, and stairs to an exterior exit door | > limit |
| `turning_circle_min` | `Space` (e.g. `bathroom`/`corridor`): maximum inscribed unobstructed horizontal circle diameter inside the net room polygon (excluding fixed furniture footprints) | < limit |
| `fire_compartment_integrity` | `Space` / `Wall`: continuity of `fire_rating` across bounding walls, slabs, doors, and unsealed penetrations recorded in `HostInterfaceGraph` | `0.0` (breach) < `1.0` |
| `utilization_max` | `Column` / `Beam` (and opening lintels): structural envelope `utilization` from `bim-struct` | > limit |
| `punching_shear_max` | `Slab` / `Column`: slab–column punching shear utilization ratio from `bim-struct` `punching_shear[]` | > limit |
| `wall_bearing_max` | `Wall` (load-bearing): axial/slenderness utilization ratio from `bim-struct` `walls[]` | > limit |
| `foundation_bearing_max` | `Foundation`: soil bearing pressure utilization (`bearing_pressure_pa / allowable_pa`) from `bim-struct` `foundations[]` | > limit |
| `mep_disconnected_port` | `Port` (skipping `medium == "electricity"`): `1.0` if unconnected to any `Segment` in its `MepSystem`, else `0.0` | > limit |
| `mep_continuity_max` | `MepSystem` (skipping `medium == "electricity"`): absolute solved flow continuity residual from `bim-mep` | > limit |
| `mep_velocity_max` | `Segment`: solved fluid/air speed `|velocity|` (m/s) | > limit |
| `mep_pressure_min` | `Port` (`kind: "sink"` on hydronic/air systems): solved gauge/operating pressure (Pa) | < limit |
| `drainage_slope_min` | `Segment` (`service == "drainage"`): actual downward fall slope from polyline/invert elevations | < limit |
| `circuit_voltage_drop_max` | `Circuit`: solved `voltage_drop_pct` (%) | > limit |
| `embodied_carbon_max` | `Site` (project-wide): building A1–A3 `kgco2e_per_m2` from `carbon` engine | > limit |
| `heating_demand_max` | `Site` (project-wide): annual `heating_kwh_m2` from `energy` engine | > limit |

Shipped packs:
- **`ibc`:** corridor ≥ 1.118 m, door ≥ 0.813 m, stair width ≥ 0.914 m, riser ≤ 0.1778 m, tread ≥ 0.2794 m, headroom ≥ 2.032 m, guard ≥ 0.914 m, bedroom egress area ≥ 0.53 m² & sill ≤ 1.118 m, ceiling height ≥ 2.134 m, navigable egress ≤ 61.0 m, member/punching-shear/wall/foundation utilization ≤ 1.0, drainage slope ≥ 0.0125, disconnected MEP ports = 0, continuity residual ≤ 1e-4, circuit voltage drop ≤ 5.0%.
- **`eurocode`:** blondel `[0.60, 0.65]`, external wall U ≤ 0.35 W/m²K, roof U ≤ 0.20 W/m²K, opening U ≤ 1.4 W/m²K, member/punching-shear/wall/foundation utilization ≤ 1.0, disconnected MEP ports = 0, continuity residual ≤ 1e-4, circuit voltage drop ≤ 4.0%.
- **`uk-regs` (Parts B/K/L/M/G/H/P):** stair width ≥ 0.85 m, riser ≤ 0.22 m, tread ≥ 0.22 m, headroom ≥ 2.0 m, guard ≥ 0.90 m, bedroom egress area ≥ 0.33 m² & sill ≤ 1.10 m, navigable egress ≤ 45.0 m, fire compartment integrity, daylight ratio ≥ 0.05, external wall U ≤ 0.26 W/m²K, roof U ≤ 0.16 W/m²K, opening U ≤ 1.4 W/m²K, accessible door ≥ 0.85 m, corridor ≥ 1.20 m, ramp slope ≤ 1:12, drainage slope ≥ 0.0125, wall/foundation/punching-shear bearing ≤ 1.0, disconnected MEP ports = 0, continuity residual ≤ 1e-4, circuit voltage drop ≤ 3.0%.
- **`accessibility`:** door ≥ 0.85 m, corridor ≥ 1.50 m, ramp slope ≤ 1:12, stair width ≥ 1.0 m, turning circle ≥ 1.50 m.
