//! `bim-mep`: the MEP trade engine ([`MepEngine`], trade `mep`) — pipe and duct network
//! hydraulics.
//!
//! Every `MepSystem` (spec/schema.md) is a directed graph: its `Port`s are the nodes and the
//! `Segment`s between them the links. Sources hold their fixed `pressure`; sinks draw their `flow`
//! (non-source ports' `flow` is a demand, default 0). Each segment loses
//! `dp = (f·L/D + minor_k)·ρ·v²/2` (Darcy-Weisbach plus minor losses), signed with the flow, where
//! `L` is the distance between its ports' `x y z`, `D` the diameter (round) or the hydraulic
//! diameter `2wh/(w+h)` (rect, area `w·h`) and `f` is `64/Re` below Re 2000 and Colebrook-White
//! above ([`hydraulics`]). Each system is solved on its own ([`solver`]): by default with the
//! global gradient algorithm ([`Method::Newton`]), or with Hardy-Cross loop corrections
//! ([`Method::HardyCross`], `bim solve --method hardy-cross`). Elevation head is not modelled.
//!
//! The result is the `bim solve --trade mep --json` document of spec/cli.md:
//! `{"segments":[{"id","service","flow","velocity","dp","reynolds","friction_factor","size","length","slope","invert_ok"}],
//! "ports":[{"id","pressure"}],"continuity_residual":r,
//! "circuits":[{"id","current","voltage_drop","voltage_drop_pct"}],
//! "panelboards":[{"id","voltage","connected_watts","demand_watts","demand_amps","max_amps","breaker_amps","utilization"}]}`,
//! segments, ports, circuits and panelboards by name. `flow` is + from `from` to `to`,
//! `dp` = p(from) − p(to), `velocity` = |flow|/area, `ports[].pressure` the gauge static pressure
//! (a source reports its fixed value), and `continuity_residual` the largest |inflow − outflow − demand|
//! over the non-source ports. At zero flow a segment reports Re 0, friction factor 0 and dp 0.
//! `size` is the recommended nominal size ([`recommend_size`]). `fittings` names are looked up in
//! [`hydraulics::FITTING_K_TABLE`] and added to `minor_k` plus automatic waypoint bend elbows.
//!
//! **Circuits** ([`circuits`]) are independent of the hydraulics: `current = Σ load_watts /
//! voltage`, `voltage_drop = current · 2 · resistivity · length / conductor_area` and
//! `voltage_drop_pct = 100 · voltage_drop / voltage`. A Port that only a Circuit refers to (as its
//! `panel` or one of its `loads`) and no Segment uses is not part of a hydraulic network: it is
//! neither validated nor reported. A `MepSystem` without Segments has nothing to solve (its ports
//! report their fixed pressure, else 0, and its demands count in `continuity_residual`).
//!
//! Invalid input is [`EngineError::Input`] (exit 2): a missing or wrong-kind `system`/`from`/`to`
//! Ref, a segment between two systems or from a port to itself, an unknown `medium`, `kind` or
//! `shape`, a non-positive or missing density, viscosity, diameter, width or height, a negative or
//! missing roughness, a negative minor_k, a source without `pressure`, a segment with no
//! resistance at all (zero length and no minor loss), a connected part of a network without a
//! source, or a Circuit whose `panel` or a load is not a Port, whose `loads` and `load_watts` are
//! not lists of the same length, whose `voltage` or `conductor_area` is not positive or whose
//! `resistivity` or `length` is negative or missing. A network whose iteration does not converge
//! is [`EngineError::Failed`] (exit 1); in particular one whose solution would put a segment
//! exactly at Re 2000, where the friction law jumps, fails naming the segments that keep
//! switching regime. A Port with no `system` that no segment uses is not part of any network and
//! not reported.

pub mod circuits;
pub mod hydraulics;
pub mod route;
pub mod solver;

use std::collections::{HashMap, HashSet};

use bim_doc::{Entity, EntityId, Value};
use bim_plugin::{EngineContext, EngineError, TradeEngine};
use serde_json::{json, Map, Value as Json};

pub use hydraulics::{Fluid, Pipe, PipeState};
pub use solver::{Method, Network, Node, Solution, SolveError};

/// The `mep` trade engine.
#[derive(Debug, Clone, Copy, Default)]
pub struct MepEngine {
    method: Method,
}

impl MepEngine {
    /// The engine with the default (Newton / global gradient) network solver.
    pub fn new() -> Self {
        MepEngine { method: Method::Newton }
    }

    /// The engine with network solver `method`.
    pub fn with_method(method: Method) -> Self {
        MepEngine { method }
    }

    /// The network solver this engine uses.
    pub fn method(&self) -> Method {
        self.method
    }
}

impl Method {
    /// The method named `name` on the command line: `newton` or `hardy-cross`.
    pub fn parse(name: &str) -> Option<Method> {
        match name {
            "newton" => Some(Method::Newton),
            "hardy-cross" => Some(Method::HardyCross),
            _ => None,
        }
    }
}

impl TradeEngine for MepEngine {
    fn name(&self) -> &str {
        "mep"
    }

    fn solve(&self, ctx: &EngineContext<'_>) -> Result<Json, EngineError> {
        solve_document(ctx, self.method)
    }

    fn metrics(&self, result: &Json) -> Vec<bim_plugin::Metric> {
        let max_dp = result
            .get("segments")
            .and_then(Json::as_array)
            .and_then(|segments| {
                segments.iter().filter_map(|s| s.get("dp").and_then(Json::as_f64).map(f64::abs)).reduce(f64::max)
            })
            .unwrap_or(0.0);
        vec![bim_plugin::Metric { key: "max_dp".to_string(), value: max_dp }]
    }
}

/// The medium of a system, for the sizing limits and hydraulic dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Medium {
    Water,
    Air,
    /// Electrical distribution (`service: "electrical"`): skipped by hydraulic Darcy-Weisbach
    /// solving; circuits are solved via voltage drop while conduit/tray segments remain in 3D
    /// geometry, clash detection, BOQ, and routing.
    Electricity,
}

