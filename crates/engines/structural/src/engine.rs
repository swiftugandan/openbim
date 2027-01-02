//! The `struct` trade engine: analytical model extraction from the document, tributary
//! distribution of area loads, linear analysis with [`Frame3`] and the `solve --trade struct`
//! output of spec/cli.md.
//!
//! # Model extraction
//!
//! * Members: every `Column` (axis from `(x, y, base elevation)` to `(x, y, top elevation)`,
//!   reference vector +y) and every `Beam` (axis from `(x1, y1)` to `(x2, y2)` at level
//!   elevation − `z_offset` − `section_h`/2, reference vector +z), in the order of
//!   [`EngineContext::entities`] (by id). `section_b` lies along local y, `section_h` along
//!   local z: `A = b·h`, `Iy = b·h³/12`, `Iz = h·b³/12`, `Wy = b·h²/6`, `Wz = h·b²/6`,
//!   `J = a·c³·(1/3 − 0.21·(c/a)·(1 − c⁴/(12·a⁴)))` with `a ≥ c` the sides; Euler–Bernoulli
//!   (no shear areas); no self-weight.
//! * Nodes: member ends, each merged into the first node created within 1e-6 (3D), followed by
//!   any interior split nodes inserted for `PointLoad`s; ids `n1, n2, …` in that order of first
//!   appearance (member starts before ends, then interior `PointLoad` nodes).
//! * Splitting: a member is split at every node lying on its axis (within 1e-6, more than 1e-6
//!   from both ends); the pieces are `<id>#1 … <id>#k` from its start. Members that merely cross
//!   are not connected.
//! * Supports: the base nodes of the columns whose base is the lowest column base elevation
//!   (within 1e-6) are fully fixed. A `Support` applies to the node within 1e-6 of its point and
//!   replaces that node's restraints with its six flags (several Supports on one node: a degree
//!   of freedom is restrained if any of them restrains it; a missing flag counts as `false`). A
//!   Support with no node within 1e-6 is an input error.
//! * `PointLoad`: all six components at the nearest node within 1e-6 of its point (ties: the
//!   first node). If no node is within 1e-6, it must lie within 1e-6 of some physical member's
//!   open interior axis (more than 1e-6 from both ends), in which case a node is inserted at its
//!   orthogonal projection onto the nearest such axis (reusing an existing node if within 1e-6)
//!   and the splitting pass splits that member there. A `PointLoad` more than 1e-6 from every
//!   node and member axis is an input error.
//! * `AreaLoad`: on its host slab's net plan region (boundary minus `SlabOpening`s), each point
//!   goes to its nearest supporting beam, i.e. the nearest analytical piece of a Beam on the
//!   slab's Level (see the `tributary` module). The load reaches the beam as the distributed
//!   load `pressure · width(s)` (−z), `width(s)` being the width of its nearest-beam region on
//!   the perpendicular through station `s`; points nearest to a beam end load that node. An
//!   AreaLoad on a slab whose Level has no Beam, or whose boundary is not a polygon, is an
//!   input error.
//! * Combinations: one per `LoadCombination` (`name`; `cases` and `factors` zipped, equal lengths
//!   required, duplicate names rejected), in entity order. Cases in no combination are ignored.
//!   Without any LoadCombination the envelopes and displacements are zero and there are no
//!   reaction rows.
//!
//! # Analysis and output
//!
//! Span loads enter [`Frame3`] as consistent nodal loads; the member end forces are then
//! corrected by them, and the internal actions at the [`ENVELOPE_STATIONS`] stations include the
//! span load (the T4.4 convention: actions of the part beyond the station on the part from the
//! start, tension positive). The deflection adds the clamped-beam deflection under the span load
//! to the end-displacement field, relative to the chord. `utilization` is the maximum over
//! stations and combinations of `|N|/(A·fy) + |My|/(Wy·fy) + |Mz|/(Wz·fy)`.
//! `tributary[]` lists every analytical piece of a Beam on a Level that has a Slab, with its
//! area summed over those slabs (strip plus credited end regions).

use std::collections::HashMap;

use bim_doc::{Entity, EntityId, Value};
use bim_plugin::{EngineContext, EngineError, TradeEngine};
use serde_json::{json, Value as Json};

use crate::frame3d::{Frame3, LoadCombination, Section3, ENVELOPE_STATIONS};
use crate::slab_fem::{self, LineSupport, PointSupport, ShearWallInput, SlabLoadCase, SlabPlateInput};
use crate::span;
use crate::tributary::{self, Segment, P2};

/// Node merge, split, Support and PointLoad matching tolerance (m).
const TOL: f64 = 1e-6;
/// Standard gravitational acceleration (m/s²) for member, wall, roof, and footing self-weight.
const GRAVITY: f64 = 9.81;
/// Default allowable soil bearing capacity (Pa) when `Material.bearing_capacity` is omitted.
const DEFAULT_BEARING_CAPACITY: f64 = 150_000.0;

type V3 = [f64; 3];
type Mat3 = [V3; 3];

/// The `struct` trade engine (spec/cli.md `solve --trade struct`).
#[derive(Debug, Clone, Copy, Default)]
pub struct StructEngine;

impl StructEngine {
    /// The engine.
    pub fn new() -> Self {
        StructEngine
    }
}

impl TradeEngine for StructEngine {
    fn name(&self) -> &str {
        "struct"
    }

    fn solve(&self, ctx: &EngineContext<'_>) -> Result<Json, EngineError> {
        solve(ctx)
    }

    fn metrics(&self, result: &Json) -> Vec<bim_plugin::Metric> {
        let max_of = |key: &str| {
            result
                .get(key)
                .and_then(Json::as_array)
                .and_then(|rows| rows.iter().filter_map(|r| r.get("utilization").and_then(Json::as_f64)).reduce(f64::max))
        };
        let max_utilization =
            ["members", "slabs", "punching_shear", "shear_walls", "lintels", "walls", "foundations"]
                .into_iter()
                .filter_map(max_of)
                .reduce(f64::max)
                .unwrap_or(0.0);
        vec![bim_plugin::Metric { key: "max_utilization".to_string(), value: max_utilization }]
    }
}

fn input(msg: String) -> EngineError {
    EngineError::Input(format!("struct: {msg}"))
}

/// Typed prop access with messages naming the entity.
struct Props<'c, 'a> {
    ctx: &'c EngineContext<'a>,
    name: &'c str,
    e: &'a Entity,
}

impl<'c, 'a> Props<'c, 'a> {
    fn get(&self, key: &str) -> Option<&'a Value> {
        self.e.props.get(key)
    }

    fn num(&self, key: &str) -> Result<f64, EngineError> {
        match self.get(key) {
            Some(Value::Num(x)) if x.is_finite() => Ok(*x),
            Some(_) => Err(input(format!("{} {}: `{key}` must be a finite number", self.e.kind, self.name))),
            None => Err(input(format!("{} {}: missing `{key}`", self.e.kind, self.name))),
        }
    }

    fn num_or(&self, key: &str, default: f64) -> Result<f64, EngineError> {
        if self.get(key).is_none() {
            Ok(default)
        } else {
            self.num(key)
        }
    }

    fn positive(&self, key: &str) -> Result<f64, EngineError> {
        let v = self.num(key)?;
        if v > 0.0 {
            Ok(v)
        } else {
            Err(input(format!("{} {}: `{key}` must be positive (got {v})", self.e.kind, self.name)))
        }
    }

    fn flag(&self, key: &str) -> Result<bool, EngineError> {
        match self.get(key) {
            None => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(input(format!("{} {}: `{key}` must be a Bool", self.e.kind, self.name))),
        }
    }

    fn text(&self, key: &str) -> Result<String, EngineError> {
        match self.get(key) {
            Some(Value::Text(s)) => Ok(s.clone()),
            Some(_) => Err(input(format!("{} {}: `{key}` must be Text", self.e.kind, self.name))),
            None => Err(input(format!("{} {}: missing `{key}`", self.e.kind, self.name))),
        }
    }

    fn list(&self, key: &str) -> Result<&'a [Value], EngineError> {
        match self.get(key) {
            Some(Value::List(v)) => Ok(v),
            Some(_) => Err(input(format!("{} {}: `{key}` must be a List", self.e.kind, self.name))),
            None => Err(input(format!("{} {}: missing `{key}`", self.e.kind, self.name))),
        }
    }

    fn nums(&self, key: &str) -> Result<Vec<f64>, EngineError> {
        self.list(key)?
            .iter()
            .map(|v| match v {
                Value::Num(x) if x.is_finite() => Ok(*x),
                _ => Err(input(format!("{} {}: `{key}` must hold finite numbers", self.e.kind, self.name))),
            })
            .collect()
    }

    fn texts(&self, key: &str) -> Result<Vec<String>, EngineError> {
        self.list(key)?
            .iter()
            .map(|v| match v {
                Value::Text(s) => Ok(s.clone()),
                _ => Err(input(format!("{} {}: `{key}` must hold Text", self.e.kind, self.name))),
            })
            .collect()
    }

    /// The live entity of kind `kind` that `key` references.
    fn target(&self, key: &str, kind: &str) -> Result<&'a Entity, EngineError> {
        let id = match self.get(key) {
            Some(Value::Ref(id)) => *id,
            Some(_) => return Err(input(format!("{} {}: `{key}` must be a Ref", self.e.kind, self.name))),
            None => return Err(input(format!("{} {}: missing `{key}`", self.e.kind, self.name))),
        };
        match self.ctx.document().get(id) {
            Some(t) if t.kind == kind => Ok(t),
            Some(t) => Err(input(format!(
                "{} {}: `{key}` references {} {}, not a {kind}",
                self.e.kind,
                self.name,
                t.kind,
                self.ctx.name(id)
            ))),
            None => Err(input(format!("{} {}: `{key}` references a missing entity", self.e.kind, self.name))),
        }
    }

    fn of<'n>(&self, e: &'a Entity, name: &'n str) -> Props<'n, 'a>
    where
        'c: 'n,
    {
        Props { ctx: self.ctx, name, e }
    }
}

/// A Column, Beam, or Chimney as authored.
struct Physical {
    entity_id: EntityId,
    id: String,
    start: V3,
    end: V3,
    b: f64,
    h: f64,
    e: f64,
    g: f64,
    fy: f64,
    density: f64,
    reference: V3,
    /// The Beam's Level (None for a Column or Chimney).
    level: Option<EntityId>,
    column: bool,
    is_chimney: bool,
}

impl Physical {
    fn is_vertical(&self) -> bool {
        self.column || self.is_chimney
    }
}

/// One analytical member.
struct Member {
    source_entity: EntityId,
    id: String,
    i: usize,
    j: usize,
    s: Section3,
    wy: f64,
    wz: f64,
    fy: f64,
    density: f64,
    section_h: f64,
    is_vertical: bool,
    r: Mat3,
    length: f64,
    level: Option<EntityId>,
    /// Span loads: (case, local load per unit profile value, profile, local equivalent nodal loads).
    span: Vec<SpanLoad>,
    /// Tributary area (None when the member supports no slab).
    tributary: Option<f64>,
}

struct SpanLoad {
    case: String,
    local: V3,
    profile: Vec<(f64, f64)>,
    equivalent: [f64; 12],
}

/// A structural / load-bearing or masonry/concrete Wall extracted from the document.
struct WallData {
    entity_id: EntityId,
    id: String,
    a: P2,
    b: P2,
    len: f64,
    z_base: f64,
    z_top: f64,
    height: f64,
    total_thickness: f64,
    struct_thickness: f64,
    /// Effective load-bearing thickness (sum of masonry/concrete `core` layers if tagged, else `struct_thickness`).
    bearing_thickness: f64,
    /// Total wall mass per m² of elevation area (kg/m²) = Σ (layer_t · layer_density) across all layers.
    mass_per_area: f64,
    /// Mass per m² carried by the load-bearing leaf (core layers when tagged, else all layers).
    wall_mass_per_area: f64,
    /// Explicit compressive strength `fc` (Pa) on a load-bearing/masonry/concrete layer, if present.
    material_fc: Option<f64>,
    /// Explicit material strength `fy` (Pa) on a structural masonry/concrete layer, if present.
    material_fy: Option<f64>,
    /// Fallback compressive strength (Pa) based on material class (concrete vs masonry).
    default_fc: f64,
    /// True when a structural/core layer is concrete (selects concrete shear resistance & defaults).
    is_concrete: bool,
    /// Explicit Young's modulus `E` (Pa) on a structural/core layer, if present.
    e_mod: Option<f64>,
    /// Explicit shear modulus `G` (Pa) on a structural/core layer, if present.
    g_mod: Option<f64>,
    masonry_or_concrete: bool,
    load_bearing: bool,
    /// Tributary area received from supported slabs.
    tributary: Option<f64>,
    /// Unfactored gravity load transferred from overlying `RoofPlane`s (N).
    roof_weight: f64,
    /// Distributed downward vertical loads along the wall: `(case, [(s, w_down N/m)])`.
    dist_loads: Vec<(String, Vec<(f64, f64)>)>,
    /// Point downward vertical loads along the wall: `(case, s, p_down N)`.
    point_loads: Vec<(String, f64, f64)>,
}

struct MaterialClass {
    masonry_or_concrete: bool,
    is_concrete: bool,
    is_structural: bool,
    density: f64,
    e_mod: Option<f64>,
    g_mod: Option<f64>,
    fy: Option<f64>,
    fc: Option<f64>,
}

/// Classify a `Material` entity for masonry/concrete lintel, bearing wall, and load-bearing checks.
fn classify_material(m: &Entity) -> MaterialClass {
    let name_lc = match m.props.get("name") {
        Some(Value::Text(s)) => s.to_ascii_lowercase(),
        _ => String::new(),
    };
    let hatch_lc = match m.props.get("hatch_pattern") {
        Some(Value::Text(s)) => s.to_ascii_lowercase(),
        _ => String::new(),
    };
    let e_mod = match m.props.get("E") {
        Some(Value::Num(x)) if x.is_finite() && *x > 0.0 => Some(*x),
        _ => None,
    };
    let g_mod = match m.props.get("G") {
        Some(Value::Num(x)) if x.is_finite() && *x > 0.0 => Some(*x),
        _ => None,
    };
    let density_prop = match m.props.get("density") {
        Some(Value::Num(x)) if x.is_finite() && *x >= 0.0 => Some(*x),
        _ => None,
    };
    let fy_prop = match m.props.get("fy") {
        Some(Value::Num(x)) if x.is_finite() && *x > 0.0 => Some(*x),
        _ => None,
    };
    let fc_prop = match m.props.get("fc") {
        Some(Value::Num(x)) if x.is_finite() && *x > 0.0 => Some(*x),
        _ => None,
    };

    const NON_MASONRY_KW: &[&str] = &[
        "wood", "timber", "gypsum", "plaster", "drywall", "glass", "glaz",
        "insul", "mineral wool", "foam", "air", "cavity", "steel", "alum", "stud", "membrane",
    ];
    const MASONRY_KW: &[&str] = &[
        "brick", "masonry", "block", "cmu", "stone", "concrete", "mortar", "precast", "aerated", "aac",
    ];
    let is_non_masonry = hatch_lc == "wood"
        || hatch_lc == "glass"
        || hatch_lc == "insulation"
        || hatch_lc == "steel"
        || NON_MASONRY_KW.iter().any(|k| name_lc.contains(k));
    let is_concrete = hatch_lc == "concrete" || name_lc.contains("concrete");
    let masonry_or_concrete = is_concrete
        || hatch_lc == "brick"
        || MASONRY_KW.iter().any(|k| name_lc.contains(k))
        || (!is_non_masonry && fc_prop.is_some())
        || (!is_non_masonry && density_prop.is_some_and(|d| d >= 1200.0) && e_mod.is_some_and(|e| e >= 2e9));

    let is_structural = masonry_or_concrete
        || e_mod.is_some_and(|e| e >= 1e9)
        || hatch_lc == "steel"
        || hatch_lc == "wood";

    let default_density = if is_concrete {
        2400.0
    } else if masonry_or_concrete {
        1800.0
    } else {
        0.0
    };
    MaterialClass {
        masonry_or_concrete,
        is_concrete,
        is_structural,
        density: density_prop.unwrap_or(default_density),
        e_mod,
        g_mod,
        fy: fy_prop,
        fc: fc_prop,
    }
}

fn is_self_weight_case(name: &str) -> bool {
    name.eq_ignore_ascii_case("dead") || name.eq_ignore_ascii_case("dl")
}

fn dead_factor(c: &LoadCombination) -> f64 {
    ["dead", "D", "DL", "G"]
        .iter()
        .find_map(|dc| {
            let has = c.factors.iter().any(|(n, _)| n.eq_ignore_ascii_case(dc));
            has.then(|| {
                c.factors
                    .iter()
                    .filter(|(n, _)| n.eq_ignore_ascii_case(dc))
                    .map(|(_, f)| *f)
                    .sum::<f64>()
            })
        })
        .unwrap_or(1.0)
}

/// Apply a distributed span load (`dir` in global N/m per unit profile value) to a `Member` and `Frame3`.
fn apply_member_span_load(
    frame: &mut Frame3,
    m: &mut Member,
    case: &str,
    dir: V3,
    profile: Vec<(f64, f64)>,
) {
    if profile.is_empty() {
        return;
    }
    let c = mul(&m.r, dir);
    let w = span::nodal_weights(&profile, m.length);
    let eq = [
        c[0] * w[0],
        c[1] * w[2],
        c[2] * w[2],
        0.0,
        -c[2] * w[3],
        c[1] * w[3],
        c[0] * w[1],
        c[1] * w[4],
        c[2] * w[4],
        0.0,
        -c[2] * w[5],
        c[1] * w[5],
    ];
    for (node, off) in [(m.i, 0), (m.j, 6)] {
        let f = mul_t(&m.r, [eq[off], eq[off + 1], eq[off + 2]]);
        let mm = mul_t(&m.r, [eq[off + 3], eq[off + 4], eq[off + 5]]);
        frame.load(node, case, [f[0], f[1], f[2], mm[0], mm[1], mm[2]]);
    }
    m.span.push(SpanLoad { case: case.to_string(), local: c, profile, equivalent: eq });
}

