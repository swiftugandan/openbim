# Plugin boundary and standards packs (v3)

Frozen v3 contract (clean break to `"schema": 3`; no legacy v1/v2 shims).

## Rust traits (`crates/bim-plugin`)

```rust
pub trait TradeEngine: Send + Sync {
    fn name(&self) -> &str;                       // "arch" | "struct" | "mep" | …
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

Built-in metrics: `arch` → `total_area` = Σ `rooms[].area`; `struct` → `max_utilization` = max of `members[].utilization`, `lintels[].utilization`, `walls[].utilization`, and `foundations[].utilization`;
`mep` → `max_dp` = max |`segments[].dp`|; each is 0 when its list is empty.
`Registry::engine_names()` returns every registered engine name, sorted.

`EngineContext` gives read-only access to the document and memoized derived data (multi-material solids, lazy priority-trimmed wall layers, rooms with `SlabOpening` subtraction and exact host-wall opening intervals, analytical structural model, solved MEP network). Engines are pure projections: they never mutate the document. A `Registry` maps names to engines and rule sets; CLI, MCP, and WASM resolve through it only.

## WASM Component Model plugins

Rule sets may be WebAssembly components (target `wasm32-wasip2`) implementing this WIT world, loaded at run time by the host (wasmtime) with no filesystem or network capabilities:

```wit
package openbim:plugin@0.1.0;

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

`bim validate <dir> --standard path/to/plugin.wasm` runs such a component under WASI 0.2 with no preopened directories, env vars, or network, 512 MiB memory cap, and 10 s fuel budget. Traps/fuel exhaustion/OOM exit 3; invalid arguments or invalid component exit 2.

## Trade packages

A directory `<dir>/plugins/<package>/` holds `trade.json` (spec/schema.md, Extension kinds) and optional WebAssembly component `engine`. The directory name equals `package`, must not collide with built-in trades (`arch`, `struct`, `mep`) or shipped packs (`ibc`, `eurocode`, `uk-regs`, `accessibility`), kinds use the package namespace, and `abi` is `openbim:trade@0.1.0`.

```wit
package openbim:trade@0.1.0;

interface types {
  record entity { id: string, kind: string, props-json: string }
  record room { id: string, level: string, area: f64, boundary: list<f64> }
  record solid { id: string, volume: f64, min: list<f64>, max: list<f64> }
  record metric { key: string, value: f64 }
  record violation { rule: string, entity: string, message: string, measured: f64, limit: f64 }
  record output { json: string, metrics: list<metric>, violations: list<violation> }
}

world trade-engine {
  use types.{entity, room, solid, output};
  export name: func() -> string;
  export solve: func(entities: list<entity>, rooms: list<room>, solids: list<solid>) -> result<output, string>;
}
```

Same sandbox rules apply. `bim solve --trade <package> --json` prints `output.json`; `bim validate --standard <package> --json` emits `output.violations`; `metrics` feed `TradeEngine::metrics`.

## Declarative packs (`crates/standards/codes/packs/*.json`, or any path)

```json
{"pack": "uk-regs", "version": "2027", "rules": [
  {"id": "UK-K-headroom", "applies_to": "Stair", "check": "headroom_min", "limit": 2.0},
  {"id": "UK-K-guard", "applies_to": "Railing", "check": "guard_height_min", "limit": 0.9},
  {"id": "UK-L-wall-u", "applies_to": "Wall", "check": "u_value_max", "limit": 0.26},
  {"id": "UK-MEP-connected", "applies_to": "Port", "check": "mep_disconnected_port", "limit": 0}
]}
```

Packs are data, reloaded on every run (hot-swappable). `where` matches when every listed prop equals the entity's effective prop; `Violation.entity` is the entity's `_name`; for `blondel` the reported `limit` is the bound crossed. Unknown pack, malformed JSON, or unknown `check` exits 2.

Check vocabulary (closed set):