/// A segment's cross-section.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Round { diameter: f64 },
    Rect { width: f64, height: f64 },
}

impl Shape {
    /// Flow area and hydraulic diameter.
    pub fn area_dh(self) -> (f64, f64) {
        match self {
            Shape::Round { diameter } => (std::f64::consts::PI * diameter * diameter / 4.0, diameter),
            Shape::Rect { width, height } => (width * height, 2.0 * width * height / (width + height)),
        }
    }
}

/// Nominal round sizes (DN, inside diameter in mm).
pub const DN: [u32; 14] = [15, 20, 25, 32, 40, 50, 65, 80, 100, 125, 150, 200, 250, 300];

/// The recommended nominal size for a segment of `shape` carrying `flow` (spec/cli.md `size`):
/// round, `DN<n>` with the smallest DN keeping velocity ≤ 2.0 m/s (water) / 6.0 m/s (air) and the
/// Darcy-Weisbach friction gradient `f/D·ρv²/2` (Colebrook/64-Re at the segment's roughness)
/// ≤ 400 Pa/m (water) / 1.5 Pa/m (air), else the largest DN; rect, `<w>x<h>` in mm keeping the
/// authored height, the width the smallest multiple of 50 mm meeting the same limits.
/// For [`Medium::Electricity`], hydraulic limits do not apply and the closest nominal conduit/tray
/// size is returned.
pub fn recommend_size(shape: Shape, flow: f64, roughness: f64, fluid: &Fluid, medium: Medium) -> String {
    let (v_max, g_max) = match medium {
        Medium::Water => (2.0, 400.0),
        Medium::Air => (6.0, 1.5),
        Medium::Electricity => {
            return match shape {
                Shape::Round { diameter } => {
                    let mm_d = diameter * 1000.0;
                    let dn = DN.iter().copied().find(|&dn| f64::from(dn) + 1e-6 >= mm_d).unwrap_or(DN[DN.len() - 1]);
                    format!("DN{dn}")
                }
                Shape::Rect { width, height } => format!("{}x{}", mm(width), mm(height)),
            };
        }
    };
    let fits = |s: Shape| {
        let (area, dh) = s.area_dh();
        let v = flow.abs() / area;
        let re = fluid.density * v * dh / fluid.viscosity;
        let (f, _) = hydraulics::friction_factor(re, roughness / dh);
        v <= v_max && f / dh * fluid.density * v * v / 2.0 <= g_max
    };
    match shape {
        Shape::Round { .. } => {
            let dn = DN
                .iter()
                .copied()
                .find(|&dn| fits(Shape::Round { diameter: f64::from(dn) / 1000.0 }))
                .unwrap_or(DN[DN.len() - 1]);
            format!("DN{dn}")
        }
        Shape::Rect { height, .. } => {
            // Velocity and gradient fall as the width grows; bound the search at 100 m.
            let k = (1..=2000u32).find(|&k| fits(Shape::Rect { width: f64::from(k) * 0.05, height })).unwrap_or(2000);
            format!("{}x{}", k * 50, mm(height))
        }
    }
}

/// `metres` in millimetres, as an integer when it is one (to 1e-6 mm).
fn mm(metres: f64) -> String {
    let x = metres * 1000.0;
    if (x - x.round()).abs() < 1e-6 {
        format!("{}", x.round() as i64)
    } else {
        format!("{x}")
    }
}

/// A finite number as JSON, else null.
fn num(x: f64) -> Json {
    serde_json::Number::from_f64(x).map_or(Json::Null, Json::Number)
}

fn input(msg: String) -> EngineError {
    EngineError::Input(msg)
}

/// The numeric prop `key` of `e`: `Ok(None)` if absent, an error if present but not a finite number.
fn opt_num(name: &str, e: &Entity, key: &str) -> Result<Option<f64>, EngineError> {
    match e.props.get(key) {
        None => Ok(None),
        Some(Value::Num(x)) if x.is_finite() => Ok(Some(*x)),
        Some(_) => Err(input(format!("{} `{name}`: `{key}` must be a finite number", e.kind))),
    }
}

fn req_num(name: &str, e: &Entity, key: &str) -> Result<f64, EngineError> {
    opt_num(name, e, key)?.ok_or_else(|| input(format!("{} `{name}`: `{key}` is required", e.kind)))
}

fn positive(name: &str, e: &Entity, key: &str) -> Result<f64, EngineError> {
    let x = req_num(name, e, key)?;
    if x > 0.0 {
        Ok(x)
    } else {
        Err(input(format!("{} `{name}`: `{key}` must be positive, got {x}", e.kind)))
    }
}

/// Like [`req_num`], but zero is allowed.
fn non_negative(name: &str, e: &Entity, key: &str) -> Result<f64, EngineError> {
    let x = req_num(name, e, key)?;
    if x >= 0.0 {
        Ok(x)
    } else {
        Err(input(format!("{} `{name}`: `{key}` must not be negative, got {x}", e.kind)))
    }
}

fn text<'e>(name: &str, e: &'e Entity, key: &str) -> Result<&'e str, EngineError> {
    match e.props.get(key) {
        Some(Value::Text(s)) => Ok(s),
        None => Err(input(format!("{} `{name}`: `{key}` is required", e.kind))),
        Some(_) => Err(input(format!("{} `{name}`: `{key}` must be text", e.kind))),
    }
}