/// Linearly interpolate and clip a piecewise-linear profile to `[s_start, s_start + span]`,
/// shifting coordinates to `[0, span]` and scaling ordinates by `scale`.
fn clip_shift_profile(profile: &[(f64, f64)], s_start: f64, span_len: f64, scale: f64) -> Vec<(f64, f64)> {
    let s_end = s_start + span_len;
    let mut out: Vec<(f64, f64)> = Vec::new();
    for w in profile.windows(2) {
        let ((sa, wa), (sb, wb)) = (w[0], w[1]);
        if sb <= sa {
            continue;
        }
        let a = sa.max(s_start);
        let b = sb.min(s_end);
        if b <= a {
            continue;
        }
        let interp = |s: f64| (wa + (wb - wa) * (s - sa) / (sb - sa)) * scale;
        let pa = (a - s_start, interp(a));
        let pb = (b - s_start, interp(b));
        if out.last().map_or(true, |&(lx, lw)| (lx - pa.0).abs() > 1e-12 || (lw - pa.1).abs() > 1e-12) {
            out.push(pa);
        }
        out.push(pb);
    }
    out
}

/// Evaluate simply-supported lintel `(V_max, M_max)` over `[0, span]` for a uniform load
/// `w_self` (N/m downward), piecewise-linear distributed loads (N/m downward) on `[0, span]`,
/// and point loads `(a, P_down)` with `0 <= a <= span`.
fn lintel_actions(
    span_len: f64,
    w_self: f64,
    dists: &[Vec<(f64, f64)>],
    points: &[(f64, f64)],
) -> (f64, f64) {
    let mut w_tot = w_self * span_len;
    let mut m0 = 0.5 * w_self * span_len * span_len;
    for prof in dists {
        w_tot += span::weighted(prof, 0.0, span_len, |_| 1.0);
        m0 += span::weighted(prof, 0.0, span_len, |x| x);
    }
    for &(a, p) in points {
        w_tot += p;
        m0 += a * p;
    }
    let r_right = m0 / span_len;
    let r_left = w_tot - r_right;

    let mut stations: Vec<f64> = (0..ENVELOPE_STATIONS)
        .map(|k| span_len * k as f64 / (ENVELOPE_STATIONS - 1) as f64)
        .collect();
    for &(a, _) in points {
        if a > 0.0 && a < span_len {
            stations.push(a);
        }
    }

    let mut v_max = 0.0f64;
    let mut m_max = 0.0f64;
    for &x in &stations {
        let mut r0 = w_self * x;
        let mut r1 = 0.5 * w_self * x * x;
        for prof in dists {
            let (d0, d1) = span::resultants(prof, x);
            r0 += d0;
            r1 += d1;
        }
        let mut p_before = 0.0;
        let mut p_at = 0.0;
        let mut pm_before = 0.0;
        for &(a, p) in points {
            if a < x - 1e-12 {
                p_before += p;
                pm_before += p * (x - a);
            } else if (a - x).abs() <= 1e-12 {
                p_at += p;
            }
        }
        let v_left = r_left - r0 - p_before;
        let v_right = v_left - p_at;
        let m_x = r_left * x - r1 - pm_before;
        v_max = v_max.max(v_left.abs()).max(v_right.abs());
        m_max = m_max.max(m_x.abs());
    }
    (v_max, m_max)
}

fn lerp3(a: V3, b: V3, t: f64) -> V3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn project_param_clamped(a: V3, b: V3, p: V3) -> f64 {
    let d = sub3(b, a);
    let l2 = dot3(d, d);
    if l2 <= 0.0 {
        0.0
    } else {
        (dot3(sub3(p, a), d) / l2).clamp(0.0, 1.0)
    }
}

fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot3(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dist3(a: V3, b: V3) -> f64 {
    let d = sub3(a, b);
    dot3(d, d).sqrt()
}

/// Rows x, y, z of the local axes (frame3d's convention).
fn axes(pi: V3, pj: V3, reference: V3) -> Option<(Mat3, f64)> {
    let d = sub3(pj, pi);
    let l = dot3(d, d).sqrt();
    if l == 0.0 {
        return None;
    }
    let x = [d[0] / l, d[1] / l, d[2] / l];
    let along = dot3(reference, x);
    let perp = [reference[0] - along * x[0], reference[1] - along * x[1], reference[2] - along * x[2]];
    let pn = dot3(perp, perp).sqrt();
    if pn <= 1e-6 * dot3(reference, reference).sqrt() {
        return None;
    }
    let z = [perp[0] / pn, perp[1] / pn, perp[2] / pn];
    Some(([x, cross3(z, x), z], l))
}

fn mul(r: &Mat3, v: V3) -> V3 {
    [dot3(r[0], v), dot3(r[1], v), dot3(r[2], v)]
}

fn mul_t(r: &Mat3, v: V3) -> V3 {
    [
        r[0][0] * v[0] + r[1][0] * v[1] + r[2][0] * v[2],
        r[0][1] * v[0] + r[1][1] * v[1] + r[2][1] * v[2],
        r[0][2] * v[0] + r[1][2] * v[1] + r[2][2] * v[2],
    ]
}

fn torsion_constant(b: f64, h: f64) -> f64 {
    let (a, c) = (b.max(h), b.min(h));
    a * c * c * c * (1.0 / 3.0 - 0.21 * (c / a) * (1.0 - c.powi(4) / (12.0 * a.powi(4))))
}

fn node_of(nodes: &mut Vec<V3>, p: V3) -> usize {
    if let Some(k) = nodes.iter().position(|q| dist3(*q, p) <= TOL) {
        return k;
    }
    nodes.push(p);
    nodes.len() - 1
}

/// Returns the index of the nearest node within `TOL` of `p` (ties go to the first node).
fn nearest_node(nodes: &[V3], p: V3) -> Option<usize> {
    nodes
        .iter()
        .enumerate()
        .map(|(k, q)| (k, dist3(*q, p)))
        .filter(|&(_, d)| d <= TOL)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(k, _)| k)
}

/// If `p` projects onto the open interior of segment `pi -> pj` (more than `TOL` from both ends)
/// within perpendicular distance `TOL`, returns `(t, foot, dist)` where `t` is the distance from `pi`.
fn interior_axis_projection(pi: V3, pj: V3, p: V3) -> Option<(f64, V3, f64)> {
    let d = sub3(pj, pi);
    let l = dot3(d, d).sqrt();
    let t = dot3(sub3(p, pi), d) / l;
    if t > TOL && t < l - TOL {
        let foot = [pi[0] + d[0] * t / l, pi[1] + d[1] * t / l, pi[2] + d[2] * t / l];
        let dist = dist3(foot, p);
        if dist <= TOL {
            return Some((t, foot, dist));
        }
    }
    None
}

fn polygon(values: &[f64], what: &str) -> Result<Vec<P2>, String> {
    if values.len() % 2 != 0 || values.len() < 6 {
        return Err(format!("{what}: `boundary` must hold at least three x, y pairs"));
    }
    Ok(values.chunks_exact(2).map(|c| [c[0], c[1]]).collect())
}

/// Replaces "node <k>" by the node id and "member <m>" by the member id in a solver message.
fn translate(msg: &str, members: &[Member]) -> String {
    let mut out = String::new();
    let mut rest = msg;
    loop {
        let next = ["node ", "member "].iter().filter_map(|w| rest.find(w).map(|p| (p, *w))).min();
        let Some((pos, word)) = next else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..pos + word.len()]);
        rest = &rest[pos + word.len()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let k: usize = rest[..digits].parse().unwrap_or(usize::MAX);
            if word == "node " {
                out.push_str(&format!("n{}", k.saturating_add(1)));
            } else if let Some(m) = members.get(k) {
                out.push_str(&m.id);
            } else {
                out.push_str(&rest[..digits]);
            }
            rest = &rest[digits..];
        }
    }
}

fn span_overlap_on_member(
    pi: V3,
    pj: V3,
    section_h: f64,
    is_column: bool,
    p1: V3,
    p2: V3,
) -> Option<(f64, f64)> {
    let d = sub3(pj, pi);
    let l = dot3(d, d).sqrt();
    if l <= TOL {
        return None;
    }
    let u = [d[0] / l, d[1] / l, d[2] / l];
    let on_line = |q: V3| -> Option<f64> {
        let s = dot3(sub3(q, pi), u);
        let foot = [pi[0] + s * u[0], pi[1] + s * u[1], pi[2] + s * u[2]];
        if dist3(q, foot) <= TOL
            || (!is_column
                && (q[0] - foot[0]).hypot(q[1] - foot[1]) <= TOL
                && (q[2] - foot[2]).abs() <= section_h / 2.0 + TOL)
        {
            Some(s)
        } else {
            None
        }
    };
    let (s1, s2) = (on_line(p1)?, on_line(p2)?);
    let (s_lo, s_hi) = (s1.min(s2).max(0.0), s1.max(s2).min(l));
    if s_hi - s_lo > TOL { Some((s_lo, s_hi)) } else { None }
}

fn span_overlap_on_wall(w: &WallData, p1: V3, p2: V3) -> Option<(f64, f64)> {
    if w.len <= TOL {
        return None;
    }
    let u = [(w.b[0] - w.a[0]) / w.len, (w.b[1] - w.a[1]) / w.len];
    let on_line = |q: V3| -> Option<f64> {
        if q[2] < w.z_base - TOL || q[2] > w.z_top + TOL {
            return None;
        }
        let dx = q[0] - w.a[0];
        let dy = q[1] - w.a[1];
        let s = dx * u[0] + dy * u[1];
        let perp = (dx * u[1] - dy * u[0]).abs();
        if perp <= TOL { Some(s) } else { None }
    };
    let (s1, s2) = (on_line(p1)?, on_line(p2)?);
    let (s_lo, s_hi) = (s1.min(s2).max(0.0), s1.max(s2).min(w.len));
    if s_hi - s_lo > TOL { Some((s_lo, s_hi)) } else { None }
}