| `check` | Measured quantity | Violation when |
|---|---|---|
| `min_width` | `Space`: shorter side of room minimum-area bounding rectangle; `Opening`: effective `width` | measured < limit |
| `min_area` | `Space`: net room floor area (after `SlabOpening` subtraction) | measured < limit |
| `min_clear_height` | `Space`: floor-to-underside of slab/roof above | measured < limit |
| `riser_max` / `riser_min` | `Stair` / `StairFlight`: riser height `(top − base) / riser_count` | > / < limit |
| `tread_min` | `Stair` / `StairFlight`: `tread` | < limit |
| `stair_width_min` | `Stair` / `StairFlight`: clear `width` | < limit |
| `headroom_min` | `Stair` / `StairFlight`: minimum vertical clearance above pitch line of every tread nosing to any overlying `Slab` (minus `SlabOpening`), `Beam`, or `RoofPlane` | < limit |
| `guard_height_min` | `Railing`: `height` above attached stair pitch line or floor datum | < limit |
| `blondel` | `Stair` / `StairFlight`: `2·riser + tread`; `limit` is `[lo, hi]` | outside `[lo, hi]` |
| `egress_clear_area_min` | `Space` (e.g. `use: "bedroom"`): max clear opening area (`width × height`) of an exterior window whose host-wall interval overlaps the room's boundary edge | < limit |
| `egress_sill_max` | `Space` (e.g. `use: "bedroom"`): sill height of the qualifying egress window (matched by exact host-wall interval) above room floor | > limit |
| `daylight_ratio_min` | `Space`: total exterior window glazing area projected onto the room's shared host-wall boundary edges / net room floor area | < limit |
| `u_value_max` | `Wall` (external only): `U = 1 / (0.13 + Σ tᵢ/λᵢ + 0.04)` W/m²K using referenced `Material.conductivity` | > limit |
| `opening_u_value_max` | `Opening`: effective `u_value` prop from `Opening` or `Product` | > limit |
| `roof_u_value_max` | `Roof` / `RoofPlane`: effective `U` from `Material.conductivity` / thickness | > limit |
| `slope_max` | `Ramp`: `(top − base elevation) / length` | > limit |
| `egress_distance_max` | `Space`: longest shortest path inside the room polygon from any vertex to nearest bounding door midpoint | > limit |
| `utilization_max` | `Column` / `Beam` (and opening lintels): structural envelope `utilization` from `bim-struct` | > limit |
| `wall_bearing_max` | `Wall` (load-bearing): axial/slenderness utilization ratio from `bim-struct` `walls[]` | > limit |
| `foundation_bearing_max` | `Foundation`: soil bearing pressure utilization (`bearing_pressure_pa / allowable_pa`) from `bim-struct` `foundations[]` | > limit |
| `mep_disconnected_port` | `Port` (skipping `MepSystem`s with `medium == "electricity"`, which are checked via `circuit_voltage_drop_max`): `1.0` if unconnected to any `Segment` in its `MepSystem`, else `0.0` | > limit |
| `mep_continuity_max` | `MepSystem` (skipping `medium == "electricity"`): absolute solved flow continuity residual from `bim-mep` | > limit |
| `mep_velocity_max` | `Segment`: solved fluid/air speed `|velocity|` (m/s) | > limit |
| `mep_pressure_min` | `Port` (`kind: "sink"` on hydronic/air systems): solved gauge/operating pressure (Pa) | < limit |
| `circuit_voltage_drop_max` | `Circuit`: solved `voltage_drop_pct` (%) | > limit |

Shipped packs:
- **`ibc`:** corridor ≥ 1.118 m, door ≥ 0.813 m, stair width ≥ 0.914 m, riser ≤ 0.1778 m, tread ≥ 0.2794 m, headroom ≥ 2.032 m, guard ≥ 0.914 m, bedroom egress area ≥ 0.53 m² & sill ≤ 1.118 m, ceiling height ≥ 2.134 m, member utilization ≤ 1.0, wall/foundation bearing ≤ 1.0, disconnected MEP ports = 0, continuity residual ≤ 1e-4, circuit voltage drop ≤ 5.0%.
- **`eurocode`:** blondel `[0.60, 0.65]`, external wall U ≤ 0.35 W/m²K, roof U ≤ 0.20 W/m²K, opening U ≤ 1.4 W/m²K, member utilization ≤ 1.0, wall/foundation bearing ≤ 1.0, disconnected MEP ports = 0, continuity residual ≤ 1e-4, circuit voltage drop ≤ 4.0%.
- **`uk-regs` (Parts B/K/L/M/G/P):** stair width ≥ 0.85 m, riser ≤ 0.22 m, tread ≥ 0.22 m, headroom ≥ 2.0 m, guard ≥ 0.90 m, bedroom egress area ≥ 0.33 m² & sill ≤ 1.10 m, daylight ratio ≥ 0.05 (exact per-room wall-segment attribution), external wall U ≤ 0.26 W/m²K, roof U ≤ 0.16 W/m²K, opening U ≤ 1.4 W/m²K, accessible door ≥ 0.85 m, corridor ≥ 1.20 m, ramp slope ≤ 1:12, wall/foundation bearing ≤ 1.0, disconnected MEP ports = 0, continuity residual ≤ 1e-4, circuit voltage drop ≤ 3.0%.
- **`accessibility`:** door ≥ 0.85 m, corridor ≥ 1.50 m, ramp slope ≤ 1:12, stair width ≥ 1.0 m.