/// The target of the Ref prop `key` of `e`, which must be a live entity of kind `kind`.
fn reference(ctx: &EngineContext<'_>, name: &str, e: &Entity, key: &str, kind: &str) -> Result<EntityId, EngineError> {
    match e.props.get(key) {
        Some(Value::Ref(id)) => match ctx.document().get(*id) {
            Some(t) if t.kind == kind => Ok(*id),
            Some(t) => Err(input(format!("{} `{name}`: `{key}` refers to {} `{}`, not a {kind}", e.kind, t.kind, ctx.name(*id)))),
            None => Err(input(format!("{} `{name}`: `{key}` refers to missing entity `{}`", e.kind, ctx.name(*id)))),
        },
        None => Err(input(format!("{} `{name}`: `{key}` is required", e.kind))),
        Some(_) => Err(input(format!("{} `{name}`: `{key}` must be a Ref to a {kind}", e.kind))),
    }
}

/// The Refs in the List prop `key` of `e`, each of which must be a live entity of kind `kind`.
fn reference_list(ctx: &EngineContext<'_>, name: &str, e: &Entity, key: &str, kind: &str) -> Result<Vec<EntityId>, EngineError> {
    let Some(Value::List(items)) = e.props.get(key) else {
        return Err(input(format!("{} `{name}`: `{key}` must be a list of Refs to {kind}s", e.kind)));
    };
    items
        .iter()
        .map(|item| match item {
            Value::Ref(id) => match ctx.document().get(*id) {
                Some(t) if t.kind == kind => Ok(*id),
                Some(t) => Err(input(format!("{} `{name}`: `{key}` holds {} `{}`, not a {kind}", e.kind, t.kind, ctx.name(*id)))),
                None => Err(input(format!("{} `{name}`: `{key}` holds missing entity `{}`", e.kind, ctx.name(*id)))),
            },
            _ => Err(input(format!("{} `{name}`: `{key}` must be a list of Refs to {kind}s", e.kind))),
        })
        .collect()
}

/// The finite numbers in the List prop `key` of `e`.
fn number_list(name: &str, e: &Entity, key: &str) -> Result<Vec<f64>, EngineError> {
    let Some(Value::List(items)) = e.props.get(key) else {
        return Err(input(format!("{} `{name}`: `{key}` must be a list of numbers", e.kind)));
    };
    items
        .iter()
        .map(|item| match item {
            Value::Num(x) if x.is_finite() => Ok(*x),
            _ => Err(input(format!("{} `{name}`: `{key}` must be a list of finite numbers", e.kind))),
        })
        .collect()
}

/// Every Port that a Circuit refers to as its `panel` or among its `loads` (whatever else is wrong
/// with the circuit is reported when it is solved).
fn circuit_ports(ents: &[(String, &Entity)]) -> HashSet<EntityId> {
    let mut ports = HashSet::new();
    for (_, e) in ents.iter().filter(|(_, e)| e.kind == "Circuit") {
        if let Some(Value::Ref(id)) = e.props.get("panel") {
            ports.insert(*id);
        }
        if let Some(Value::List(loads)) = e.props.get("loads") {
            ports.extend(loads.iter().filter_map(|v| if let Value::Ref(id) = v { Some(*id) } else { None }));
        }
    }
    ports
}

/// A solved hydraulic/air segment.
#[derive(Debug, Clone, PartialEq)]
pub struct SolvedSegment {
    pub id: String,
    pub service: Option<String>,
    pub flow: f64,
    pub velocity: f64,
    pub dp: f64,
    pub reynolds: f64,
    pub friction_factor: f64,
    pub size: String,
    pub length: f64,
    /// Actual gravity fall slope (drop / horizontal run) for drainage segments, or `None`.
    pub slope: Option<f64>,
    /// True for non-drainage segments, or when drainage slope/inverts meet the required fall without backfall.
    pub invert_ok: bool,
}

/// A solved hydraulic/air port.
#[derive(Debug, Clone, PartialEq)]
pub struct SolvedPort {
    pub id: String,
    pub pressure: f64,
}

/// A solved electrical circuit.
#[derive(Debug, Clone, PartialEq)]
pub struct SolvedCircuit {
    pub id: String,
    pub current: f64,
    pub voltage_drop: f64,
    pub voltage_drop_pct: f64,
}

/// A solved electrical panelboard load schedule.
#[derive(Debug, Clone, PartialEq)]
pub struct SolvedPanelboard {
    pub id: String,
    pub voltage: f64,
    pub connected_watts: f64,
    pub demand_watts: f64,
    pub demand_amps: f64,
    pub max_amps: f64,
    pub breaker_amps: u32,
    pub utilization: f64,
}

/// Complete typed result of solving a document's MEP networks, circuits, and panelboards.
#[derive(Debug, Clone, PartialEq)]
pub struct MepSolution {
    pub segments: Vec<SolvedSegment>,
    pub ports: Vec<SolvedPort>,
    pub continuity_residual: f64,
    /// Per-system (keyed by `MepSystem` `_name`) max absolute continuity residual over non-source
    /// ports, covering non-electricity systems only.
    pub system_continuity_residuals: HashMap<String, f64>,
    pub circuits: Vec<SolvedCircuit>,
    pub panelboards: Vec<SolvedPanelboard>,
}

fn solve_one_circuit(ctx: &EngineContext<'_>, name: &str, e: &Entity) -> Result<SolvedCircuit, EngineError> {
    reference(ctx, name, e, "panel", "Panelboard")?;
    let loads = reference_list(ctx, name, e, "loads", "Port")?;
    let watts = number_list(name, e, "load_watts")?;
    if watts.len() != loads.len() {
        return Err(input(format!(
            "Circuit `{name}`: `load_watts` has {} entries but `loads` has {}",
            watts.len(),
            loads.len()
        )));
    }
    let voltage = positive(name, e, "voltage")?;
    let area = positive(name, e, "conductor_area")?;
    let resistivity = non_negative(name, e, "resistivity")?;
    let length = non_negative(name, e, "length")?;
    let r = circuits::circuit(&watts, voltage, area, resistivity, length);
    Ok(SolvedCircuit {
        id: name.to_string(),
        current: r.current,
        voltage_drop: r.voltage_drop,
        voltage_drop_pct: r.voltage_drop_pct,
    })
}