fn solve(ctx: &EngineContext<'_>) -> Result<Json, EngineError> {
    let entities = ctx.entities();
    let of_kind = |kind: &'static str| entities.iter().filter(move |(_, e)| e.kind == kind);

    // ---------------------------------------------------------------- members as authored
    let level_elevation = |p: &Props<'_, '_>, key: &str| -> Result<(EntityId, f64), EngineError> {
        let l = p.target(key, "Level")?;
        let name = ctx.name(l.id);
        Ok((l.id, p.of(l, &name).num("elevation")?))
    };
    let material = |p: &Props<'_, '_>| -> Result<(f64, f64, f64, f64), EngineError> {
        let m = p.target("material", "Material")?;
        let name = ctx.name(m.id);
        let mp = p.of(m, &name);
        let density = match mp.get("density") {
            None => 0.0,
            Some(Value::Num(x)) if x.is_finite() && *x >= 0.0 => *x,
            Some(_) => return Err(input(format!("Material {name}: `density` must be a non-negative finite number"))),
        };
        Ok((mp.positive("E")?, mp.positive("G")?, mp.positive("fy")?, density))
    };
    let mut physical: Vec<Physical> = Vec::new();
    for (name, e) in entities.iter().filter(|(_, e)| matches!(e.kind.as_str(), "Column" | "Beam" | "Chimney")) {
        let p = Props { ctx, name, e };
        if e.kind == "Chimney" {
            let (x, y) = (p.num("x")?, p.num("y")?);
            let (_, zb) = level_elevation(&p, "level")?;
            let zt = if p.get("top").is_some() {
                level_elevation(&p, "top")?.1
            } else {
                zb + p.positive("height")?
            };
            if zt <= zb + TOL {
                return Err(input(format!("Chimney {name}: top elevation ({zt}) must exceed base elevation ({zb})")));
            }
            let (b, h) = (p.positive("width")?, p.positive("depth")?);
            let (em, gm, fy, density) = if p.get("material").is_some() {
                let m = p.target("material", "Material")?;
                let mname = ctx.name(m.id);
                let mp = p.of(m, &mname);
                let em = if mp.get("E").is_some() { mp.positive("E")? } else { 10e9 };
                let gm = if mp.get("G").is_some() { mp.positive("G")? } else { em / 2.4 };
                let fy = if mp.get("fc").is_some() {
                    mp.positive("fc")?
                } else if mp.get("fy").is_some() {
                    mp.positive("fy")?
                } else {
                    6e6
                };
                let density = match mp.get("density") {
                    None => 0.0,
                    Some(Value::Num(x)) if x.is_finite() && *x >= 0.0 => *x,
                    Some(_) => {
                        return Err(input(format!(
                            "Material {mname}: `density` must be a non-negative finite number"
                        )));
                    }
                };
                (em, gm, fy, density)
            } else {
                (10e9, 10e9 / 2.4, 6e6, 0.0)
            };
            physical.push(Physical {
                entity_id: e.id,
                id: name.clone(),
                start: [x, y, zb],
                end: [x, y, zt],
                b,
                h,
                e: em,
                g: gm,
                fy,
                density,
                reference: [0.0, 1.0, 0.0],
                level: None,
                column: false,
                is_chimney: true,
            });
            continue;
        }
        let (b, h) = (p.positive("section_b")?, p.positive("section_h")?);
        let (em, gm, fy, density) = material(&p)?;
        let column = e.kind == "Column";
        let (start, end, reference, level) = if column {
            let (x, y) = (p.num("x")?, p.num("y")?);
            let (_, zb) = level_elevation(&p, "base")?;
            let (_, zt) = level_elevation(&p, "top")?;
            ([x, y, zb], [x, y, zt], [0.0, 1.0, 0.0], None)
        } else {
            let (lid, z0) = level_elevation(&p, "level")?;
            let z = z0 - p.num_or("z_offset", 0.0)? - h / 2.0;
            ([p.num("x1")?, p.num("y1")?, z], [p.num("x2")?, p.num("y2")?, z], [0.0, 0.0, 1.0], Some(lid))
        };
        physical.push(Physical {
            entity_id: e.id,
            id: name.clone(),
            start,
            end,
            b,
            h,
            e: em,
            g: gm,
            fy,
            density,
            reference,
            level,
            column,
            is_chimney: false,
        });
    }

    // ---------------------------------------------------------------- walls (for snapping, slab/roof transfer, lintels & bearing)
    let mut walls: Vec<WallData> = Vec::new();
    for (name, e) in of_kind("Wall") {
        let p = Props { ctx, name, e };
        let Ok((_, z_lvl)) = level_elevation(&p, "level") else { continue };
        let (Ok(x1), Ok(y1), Ok(x2), Ok(y2), Ok(height)) =
            (p.num("x1"), p.num("y1"), p.num("x2"), p.num("y2"), p.positive("height"))
        else {
            continue;
        };
        let len = (x2 - x1).hypot(y2 - y1);
        if len <= TOL {
            continue;
        }
        let base_offset = p.num_or("base_offset", 0.0).unwrap_or(0.0);
        let z_base = z_lvl + base_offset;
        let z_top = z_base + height;

        let mut total_thickness = 0.0;
        let mut struct_thickness = 0.0;
        let mut core_thickness = 0.0;
        let mut mass_per_area = 0.0;
        let mut core_mass_per_area = 0.0;
        let mut masonry_or_concrete = false;
        let mut has_concrete = false;
        let mut has_core_concrete = false;
        let mut has_core_mc = false;
        let mut has_structural_layer = false;
        let mut has_layer_materials = false;
        let mut material_fc: Option<f64> = None;
        let mut core_fc: Option<f64> = None;
        let mut material_fy: Option<f64> = None;
        let mut core_fy: Option<f64> = None;
        let mut material_e: Option<f64> = None;
        let mut core_e: Option<f64> = None;
        let mut material_g: Option<f64> = None;
        let mut core_g: Option<f64> = None;

        if let Ok(wt) = p.target("type", "WallType") {
            let wt_name = ctx.name(wt.id);
            let wtp = p.of(wt, &wt_name);
            let thicknesses = wtp.nums("layer_thickness").unwrap_or_default();
            let mat_vals = wtp.list("layer_material").unwrap_or(&[]);
            let role_vals = wtp.list("layer_role").unwrap_or(&[]);
            for (idx, &t) in thicknesses.iter().enumerate() {
                if t <= 0.0 {
                    continue;
                }
                total_thickness += t;
                let is_core = matches!(role_vals.get(idx), Some(Value::Text(s)) if s == "core");
                if let Some(Value::Ref(mid)) = mat_vals.get(idx) {
                    if let Some(mat_e) = ctx.document().get(*mid) {
                        has_layer_materials = true;
                        let mc = classify_material(mat_e);
                        mass_per_area += t * mc.density;
                        if is_core {
                            core_mass_per_area += t * mc.density;
                        }
                        if mc.masonry_or_concrete {
                            masonry_or_concrete = true;
                            has_concrete |= mc.is_concrete;
                            struct_thickness += t;
                            if material_fc.is_none() {
                                material_fc = mc.fc;
                            }
                            if material_fy.is_none() {
                                material_fy = mc.fy;
                            }
                            if material_e.is_none() {
                                material_e = mc.e_mod;
                            }
                            if material_g.is_none() {
                                material_g = mc.g_mod;
                            }
                            if is_core {
                                has_core_mc = true;
                                has_core_concrete |= mc.is_concrete;
                                core_thickness += t;
                                if core_fc.is_none() {
                                    core_fc = mc.fc;
                                }
                                if core_fy.is_none() {
                                    core_fy = mc.fy;
                                }
                                if core_e.is_none() {
                                    core_e = mc.e_mod;
                                }
                                if core_g.is_none() {
                                    core_g = mc.g_mod;
                                }
                            }
                        }
                        if mc.is_structural {
                            has_structural_layer = true;
                        }
                    }
                }
            }
        }
        if struct_thickness <= 0.0 {
            struct_thickness = total_thickness;
        }
        let bearing_thickness = if has_core_mc { core_thickness } else { struct_thickness };
        let wall_mass_per_area = if has_core_mc { core_mass_per_area } else { mass_per_area };
        let (eff_fc, eff_fy, eff_e, eff_g, eff_concrete, default_fc) = if has_core_mc {
            (
                core_fc,
                core_fy.or(material_fy),
                core_e.or(material_e),
                core_g.or(material_g),
                has_core_concrete,
                if has_core_concrete { 25e6 } else { 5e6 },
            )
        } else {
            (
                material_fc,
                material_fy,
                material_e,
                material_g,
                has_concrete,
                if has_concrete { 25e6 } else { 5e6 },
            )
        };
        let load_bearing = match e.props.get("load_bearing") {
            Some(Value::Bool(b)) => *b,
            _ => {
                if has_layer_materials {
                    has_structural_layer && total_thickness >= 0.08
                } else {
                    total_thickness >= 0.15
                }
            }
        };
        walls.push(WallData {
            entity_id: e.id,
            id: name.clone(),
            a: [x1, y1],
            b: [x2, y2],
            len,
            z_base,
            z_top,
            height,
            total_thickness,
            struct_thickness,
            bearing_thickness,
            mass_per_area,
            wall_mass_per_area,
            material_fc: eff_fc,
            material_fy: eff_fy,
            default_fc,
            is_concrete: eff_concrete,
            e_mod: eff_e,
            g_mod: eff_g,
            masonry_or_concrete,
            load_bearing,
            tributary: None,
            roof_weight: 0.0,
            dist_loads: Vec::new(),
            point_loads: Vec::new(),
        });
    }

    // ---------------------------------------------------------------- slab geometry (for PointLoad landing, FEM & punching shear)
    struct SlabGeom {
        entity_id: EntityId,
        id: String,
        level: Option<EntityId>,
        z_slab: f64,
        thickness: f64,
        outer: Result<Vec<P2>, String>,
        holes: Vec<Vec<P2>>,
        e: f64,
        nu: f64,
        g: f64,
        fc: f64,
        density: f64,
        area_loads: Vec<(String, f64)>,
        point_loads: Vec<(String, f64, f64, f64)>,
    }
    let has_any_slab = of_kind("Slab").next().is_some();
    let host_graph = has_any_slab.then(|| &ctx.model().host_interface_graph);
    let mut slab_geoms: Vec<SlabGeom> = Vec::new();
    for (name, e) in of_kind("Slab") {
        let p = Props { ctx, name, e };
        let (level, z_slab) = match level_elevation(&p, "level") {
            Ok((lid, z)) => (Some(lid), z),
            Err(err) => {
                slab_geoms.push(SlabGeom {
                    entity_id: e.id,
                    id: name.clone(),
                    level: None,
                    z_slab: 0.0,
                    thickness: 0.0,
                    outer: Err(err.message().to_string()),
                    holes: Vec::new(),
                    e: 30e9,
                    nu: 0.2,
                    g: 12.5e9,
                    fc: 30e6,
                    density: 0.0,
                    area_loads: Vec::new(),
                    point_loads: Vec::new(),
                });
                continue;
            }
        };
        let thickness = p.num_or("thickness", 0.0).unwrap_or(0.0).max(0.0);
        let outer = p
            .nums("boundary")
            .map_err(|err| err.message().to_string())
            .and_then(|vals| polygon(&vals, &format!("Slab {name}")));
        let mut holes: Vec<Vec<P2>> = Vec::new();
        let mut hole_err: Option<String> = None;
        for (hn, he) in of_kind("SlabOpening") {
            if matches!(he.props.get("host"), Some(Value::Ref(h)) if *h == e.id) {
                let hp = Props { ctx, name: hn, e: he };
                match hp
                    .nums("boundary")
                    .map_err(|err| err.message().to_string())
                    .and_then(|vals| polygon(&vals, &format!("SlabOpening {hn}")))
                {
                    Ok(poly) => holes.push(poly),
                    Err(msg) => {
                        if hole_err.is_none() {
                            hole_err = Some(msg);
                        }
                    }
                }
            }
        }
        if let Some(hg) = host_graph {
            for av in hg.auto_void_polygons_for(e.id) {
                if av.len() >= 3 {
                    holes.push(av.into_iter().map(|pt| [pt[0], pt[1]]).collect());
                }
            }
        }
        let outer = match (outer, hole_err) {
            (Ok(poly), None) => Ok(poly),
            (Err(msg), _) => Err(msg),
            (Ok(_), Some(msg)) => Err(msg),
        };
        let (mut e_mod, mut g_opt, mut fc_val, mut density, mut default_nu) =
            (30e9_f64, None, 30e6_f64, 0.0_f64, 0.2_f64);
        if let Ok(mat_e) = p.target("material", "Material") {
            let name_lc = match mat_e.props.get("name") {
                Some(Value::Text(s)) => s.to_ascii_lowercase(),
                _ => String::new(),
            };
            let hatch_lc = match mat_e.props.get("hatch_pattern") {
                Some(Value::Text(s)) => s.to_ascii_lowercase(),
                _ => String::new(),
            };
            if hatch_lc == "steel" || name_lc.contains("steel") {
                default_nu = 0.3;
            }
            if let Some(Value::Num(x)) = mat_e.props.get("E") {
                if x.is_finite() && *x > 0.0 {
                    e_mod = *x;
                }
            }
            if let Some(Value::Num(x)) = mat_e.props.get("G") {
                if x.is_finite() && *x > 0.0 {
                    g_opt = Some(*x);
                }
            }
            if let Some(Value::Num(x)) = mat_e.props.get("fc") {
                if x.is_finite() && *x > 0.0 {
                    fc_val = *x;
                }
            }
            if let Some(Value::Num(x)) = mat_e.props.get("density") {
                if x.is_finite() && *x >= 0.0 {
                    density = *x;
                }
            }
        }
        let (nu, g_mod) = slab_fem::isotropic_nu_g(e_mod, g_opt, default_nu);
        slab_geoms.push(SlabGeom {
            entity_id: e.id,
            id: name.clone(),
            level,
            z_slab,
            thickness,
            outer,
            holes,
            e: e_mod,
            nu,
            g: g_mod,
            fc: fc_val,
            density,
            area_loads: Vec::new(),
            point_loads: Vec::new(),
        });
    }

    // Analytical beam-to-column snapping: when a beam end falls within a column's cross-section
    // footprint and its top or centroid lies within `h/2 + TOL` of the column top, snap directly
    // to the column top node (preventing spurious short `#2` column stubs). Otherwise, snap
    // face-connected ends to the column axis if not already meeting another member.
    let col_boxes: Vec<(usize, f64, f64, f64, f64, f64, f64)> = physical
        .iter()
        .enumerate()
        .filter(|(_, m)| m.column)
        .map(|(i, m)| {
            let (zb, zt) = if m.start[2] <= m.end[2] { (m.start[2], m.end[2]) } else { (m.end[2], m.start[2]) };
            (i, m.start[0], m.start[1], zb, zt, m.b, m.h)
        })
        .collect();
    let orig_segs: Vec<(V3, V3)> = physical.iter().map(|m| (m.start, m.end)).collect();
    let seg_dist = |p: V3, a: V3, b: V3| -> f64 {
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
        let ab2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
        let t = if ab2 > 1e-18 {
            ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / ab2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dx = p[0] - (a[0] + t * ab[0]);
        let dy = p[1] - (a[1] + t * ab[1]);
        let dz = p[2] - (a[2] + t * ab[2]);
        (dx * dx + dy * dy + dz * dz).sqrt()
    };
    for bi in 0..physical.len() {
        if physical[bi].is_vertical() {
            continue;
        }
        let bh = physical[bi].h;
        for end_idx in 0..2 {
            let pt = if end_idx == 0 { physical[bi].start } else { physical[bi].end };
            let beam_top = pt[2] + bh / 2.0;
            // First check top-of-column snap (applies even if the beam end already sits on the
            // column axis at `zt - h/2`, avoiding a stub split between `zt - h/2` and `zt`).
            let top_match = col_boxes
                .iter()
                .filter(|&&(_, cx, cy, zb, zt, cb, ch)| {
                    (pt[0] - cx).abs() <= cb / 2.0 + TOL
                        && (pt[1] - cy).abs() <= ch / 2.0 + TOL
                        && pt[2] >= zb - bh - TOL
                        && pt[2] <= zt + bh / 2.0 + TOL
                        && ((beam_top - zt).abs() <= bh / 2.0 + TOL || (pt[2] - zt).abs() <= bh / 2.0 + TOL)
                })
                .min_by(|a, b| {
                    let da = (beam_top - a.4).abs().min((pt[2] - a.4).abs());
                    let db = (beam_top - b.4).abs().min((pt[2] - b.4).abs());
                    da.total_cmp(&db)
                        .then_with(|| (pt[0] - a.1).hypot(pt[1] - a.2).total_cmp(&(pt[0] - b.1).hypot(pt[1] - b.2)))
                });
            if let Some(&(_, cx, cy, _, zt, _, _)) = top_match {
                let snapped = [cx, cy, zt];
                if end_idx == 0 {
                    physical[bi].start = snapped;
                } else {
                    physical[bi].end = snapped;
                }
                continue;
            }
            let near_other = orig_segs
                .iter()
                .enumerate()
                .any(|(oi, &(a, b))| oi != bi && seg_dist(pt, a, b) <= TOL);
            if near_other {
                continue;
            }
            if let Some(&(_, cx, cy, zb, zt, _, _)) = col_boxes
                .iter()
                .filter(|&&(_, cx, cy, zb, zt, cb, ch)| {
                    (pt[0] - cx).abs() <= cb / 2.0 + TOL
                        && (pt[1] - cy).abs() <= ch / 2.0 + TOL
                        && pt[2] >= zb - TOL
                        && pt[2] <= zt + bh / 2.0 + TOL
                })
                .min_by(|a, b| (pt[0] - a.1).hypot(pt[1] - a.2).total_cmp(&(pt[0] - b.1).hypot(pt[1] - b.2)))
            {
                let snapped = [cx, cy, pt[2].clamp(zb, zt)];
                if end_idx == 0 {
                    physical[bi].start = snapped;
                } else {
                    physical[bi].end = snapped;
                }
            }
        }
    }

    // ---------------------------------------------------------------- nodes, point loads and splitting
    let mut nodes: Vec<V3> = Vec::new();
    let ends: Vec<(usize, usize)> = physical
        .iter()
        .map(|m| {
            let i = node_of(&mut nodes, m.start);
            let j = node_of(&mut nodes, m.end);
            (i, j)
        })
        .collect();
    for (m, &(i, j)) in physical.iter().zip(&ends) {
        if i == j {
            return Err(input(format!("{} has zero length (its ends merge within {TOL})", m.id)));
        }
    }
    let mut point_loads: Vec<(usize, String, [f64; 6])> = Vec::new();
    // Horizontal lateral loads `(case, x, y, z, fx, fy)` for rigid-diaphragm shear-wall distribution.
    let mut lateral_loads: Vec<(String, f64, f64, f64, f64, f64)> = Vec::new();
    for (name, e) in of_kind("PointLoad") {
        let p = Props { ctx, name, e };
        let mut f = [0.0; 6];
        for (v, key) in f.iter_mut().zip(["fx", "fy", "fz", "mx", "my", "mz"]) {
            *v = p.num_or(key, 0.0)?;
        }
        let case = p.text("case")?;

        if let Some(snap_val) = p.get("snap_to") {
            let tid = match snap_val {
                Value::Ref(id) => *id,
                _ => return Err(input(format!("PointLoad {name}: `snap_to` must be a Ref"))),
            };
            let resolve_t = |p0: V3, p1: V3| -> Result<f64, EngineError> {
                if p.get("t").is_some() {
                    let t = p.num("t")?;
                    if !(0.0..=1.0).contains(&t) {
                        return Err(input(format!("PointLoad {name}: `t` must lie in [0, 1] (got {t})")));
                    }
                    Ok(t)
                } else if p.get("x").is_some() || p.get("y").is_some() || p.get("z").is_some() {
                    let raw = [p.num("x")?, p.num("y")?, p.num("z")?];
                    Ok(project_param_clamped(p0, p1, raw))
                } else {
                    Ok(0.5)
                }
            };
            if let Some(pi) = physical.iter().position(|m| m.entity_id == tid) {
                let (i, j) = ends[pi];
                let (p0, p1) = (nodes[i], nodes[j]);
                let t = resolve_t(p0, p1)?;
                let pt = lerp3(p0, p1, t);
                let k = if let Some(k) = nearest_node(&nodes, pt) {
                    k
                } else {
                    nodes.push(pt);
                    nodes.len() - 1
                };
                if f[0] != 0.0 || f[1] != 0.0 {
                    lateral_loads.push((case.clone(), pt[0], pt[1], pt[2], f[0], f[1]));
                }
                point_loads.push((k, case, f));
            } else if let Some(wi) = walls.iter().position(|w| w.entity_id == tid) {
                let w = &walls[wi];
                let (p0, p1) = ([w.a[0], w.a[1], w.z_top], [w.b[0], w.b[1], w.z_top]);
                let t = resolve_t(p0, p1)?;
                let s = t * w.len;
                let pt = lerp3(p0, p1, t);
                if f[0] != 0.0 || f[1] != 0.0 {
                    lateral_loads.push((case.clone(), pt[0], pt[1], pt[2], f[0], f[1]));
                }
                walls[wi].point_loads.push((case, s, -f[2]));
            } else {
                return Err(input(format!(
                    "PointLoad {name}: `snap_to` must reference a Beam, Column, or Wall"
                )));
            }
        } else {
            let pt = [p.num("x")?, p.num("y")?, p.num("z")?];
            let frame_hit = if let Some(k) = nearest_node(&nodes, pt) {
                Some(k)
            } else {
                let best = ends
                    .iter()
                    .filter_map(|&(i, j)| interior_axis_projection(nodes[i], nodes[j], pt))
                    .min_by(|a, b| a.2.total_cmp(&b.2));
                best.map(|(_, foot, _)| {
                    if let Some(k) = nearest_node(&nodes, foot) {
                        k
                    } else {
                        nodes.push(foot);
                        nodes.len() - 1
                    }
                })
            };
            if let Some(k) = frame_hit {
                if f[0] != 0.0 || f[1] != 0.0 {
                    lateral_loads.push((case.clone(), nodes[k][0], nodes[k][1], nodes[k][2], f[0], f[1]));
                }
                point_loads.push((k, case, f));
            } else if let Some(si) = slab_geoms.iter().position(|sg| {
                sg.outer.as_ref().is_ok_and(|outer| {
                    pt[2] >= sg.z_slab - sg.thickness - 0.10
                        && pt[2] <= sg.z_slab + 0.10
                        && slab_fem::point_in_slab_region([pt[0], pt[1]], outer, &sg.holes, 1e-4)
                })
            }) {
                if f[0] != 0.0 || f[1] != 0.0 {
                    lateral_loads.push((case.clone(), pt[0], pt[1], pt[2], f[0], f[1]));
                }
                if f[2] != 0.0 {
                    slab_geoms[si].point_loads.push((case, pt[0], pt[1], f[2]));
                }
            } else {
                return Err(input(format!(
                    "PointLoad {name}: no analytical node or member axis within {TOL} of {pt:?}"
                )));
            }
        }
    }
    let mut members: Vec<Member> = Vec::new();
    for (m, &(i, j)) in physical.iter().zip(&ends) {
        let (pi, pj) = (nodes[i], nodes[j]);
        let mut inner: Vec<(f64, usize)> = Vec::new();
        for (k, &p) in nodes.iter().enumerate() {
            if k == i || k == j {
                continue;
            }
            if let Some((t, _, _)) = interior_axis_projection(pi, pj, p) {
                inner.push((t, k));
            }
        }
        inner.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut chain = vec![i];
        chain.extend(inner.iter().map(|&(_, k)| k));
        chain.push(j);
        let k_total = chain.len() - 1;
        let (b, h) = (m.b, m.h);
        let s = Section3 {
            e: m.e,
            g: m.g,
            a: b * h,
            iy: b * h * h * h / 12.0,
            iz: h * b * b * b / 12.0,
            j: torsion_constant(b, h),
            asy: None,
            asz: None,
        };
        for (n, w) in chain.windows(2).enumerate() {
            let id = if k_total == 1 { m.id.clone() } else { format!("{}#{}", m.id, n + 1) };
            let (r, length) = axes(nodes[w[0]], nodes[w[1]], m.reference)
                .ok_or_else(|| input(format!("{id}: degenerate axis or reference vector")))?;
            members.push(Member {
                source_entity: m.entity_id,
                id,
                i: w[0],
                j: w[1],
                s,
                wy: b * h * h / 6.0,
                wz: h * b * b / 6.0,
                fy: m.fy,
                density: m.density,
                section_h: h,
                is_vertical: m.is_vertical(),
                r,
                length,
                level: m.level,
                span: Vec::new(),
                tributary: None,
            });
        }
    }

    let mut frame = Frame3::new();
    for p in &nodes {
        frame.add_node(p[0], p[1], p[2]);
    }
    for m in &members {
        // The local z row is the member's reference direction made orthogonal to its axis.
        frame.add_member(m.i, m.j, m.s, m.r[2]);
    }

    // ---------------------------------------------------------------- supports
    let mut restraints: Vec<[bool; 6]> = vec![[false; 6]; nodes.len()];
    let base = physical.iter().filter(|m| m.is_vertical()).map(|m| m.start[2]).fold(f64::INFINITY, f64::min);
    for (m, &(i, _)) in physical.iter().zip(&ends) {
        if m.is_vertical() && (m.start[2] - base).abs() <= TOL {
            restraints[i] = [true; 6];
        }
    }
    let mut overrides: HashMap<usize, [bool; 6]> = HashMap::new();
    for (name, e) in of_kind("Support") {
        let p = Props { ctx, name, e };
        let pt = [p.num("x")?, p.num("y")?, p.num("z")?];
        let k = nearest_node(&nodes, pt).or_else(|| {
            // Allow Support authored at a Beam's level datum / top or soffit face (within section_h/2).
            physical
                .iter()
                .zip(&ends)
                .filter(|(m, _)| !m.is_vertical())
                .flat_map(|(m, &(i, j))| [(i, m.h), (j, m.h)])
                .filter_map(|(k, h)| {
                    let q = nodes[k];
                    let dxy = (pt[0] - q[0]).hypot(pt[1] - q[1]);
                    let dz = (pt[2] - q[2]).abs();
                    if dxy <= TOL && dz <= h / 2.0 + TOL { Some((k, dz)) } else { None }
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(k, _)| k)
        }).ok_or_else(|| input(format!("Support {name}: no analytical node within {TOL} of {pt:?}")))?;
        let mut flags = [false; 6];
        for (f, key) in flags.iter_mut().zip(["ux", "uy", "uz", "rx", "ry", "rz"]) {
            *f = p.flag(key)?;
        }
        let entry = overrides.entry(k).or_insert([false; 6]);
        for (a, b) in entry.iter_mut().zip(flags) {
            *a |= b;
        }
    }
    let mut resolved_supports: Vec<(V3, [bool; 6])> = Vec::new();
    for (k, f) in overrides {
        restraints[k] = f;
    }
    for (k, r) in restraints.iter().enumerate() {
        if r.iter().any(|&b| b) {
            frame.fix(k, *r);
            if r[2] {
                resolved_supports.push((nodes[k], *r));
            }
        }
    }

    // ---------------------------------------------------------------- point loads
    for (k, case, f) in point_loads {
        frame.load(k, &case, f);
    }

    // ---------------------------------------------------------------- line loads
    for (name, e) in of_kind("LineLoad") {
        let p = Props { ctx, name, e };
        let dir = [p.num_or("fx", 0.0)?, p.num_or("fy", 0.0)?, p.num_or("fz", 0.0)?];
        let case = p.text("case")?;
        let has_coords = ["x1", "y1", "z1", "x2", "y2", "z2"].iter().any(|k| p.get(k).is_some());
        let span_pts = if has_coords {
            let p1 = [p.num("x1")?, p.num("y1")?, p.num("z1")?];
            let p2 = [p.num("x2")?, p.num("y2")?, p.num("z2")?];
            if dist3(p1, p2) <= TOL {
                return Err(input(format!("LineLoad {name}: span endpoints coincide")));
            }
            Some((p1, p2))
        } else {
            None
        };

        if let Some(host_val) = p.get("host") {
            let hid = match host_val {
                Value::Ref(id) => *id,
                _ => return Err(input(format!("LineLoad {name}: `host` must be a Ref"))),
            };
            let mut matched_beam = false;
            for m in &mut members {
                if m.source_entity != hid {
                    continue;
                }
                matched_beam = true;
                let profile = if let Some((p1, p2)) = span_pts {
                    let pi = nodes[m.i];
                    let pj = nodes[m.j];
                    let d = sub3(pj, pi);
                    let u = [d[0] / m.length, d[1] / m.length, d[2] / m.length];
                    let s1 = dot3(sub3(p1, pi), u);
                    let s2 = dot3(sub3(p2, pi), u);
                    let (s_lo, s_hi) = (s1.min(s2).max(0.0), s1.max(s2).min(m.length));
                    if s_hi - s_lo > TOL { vec![(s_lo, 1.0), (s_hi, 1.0)] } else { Vec::new() }
                } else {
                    vec![(0.0, 1.0), (m.length, 1.0)]
                };
                if (dir[0] != 0.0 || dir[1] != 0.0) && profile.len() == 2 {
                    let (s_lo, s_hi) = (profile[0].0, profile[1].0);
                    let span_len = s_hi - s_lo;
                    let mid = lerp3(nodes[m.i], nodes[m.j], (0.5 * (s_lo + s_hi)) / m.length);
                    lateral_loads.push((case.clone(), mid[0], mid[1], mid[2], dir[0] * span_len, dir[1] * span_len));
                }
                apply_member_span_load(&mut frame, m, &case, dir, profile);
            }
            if !matched_beam {
                if let Some(wi) = walls.iter().position(|w| w.entity_id == hid) {
                    let w = &walls[wi];
                    let (s_lo, s_hi) = if let Some((p1, p2)) = span_pts {
                        let u = [(w.b[0] - w.a[0]) / w.len, (w.b[1] - w.a[1]) / w.len];
                        let s1 = (p1[0] - w.a[0]) * u[0] + (p1[1] - w.a[1]) * u[1];
                        let s2 = (p2[0] - w.a[0]) * u[0] + (p2[1] - w.a[1]) * u[1];
                        (s1.min(s2).max(0.0), s1.max(s2).min(w.len))
                    } else {
                        (0.0, w.len)
                    };
                    if s_hi - s_lo > TOL {
                        if dir[0] != 0.0 || dir[1] != 0.0 {
                            let tm = 0.5 * (s_lo + s_hi) / w.len;
                            let mx = w.a[0] + tm * (w.b[0] - w.a[0]);
                            let my = w.a[1] + tm * (w.b[1] - w.a[1]);
                            let span_len = s_hi - s_lo;
                            lateral_loads.push((case.clone(), mx, my, w.z_top, dir[0] * span_len, dir[1] * span_len));
                        }
                        walls[wi].dist_loads.push((case, vec![(s_lo, -dir[2]), (s_hi, -dir[2])]));
                    }
                } else {
                    return Err(input(format!("LineLoad {name}: `host` must reference a Beam or Wall")));
                }
            }
        } else if let Some((p1, p2)) = span_pts {
            let mut matched = false;
            for m in &mut members {
                if let Some((s_lo, s_hi)) =
                    span_overlap_on_member(nodes[m.i], nodes[m.j], m.section_h, m.is_vertical, p1, p2)
                {
                    matched = true;
                    if dir[0] != 0.0 || dir[1] != 0.0 {
                        let span_len = s_hi - s_lo;
                        let mid = lerp3(nodes[m.i], nodes[m.j], (0.5 * (s_lo + s_hi)) / m.length);
                        lateral_loads.push((case.clone(), mid[0], mid[1], mid[2], dir[0] * span_len, dir[1] * span_len));
                    }
                    apply_member_span_load(&mut frame, m, &case, dir, vec![(s_lo, 1.0), (s_hi, 1.0)]);
                }
            }
            for w in &mut walls {
                if let Some((s_lo, s_hi)) = span_overlap_on_wall(w, p1, p2) {
                    matched = true;
                    if dir[0] != 0.0 || dir[1] != 0.0 {
                        let tm = 0.5 * (s_lo + s_hi) / w.len;
                        let mx = w.a[0] + tm * (w.b[0] - w.a[0]);
                        let my = w.a[1] + tm * (w.b[1] - w.a[1]);
                        let span_len = s_hi - s_lo;
                        lateral_loads.push((case.clone(), mx, my, w.z_top, dir[0] * span_len, dir[1] * span_len));
                    }
                    w.dist_loads.push((case.clone(), vec![(s_lo, -dir[2]), (s_hi, -dir[2])]));
                }
            }
            if !matched {
                return Err(input(format!(
                    "LineLoad {name}: explicit span {p1:?}..{p2:?} matches no analytical member or Wall"
                )));
            }
        } else {
            return Err(input(format!(
                "LineLoad {name}: must specify either `host` or explicit `x1,y1,z1..x2,y2,z2`"
            )));
        }
    }

    // ---------------------------------------------------------------- slabs and tributary areas
    #[derive(Clone, Copy)]
    enum SlabSupport {
        Member(usize),
        Wall(usize),
    }
    struct SlabInfo {
        /// Supporting beams/walls and their tributary partition.
        part: Result<Option<(Vec<SlabSupport>, tributary::Partition)>, String>,
        /// True if at least one `Column` supports or meets this slab from below.
        has_column_support: bool,
    }
    let loaded_slabs: std::collections::HashSet<EntityId> = of_kind("AreaLoad")
        .filter_map(|(_, e)| match e.props.get("host") {
            Some(Value::Ref(id)) => Some(*id),
            _ => None,
        })
        .collect();
    let column_supports_slab = |sg: &SlabGeom, m: &Physical| -> bool {
        if !m.column {
            return false;
        }
        let (zb, zt) = if m.start[2] <= m.end[2] { (m.start[2], m.end[2]) } else { (m.end[2], m.start[2]) };
        if zb >= sg.z_slab - sg.thickness - 0.05 || zt < sg.z_slab - sg.thickness - 0.10 {
            return false;
        }
        let Ok(outer) = &sg.outer else { return false };
        let tol = 0.5 * m.b.max(m.h) + 0.05;
        slab_fem::point_in_slab_region([m.start[0], m.start[1]], outer, &sg.holes, tol)
    };
    let mut slabs: HashMap<EntityId, SlabInfo> = HashMap::new();
    for sg in &slab_geoms {
        let has_area_load = loaded_slabs.contains(&sg.entity_id);
        let has_column_support = physical.iter().any(|m| column_supports_slab(sg, m));
        let part = (|| -> Result<Option<(Vec<SlabSupport>, tributary::Partition)>, String> {
            let Some(level) = sg.level else {
                return Err(sg.outer.as_ref().err().cloned().unwrap_or_else(|| "missing `level`".into()));
            };
            let outer = sg.outer.as_ref().map_err(Clone::clone)?;
            let mut support: Vec<SlabSupport> = (0..members.len())
                .filter(|&k| members[k].level == Some(level))
                .map(SlabSupport::Member)
                .collect();
            if has_area_load {
                for (wi, w) in walls.iter().enumerate() {
                    // A load-bearing wall supports a slab if it rises from below to the slab soffit/datum.
                    if w.load_bearing
                        && w.z_base < sg.z_slab - TOL
                        && w.z_top >= sg.z_slab - sg.thickness - 0.05
                        && w.z_top <= sg.z_slab + 0.05
                    {
                        support.push(SlabSupport::Wall(wi));
                    }
                }
            }
            if support.is_empty() {
                return Ok(None);
            }
            let segs: Vec<Segment> = support
                .iter()
                .map(|&s| match s {
                    SlabSupport::Member(k) => {
                        let (a, b) = (nodes[members[k].i], nodes[members[k].j]);
                        Segment { a: [a[0], a[1]], b: [b[0], b[1]] }
                    }
                    SlabSupport::Wall(wi) => Segment { a: walls[wi].a, b: walls[wi].b },
                })
                .collect();
            let part = tributary::partition(outer, &sg.holes, &segs);
            Ok(Some((support, part)))
        })();
        if let Ok(Some((support, part))) = &part {
            for (n, &sup) in support.iter().enumerate() {
                let area = part.area(n);
                match sup {
                    SlabSupport::Member(k) => *members[k].tributary.get_or_insert(0.0) += area,
                    SlabSupport::Wall(wi) => {
                        if area > 1e-12 {
                            *walls[wi].tributary.get_or_insert(0.0) += area;
                        }
                    }
                }
            }
        }
        slabs.insert(sg.entity_id, SlabInfo { part, has_column_support });
    }

    // ---------------------------------------------------------------- area loads
    for (name, e) in of_kind("AreaLoad") {
        let p = Props { ctx, name, e };
        let slab = p.target("host", "Slab")?;
        let q = p.num("pressure")?;
        let case = p.text("case")?;
        if let Some(sg) = slab_geoms.iter_mut().find(|sg| sg.entity_id == slab.id) {
            sg.area_loads.push((case.clone(), q));
        }
        let info = &slabs[&slab.id];
        let (support, part) = match &info.part {
            Err(msg) => return Err(EngineError::Input(msg.clone())),
            Ok(None) if info.has_column_support => {
                // Pure column-supported flat slab: handled directly by Mindlin–Reissner slab FEM & punching shear.
                continue;
            }
            Ok(None) => {
                return Err(input(format!(
                    "AreaLoad {name}: slab {} has no supporting Beam, load-bearing Wall, or Column on its Level",
                    ctx.name(slab.id)
                )))
            }
            Ok(Some(x)) => x,
        };
        let dir = [0.0, 0.0, -q];
        for (n, &sup) in support.iter().enumerate() {
            let profile = &part.profiles[n];
            if profile.is_empty() {
                continue;
            }
            match sup {
                SlabSupport::Member(k) => {
                    apply_member_span_load(&mut frame, &mut members[k], &case, dir, profile.clone());
                }
                SlabSupport::Wall(wi) => {
                    let scaled: Vec<(f64, f64)> = profile.iter().map(|&(s, w)| (s, q * w)).collect();
                    walls[wi].dist_loads.push((case.clone(), scaled));
                }
            }
        }
        for &(n, end, area) in &part.caps {
            match support[n] {
                SlabSupport::Member(k) => {
                    let m = &members[k];
                    let node = if end == 0 { m.i } else { m.j };
                    frame.load(node, &case, [0.0, 0.0, -q * area, 0.0, 0.0, 0.0]);
                }
                SlabSupport::Wall(wi) => {
                    let s = if end == 0 { 0.0 } else { walls[wi].len };
                    walls[wi].point_loads.push((case.clone(), s, q * area));
                }
            }
        }
    }

    // ---------------------------------------------------------------- combinations
    let mut combos: Vec<LoadCombination> = Vec::new();
    for (name, e) in of_kind("LoadCombination") {
        let p = Props { ctx, name, e };
        let cname = p.text("name")?;
        let cases = p.texts("cases")?;
        let factors = p.nums("factors")?;
        if cases.len() != factors.len() {
            return Err(input(format!(
                "LoadCombination {name}: {} cases but {} factors",
                cases.len(),
                factors.len()
            )));
        }
        if combos.iter().any(|c| c.name == cname) {
            return Err(input(format!("two LoadCombinations are named {cname:?}")));
        }
        let c = LoadCombination { name: cname, factors: cases.into_iter().zip(factors).collect() };
        frame.add_combination(c.clone());
        combos.push(c);
    }

    // ---------------------------------------------------------------- member gravity self-weight
    // Automatically inject `w = ρ · A · g` (global -z) into dead load cases (`"dead"` / `"DL"`,
    // case-insensitive) referenced by combinations so dead-only models (including standalone
    // chimneys, columns, and beams) develop real vertical reactions. Zero density yields zero load.
    let mut self_weight_cases: Vec<String> = Vec::new();
    for c in &combos {
        if c.factors.iter().any(|(name, _)| self_weight_cases.iter().any(|dc| dc == name)) {
            continue;
        }
        if let Some((dc, _)) = c.factors.iter().find(|(name, _)| is_self_weight_case(name)) {
            self_weight_cases.push(dc.clone());
        }
    }
    for dc in &self_weight_cases {
        for m in &mut members {
            let w = m.density * m.s.a * GRAVITY;
            if w > 0.0 {
                apply_member_span_load(&mut frame, m, dc, [0.0, 0.0, -w], vec![(0.0, 1.0), (m.length, 1.0)]);
            }
        }
    }

    let results = frame
        .analyze()
        .map_err(|e| EngineError::Failed(format!("struct: analysis failed: {}", translate(&e, &members))))?;

    // ---------------------------------------------------------------- recovery
    let factor = |c: &LoadCombination, case: &str| -> f64 {
        c.factors.iter().filter(|(n, _)| n == case).map(|(_, f)| f).sum()
    };
    let stations = ENVELOPE_STATIONS;
    let mut member_rows = Vec::with_capacity(members.len());
    for (k, m) in members.iter().enumerate() {
        let l = m.length;
        let xs: Vec<f64> = (0..stations).map(|n| l * n as f64 / (stations - 1) as f64).collect();
        // Per span load and station: (∫w, ∫(x−s)w, clamped deflection).
        let pre: Vec<Vec<(f64, f64, f64)>> = m
            .span
            .iter()
            .map(|sl| {
                xs.iter()
                    .map(|&x| {
                        let (r0, r1) = span::resultants(&sl.profile, x);
                        (r0, r1, span::clamped_deflection(&sl.profile, l, x))
                    })
                    .collect()
            })
            .collect();
        let mut lo = [0.0f64; 6];
        let mut hi = [0.0f64; 6];
        let (mut deflection, mut util) = (0.0f64, 0.0f64);
        for (ci, c) in combos.iter().enumerate() {
            let mut f = results.member_end_forces(&c.name, k);
            let fac: Vec<f64> = m.span.iter().map(|sl| factor(c, &sl.case)).collect();
            for (sl, &a) in m.span.iter().zip(&fac) {
                for (v, e) in f.iter_mut().zip(sl.equivalent) {
                    *v -= a * e;
                }
            }
            let (di, dj) = (results.displacement(&c.name, m.i), results.displacement(&c.name, m.j));
            let (u1, t1) = (mul(&m.r, [di[0], di[1], di[2]]), mul(&m.r, [di[3], di[4], di[5]]));
            let (u2, t2) = (mul(&m.r, [dj[0], dj[1], dj[2]]), mul(&m.r, [dj[3], dj[4], dj[5]]));
            for (n, &x) in xs.iter().enumerate() {
                let mut act = [-f[0], -f[1], -f[2], -f[3], -f[4] - x * f[2], -f[5] + x * f[1]];
                let (mut vp, mut wp) = (0.0, 0.0);
                for ((sl, &a), p) in m.span.iter().zip(&fac).zip(&pre) {
                    let (r0, r1, cd) = p[n];
                    let c3 = [a * sl.local[0], a * sl.local[1], a * sl.local[2]];
                    act[0] -= c3[0] * r0;
                    act[1] -= c3[1] * r0;
                    act[2] -= c3[2] * r0;
                    act[4] -= c3[2] * r1;
                    act[5] += c3[1] * r1;
                    vp += c3[1] * cd;
                    wp += c3[2] * cd;
                }
                for q in 0..6 {
                    if ci == 0 && n == 0 {
                        lo[q] = act[q];
                        hi[q] = act[q];
                    } else {
                        lo[q] = lo[q].min(act[q]);
                        hi[q] = hi[q].max(act[q]);
                    }
                }
                util = util.max(
                    act[0].abs() / (m.s.a * m.fy) + act[4].abs() / (m.wy * m.fy) + act[5].abs() / (m.wz * m.fy),
                );
                // Transverse field relative to the chord: Hermite part plus the clamped span part.
                let xi = x / l;
                let (h2, h4) = (l * (xi - 2.0 * xi * xi + xi * xi * xi), l * (xi * xi * xi - xi * xi));
                let (h1, h3) = (1.0 - 3.0 * xi * xi + 2.0 * xi * xi * xi, 3.0 * xi * xi - 2.0 * xi * xi * xi);
                let v = (h1 - (1.0 - xi)) * u1[1] + (h3 - xi) * u2[1] + h2 * t1[2] + h4 * t2[2] + vp / (m.s.e * m.s.iz);
                let w = (h1 - (1.0 - xi)) * u1[2] + (h3 - xi) * u2[2] - h2 * t1[1] - h4 * t2[1] + wp / (m.s.e * m.s.iy);
                deflection = deflection.max(v.hypot(w));
            }
        }
        member_rows.push(json!({
            "id": m.id,
            "N": [lo[0], hi[0]],
            "Vy": [lo[1], hi[1]],
            "Vz": [lo[2], hi[2]],
            "T": [lo[3], hi[3]],
            "My": [lo[4], hi[4]],
            "Mz": [lo[5], hi[5]],
            "deflection": deflection,
            "utilization": util,
        }));
    }

    // ---------------------------------------------------------------- roof plane self-weight onto walls
    for (rn, re) in of_kind("RoofPlane") {
        let rp = Props { ctx, name: rn, e: re };
        let Ok(roof) = rp.target("roof", "Roof") else { continue };
        let roof_name = ctx.name(roof.id);
        let roof_p = rp.of(roof, &roof_name);
        let Ok((_, roof_lvl_z)) = level_elevation(&roof_p, "level") else { continue };
        let base = rp.num_or("eave_elevation", 0.0).unwrap_or(0.0);
        let slope = rp.num_or("slope", 0.0).unwrap_or(0.0).max(0.0);
        let angle = rp.num_or("angle", 0.0).unwrap_or(0.0);
        let thickness = rp.num_or("thickness", 0.0).unwrap_or(0.0).max(0.0);
        if thickness <= 0.0 {
            continue;
        }
        let mat_e = rp.target("material", "Material").ok().or_else(|| roof_p.target("material", "Material").ok());
        let density = mat_e
            .and_then(|m| match m.props.get("density") {
                Some(Value::Num(x)) if x.is_finite() && *x > 0.0 => Some(*x),
                _ => None,
            })
            .unwrap_or(0.0);
        if density <= 0.0 {
            continue;
        }
        let Ok(vals) = rp.nums("boundary") else { continue };
        let Ok(outer) = polygon(&vals, &format!("RoofPlane {rn}")) else { continue };
        let mut holes: Vec<Vec<P2>> = Vec::new();
        for (hn, he) in of_kind("RoofOpening") {
            if matches!(he.props.get("host"), Some(Value::Ref(h)) if *h == re.id || *h == roof.id) {
                let hp = Props { ctx, name: hn, e: he };
                if let Ok(hvals) = hp.nums("boundary") {
                    if let Ok(hpoly) = polygon(&hvals, &format!("RoofOpening {hn}")) {
                        holes.push(hpoly);
                    }
                }
            }
        }
        let b0 = outer[0];
        let (ca, sa) = (angle.cos(), angle.sin());
        let (mut r_min_x, mut r_max_x) = (f64::INFINITY, f64::NEG_INFINITY);
        let (mut r_min_y, mut r_max_y) = (f64::INFINITY, f64::NEG_INFINITY);
        let (mut z_min, mut z_max) = (f64::INFINITY, f64::NEG_INFINITY);
        for &pt in &outer {
            r_min_x = r_min_x.min(pt[0]);
            r_max_x = r_max_x.max(pt[0]);
            r_min_y = r_min_y.min(pt[1]);
            r_max_y = r_max_y.max(pt[1]);
            let run = (pt[0] - b0[0]) * ca + (pt[1] - b0[1]) * sa;
            let z = roof_lvl_z + base + slope * run;
            z_min = z_min.min(z);
            z_max = z_max.max(z);
        }
        let pad = 2.0;
        let sup_walls: Vec<usize> = walls
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                let w_min_x = w.a[0].min(w.b[0]);
                let w_max_x = w.a[0].max(w.b[0]);
                let w_min_y = w.a[1].min(w.b[1]);
                let w_max_y = w.a[1].max(w.b[1]);
                w.load_bearing
                    && w.z_base < roof_lvl_z + base + 0.1
                    && w.z_top >= z_min - 0.5
                    && w.z_top <= z_max + 0.5
                    && w_max_x >= r_min_x - pad
                    && w_min_x <= r_max_x + pad
                    && w_max_y >= r_min_y - pad
                    && w_min_y <= r_max_y + pad
            })
            .map(|(wi, _)| wi)
            .collect();
        if sup_walls.is_empty() {
            continue;
        }
        let segs: Vec<Segment> = sup_walls.iter().map(|&wi| Segment { a: walls[wi].a, b: walls[wi].b }).collect();
        let part = tributary::partition(&outer, &holes, &segs);
        let q_roof = density * thickness * GRAVITY;
        for (n, &wi) in sup_walls.iter().enumerate() {
            walls[wi].roof_weight += part.area(n) * q_roof;
        }
    }

    // ---------------------------------------------------------------- opening lintels
    let mut lintel_rows: Vec<Json> = Vec::new();
    for (op_name, op_e) in of_kind("Opening") {
        let op = Props { ctx, name: op_name, e: op_e };
        let Some(Value::Ref(host_id)) = op.get("host") else { continue };
        let Some(w) = walls.iter().find(|w| w.entity_id == *host_id) else { continue };
        if !w.masonry_or_concrete {
            continue;
        }
        let (Ok(span_len), Ok(op_h), Ok(offset)) = (op.positive("width"), op.positive("height"), op.num("offset"))
        else {
            continue;
        };
        let sill = op.num_or("sill", 0.0).unwrap_or(0.0);
        let h_above = (w.height - (sill + op_h)).max(0.0);
        let w_self_base = w.mass_per_area * GRAVITY * h_above;

        let mut v_max = 0.0f64;
        let mut m_max = 0.0f64;
        if combos.is_empty() {
            let dists: Vec<Vec<(f64, f64)>> = w
                .dist_loads
                .iter()
                .map(|(_, prof)| clip_shift_profile(prof, offset, span_len, 1.0))
                .filter(|p| !p.is_empty())
                .collect();
            let pts: Vec<(f64, f64)> = w
                .point_loads
                .iter()
                .filter(|&&(_, s, _)| s > offset + TOL && s < offset + span_len - TOL)
                .map(|&(_, s, p_down)| (s - offset, p_down))
                .collect();
            let (v, m) = lintel_actions(span_len, w_self_base, &dists, &pts);
            v_max = v_max.max(v);
            m_max = m_max.max(m);
        } else {
            for c in &combos {
                let dead_f = dead_factor(c);
                let dists: Vec<Vec<(f64, f64)>> = w
                    .dist_loads
                    .iter()
                    .filter_map(|(case, prof)| {
                        let a = factor(c, case);
                        if a == 0.0 {
                            return None;
                        }
                        let shifted = clip_shift_profile(prof, offset, span_len, a);
                        (!shifted.is_empty()).then_some(shifted)
                    })
                    .collect();
                let pts: Vec<(f64, f64)> = w
                    .point_loads
                    .iter()
                    .filter_map(|(case, s, p_down)| {
                        let a = factor(c, case);
                        if a != 0.0 && *s > offset + TOL && *s < offset + span_len - TOL {
                            Some((s - offset, a * p_down))
                        } else {
                            None
                        }
                    })
                    .collect();
                let (v, m) = lintel_actions(span_len, dead_f * w_self_base, &dists, &pts);
                v_max = v_max.max(v);
                m_max = m_max.max(m);
            }
        }

        // Standard reinforced precast/RC lintel section matching structural masonry thickness.
        let b_l = w.struct_thickness.max(0.10);
        let h_l = (span_len / 10.0).clamp(0.15, 0.45);
        let d_l = 0.85 * h_l;
        // Keep RC/precast lintel concrete strength decoupled from unreinforced masonry wall `fc`.
        let f_ck = w.material_fy.unwrap_or(25e6);
        let f_cd = f_ck / 1.5;
        let m_rd = 0.15 * f_cd * b_l * d_l * d_l;
        let v_rd = 0.035 * f_ck * b_l * d_l;
        let utilization = (m_max / m_rd).max(v_max / v_rd);

        lintel_rows.push(json!({
            "id": op_name,
            "opening": op_name,
            "host": w.id,
            "span": span_len,
            "shear": v_max,
            "moment": m_max,
            "utilization": utilization,
        }));
    }

    // ---------------------------------------------------------------- masonry wall axial takedown & slenderness
    let scenarios: Vec<(f64, Option<&LoadCombination>)> = if combos.is_empty() {
        vec![(1.0, None)]
    } else {
        combos.iter().map(|c| (dead_factor(c), Some(c))).collect()
    };
    let mut lb_order: Vec<usize> = walls.iter().enumerate().filter(|(_, w)| w.load_bearing).map(|(i, _)| i).collect();
    lb_order.sort_by(|&a, &b| walls[b].z_base.total_cmp(&walls[a].z_base).then_with(|| a.cmp(&b)));

    let mut max_wall_axial = vec![0.0f64; walls.len()];
    let mut fnd_wall_per_m_by_scenario: Vec<Vec<f64>> = Vec::with_capacity(scenarios.len());
    for &(dead_f, combo_opt) in &scenarios {
        let case_fac = |case: &str| match combo_opt {
            None => 1.0,
            Some(c) => factor(c, case),
        };
        let mut own_load = vec![0.0f64; walls.len()];
        let mut extra_load = vec![0.0f64; walls.len()];
        for (wi, w) in walls.iter().enumerate() {
            let mut total = dead_f * (w.wall_mass_per_area * GRAVITY * w.height * w.len + w.roof_weight);
            for (case, prof) in &w.dist_loads {
                let a = case_fac(case);
                if a != 0.0 {
                    total += a * span::weighted(prof, 0.0, w.len, |_| 1.0);
                }
            }
            for &(ref case, _, p_down) in &w.point_loads {
                let a = case_fac(case);
                if a != 0.0 {
                    total += a * p_down;
                }
            }
            own_load[wi] = total;
            extra_load[wi] = dead_f * (w.mass_per_area - w.wall_mass_per_area) * GRAVITY * w.height * w.len;
        }
        // Propagate upper load-bearing wall reactions down onto aligned lower load-bearing walls.
        for (pos, &ui) in lb_order.iter().enumerate() {
            let u = &walls[ui];
            let ux = (u.b[0] - u.a[0]) / u.len;
            let uy = (u.b[1] - u.a[1]) / u.len;
            let u_own_per_m = own_load[ui] / u.len;
            let u_extra_per_m = extra_load[ui] / u.len;
            let mut covered: Vec<(f64, f64)> = Vec::new();
            for &li in &lb_order[pos + 1..] {
                let l = &walls[li];
                if l.z_base >= u.z_base - 0.1 || (l.z_top - u.z_base).abs() > 0.6 {
                    continue;
                }
                let lx = (l.b[0] - l.a[0]) / l.len;
                let ly = (l.b[1] - l.a[1]) / l.len;
                if (ux * ly - uy * lx).abs() > 0.05 {
                    continue;
                }
                let dx0 = l.a[0] - u.a[0];
                let dy0 = l.a[1] - u.a[1];
                let dx1 = l.b[0] - u.a[0];
                let dy1 = l.b[1] - u.a[1];
                let perp0 = (dx0 * uy - dy0 * ux).abs();
                let perp1 = (dx1 * uy - dy1 * ux).abs();
                if perp0.max(perp1) > (u.total_thickness + l.total_thickness) * 0.5 + 0.15 {
                    continue;
                }
                let s0 = dx0 * ux + dy0 * uy;
                let s1 = dx1 * ux + dy1 * uy;
                let (s_lo, s_hi) = (s0.min(s1).max(0.0), s0.max(s1).min(u.len));
                if s_hi - s_lo <= TOL {
                    continue;
                }
                // Subtract any interval on `u` already transferred to avoid double-counting.
                let mut rem = vec![(s_lo, s_hi)];
                for &(ca, cb) in &covered {
                    let mut next = Vec::new();
                    for (ra, rb) in rem {
                        if cb <= ra || ca >= rb {
                            next.push((ra, rb));
                        } else {
                            if ra < ca {
                                next.push((ra, ca));
                            }
                            if cb < rb {
                                next.push((cb, rb));
                            }
                        }
                    }
                    rem = next;
                }
                let new_ov: f64 = rem.iter().map(|&(a, b)| b - a).sum();
                if new_ov > TOL {
                    own_load[li] += u_own_per_m * new_ov;
                    extra_load[li] += u_extra_per_m * new_ov;
                    covered.extend(rem);
                }
            }
        }
        let mut fnd_per_m = vec![0.0f64; walls.len()];
        for (wi, w) in walls.iter().enumerate() {
            let axial = (own_load[wi] / w.len).max(0.0);
            if w.load_bearing {
                max_wall_axial[wi] = max_wall_axial[wi].max(axial);
            }
            fnd_per_m[wi] = ((own_load[wi] + extra_load[wi]) / w.len).max(0.0);
        }
        fnd_wall_per_m_by_scenario.push(fnd_per_m);
    }

    let mut wall_rows: Vec<Json> = Vec::new();
    for (wi, w) in walls.iter().enumerate() {
        if !w.load_bearing {
            continue;
        }
        let t = w.bearing_thickness.max(1e-6);
        let slenderness = w.height / t;
        // EN 1996-1-1 / BS 5628 capacity reduction factor for nominal eccentricity e = 0.05t.
        let phi = (1.14 * (1.0 - 2.0 * 0.05) - 0.02 * slenderness).clamp(0.1, 1.0);
        let f_c = w.material_fc.or(w.material_fy).unwrap_or(w.default_fc);
        let f_cd = f_c / 1.5;
        let n_rd = phi * f_cd * t;
        let axial_per_m = max_wall_axial[wi];
        let utilization = axial_per_m / n_rd;
        wall_rows.push(json!({
            "id": w.id,
            "axial_per_m": axial_per_m,
            "slenderness": slenderness,
            "utilization": utilization,
        }));
    }

    // ---------------------------------------------------------------- foundation soil bearing checks
    let mut foundation_rows: Vec<Json> = Vec::new();
    for (fname, fe) in of_kind("Foundation") {
        let fp = Props { ctx, name: fname, e: fe };
        let Ok(kind) = fp.text("kind") else { continue };
        let Ok(width) = fp.positive("width") else { continue };
        let thickness = fp.num_or("thickness", 0.0).unwrap_or(0.0).max(0.0);
        let Some(Value::Ref(host_id)) = fp.get("host") else { continue };
        if ctx.document().get(*host_id).is_none() {
            continue;
        }
        let host_name = ctx.name(*host_id);
        let (fnd_density, allowable_pa) = if let Ok(mat_e) = fp.target("material", "Material") {
            let dens = match mat_e.props.get("density") {
                Some(Value::Num(x)) if x.is_finite() && *x >= 0.0 => *x,
                _ => 0.0,
            };
            let cap = match mat_e.props.get("bearing_capacity") {
                Some(Value::Num(x)) if x.is_finite() && *x > 0.0 => *x,
                _ => DEFAULT_BEARING_CAPACITY,
            };
            (dens, cap)
        } else {
            (0.0, DEFAULT_BEARING_CAPACITY)
        };

        let q_max = if kind == "strip" {
            let Some(wi) = walls.iter().position(|w| w.entity_id == *host_id) else { continue };
            let mut qm = 0.0f64;
            for (si, &(dead_f, _)) in scenarios.iter().enumerate() {
                let q = fnd_wall_per_m_by_scenario[si][wi] / width + dead_f * fnd_density * thickness * GRAVITY;
                qm = qm.max(q);
            }
            qm
        } else if kind == "pad" {
            let Some(pi) = physical.iter().position(|m| m.entity_id == *host_id && m.is_vertical()) else {
                continue;
            };
            let area = width * width;
            let base_node = if physical[pi].start[2] <= physical[pi].end[2] { ends[pi].0 } else { ends[pi].1 };
            let mut qm = 0.0f64;
            for &(dead_f, combo_opt) in &scenarios {
                let (n, mx, my) = if let Some(c) = combo_opt {
                    let r = results.reaction(&c.name, base_node);
                    (r[2].max(0.0), r[3].abs(), r[4].abs())
                } else {
                    let m = &physical[pi];
                    (m.density * m.b * m.h * dist3(m.start, m.end) * GRAVITY, 0.0, 0.0)
                };
                let n_tot = n + dead_f * fnd_density * area * thickness * GRAVITY;
                let q = if n_tot <= 0.0 {
                    0.0
                } else {
                    let ex = my / n_tot;
                    let ey = mx / n_tot;
                    if ex / width + ey / width <= 1.0 / 6.0 {
                        (n_tot / area) * (1.0 + 6.0 * (ex + ey) / width)
                    } else if ey <= 1e-9 {
                        let eff = (width / 2.0 - ex).max(0.01 * width);
                        2.0 * n_tot / (3.0 * width * eff)
                    } else if ex <= 1e-9 {
                        let eff = (width / 2.0 - ey).max(0.01 * width);
                        2.0 * n_tot / (3.0 * width * eff)
                    } else {
                        (n_tot / area) * (1.0 + 6.0 * (ex + ey) / width)
                    }
                };
                qm = qm.max(q);
            }
            qm
        } else {
            continue;
        };

        foundation_rows.push(json!({
            "id": fname,
            "host": host_name,
            "bearing_pressure_pa": q_max,
            "allowable_pa": allowable_pa,
            "utilization": q_max / allowable_pa,
        }));
    }

    // ---------------------------------------------------------------- Mindlin–Reissner slab plate FEM & punching shear
    let mut slab_rows: Vec<Json> = Vec::with_capacity(slab_geoms.len());
    let mut punching_rows: Vec<Json> = Vec::new();
    for sg in &slab_geoms {
        let Ok(outer) = &sg.outer else {
            slab_rows.push(json!({
                "id": sg.id,
                "mx_max": 0.0,
                "my_max": 0.0,
                "mxy_max": 0.0,
                "deflection_max": 0.0,
                "utilization": 0.0,
            }));
            continue;
        };
        let mut line_supports: Vec<LineSupport> = Vec::new();
        for w in &walls {
            if w.load_bearing
                && w.z_base < sg.z_slab - TOL
                && w.z_top >= sg.z_slab - sg.thickness - 0.10
                && w.z_top <= sg.z_slab + 0.10
            {
                line_supports.push(LineSupport { a: w.a, b: w.b });
            }
        }
        for m in &members {
            if m.is_vertical {
                continue;
            }
            let z_top = nodes[m.i][2].max(nodes[m.j][2]) + 0.5 * m.section_h;
            let on_level = sg.level.is_some() && m.level == sg.level;
            let touches_soffit = z_top >= sg.z_slab - sg.thickness - 0.10 && z_top <= sg.z_slab + 0.10;
            if on_level || touches_soffit {
                let (pi, pj) = (nodes[m.i], nodes[m.j]);
                line_supports.push(LineSupport { a: [pi[0], pi[1]], b: [pj[0], pj[1]] });
            }
        }

        let mut point_supports: Vec<PointSupport> = Vec::new();
        let mut col_indices: Vec<usize> = Vec::new();
        for (pi, m) in physical.iter().enumerate() {
            if column_supports_slab(sg, m) {
                col_indices.push(pi);
                point_supports.push(PointSupport {
                    tag: pi,
                    p: [m.start[0], m.start[1]],
                    rx: false,
                    ry: false,
                });
            }
        }
        for &(pt, flags) in &resolved_supports {
            if pt[2] >= sg.z_slab - sg.thickness - 0.10
                && pt[2] <= sg.z_slab + 0.10
                && slab_fem::point_in_slab_region([pt[0], pt[1]], outer, &sg.holes, 0.05)
            {
                point_supports.push(PointSupport {
                    tag: usize::MAX,
                    p: [pt[0], pt[1]],
                    rx: flags[3],
                    ry: flags[4],
                });
            }
        }

        let mut slab_cases: Vec<SlabLoadCase> = Vec::with_capacity(scenarios.len());
        let mut q_eff_max = 0.0f64;
        for &(dead_f, combo_opt) in &scenarios {
            let case_fac = |case: &str| match combo_opt {
                None => 1.0,
                Some(c) => factor(c, case),
            };
            let mut q_tot = dead_f * sg.density * GRAVITY * sg.thickness;
            for (case, pressure) in &sg.area_loads {
                q_tot += case_fac(case) * pressure;
            }
            let pts: Vec<(f64, f64, f64)> = sg
                .point_loads
                .iter()
                .filter_map(|(case, x, y, fz)| {
                    let a = case_fac(case);
                    (a != 0.0).then_some((*x, *y, a * fz))
                })
                .collect();
            q_eff_max = q_eff_max.max(q_tot.abs());
            slab_cases.push(SlabLoadCase { uniform_pressure: q_tot, point_loads: pts });
        }

        let fem_res = slab_fem::solve_slab_plate(
            &SlabPlateInput {
                outer,
                holes: &sg.holes,
                thickness: sg.thickness,
                e: sg.e,
                nu: sg.nu,
                g: sg.g,
                fc: sg.fc,
                line_supports: &line_supports,
                point_supports: &point_supports,
            },
            &slab_cases,
        );
        slab_rows.push(json!({
            "id": sg.id,
            "mx_max": fem_res.mx_max,
            "my_max": fem_res.my_max,
            "mxy_max": fem_res.mxy_max,
            "deflection_max": fem_res.deflection_max,
            "utilization": fem_res.utilization,
        }));

        if !col_indices.is_empty() && sg.thickness > 0.0 {
            let net_area = (slab_fem::polygon_area_signed(outer).abs()
                - sg.holes.iter().map(|h| slab_fem::polygon_area_signed(h).abs()).sum::<f64>())
            .max(0.0);
            let fallback_v = (q_eff_max * net_area) / col_indices.len() as f64;
            for &pi in &col_indices {
                let col = &physical[pi];
                let v_ed = if fem_res.solved {
                    fem_res
                        .point_reactions
                        .iter()
                        .find(|&&(tag, _)| tag == pi)
                        .map(|&(_, r)| r)
                        .unwrap_or(fallback_v)
                } else {
                    fallback_v
                };
                let (shear_pa, allowable_pa, util) = slab_fem::punching_shear_check(
                    v_ed,
                    col.start[0],
                    col.start[1],
                    col.b,
                    col.h,
                    sg.thickness,
                    sg.fc,
                    outer,
                    &sg.holes,
                );
                punching_rows.push(json!({
                    "column": col.id,
                    "slab": sg.id,
                    "shear_pa": shear_pa,
                    "allowable_pa": allowable_pa,
                    "utilization": util,
                }));
            }
        }
    }

    // ---------------------------------------------------------------- lateral shear-wall distribution
    let mut shear_wall_rows: Vec<Json> = Vec::new();
    let sw_indices: Vec<usize> = walls
        .iter()
        .enumerate()
        .filter(|(_, w)| w.load_bearing && w.bearing_thickness.max(w.total_thickness) > 0.0)
        .map(|(i, _)| i)
        .collect();
    if !sw_indices.is_empty() {
        let min_wall_base = walls.iter().map(|w| w.z_base).fold(f64::INFINITY, f64::min);
        let struct_base_z = base.min(min_wall_base);
        // Group shear walls by storey base elevation (within 0.15 m).
        let mut sorted_sw = sw_indices.clone();
        sorted_sw.sort_by(|&a, &b| walls[a].z_base.total_cmp(&walls[b].z_base).then_with(|| a.cmp(&b)));
        let mut storeys: Vec<(f64, Vec<usize>)> = Vec::new();
        for wi in sorted_sw {
            let zb = walls[wi].z_base;
            if let Some(last) = storeys.last_mut() {
                if (zb - last.0).abs() <= 0.15 {
                    last.1.push(wi);
                    continue;
                }
            }
            storeys.push((zb, vec![wi]));
        }

        let mut gov_shear = vec![0.0f64; walls.len()];
        let mut gov_util = vec![0.0f64; walls.len()];
        for (storey_z, group) in &storeys {
            let sw_inputs: Vec<ShearWallInput> = group
                .iter()
                .map(|&wi| {
                    let w = &walls[wi];
                    let t_eff = w.bearing_thickness.max(w.total_thickness);
                    let default_e = if w.is_concrete { 30e9 } else if w.masonry_or_concrete { 10e9 } else { 20e9 };
                    let e_mod = w.e_mod.unwrap_or(default_e);
                    let (_, g_mod) = slab_fem::isotropic_nu_g(e_mod, w.g_mod, if w.is_concrete { 0.2 } else { 0.25 });
                    ShearWallInput {
                        mid: [0.5 * (w.a[0] + w.b[0]), 0.5 * (w.a[1] + w.b[1])],
                        len: w.len,
                        height: w.height,
                        thickness: t_eff,
                        e: e_mod,
                        g: g_mod,
                        dir: ShearWallInput::canonical_dir(w.a, w.b),
                    }
                })
                .collect();
            for &(_, combo_opt) in &scenarios {
                let case_fac = |case: &str| match combo_opt {
                    None => 1.0,
                    Some(c) => factor(c, case),
                };
                let story_loads: Vec<(f64, f64, f64, f64)> = lateral_loads
                    .iter()
                    .filter(|&&(ref _c, _x, _y, z, _fx, _fy)| z > *storey_z + TOL && z > struct_base_z + TOL)
                    .filter_map(|(case, x, y, _z, fx, fy)| {
                        let a = case_fac(case);
                        (a != 0.0).then_some((*x, *y, a * fx, a * fy))
                    })
                    .collect();
                if story_loads.is_empty() {
                    continue;
                }
                let shears = slab_fem::distribute_shear_walls(&sw_inputs, &story_loads);
                for (&wi, v_i) in group.iter().zip(shears) {
                    let w = &walls[wi];
                    let t_eff = w.bearing_thickness.max(w.total_thickness);
                    let f_c = w.material_fc.or(w.material_fy).unwrap_or(w.default_fc);
                    let shear_coeff = if w.is_concrete { 0.035 } else { 0.025 };
                    let v_rd = (shear_coeff * f_c * t_eff * (0.8 * w.len)).max(1.0);
                    let util = v_i.abs() / v_rd;
                    if v_i.abs() > gov_shear[wi].abs() || (gov_shear[wi] == 0.0 && v_i != 0.0) {
                        gov_shear[wi] = v_i;
                    }
                    gov_util[wi] = gov_util[wi].max(util);
                }
            }
        }
        for &wi in &sw_indices {
            shear_wall_rows.push(json!({
                "id": walls[wi].id,
                "lateral_shear_n": gov_shear[wi],
                "utilization": gov_util[wi],
            }));
        }
    }

    let first = combos.first().map(|c| c.name.as_str());
    let node_rows: Vec<Json> = nodes
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let d = first.map_or([0.0; 6], |c| results.displacement(c, k));
            json!({"id": format!("n{}", k + 1), "x": p[0], "y": p[1], "z": p[2],
                   "ux": d[0], "uy": d[1], "uz": d[2], "rx": d[3], "ry": d[4], "rz": d[5]})
        })
        .collect();
    let mut reaction_rows = Vec::new();
    for c in &combos {
        for (k, r) in restraints.iter().enumerate() {
            if r.iter().any(|&b| b) {
                let f = results.reaction(&c.name, k);
                reaction_rows.push(json!({"node": format!("n{}", k + 1), "fx": f[0], "fy": f[1], "fz": f[2],
                                          "mx": f[3], "my": f[4], "mz": f[5], "combination": c.name}));
            }
        }
    }
    let mut tributary_rows: Vec<Json> = members
        .iter()
        .filter_map(|m| m.tributary.map(|a| json!({"member": m.id, "area": a})))
        .collect();
    for w in &walls {
        if let Some(a) = w.tributary {
            tributary_rows.push(json!({"member": w.id, "area": a}));
        }
    }

    let out = json!({
        "nodes": node_rows,
        "members": member_rows,
        "slabs": slab_rows,
        "punching_shear": punching_rows,
        "shear_walls": shear_wall_rows,
        "reactions": reaction_rows,
        "tributary": tributary_rows,
        "lintels": lintel_rows,
        "walls": wall_rows,
        "foundations": foundation_rows,
    });
    if !all_finite(&out) {
        return Err(EngineError::Failed(
            "struct: the analysis produced non-finite numbers (check units and magnitudes)".to_string(),
        ));
    }
    Ok(out)
}