/// The solved `circuits` array: every `Circuit`, by name.
fn solve_circuits(ctx: &EngineContext<'_>, ents: &[(String, &Entity)]) -> Result<Vec<SolvedCircuit>, EngineError> {
    let mut out = Vec::new();
    for (name, e) in ents.iter().filter(|(_, e)| e.kind == "Circuit") {
        out.push(solve_one_circuit(ctx, name, e)?);
    }
    Ok(out)
}

/// Solves every valid `Circuit` independently, skipping malformed circuits so code checks can
/// still report voltage-drop violations even when another circuit or hydraulic system is broken.
pub fn solve_circuits_best_effort(ctx: &EngineContext<'_>) -> Vec<SolvedCircuit> {
    let ents = ctx.entities();
    ents.iter()
        .filter(|(_, e)| e.kind == "Circuit")
        .filter_map(|(name, e)| solve_one_circuit(ctx, name, e).ok())
        .collect()
}

/// Groups `Circuit` loads by `Circuit.panel` and evaluates each `Panelboard` load schedule.
/// Missing `voltage`/`max_amps` fall back cleanly to preserve compatibility with minimal fixtures
/// (when present, invalid values are rejected in strict mode).
fn solve_panelboards(
    ents: &[(String, &Entity)],
    strict: bool,
) -> Result<Vec<SolvedPanelboard>, EngineError> {
    let mut connected: HashMap<EntityId, f64> = HashMap::new();
    let mut first_voltage: HashMap<EntityId, f64> = HashMap::new();

    for (_, e) in ents.iter().filter(|(_, e)| e.kind == "Circuit") {
        let Some(Value::Ref(panel_id)) = e.props.get("panel") else { continue };
        let watts: f64 = match e.props.get("load_watts") {
            Some(Value::List(items)) => items
                .iter()
                .filter_map(|v| match v {
                    Value::Num(x) if x.is_finite() => Some(*x),
                    _ => None,
                })
                .sum(),
            _ => 0.0,
        };
        *connected.entry(*panel_id).or_insert(0.0) += watts;
        if let Some(Value::Num(v)) = e.props.get("voltage") {
            if v.is_finite() && *v > 0.0 {
                first_voltage.entry(*panel_id).or_insert(*v);
            }
        }
    }

    let mut out = Vec::new();
    for (name, e) in ents.iter().filter(|(_, e)| e.kind == "Panelboard") {
        let parsed = (|| -> Result<SolvedPanelboard, EngineError> {
            let voltage = match opt_num(name, e, "voltage")? {
                Some(v) if v > 0.0 => v,
                Some(v) => {
                    return Err(input(format!(
                        "Panelboard `{name}`: `voltage` must be positive, got {v}"
                    )))
                }
                None => first_voltage.get(&e.id).copied().unwrap_or(230.0),
            };
            let max_amps = match opt_num(name, e, "max_amps")? {
                Some(a) if a > 0.0 => a,
                Some(a) => {
                    return Err(input(format!(
                        "Panelboard `{name}`: `max_amps` must be positive, got {a}"
                    )))
                }
                None => 100.0,
            };
            let demand_factor = match opt_num(name, e, "demand_factor")? {
                Some(df) if (0.0..=1.0).contains(&df) => df,
                Some(df) => {
                    return Err(input(format!(
                        "Panelboard `{name}`: `demand_factor` must be in [0, 1], got {df}"
                    )))
                }
                None => circuits::DEFAULT_DEMAND_FACTOR,
            };
            let phases: u8 = match opt_num(name, e, "phases")? {
                Some(p) if (p - 1.0).abs() < 1e-9 => 1,
                Some(p) if (p - 3.0).abs() < 1e-9 => 3,
                Some(p) => {
                    return Err(input(format!(
                        "Panelboard `{name}`: `phases` must be 1 or 3, got {p}"
                    )))
                }
                None => 1,
            };
            if let Some(cb) = opt_num(name, e, "circuit_breaker_amps")? {
                if cb <= 0.0 {
                    return Err(input(format!(
                        "Panelboard `{name}`: `circuit_breaker_amps` must be positive, got {cb}"
                    )));
                }
            }
            let connected_watts = connected.get(&e.id).copied().unwrap_or(0.0);
            let res = circuits::panelboard(connected_watts, voltage, max_amps, demand_factor, phases);
            Ok(SolvedPanelboard {
                id: name.clone(),
                voltage,
                connected_watts: res.connected_watts,
                demand_watts: res.demand_watts,
                demand_amps: res.demand_amps,
                max_amps,
                breaker_amps: res.breaker_amps,
                utilization: res.utilization,
            })
        })();
        match parsed {
            Ok(pb) => out.push(pb),
            Err(err) if strict => return Err(err),
            Err(_) => {}
        }
    }
    Ok(out)
}

/// Standard 90° elbow minor-loss coefficient (matches WNTR / Ashrae / Crane TP-410).
pub const K_ELBOW_90: f64 = 0.9;

/// Default minimum gravity fall slope for `drainage` segments when `Segment.slope` is unset (1:80).
pub const DEFAULT_DRAINAGE_SLOPE: f64 = 0.0125;

fn opt_text<'e>(name: &str, e: &'e Entity, key: &str) -> Result<Option<&'e str>, EngineError> {
    match e.props.get(key) {
        None => Ok(None),
        Some(Value::Text(s)) => Ok(Some(s)),
        Some(_) => Err(input(format!("{} `{name}`: `{key}` must be text", e.kind))),
    }
}

fn opt_text_list(name: &str, e: &Entity, key: &str) -> Result<Vec<String>, EngineError> {
    let Some(val) = e.props.get(key) else {
        return Ok(Vec::new());
    };
    let Value::List(items) = val else {
        return Err(input(format!("{} `{name}`: `{key}` must be a list of strings", e.kind)));
    };
    items
        .iter()
        .map(|item| match item {
            Value::Text(s) => Ok(s.clone()),
            _ => Err(input(format!("{} `{name}`: `{key}` must contain only strings", e.kind))),
        })
        .collect()
}

/// Evaluates gravity drainage fall slope and invert validity for a segment polyline.
///
/// For non-drainage segments without an explicit `slope` prop, returns `(None, true)`.
/// For drainage segments (or segments declaring `slope`), computes `(z_start - z_end) / horiz_len`
/// using explicit `invert_start`/`invert_end` when present and falling back to endpoint `z`.
/// Interior waypoint backfalls (rising legs) always mark `invert_ok = false`.
pub fn evaluate_drainage_slope(
    pts: &[[f64; 3]],
    service: Option<&str>,
    req_slope: Option<f64>,
    invert_start: Option<f64>,
    invert_end: Option<f64>,
) -> (Option<f64>, bool) {
    let is_drainage = service == Some("drainage");
    if !is_drainage && req_slope.is_none() {
        return (None, true);
    }
    let min_slope = req_slope.unwrap_or(DEFAULT_DRAINAGE_SLOPE);
    let horiz_len: f64 = pts
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum();
    let z_start = invert_start.unwrap_or_else(|| pts.first().map_or(0.0, |p| p[2]));
    let z_end = invert_end.unwrap_or_else(|| pts.last().map_or(0.0, |p| p[2]));
    let drop = z_start - z_end;

    // When both explicit inverts override a straight 2-point segment, honor them directly;
    // when interior waypoints are present, verify no leg rises uphill (trap/backfall).
    let monotone_ok = if invert_start.is_some() && invert_end.is_some() && pts.len() <= 2 {
        true
    } else {
        pts.windows(2).all(|w| w[1][2] <= w[0][2] + 1e-6)
    };

    if horiz_len > 1e-6 {
        let actual_slope = drop / horiz_len;
        let ok = actual_slope + 1e-9 >= min_slope && monotone_ok;
        (Some(actual_slope), ok)
    } else {
        // Purely vertical stack: downward (or zero-height) is OK; upward vertical is not.
        (None, drop >= -1e-9)
    }
}

fn opt_waypoints(name: &str, e: &Entity) -> Result<Vec<[f64; 3]>, EngineError> {
    let Some(val) = e.props.get("waypoints") else {
        return Ok(Vec::new());
    };
    let Value::List(items) = val else {
        return Err(input(format!("{} `{name}`: `waypoints` must be a list of numbers", e.kind)));
    };
    if items.len() % 3 != 0 {
        return Err(input(format!(
            "{} `{name}`: `waypoints` length ({}) must be a multiple of 3",
            e.kind,
            items.len()
        )));
    }
    let mut pts = Vec::with_capacity(items.len() / 3);
    for chunk in items.chunks_exact(3) {
        let (Value::Num(x), Value::Num(y), Value::Num(z)) = (&chunk[0], &chunk[1], &chunk[2]) else {
            return Err(input(format!("{} `{name}`: `waypoints` must contain only finite numbers", e.kind)));
        };
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return Err(input(format!("{} `{name}`: `waypoints` must contain only finite numbers", e.kind)));
        }
        pts.push([*x, *y, *z]);
    }
    Ok(pts)
}

/// Computes total polyline length (m) and accumulated elbow minor-loss coefficient `K`
/// (`K_ELBOW_90 * (angle / (π/2))` per non-collinear interior bend).
pub fn polyline_length_and_elbow_k(points: &[[f64; 3]]) -> (f64, f64) {
    if points.len() < 2 {
        return (0.0, 0.0);
    }
    let mut total_len = 0.0;
    let mut dirs: Vec<[f64; 3]> = Vec::with_capacity(points.len() - 1);
    for w in points.windows(2) {
        let dx = w[1][0] - w[0][0];
        let dy = w[1][1] - w[0][1];
        let dz = w[1][2] - w[0][2];
        let l = (dx * dx + dy * dy + dz * dz).sqrt();
        total_len += l;
        if l > 1e-9 {
            dirs.push([dx / l, dy / l, dz / l]);
        }
    }
    let mut elbow_k = 0.0;
    for w in dirs.windows(2) {
        let cos_a = (w[0][0] * w[1][0] + w[0][1] * w[1][1] + w[0][2] * w[1][2]).clamp(-1.0, 1.0);
        let theta = cos_a.acos();
        if theta > 1e-3 {
            elbow_k += K_ELBOW_90 * (theta / std::f64::consts::FRAC_PI_2);
        }
    }
    (total_len, elbow_k)
}

struct System {
    name: String,
    fluid: Option<Fluid>,
    medium: Medium,
    service: Option<String>,
    /// Port indices (into `ports`) of this system, by name.
    ports: Vec<usize>,
    /// Segment indices (into `segments`) of this system, by name.
    segments: Vec<usize>,
}

struct PortIn {
    name: String,
    xyz: [f64; 3],
    fixed: Option<f64>,
    demand: f64,
}

struct SegmentIn {
    name: String,
    service: Option<String>,
    from: usize,
    to: usize,
    shape: Shape,
    roughness: f64,
    k: f64,
    /// Total routed length along the segment polyline (m).
    length: f64,
    /// Evaluated gravity slope for drainage segments, or `None`.
    slope: Option<f64>,
    /// Gravity fall / invert check result.
    invert_ok: bool,
}

impl SegmentIn {
    /// The segment as a pipe between nodes `a` and `b`.
    fn pipe(&self, a: usize, b: usize) -> Pipe {
        let (area, dh) = self.shape.area_dh();
        Pipe { a, b, area, dh, length: self.length, roughness: self.roughness, k: self.k }
    }
}