fn all_finite(v: &Json) -> bool {
    match v {
        Json::Null => false,
        Json::Array(a) => a.iter().all(all_finite),
        Json::Object(o) => o.values().all(all_finite),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::{Document, Op};

    struct Builder {
        doc: Document,
        names: HashMap<EntityId, String>,
        ids: HashMap<String, EntityId>,
        next: u128,
    }

    impl Builder {
        fn new() -> Self {
            Self { doc: Document::new(), names: HashMap::new(), ids: HashMap::new(), next: 1 }
        }

        fn add(&mut self, name: &str, kind: &str, props: Vec<(&str, Value)>) -> EntityId {
            let id = EntityId::new_ulid(1, self.next);
            self.next += 1;
            self.doc.apply(Op::Create { id, kind: kind.to_string() }).unwrap();
            for (k, v) in props {
                self.doc.apply(Op::Set { id, key: k.to_string(), value: v }).unwrap();
            }
            self.names.insert(id, name.to_string());
            self.ids.insert(name.to_string(), id);
            id
        }

        fn r(&self, name: &str) -> Value {
            Value::Ref(self.ids[name])
        }

        fn solve(&self) -> Result<Json, EngineError> {
            let ctx = EngineContext::new(&self.doc).with_names(self.names.clone());
            StructEngine::new().solve(&ctx)
        }
    }

    fn simply_supported_beam() -> Builder {
        let mut b = Builder::new();
        b.add(
            "S200",
            "Material",
            vec![
                ("name", Value::Text("S200".into())),
                ("E", Value::Num(200e9)),
                ("G", Value::Num(80e9)),
                ("density", Value::Num(7850.0)),
                ("fy", Value::Num(355e6)),
            ],
        );
        b.add("L1", "Level", vec![("elevation", Value::Num(3.0))]);
        let (mat, lvl) = (b.r("S200"), b.r("L1"));
        b.add(
            "B",
            "Beam",
            vec![
                ("level", lvl),
                ("x1", Value::Num(0.0)),
                ("y1", Value::Num(0.0)),
                ("x2", Value::Num(6.0)),
                ("y2", Value::Num(0.0)),
                ("section_b", Value::Num(0.3)),
                ("section_h", Value::Num(0.5)),
                ("material", mat),
            ],
        );
        b.add(
            "SA",
            "Support",
            vec![
                ("x", Value::Num(0.0)),
                ("y", Value::Num(0.0)),
                ("z", Value::Num(2.75)),
                ("ux", Value::Bool(true)),
                ("uy", Value::Bool(true)),
                ("uz", Value::Bool(true)),
                ("rx", Value::Bool(true)),
            ],
        );
        b.add(
            "SB",
            "Support",
            vec![
                ("x", Value::Num(6.0)),
                ("y", Value::Num(0.0)),
                ("z", Value::Num(2.75)),
                ("uy", Value::Bool(true)),
                ("uz", Value::Bool(true)),
            ],
        );
        b.add(
            "ULS",
            "LoadCombination",
            vec![
                ("name", Value::Text("ULS".into())),
                ("cases", Value::List(vec![Value::Text("D".into())])),
                ("factors", Value::List(vec![Value::Num(1.0)])),
            ],
        );
        b
    }

    fn add_point_load(b: &mut Builder, name: &str, x: f64, y: f64, z: f64, fz: f64) {
        b.add(
            name,
            "PointLoad",
            vec![
                ("x", Value::Num(x)),
                ("y", Value::Num(y)),
                ("z", Value::Num(z)),
                ("fz", Value::Num(fz)),
                ("case", Value::Text("D".into())),
            ],
        );
    }

    fn member_ids(out: &Json) -> Vec<String> {
        out["members"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_string()).collect()
    }

    fn peak_abs_my(out: &Json) -> f64 {
        out["members"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["My"].as_array().unwrap().iter())
            .map(|v| v.as_f64().unwrap().abs())
            .fold(0.0, f64::max)
    }

    #[test]
    fn midspan_point_load_splits_unsplit_beam_and_matches_pl_over_4() {
        let mut b = simply_supported_beam();
        add_point_load(&mut b, "P1", 3.0, 0.0, 2.75, -10e3);
        let out = b.solve().unwrap();
        assert_eq!(out["nodes"].as_array().unwrap().len(), 3);
        assert_eq!(member_ids(&out), vec!["B#1", "B#2"]);
        let my = peak_abs_my(&out);
        assert!((my - 15e3).abs() <= 1e-6, "expected 15 kN*m, got {my}");
        let fzs: Vec<f64> =
            out["reactions"].as_array().unwrap().iter().map(|r| r["fz"].as_f64().unwrap()).collect();
        assert_eq!(fzs.len(), 2);
        for fz in fzs {
            assert!((fz - 5e3).abs() <= 1e-6, "expected 5 kN reaction, got {fz}");
        }
    }

    #[test]
    fn interior_point_loads_within_tol_merge_onto_one_projected_node() {
        let mut b = simply_supported_beam();
        // Opposite sides of the beam axis within TOL (1.6e-6 apart), plus a slightly shifted load
        // whose projection onto the axis is within TOL of the first projected node.
        add_point_load(&mut b, "P1", 3.0, 8e-7, 2.75, -5e3);
        add_point_load(&mut b, "P2", 3.0, -8e-7, 2.75, -5e3);
        add_point_load(&mut b, "P3", 3.0 + 5e-7, 9e-7, 2.75, -5e3);
        let out = b.solve().unwrap();
        let nodes = out["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 3);
        assert!((nodes[2]["x"].as_f64().unwrap() - 3.0).abs() <= 1e-12);
        assert!(nodes[2]["y"].as_f64().unwrap().abs() <= 1e-12);
        assert_eq!(member_ids(&out), vec!["B#1", "B#2"]);
        let my = peak_abs_my(&out);
        assert!((my - 22.5e3).abs() <= 1e-6, "expected 22.5 kN*m, got {my}");
    }

    #[test]
    fn point_load_within_tol_of_end_node_attaches_without_splitting() {
        let mut b = simply_supported_beam();
        add_point_load(&mut b, "P1", 5e-7, 0.0, 2.75, -10e3);
        let out = b.solve().unwrap();
        assert_eq!(out["nodes"].as_array().unwrap().len(), 2);
        assert_eq!(member_ids(&out), vec!["B"]);
    }

    #[test]
    fn point_load_off_axis_or_beyond_end_is_input_error() {
        for (x, y, z) in [(3.0, 0.5, 2.75), (3.0, 2e-6, 2.75), (-2e-6, 0.0, 2.75), (6.0 + 2e-6, 0.0, 2.75)] {
            let mut b = simply_supported_beam();
            add_point_load(&mut b, "Pbad", x, y, z, -10e3);
            let err = b.solve().unwrap_err();
            assert!(matches!(err, EngineError::Input(_)), "expected Input error for ({x},{y},{z}), got {err:?}");
            assert_eq!(err.exit_code(), 2);
        }
    }

    #[test]
    fn point_load_without_members_is_input_error() {
        let mut b = Builder::new();
        add_point_load(&mut b, "P1", 0.0, 0.0, 0.0, -10e3);
        let err = b.solve().unwrap_err();
        assert!(matches!(err, EngineError::Input(_)), "got {err:?}");
        assert_eq!(err.exit_code(), 2);
    }

    #[test]
    fn point_load_on_column_interior_splits_column() {
        let mut b = Builder::new();
        b.add(
            "S200",
            "Material",
            vec![
                ("name", Value::Text("S200".into())),
                ("E", Value::Num(200e9)),
                ("G", Value::Num(80e9)),
                ("density", Value::Num(7850.0)),
                ("fy", Value::Num(355e6)),
            ],
        );
        b.add("L0", "Level", vec![("elevation", Value::Num(0.0))]);
        b.add("L1", "Level", vec![("elevation", Value::Num(4.0))]);
        let (mat, l0, l1) = (b.r("S200"), b.r("L0"), b.r("L1"));
        b.add(
            "C",
            "Column",
            vec![
                ("x", Value::Num(0.0)),
                ("y", Value::Num(0.0)),
                ("base", l0),
                ("top", l1),
                ("section_b", Value::Num(0.3)),
                ("section_h", Value::Num(0.3)),
                ("material", mat),
            ],
        );
        b.add(
            "P1",
            "PointLoad",
            vec![
                ("x", Value::Num(0.0)),
                ("y", Value::Num(0.0)),
                ("z", Value::Num(2.0)),
                ("fx", Value::Num(10e3)),
                ("case", Value::Text("W".into())),
            ],
        );
        b.add(
            "ULS",
            "LoadCombination",
            vec![
                ("name", Value::Text("ULS".into())),
                ("cases", Value::List(vec![Value::Text("W".into())])),
                ("factors", Value::List(vec![Value::Num(1.0)])),
            ],
        );
        let out = b.solve().unwrap();
        assert_eq!(out["nodes"].as_array().unwrap().len(), 3);
        assert_eq!(member_ids(&out), vec!["C#1", "C#2"]);
        // Column local z is global +y, so local y is global +x: fx bends about local z (Mz).
        let mz = out["members"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["Mz"].as_array().unwrap().iter())
            .map(|v| v.as_f64().unwrap().abs())
            .fold(0.0, f64::max);
        assert!((mz - 20e3).abs() <= 1e-6, "expected 20 kN*m cantilever moment, got {mz}");
    }

    #[test]
    fn point_load_with_non_finite_coord_is_input_error() {
        let mut b = simply_supported_beam();
        add_point_load(&mut b, "Pnan", f64::NAN, 0.0, 2.75, -10e3);
        let err = b.solve().unwrap_err();
        assert!(matches!(err, EngineError::Input(_)), "got {err:?}");
        assert_eq!(err.exit_code(), 2);
    }

    #[test]
    fn point_load_snap_to_beam_and_uniform_line_load_match_closed_form() {
        let mut b = simply_supported_beam();
        let beam_ref = b.r("B");
        b.add(
            "PL",
            "PointLoad",
            vec![
                ("snap_to", beam_ref.clone()),
                ("t", Value::Num(0.5)),
                ("fz", Value::Num(-20e3)),
                ("case", Value::Text("D".into())),
            ],
        );
        b.add(
            "LL",
            "LineLoad",
            vec![
                ("host", beam_ref),
                ("fz", Value::Num(-10e3)),
                ("case", Value::Text("D".into())),
            ],
        );
        let out = b.solve().unwrap();
        assert_eq!(member_ids(&out), vec!["B#1", "B#2"]);
        let total_rz: f64 = out["reactions"].as_array().unwrap().iter().map(|r| r["fz"].as_f64().unwrap()).sum();
        assert!((total_rz - 80e3).abs() <= 1e-6, "expected 80 kN total reaction, got {total_rz}");
        // wL^2/8 + PL/4 = 10e3 * 36 / 8 + 20e3 * 6 / 4 = 45e3 + 30e3 = 75e3 Nm
        let my = peak_abs_my(&out);
        assert!((my - 75e3).abs() <= 1e-5, "expected 75 kNm peak My, got {my}");
        // Midspan nodal displacement: -(5 w L^4 / (384 EI) + P L^3 / (48 EI))
        let e = 200e9;
        let iy = 0.3 * 0.5_f64.powi(3) / 12.0;
        let expected_uz = -(5.0 * 10e3 * 6.0_f64.powi(4) / (384.0 * e * iy)
            + 20e3 * 6.0_f64.powi(3) / (48.0 * e * iy));
        let uz_mid = out["nodes"][2]["uz"].as_f64().unwrap();
        assert!((uz_mid - expected_uz).abs() <= 1e-9, "got uz={uz_mid}, expected {expected_uz}");
    }

    #[test]
    fn line_load_explicit_span_partial_matches_statics() {
        let mut b = simply_supported_beam();
        // Uniform load -10 kN/m over [0, 3] (left half of 6 m beam): total 30 kN at x=1.5 -> R1=22.5 kN, R2=7.5 kN.
        b.add(
            "LL_PART",
            "LineLoad",
            vec![
                ("x1", Value::Num(0.0)),
                ("y1", Value::Num(0.0)),
                ("z1", Value::Num(3.0)), // level datum within beam section_h/2
                ("x2", Value::Num(3.0)),
                ("y2", Value::Num(0.0)),
                ("z2", Value::Num(3.0)),
                ("fz", Value::Num(-10e3)),
                ("case", Value::Text("D".into())),
            ],
        );
        let out = b.solve().unwrap();
        let fzs: Vec<f64> = out["reactions"].as_array().unwrap().iter().map(|r| r["fz"].as_f64().unwrap()).collect();
        assert!((fzs[0] - 22.5e3).abs() <= 1e-5, "R1={}", fzs[0]);
        assert!((fzs[1] - 7.5e3).abs() <= 1e-5, "R2={}", fzs[1]);
    }

    #[test]
    fn area_load_transfers_to_beam_and_load_bearing_wall_and_evaluates_lintel() {
        let mut b = Builder::new();
        b.add(
            "STEEL",
            "Material",
            vec![
                ("name", Value::Text("Steel".into())),
                ("E", Value::Num(210e9)),
                ("G", Value::Num(80.769e9)),
                ("density", Value::Num(7850.0)),
                ("fy", Value::Num(250e6)),
            ],
        );
        b.add(
            "BRICK",
            "Material",
            vec![
                ("name", Value::Text("Brick".into())),
                ("E", Value::Num(10e9)),
                ("G", Value::Num(4e9)),
                ("density", Value::Num(1800.0)),
            ],
        );
        b.add(
            "STUD",
            "Material",
            vec![
                ("name", Value::Text("Gypsum Drywall".into())),
                ("density", Value::Num(800.0)),
            ],
        );
        let (brick, stud) = (b.r("BRICK"), b.r("STUD"));
        b.add(
            "WT_MAS",
            "WallType",
            vec![
                ("layer_thickness", Value::List(vec![Value::Num(0.2)])),
                ("layer_material", Value::List(vec![brick.clone()])),
            ],
        );
        b.add(
            "WT_PART",
            "WallType",
            vec![
                ("layer_thickness", Value::List(vec![Value::Num(0.1)])),
                ("layer_material", Value::List(vec![stud])),
            ],
        );
        b.add("L1", "Level", vec![("elevation", Value::Num(0.0))]);
        b.add("L2", "Level", vec![("elevation", Value::Num(3.0))]);
        let (steel, l1, l2, wt_mas, wt_part) = (b.r("STEEL"), b.r("L1"), b.r("L2"), b.r("WT_MAS"), b.r("WT_PART"));
        b.add(
            "B1",
            "Beam",
            vec![
                ("level", l2.clone()),
                ("x1", Value::Num(0.0)),
                ("y1", Value::Num(0.0)),
                ("x2", Value::Num(6.0)),
                ("y2", Value::Num(0.0)),
                ("section_b", Value::Num(0.2)),
                ("section_h", Value::Num(0.4)),
                ("material", steel),
            ],
        );
        // Supports at level elevation z=3.0 (top of beam, 0.2m above centroid z=2.8).
        b.add(
            "SUP_1",
            "Support",
            vec![
                ("x", Value::Num(0.0)),
                ("y", Value::Num(0.0)),
                ("z", Value::Num(3.0)),
                ("ux", Value::Bool(true)),
                ("uy", Value::Bool(true)),
                ("uz", Value::Bool(true)),
                ("rx", Value::Bool(true)),
            ],
        );
        b.add(
            "SUP_2",
            "Support",
            vec![
                ("x", Value::Num(6.0)),
                ("y", Value::Num(0.0)),
                ("z", Value::Num(3.0)),
                ("uy", Value::Bool(true)),
                ("uz", Value::Bool(true)),
            ],
        );
        b.add(
            "W_MAS",
            "Wall",
            vec![
                ("level", l1.clone()),
                ("type", wt_mas),
                ("x1", Value::Num(0.0)),
                ("y1", Value::Num(4.0)),
                ("x2", Value::Num(6.0)),
                ("y2", Value::Num(4.0)),
                ("height", Value::Num(3.0)),
            ],
        );
        b.add(
            "W_PART",
            "Wall",
            vec![
                ("level", l1),
                ("type", wt_part),
                ("x1", Value::Num(3.0)),
                ("y1", Value::Num(0.0)),
                ("x2", Value::Num(3.0)),
                ("y2", Value::Num(4.0)),
                ("height", Value::Num(3.0)),
            ],
        );
        let (w_mas, w_part) = (b.r("W_MAS"), b.r("W_PART"));
        b.add(
            "OP_WIN",
            "Opening",
            vec![
                ("host", w_mas),
                ("kind", Value::Text("window".into())),
                ("offset", Value::Num(2.0)),
                ("width", Value::Num(1.8)),
                ("height", Value::Num(1.2)),
                ("sill", Value::Num(0.9)),
            ],
        );
        b.add(
            "OP_DOOR_PART",
            "Opening",
            vec![
                ("host", w_part),
                ("kind", Value::Text("door".into())),
                ("offset", Value::Num(1.0)),
                ("width", Value::Num(0.9)),
                ("height", Value::Num(2.1)),
                ("sill", Value::Num(0.0)),
            ],
        );
        b.add(
            "S1",
            "Slab",
            vec![
                ("level", l2),
                ("material", brick),
                ("thickness", Value::Num(0.2)),
                (
                    "boundary",
                    Value::List(vec![
                        Value::Num(0.0),
                        Value::Num(0.0),
                        Value::Num(6.0),
                        Value::Num(0.0),
                        Value::Num(6.0),
                        Value::Num(4.0),
                        Value::Num(0.0),
                        Value::Num(4.0),
                    ]),
                ),
            ],
        );
        let s1 = b.r("S1");
        b.add("AL1", "AreaLoad", vec![("host", s1), ("pressure", Value::Num(2e3)), ("case", Value::Text("dead".into()))]);
        b.add(
            "ULS",
            "LoadCombination",
            vec![
                ("name", Value::Text("ULS".into())),
                ("cases", Value::List(vec![Value::Text("dead".into())])),
                ("factors", Value::List(vec![Value::Num(1.0)])),
            ],
        );
        let out = b.solve().unwrap();
        // Slab 6x4 = 24 m^2 splits evenly between B1 (12 m^2) and W_MAS (12 m^2); non-structural W_PART ignored.
        let trib: HashMap<&str, f64> = out["tributary"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["member"].as_str().unwrap(), r["area"].as_f64().unwrap()))
            .collect();
        assert!((trib["B1"] - 12.0).abs() <= 1e-6, "trib={trib:?}");
        assert!((trib["W_MAS"] - 12.0).abs() <= 1e-6, "trib={trib:?}");
        assert!(!trib.contains_key("W_PART"), "non-structural partition should not take slab load");

        // Beam receives 12 m^2 * 2 kPa = 24 kN slab load + self-weight (0.2*0.4*6*7850*9.81).
        let self_wt = 0.2 * 0.4 * 6.0 * 7850.0 * GRAVITY;
        let expected_rz = 24e3 + self_wt;
        let total_rz: f64 = out["reactions"].as_array().unwrap().iter().map(|r| r["fz"].as_f64().unwrap()).sum();
        assert!(
            (total_rz - expected_rz).abs() <= 1e-4,
            "expected {expected_rz} N beam reaction, got {total_rz}"
        );

        // Only OP_WIN (masonry wall) gets a lintel entry, not OP_DOOR_PART (gypsum partition).
        let lintels = out["lintels"].as_array().unwrap();
        assert_eq!(lintels.len(), 1, "lintels={lintels:?}");
        let l = &lintels[0];
        assert_eq!(l["opening"].as_str().unwrap(), "OP_WIN");
        assert_eq!(l["host"].as_str().unwrap(), "W_MAS");
        assert!((l["span"].as_f64().unwrap() - 1.8).abs() <= 1e-9);
        // w = 4000 (slab transfer) + 0.2*1800*9.81*0.9 (self-weight) = 7178.44 N/m
        let w_exp = 4000.0 + 0.2 * 1800.0 * 9.81 * 0.9;
        assert!((l["shear"].as_f64().unwrap() - w_exp * 1.8 / 2.0).abs() <= 1e-2);
        assert!((l["moment"].as_f64().unwrap() - w_exp * 1.8 * 1.8 / 8.0).abs() <= 1e-2);
        assert!(l["utilization"].as_f64().unwrap() > 0.0 && l["utilization"].as_f64().unwrap() < 1.0);
    }

    #[test]
    fn wall_line_load_and_snapped_point_load_feed_lintel() {
        let mut b = Builder::new();
        b.add(
            "CONC",
            "Material",
            vec![
                ("name", Value::Text("Concrete".into())),
                ("E", Value::Num(30e9)),
                ("density", Value::Num(2400.0)),
            ],
        );
        let conc = b.r("CONC");
        b.add(
            "WT_C",
            "WallType",
            vec![
                ("layer_thickness", Value::List(vec![Value::Num(0.2)])),
                ("layer_material", Value::List(vec![conc])),
            ],
        );
        b.add("L0", "Level", vec![("elevation", Value::Num(0.0))]);
        let (l0, wt_c) = (b.r("L0"), b.r("WT_C"));
        b.add(
            "W1",
            "Wall",
            vec![
                ("level", l0),
                ("type", wt_c),
                ("x1", Value::Num(0.0)),
                ("y1", Value::Num(0.0)),
                ("x2", Value::Num(4.0)),
                ("y2", Value::Num(0.0)),
                ("height", Value::Num(2.1)), // exact opening head -> zero wall self-weight above
            ],
        );
        let w1 = b.r("W1");
        b.add(
            "OP1",
            "Opening",
            vec![
                ("host", w1.clone()),
                ("kind", Value::Text("door".into())),
                ("offset", Value::Num(1.0)),
                ("width", Value::Num(2.0)),
                ("height", Value::Num(2.1)),
                ("sill", Value::Num(0.0)),
            ],
        );
        b.add("LLW", "LineLoad", vec![("host", w1.clone()), ("fz", Value::Num(-5e3)), ("case", Value::Text("D".into()))]);
        b.add(
            "PLW",
            "PointLoad",
            vec![("snap_to", w1), ("t", Value::Num(0.5)), ("fz", Value::Num(-10e3)), ("case", Value::Text("D".into()))],
        );
        b.add(
            "ULS",
            "LoadCombination",
            vec![
                ("name", Value::Text("ULS".into())),
                ("cases", Value::List(vec![Value::Text("D".into())])),
                ("factors", Value::List(vec![Value::Num(1.0)])),
            ],
        );
        let out = b.solve().unwrap();
        let l = &out["lintels"][0];
        // V = wL/2 + P/2 = 5e3*2/2 + 10e3/2 = 10e3 N; M = wL^2/8 + PL/4 = 5e3*4/8 + 10e3*2/4 = 7.5e3 Nm.
        assert!((l["shear"].as_f64().unwrap() - 10e3).abs() <= 1e-3, "l={l}");
        assert!((l["moment"].as_f64().unwrap() - 7.5e3).abs() <= 1e-3, "l={l}");
        let metrics = StructEngine::new().metrics(&out);
        assert!((metrics[0].value - l["utilization"].as_f64().unwrap()).abs() <= 1e-12);
    }

    #[test]
    fn face_connected_portal_frame_snaps_to_column_axes() {
        let mut b = Builder::new();
        b.add(
            "STEEL",
            "Material",
            vec![
                ("E", Value::Num(210e9)),
                ("G", Value::Num(81e9)),
                ("fy", Value::Num(275e6)),
            ],
        );
        let steel = b.r("STEEL");
        b.add("L0", "Level", vec![("elevation", Value::Num(0.0))]);
        b.add("L1", "Level", vec![("elevation", Value::Num(3.0))]);
        let (l0, l1) = (b.r("L0"), b.r("L1"));
        // Columns at x = 0 and x = 2.4 (0.20 m square -> inner faces at x = 0.10 and x = 2.30).
        for (cid, x) in [("CW", 0.0), ("CE", 2.4)] {
            b.add(
                cid,
                "Column",
                vec![
                    ("x", Value::Num(x)),
                    ("y", Value::Num(0.0)),
                    ("base", l0.clone()),
                    ("top", l1.clone()),
                    ("section_b", Value::Num(0.20)),
                    ("section_h", Value::Num(0.20)),
                    ("material", steel.clone()),
                ],
            );
            b.add(
                &format!("S_{cid}"),
                "Support",
                vec![
                    ("x", Value::Num(x)),
                    ("y", Value::Num(0.0)),
                    ("z", Value::Num(0.0)),
                    ("ux", Value::Bool(true)),
                    ("uy", Value::Bool(true)),
                    ("uz", Value::Bool(true)),
                    ("rx", Value::Bool(true)),
                    ("ry", Value::Bool(true)),
                    ("rz", Value::Bool(true)),
                ],
            );
        }
        // Beam authored flush between column faces (0.10..2.30 -> 2.20 m long).
        b.add(
            "BM",
            "Beam",
            vec![
                ("level", l1),
                ("x1", Value::Num(0.10)),
                ("y1", Value::Num(0.0)),
                ("x2", Value::Num(2.30)),
                ("y2", Value::Num(0.0)),
                ("section_b", Value::Num(0.20)),
                ("section_h", Value::Num(0.24)),
                ("material", steel),
            ],
        );
        let bm = b.r("BM");
        b.add(
            "LL",
            "LineLoad",
            vec![
                ("host", bm),
                ("fx", Value::Num(0.0)),
                ("fy", Value::Num(0.0)),
                ("fz", Value::Num(-4000.0)),
                ("case", Value::Text("dead".into())),
            ],
        );
        b.add(
            "ULS",
            "LoadCombination",
            vec![
                ("name", Value::Text("ULS".into())),
                ("cases", Value::List(vec![Value::Text("dead".into())])),
                ("factors", Value::List(vec![Value::Num(1.0)])),
            ],
        );
        let out = b.solve().expect("face-connected portal frame must solve cleanly");
        assert_eq!(out["nodes"].as_array().unwrap().len(), 4, "expected 4 nodes (no stub split)");
        assert_eq!(member_ids(&out), vec!["BM", "CE", "CW"], "expected no #2 column stub splits");
        let sum_rz: f64 = out["reactions"].as_array().unwrap().iter().map(|r| r["fz"].as_f64().unwrap()).sum();
        assert!((sum_rz - 9600.0).abs() <= 1e-2, "expected snapped beam total reaction 9600 N, got {sum_rz}");
    }

    #[test]
    fn self_weight_applies_to_beams_columns_and_standalone_chimneys() {
        let mut b = Builder::new();
        b.add(
            "BRICK",
            "Material",
            vec![("name", Value::Text("Brickwork".into())), ("density", Value::Num(1900.0)), ("fc", Value::Num(8e6))],
        );
        b.add("L0", "Level", vec![("elevation", Value::Num(0.0))]);
        b.add("L1", "Level", vec![("elevation", Value::Num(8.5))]);
        let (brick, l0, l1) = (b.r("BRICK"), b.r("L0"), b.r("L1"));
        b.add(
            "CH1",
            "Chimney",
            vec![
                ("level", l0),
                ("top", l1),
                ("x", Value::Num(0.0)),
                ("y", Value::Num(0.0)),
                ("width", Value::Num(0.64)),
                ("depth", Value::Num(0.96)),
                ("material", brick),
            ],
        );
        b.add(
            "ULS",
            "LoadCombination",
            vec![
                ("name", Value::Text("ULS".into())),
                ("cases", Value::List(vec![Value::Text("dead".into())])),
                ("factors", Value::List(vec![Value::Num(1.35)])),
            ],
        );
        let out = b.solve().unwrap();
        let want_w = 1900.0 * 0.64 * 0.96 * 8.5 * GRAVITY;
        let rz = out["reactions"][0]["fz"].as_f64().unwrap();
        assert!((rz - 1.35 * want_w).abs() <= 1e-3, "chimney rz={rz}, want {}", 1.35 * want_w);
        let n_min = out["members"][0]["N"][0].as_f64().unwrap();
        assert!((n_min + 1.35 * want_w).abs() <= 1e-3, "chimney N_min={n_min}");

        // Also test DL case on a beam + column portal frame with centerline beam top-snap.
        let mut pf = Builder::new();
        pf.add(
            "STEEL",
            "Material",
            vec![
                ("E", Value::Num(210e9)),
                ("G", Value::Num(81e9)),
                ("fy", Value::Num(275e6)),
                ("density", Value::Num(7850.0)),
            ],
        );
        let steel = pf.r("STEEL");
        pf.add("L0", "Level", vec![("elevation", Value::Num(0.0))]);
        pf.add("L1", "Level", vec![("elevation", Value::Num(3.0))]);
        let (l0, l1) = (pf.r("L0"), pf.r("L1"));
        for (cid, x) in [("CW", 0.0), ("CE", 4.0)] {
            pf.add(
                cid,
                "Column",
                vec![
                    ("x", Value::Num(x)),
                    ("y", Value::Num(0.0)),
                    ("base", l0.clone()),
                    ("top", l1.clone()),
                    ("section_b", Value::Num(0.20)),
                    ("section_h", Value::Num(0.20)),
                    ("material", steel.clone()),
                ],
            );
        }
        pf.add(
            "BM",
            "Beam",
            vec![
                ("level", l1),
                ("x1", Value::Num(0.0)),
                ("y1", Value::Num(0.0)),
                ("x2", Value::Num(4.0)),
                ("y2", Value::Num(0.0)),
                ("section_b", Value::Num(0.20)),
                ("section_h", Value::Num(0.30)),
                ("z_offset", Value::Num(0.0)),
                ("material", steel),
            ],
        );
        pf.add(
            "LC",
            "LoadCombination",
            vec![
                ("name", Value::Text("DL_ONLY".into())),
                ("cases", Value::List(vec![Value::Text("DL".into())])),
                ("factors", Value::List(vec![Value::Num(1.0)])),
            ],
        );
        let pf_out = pf.solve().unwrap();
        assert_eq!(pf_out["nodes"].as_array().unwrap().len(), 4);
        assert_eq!(member_ids(&pf_out), vec!["BM", "CE", "CW"]);
        let want_pf = (2.0 * 0.20 * 0.20 * 3.0 + 0.20 * 0.30 * 4.0) * 7850.0 * GRAVITY;
        let got_pf: f64 = pf_out["reactions"].as_array().unwrap().iter().map(|r| r["fz"].as_f64().unwrap()).sum();
        assert!((got_pf - want_pf).abs() <= 1e-2, "portal self-weight got={got_pf}, want={want_pf}");
    }

    #[test]
    fn wall_takedown_slenderness_and_foundation_bearing_match_closed_form() {
        let mut b = Builder::new();
        b.add(
            "BRICK",
            "Material",
            vec![("name", Value::Text("Brick".into())), ("density", Value::Num(1800.0)), ("fc", Value::Num(4e6))],
        );
        b.add(
            "CONC",
            "Material",
            vec![
                ("name", Value::Text("Concrete".into())),
                ("density", Value::Num(2400.0)),
                ("bearing_capacity", Value::Num(100_000.0)),
            ],
        );
        let (brick, conc) = (b.r("BRICK"), b.r("CONC"));
        b.add(
            "WT",
            "WallType",
            vec![
                ("layer_thickness", Value::List(vec![Value::Num(0.20)])),
                ("layer_material", Value::List(vec![brick])),
                ("layer_role", Value::List(vec![Value::Text("core".into())])),
            ],
        );
        b.add("L0", "Level", vec![("elevation", Value::Num(0.0))]);
        b.add("L1", "Level", vec![("elevation", Value::Num(3.0))]);
        let (wt, l0, l1) = (b.r("WT"), b.r("L0"), b.r("L1"));
        b.add(
            "W_G",
            "Wall",
            vec![
                ("level", l0),
                ("type", wt.clone()),
                ("x1", Value::Num(0.0)),
                ("y1", Value::Num(0.0)),
                ("x2", Value::Num(5.0)),
                ("y2", Value::Num(0.0)),
                ("height", Value::Num(3.0)),
            ],
        );
        b.add(
            "W_1",
            "Wall",
            vec![
                ("level", l1),
                ("type", wt),
                ("x1", Value::Num(0.0)),
                ("y1", Value::Num(0.0)),
                ("x2", Value::Num(5.0)),
                ("y2", Value::Num(0.0)),
                ("height", Value::Num(3.0)),
            ],
        );
        let w_g = b.r("W_G");
        b.add(
            "F_STRIP",
            "Foundation",
            vec![
                ("kind", Value::Text("strip".into())),
                ("host", w_g.clone()),
                ("width", Value::Num(0.50)),
                ("depth", Value::Num(0.30)),
                ("thickness", Value::Num(0.30)),
                ("material", conc),
            ],
        );
        b.add(
            "LL_TOP",
            "LineLoad",
            vec![("host", b.r("W_1")), ("fz", Value::Num(-40_000.0)), ("case", Value::Text("dead".into()))],
        );
        b.add(
            "ULS",
            "LoadCombination",
            vec![
                ("name", Value::Text("ULS".into())),
                ("cases", Value::List(vec![Value::Text("dead".into())])),
                ("factors", Value::List(vec![Value::Num(1.0)])),
            ],
        );
        let out = b.solve().unwrap();
        let walls_by_id: HashMap<&str, &Json> =
            out["walls"].as_array().unwrap().iter().map(|r| (r["id"].as_str().unwrap(), r)).collect();
        let wall_sw = 0.20 * 1800.0 * 3.0 * GRAVITY;
        let want_w1 = 40_000.0 + wall_sw;
        let want_wg = want_w1 + wall_sw;
        assert!((walls_by_id["W_1"]["axial_per_m"].as_f64().unwrap() - want_w1).abs() <= 1e-2);
        assert!((walls_by_id["W_G"]["axial_per_m"].as_f64().unwrap() - want_wg).abs() <= 1e-2);
        let slend = 3.0 / 0.20;
        let phi = 1.14 * 0.9 - 0.02 * slend;
        let want_util = want_wg / (phi * (4e6 / 1.5) * 0.20);
        assert!((walls_by_id["W_G"]["slenderness"].as_f64().unwrap() - slend).abs() <= 1e-9);
        assert!((walls_by_id["W_G"]["utilization"].as_f64().unwrap() - want_util).abs() <= 1e-9);

        let fnd = &out["foundations"][0];
        let want_q = want_wg / 0.50 + 2400.0 * 0.30 * GRAVITY;
        assert_eq!(fnd["id"].as_str().unwrap(), "F_STRIP");
        assert_eq!(fnd["host"].as_str().unwrap(), "W_G");
        assert!((fnd["bearing_pressure_pa"].as_f64().unwrap() - want_q).abs() <= 1e-2);
        assert!((fnd["allowable_pa"].as_f64().unwrap() - 100_000.0).abs() <= 1e-6);
        assert!((fnd["utilization"].as_f64().unwrap() - want_q / 100_000.0).abs() <= 1e-9);

        let m = StructEngine::new().metrics(&out);
        assert!((m[0].value - (want_q / 100_000.0).max(want_util)).abs() <= 1e-9);
    }

    #[test]
    fn metrics_includes_slabs_punching_shear_and_shear_walls() {
        let eng = StructEngine::new();
        for (key, row) in [
            ("slabs", json!({"id": "S1", "mx_max": 1.0, "my_max": 1.0, "mxy_max": 0.5, "deflection_max": 0.01, "utilization": 0.81})),
            ("punching_shear", json!({"column": "C1", "slab": "S1", "shear_pa": 1e6, "allowable_pa": 7e5, "utilization": 1.43})),
            ("shear_walls", json!({"id": "W1", "lateral_shear_n": 5e4, "utilization": 0.95})),
        ] {
            let mut doc = json!({
                "members": [{"id": "B1", "utilization": 0.25}],
                "slabs": [],
                "punching_shear": [],
                "shear_walls": [],
                "lintels": [],
                "walls": [],
                "foundations": [],
            });
            let want = row["utilization"].as_f64().unwrap();
            doc[key] = json!([row]);
            let m = eng.metrics(&doc);
            assert_eq!(m[0].key, "max_utilization");
            assert!((m[0].value - want).abs() <= 1e-12, "key={key}, got={}, want={want}", m[0].value);
        }
    }

    #[test]
    fn slab_fem_honors_host_interface_auto_void_and_flat_slab_punching_flags_overload() {
        let mut b = Builder::new();
        b.add(
            "CONC",
            "Material",
            vec![
                ("name", Value::Text("C30 Concrete".into())),
                ("E", Value::Num(30e9)),
                ("G", Value::Num(12.5e9)),
                ("fy", Value::Num(30e6)),
                ("fc", Value::Num(30e6)),
                ("density", Value::Num(0.0)),
            ],
        );
        let conc = b.r("CONC");
        b.add("L0", "Level", vec![("elevation", Value::Num(0.0))]);
        b.add("L1", "Level", vec![("elevation", Value::Num(3.0))]);
        let (l0, l1) = (b.r("L0"), b.r("L1"));
        b.add(
            "S_FLAT",
            "Slab",
            vec![
                ("level", l1.clone()),
                ("material", conc.clone()),
                ("thickness", Value::Num(0.12)),
                (
                    "boundary",
                    Value::List(vec![
                        Value::Num(0.0), Value::Num(0.0),
                        Value::Num(12.0), Value::Num(0.0),
                        Value::Num(12.0), Value::Num(12.0),
                        Value::Num(0.0), Value::Num(12.0),
                    ]),
                ),
            ],
        );
        for (cid, x, y) in [
            ("C_INT", 6.0, 6.0),
            ("C_SW", 0.15, 0.15),
            ("C_SE", 11.85, 0.15),
            ("C_NW", 0.15, 11.85),
            ("C_NE", 11.85, 11.85),
        ] {
            b.add(
                cid,
                "Column",
                vec![
                    ("x", Value::Num(x)),
                    ("y", Value::Num(y)),
                    ("base", l0.clone()),
                    ("top", l1.clone()),
                    ("section_b", Value::Num(0.25)),
                    ("section_h", Value::Num(0.25)),
                    ("material", conc.clone()),
                ],
            );
        }
        b.add(
            "AL1",
            "AreaLoad",
            vec![("host", b.r("S_FLAT")), ("pressure", Value::Num(25_000.0)), ("case", Value::Text("live".into()))],
        );
        b.add(
            "ULS",
            "LoadCombination",
            vec![
                ("name", Value::Text("ULS".into())),
                ("cases", Value::List(vec![Value::Text("live".into())])),
                ("factors", Value::List(vec![Value::Num(1.0)])),
            ],
        );
        let solid_out = b.solve().unwrap();
        let ps = solid_out["punching_shear"].as_array().unwrap();
        assert_eq!(ps.len(), 5);
        let c_int = ps.iter().find(|r| r["column"] == "C_INT").unwrap();
        assert!(c_int["utilization"].as_f64().unwrap() > 1.0, "expected overloaded thin slab: {c_int}");
        let m = StructEngine::new().metrics(&solid_out);
        assert!(m[0].value >= c_int["utilization"].as_f64().unwrap() - 1e-12);

        // Add a penetrating Chimney (triggers HostInterfaceGraph auto-void with no SlabOpening).
        b.add(
            "CH_VOID",
            "Chimney",
            vec![
                ("level", l0),
                ("height", Value::Num(6.0)),
                ("x", Value::Num(3.0)),
                ("y", Value::Num(3.0)),
                ("width", Value::Num(1.2)),
                ("depth", Value::Num(1.2)),
                ("material", conc),
            ],
        );
        let void_out = b.solve().unwrap();
        let w_solid = solid_out["slabs"][0]["deflection_max"].as_f64().unwrap();
        let w_void = void_out["slabs"][0]["deflection_max"].as_f64().unwrap();
        assert!(w_void > 0.0 && w_void.is_finite() && (w_void - w_solid).abs() > 1e-6);
    }
}