fn solve_one_system(
    sys: &System,
    ports: &[PortIn],
    segments: &[SegmentIn],
    method: Method,
) -> Result<(Vec<(usize, f64)>, Vec<(usize, f64)>, f64), EngineError> {
    let mut local_pressures = Vec::with_capacity(sys.ports.len());
    let mut local_flows = Vec::with_capacity(sys.segments.len());

    if sys.segments.is_empty() {
        for &p in &sys.ports {
            local_pressures.push((p, ports[p].fixed.unwrap_or(0.0)));
        }
    } else {
        let fluid = sys.fluid.expect("non-electricity system has fluid");
        let local: HashMap<usize, usize> = sys.ports.iter().enumerate().map(|(k, &p)| (p, k)).collect();
        let nodes = sys.ports.iter().map(|&p| Node { fixed: ports[p].fixed, demand: ports[p].demand }).collect();
        let pipes = sys.segments.iter().map(|&s| segments[s].pipe(local[&segments[s].from], local[&segments[s].to])).collect();
        let net = Network { fluid, nodes, pipes };
        let sol = solver::solve(&net, method).map_err(|e| match e {
            SolveError::NoSource(k) => input(format!(
                "Port `{}`: its part of the network has no source (a fixed pressure)",
                ports[sys.ports[k]].name
            )),
            SolveError::Transition(pipes) => {
                let names: Vec<&str> = pipes.iter().map(|&k| segments[sys.segments[k]].name.as_str()).collect();
                EngineError::Failed(format!(
                    "no solution: segment(s) {} would sit on the laminar/turbulent jump of the friction factor at Re 2000",
                    names.join(", ")
                ))
            }
            SolveError::NotConverged(why) => EngineError::Failed(why),
        })?;
        for (k, &s) in sys.segments.iter().enumerate() {
            local_flows.push((s, sol.flows[k]));
        }
        for (k, &p) in sys.ports.iter().enumerate() {
            local_pressures.push((p, sol.pressures[k]));
        }
    }

    // Per-system continuity residual across non-source ports.
    let mut net_in: HashMap<usize, f64> = sys.ports.iter().map(|&p| (p, -ports[p].demand)).collect();
    for &(s, q) in &local_flows {
        *net_in.get_mut(&segments[s].from).unwrap() -= q;
        *net_in.get_mut(&segments[s].to).unwrap() += q;
    }
    let residual = sys
        .ports
        .iter()
        .filter(|&&p| ports[p].fixed.is_none())
        .map(|&p| net_in[&p].abs())
        .fold(0.0, f64::max);

    Ok((local_flows, local_pressures, residual))
}

struct ParsedMep {
    systems: Vec<System>,
    ports: Vec<PortIn>,
    segments: Vec<SegmentIn>,
    segment_system: Vec<usize>,
}

fn parse_mep(ctx: &EngineContext<'_>, ents: &[(String, &Entity)], strict: bool) -> Result<ParsedMep, EngineError> {
    // Systems.
    let mut systems: Vec<System> = Vec::new();
    let mut system_index: HashMap<EntityId, usize> = HashMap::new();
    let mut bad_systems: HashSet<EntityId> = HashSet::new();
    for (name, e) in ents.iter().filter(|(_, e)| e.kind == "MepSystem") {
        let parsed = (|| -> Result<System, EngineError> {
            let medium = match text(name, e, "medium")? {
                "water" => Medium::Water,
                "air" => Medium::Air,
                "electricity" => Medium::Electricity,
                other => return Err(input(format!("MepSystem `{name}`: unknown medium `{other}` (water, air, electricity)"))),
            };
            let service = opt_text(name, e, "service")?.map(str::to_string);
            let fluid = match medium {
                Medium::Electricity => None,
                Medium::Water | Medium::Air => {
                    Some(Fluid { density: positive(name, e, "density")?, viscosity: positive(name, e, "viscosity")? })
                }
            };
            Ok(System { name: name.clone(), fluid, medium, service, ports: Vec::new(), segments: Vec::new() })
        })();
        match parsed {
            Ok(sys) => {
                system_index.insert(e.id, systems.len());
                systems.push(sys);
            }
            Err(err) if strict => return Err(err),
            Err(_) => {
                bad_systems.insert(e.id);
            }
        }
    }

    // Segments reference ports: a port without `system` is only an error if a segment uses it.
    let used: HashSet<EntityId> = ents
        .iter()
        .filter(|(_, e)| e.kind == "Segment")
        .flat_map(|(_, e)| ["from", "to"].into_iter().filter_map(|k| match e.props.get(k) {
            Some(Value::Ref(id)) => Some(*id),
            _ => None,
        }))
        .collect();
    // A port that only a circuit refers to is electrical, not part of a hydraulic network.
    let circuit_only = circuit_ports(ents);

    // Track each port's system (including Electricity ports so cross-system Segment errors are caught).
    let mut port_system: HashMap<EntityId, usize> = HashMap::new();
    let mut ports: Vec<PortIn> = Vec::new();
    let mut port_index: HashMap<EntityId, (usize, usize)> = HashMap::new(); // id -> (port, system)
    for (name, e) in ents.iter().filter(|(_, e)| e.kind == "Port") {
        if !used.contains(&e.id) && (!e.props.contains_key("system") || circuit_only.contains(&e.id)) {
            continue;
        }
        let sys_ent_id = match reference(ctx, name, e, "system", "MepSystem") {
            Ok(id) => id,
            Err(err) if strict => return Err(err),
            Err(_) => continue,
        };
        if bad_systems.contains(&sys_ent_id) {
            continue;
        }
        let sys = system_index[&sys_ent_id];
        port_system.insert(e.id, sys);
        // Electricity ports are skipped by the hydraulic Darcy-Weisbach solver.
        if systems[sys].medium == Medium::Electricity {
            continue;
        }
        let parsed = (|| -> Result<PortIn, EngineError> {
            let xyz = [req_num(name, e, "x")?, req_num(name, e, "y")?, req_num(name, e, "z")?];
            let (fixed, demand) = match text(name, e, "kind")? {
                "source" => {
                    let p = opt_num(name, e, "pressure")?
                        .ok_or_else(|| input(format!("Port `{name}`: a source needs a `pressure`")))?;
                    (Some(p), 0.0)
                }
                "sink" | "junction" => (None, opt_num(name, e, "flow")?.unwrap_or(0.0)),
                other => return Err(input(format!("Port `{name}`: unknown kind `{other}` (source, sink, junction)"))),
            };
            Ok(PortIn { name: name.clone(), xyz, fixed, demand })
        })();
        match parsed {
            Ok(port) => {
                let idx = ports.len();
                port_index.insert(e.id, (idx, sys));
                systems[sys].ports.push(idx);
                ports.push(port);
            }
            Err(err) if strict => return Err(err),
            Err(_) => {}
        }
    }

    // Segments.
    let mut segments: Vec<SegmentIn> = Vec::new();
    let mut segment_system: Vec<usize> = Vec::new();
    for (name, e) in ents.iter().filter(|(_, e)| e.kind == "Segment") {
        let parsed_refs = (|| -> Result<(EntityId, EntityId, usize, usize), EngineError> {
            let from_id = reference(ctx, name, e, "from", "Port")?;
            let to_id = reference(ctx, name, e, "to", "Port")?;
            let Some(&sys_a) = port_system.get(&from_id) else {
                return Err(input(format!("Segment `{name}`: `from` port has no valid system")));
            };
            let Some(&sys_b) = port_system.get(&to_id) else {
                return Err(input(format!("Segment `{name}`: `to` port has no valid system")));
            };
            if sys_a != sys_b {
                return Err(input(format!("Segment `{name}`: connects ports of two different systems")));
            }
            if from_id == to_id {
                return Err(input(format!("Segment `{name}`: runs from a port to itself")));
            }
            Ok((from_id, to_id, sys_a, sys_b))
        })();
        let (from_id, to_id, sys_a, _) = match parsed_refs {
            Ok(v) => v,
            Err(err) if strict => return Err(err),
            Err(_) => continue,
        };
        // Skip electrical conduit/tray segments from hydraulic Darcy-Weisbach solving.
        if systems[sys_a].medium == Medium::Electricity {
            continue;
        }
        let (Some(&(from, _)), Some(&(to, _))) = (port_index.get(&from_id), port_index.get(&to_id)) else {
            continue;
        };
        let parsed = (|| -> Result<SegmentIn, EngineError> {
            let shape = match text(name, e, "shape")? {
                "round" => Shape::Round { diameter: positive(name, e, "diameter")? },
                "rect" => Shape::Rect { width: positive(name, e, "width")?, height: positive(name, e, "height")? },
                other => return Err(input(format!("Segment `{name}`: unknown shape `{other}` (round, rect)"))),
            };
            let roughness = req_num(name, e, "roughness")?;
            let base_k = opt_num(name, e, "minor_k")?.unwrap_or(0.0);
            if roughness < 0.0 || base_k < 0.0 {
                return Err(input(format!("Segment `{name}`: roughness and minor_k must not be negative")));
            }
            let fittings = opt_text_list(name, e, "fittings")?;
            let fittings_k = hydraulics::fittings_k(&fittings)
                .map_err(|bad| input(format!("Segment `{name}`: unknown fitting `{bad}`")))?;
            let req_slope = opt_num(name, e, "slope")?;
            if let Some(s) = req_slope {
                if s < 0.0 {
                    return Err(input(format!("Segment `{name}`: `slope` must not be negative, got {s}")));
                }
            }
            let invert_start = opt_num(name, e, "invert_start")?;
            let invert_end = opt_num(name, e, "invert_end")?;
            let service = opt_text(name, e, "service")?
                .map(str::to_string)
                .or_else(|| systems[sys_a].service.clone());
            let waypoints = opt_waypoints(name, e)?;
            let (pa, pb) = (ports[from].xyz, ports[to].xyz);
            let mut pts = Vec::with_capacity(waypoints.len() + 2);
            pts.push(pa);
            pts.extend(waypoints);
            pts.push(pb);
            let (length, elbow_k) = polyline_length_and_elbow_k(&pts);
            let k = base_k + elbow_k + fittings_k;
            if length == 0.0 && k == 0.0 {
                return Err(input(format!("Segment `{name}`: zero length and no minor loss (no resistance)")));
            }
            let (slope, invert_ok) = evaluate_drainage_slope(
                &pts,
                service.as_deref(),
                req_slope,
                invert_start,
                invert_end,
            );
            Ok(SegmentIn { name: name.clone(), service, from, to, shape, roughness, k, length, slope, invert_ok })
        })();
        match parsed {
            Ok(seg) => {
                systems[sys_a].segments.push(segments.len());
                segment_system.push(sys_a);
                segments.push(seg);
            }
            Err(err) if strict => return Err(err),
            Err(_) => {}
        }
    }

    Ok(ParsedMep { systems, ports, segments, segment_system })
}

/// Solves all hydronic/air systems (skipping `medium: "electricity"`) and electrical circuits,
/// returning typed results including per-system continuity residuals.
pub fn solve_document_details(ctx: &EngineContext<'_>, method: Method) -> Result<MepSolution, EngineError> {
    let ents = ctx.entities();
    let parsed = parse_mep(ctx, &ents, true)?;
    let mut flow = vec![0.0; parsed.segments.len()];
    let mut pressure = vec![0.0; parsed.ports.len()];
    let mut sys_residuals = HashMap::new();
    let mut max_residual = 0.0f64;

    for sys in &parsed.systems {
        if sys.medium == Medium::Electricity {
            continue;
        }
        let (flows, pressures, residual) = solve_one_system(sys, &parsed.ports, &parsed.segments, method)?;
        for (s, q) in flows {
            flow[s] = q;
        }
        for (p, pr) in pressures {
            pressure[p] = pr;
        }
        sys_residuals.insert(sys.name.clone(), residual);
        max_residual = max_residual.max(residual);
    }

    let mut seg_out = Vec::with_capacity(parsed.segments.len());
    for (s, seg) in parsed.segments.iter().enumerate() {
        let sys = &parsed.systems[parsed.segment_system[s]];
        let fluid = sys.fluid.expect("non-electricity system has fluid");
        let st = seg.pipe(seg.from, seg.to).state(&fluid, flow[s]);
        seg_out.push(SolvedSegment {
            id: seg.name.clone(),
            service: seg.service.clone(),
            flow: flow[s],
            velocity: st.velocity,
            dp: st.dp,
            reynolds: st.reynolds,
            friction_factor: st.friction_factor,
            size: recommend_size(seg.shape, flow[s], seg.roughness, &fluid, sys.medium),
            length: seg.length,
            slope: seg.slope,
            invert_ok: seg.invert_ok,
        });
    }
    let port_out = parsed
        .ports
        .iter()
        .zip(&pressure)
        .map(|(p, &pr)| SolvedPort { id: p.name.clone(), pressure: pr })
        .collect();
    let circuits = solve_circuits(ctx, &ents)?;
    let panelboards = solve_panelboards(&ents, true)?;
    Ok(MepSolution {
        segments: seg_out,
        ports: port_out,
        continuity_residual: max_residual,
        system_continuity_residuals: sys_residuals,
        circuits,
        panelboards,
    })
}

/// Solves each non-electricity `MepSystem` and each `Circuit` independently, skipping systems or
/// circuits that fail validation/solving so code checks (`bim-codes`) still report violations on
/// healthy systems and circuits alongside broken ones.
pub fn solve_best_effort(ctx: &EngineContext<'_>, method: Method) -> MepSolution {
    let ents = ctx.entities();
    let parsed = parse_mep(ctx, &ents, false).expect("non-strict parse cannot fail");
    let mut solved_seg: Vec<Option<f64>> = vec![None; parsed.segments.len()];
    let mut solved_port: Vec<Option<f64>> = vec![None; parsed.ports.len()];
    let mut sys_residuals = HashMap::new();
    let mut max_residual = 0.0f64;

    for sys in &parsed.systems {
        if sys.medium == Medium::Electricity {
            continue;
        }
        let Ok((flows, pressures, residual)) = solve_one_system(sys, &parsed.ports, &parsed.segments, method) else {
            continue;
        };
        for (s, q) in flows {
            solved_seg[s] = Some(q);
        }
        for (p, pr) in pressures {
            solved_port[p] = Some(pr);
        }
        sys_residuals.insert(sys.name.clone(), residual);
        max_residual = max_residual.max(residual);
    }

    let mut seg_out = Vec::new();
    for (s, seg) in parsed.segments.iter().enumerate() {
        let Some(q) = solved_seg[s] else { continue };
        let sys = &parsed.systems[parsed.segment_system[s]];
        let fluid = sys.fluid.expect("non-electricity system has fluid");
        let st = seg.pipe(seg.from, seg.to).state(&fluid, q);
        seg_out.push(SolvedSegment {
            id: seg.name.clone(),
            service: seg.service.clone(),
            flow: q,
            velocity: st.velocity,
            dp: st.dp,
            reynolds: st.reynolds,
            friction_factor: st.friction_factor,
            size: recommend_size(seg.shape, q, seg.roughness, &fluid, sys.medium),
            length: seg.length,
            slope: seg.slope,
            invert_ok: seg.invert_ok,
        });
    }
    let port_out = parsed
        .ports
        .iter()
        .zip(&solved_port)
        .filter_map(|(p, pr)| pr.map(|pressure| SolvedPort { id: p.name.clone(), pressure }))
        .collect();
    MepSolution {
        segments: seg_out,
        ports: port_out,
        continuity_residual: max_residual,
        system_continuity_residuals: sys_residuals,
        circuits: solve_circuits_best_effort(ctx),
        panelboards: solve_panelboards(&ents, false).unwrap_or_default(),
    }
}

fn solve_document(ctx: &EngineContext<'_>, method: Method) -> Result<Json, EngineError> {
    let sol = solve_document_details(ctx, method)?;
    let seg_json: Vec<Json> = sol
        .segments
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "service": s.service,
                "flow": num(s.flow),
                "velocity": num(s.velocity),
                "dp": num(s.dp),
                "reynolds": num(s.reynolds),
                "friction_factor": num(s.friction_factor),
                "size": s.size,
                "length": num(s.length),
                "slope": s.slope.map_or(Json::Null, num),
                "invert_ok": s.invert_ok,
            })
        })
        .collect();
    let port_json: Vec<Json> = sol
        .ports
        .iter()
        .map(|p| json!({"id": p.id, "pressure": num(p.pressure)}))
        .collect();
    let circuit_json: Vec<Json> = sol
        .circuits
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "current": num(c.current),
                "voltage_drop": num(c.voltage_drop),
                "voltage_drop_pct": num(c.voltage_drop_pct),
            })
        })
        .collect();
    let panelboard_json: Vec<Json> = sol
        .panelboards
        .iter()
        .map(|pb| {
            json!({
                "id": pb.id,
                "voltage": num(pb.voltage),
                "connected_watts": num(pb.connected_watts),
                "demand_watts": num(pb.demand_watts),
                "demand_amps": num(pb.demand_amps),
                "max_amps": num(pb.max_amps),
                "breaker_amps": pb.breaker_amps,
                "utilization": num(pb.utilization),
            })
        })
        .collect();
    let mut out = Map::new();
    out.insert("segments".into(), Json::Array(seg_json));
    out.insert("ports".into(), Json::Array(port_json));
    out.insert("continuity_residual".into(), num(sol.continuity_residual));
    out.insert("circuits".into(), Json::Array(circuit_json));
    out.insert("panelboards".into(), Json::Array(panelboard_json));
    Ok(Json::Object(out))
}

#[cfg(test)]
mod tests;
