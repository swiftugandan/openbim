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
use crate::span;
use crate::tributary::{self, Segment, P2};

/// Node merge, split, Support and PointLoad matching tolerance (m).
const TOL: f64 = 1e-6;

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
        let member_max = result
            .get("members")
            .and_then(Json::as_array)
            .and_then(|members| members.iter().filter_map(|m| m.get("utilization").and_then(Json::as_f64)).reduce(f64::max));
        let lintel_max = result
            .get("lintels")
            .and_then(Json::as_array)
            .and_then(|lintels| lintels.iter().filter_map(|l| l.get("utilization").and_then(Json::as_f64)).reduce(f64::max));
        let max_utilization = match (member_max, lintel_max) {
            (Some(a), Some(b)) => a.max(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => 0.0,
        };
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

/// A Column or Beam as authored.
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
    reference: V3,
    /// The Beam's Level (None for a Column).
    level: Option<EntityId>,
    column: bool,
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
    section_h: f64,
    column: bool,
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
    struct_thickness: f64,
    /// Wall mass per m² of elevation area (kg/m²) = Σ (layer_t · layer_density).
    mass_per_area: f64,
    /// Explicit material strength `fy` (Pa) on a structural masonry/concrete layer, if present.
    material_fy: Option<f64>,
    masonry_or_concrete: bool,
    load_bearing: bool,
    /// Tributary area received from supported slabs.
    tributary: Option<f64>,
    /// Distributed downward vertical loads along the wall: `(case, [(s, w_down N/m)])`.
    dist_loads: Vec<(String, Vec<(f64, f64)>)>,
    /// Point downward vertical loads along the wall: `(case, s, p_down N)`.
    point_loads: Vec<(String, f64, f64)>,
}

/// Classify a `Material` entity for masonry/concrete lintel checks and wall load-bearing status.
/// Returns `(is_masonry_or_concrete, is_structural, density_kg_m3, fy_opt)`.
fn classify_material(m: &Entity) -> (bool, bool, f64, Option<f64>) {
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
    let density_prop = match m.props.get("density") {
        Some(Value::Num(x)) if x.is_finite() && *x >= 0.0 => Some(*x),
        _ => None,
    };
    let fy_prop = match m.props.get("fy") {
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
    let is_masonry_or_concrete = hatch_lc == "brick"
        || hatch_lc == "concrete"
        || MASONRY_KW.iter().any(|k| name_lc.contains(k))
        || (!is_non_masonry && density_prop.is_some_and(|d| d >= 1200.0) && e_mod.is_some_and(|e| e >= 2e9));

    let is_structural = is_masonry_or_concrete
        || e_mod.is_some_and(|e| e >= 1e9)
        || hatch_lc == "steel"
        || hatch_lc == "wood";

    let default_density = if hatch_lc == "concrete" || name_lc.contains("concrete") {
        2400.0
    } else if is_masonry_or_concrete {
        1800.0
    } else {
        0.0
    };
    (is_masonry_or_concrete, is_structural, density_prop.unwrap_or(default_density), fy_prop)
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
    let material = |p: &Props<'_, '_>| -> Result<(f64, f64, f64), EngineError> {
        let m = p.target("material", "Material")?;
        let name = ctx.name(m.id);
        let mp = p.of(m, &name);
        Ok((mp.positive("E")?, mp.positive("G")?, mp.positive("fy")?))
    };
    let mut physical: Vec<Physical> = Vec::new();
    for (name, e) in entities.iter().filter(|(_, e)| e.kind == "Column" || e.kind == "Beam") {
        let p = Props { ctx, name, e };
        let (b, h) = (p.positive("section_b")?, p.positive("section_h")?);
        let (em, gm, fy) = material(&p)?;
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
            reference,
            level,
            column,
        });
    }

    // ---------------------------------------------------------------- walls (for snapping, slab transfer & lintels)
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
        let mut mass_per_area = 0.0;
        let mut masonry_or_concrete = false;
        let mut has_structural_layer = false;
        let mut has_layer_materials = false;
        let mut material_fy: Option<f64> = None;

        if let Ok(wt) = p.target("type", "WallType") {
            let wt_name = ctx.name(wt.id);
            let wtp = p.of(wt, &wt_name);
            let thicknesses = wtp.nums("layer_thickness").unwrap_or_default();
            let mat_vals = wtp.list("layer_material").unwrap_or(&[]);
            for (idx, &t) in thicknesses.iter().enumerate() {
                if t <= 0.0 {
                    continue;
                }
                total_thickness += t;
                if let Some(Value::Ref(mid)) = mat_vals.get(idx) {
                    if let Some(mat_e) = ctx.document().get(*mid) {
                        has_layer_materials = true;
                        let (is_mc, is_struct, density, fy_opt) = classify_material(mat_e);
                        mass_per_area += t * density;
                        if is_mc {
                            masonry_or_concrete = true;
                            struct_thickness += t;
                            if material_fy.is_none() {
                                material_fy = fy_opt;
                            }
                        }
                        if is_struct {
                            has_structural_layer = true;
                        }
                    }
                }
            }
        }
        if struct_thickness <= 0.0 {
            struct_thickness = total_thickness;
        }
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
            struct_thickness,
            mass_per_area,
            material_fy,
            masonry_or_concrete,
            load_bearing,
            tributary: None,
            dist_loads: Vec::new(),
            point_loads: Vec::new(),
        });
    }

    // Analytical beam-to-column face snapping: if a beam end terminates within a column's cross-
    // section footprint (and is not already meeting another member axis), snap it to the column axis.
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
        if physical[bi].column {
            continue;
        }
        let bh = physical[bi].h;
        for end_idx in 0..2 {
            let pt = if end_idx == 0 { physical[bi].start } else { physical[bi].end };
            let near_other = orig_segs
                .iter()
                .enumerate()
                .any(|(oi, &(a, b))| oi != bi && seg_dist(pt, a, b) <= TOL);
            if near_other {
                continue;
            }
            if let Some(&(_, cx, cy, zb, zt, _, _)) = col_boxes.iter().find(|&&(_, cx, cy, zb, zt, cb, ch)| {
                (pt[0] - cx).abs() <= cb / 2.0 + TOL
                    && (pt[1] - cy).abs() <= ch / 2.0 + TOL
                    && pt[2] >= zb - TOL
                    && pt[2] <= zt + bh / 2.0 + TOL
            }) {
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
                point_loads.push((k, case, f));
            } else if let Some(wi) = walls.iter().position(|w| w.entity_id == tid) {
                let w = &walls[wi];
                let (p0, p1) = ([w.a[0], w.a[1], w.z_top], [w.b[0], w.b[1], w.z_top]);
                let t = resolve_t(p0, p1)?;
                let s = t * w.len;
                walls[wi].point_loads.push((case, s, -f[2]));
            } else {
                return Err(input(format!(
                    "PointLoad {name}: `snap_to` must reference a Beam, Column, or Wall"
                )));
            }
        } else {
            let pt = [p.num("x")?, p.num("y")?, p.num("z")?];
            let k = if let Some(k) = nearest_node(&nodes, pt) {
                k
            } else {
                let best = ends
                    .iter()
                    .filter_map(|&(i, j)| interior_axis_projection(nodes[i], nodes[j], pt))
                    .min_by(|a, b| a.2.total_cmp(&b.2));
                let Some((_, foot, _)) = best else {
                    return Err(input(format!(
                        "PointLoad {name}: no analytical node or member axis within {TOL} of {pt:?}"
                    )));
                };
                if let Some(k) = nearest_node(&nodes, foot) {
                    k
                } else {
                    nodes.push(foot);
                    nodes.len() - 1
                }
            };
            point_loads.push((k, case, f));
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
                section_h: h,
                column: m.column,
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
    let base = physical.iter().filter(|m| m.column).map(|m| m.start[2]).fold(f64::INFINITY, f64::min);
    for (m, &(i, _)) in physical.iter().zip(&ends) {
        if m.column && (m.start[2] - base).abs() <= TOL {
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
                .filter(|(m, _)| !m.column)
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
    for (k, f) in overrides {
        restraints[k] = f;
    }
    for (k, r) in restraints.iter().enumerate() {
        if r.iter().any(|&b| b) {
            frame.fix(k, *r);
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
                    span_overlap_on_member(nodes[m.i], nodes[m.j], m.section_h, m.column, p1, p2)
                {
                    matched = true;
                    apply_member_span_load(&mut frame, m, &case, dir, vec![(s_lo, 1.0), (s_hi, 1.0)]);
                }
            }
            for w in &mut walls {
                if let Some((s_lo, s_hi)) = span_overlap_on_wall(w, p1, p2) {
                    matched = true;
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
    }
    let mut slabs: HashMap<EntityId, SlabInfo> = HashMap::new();
    for (name, e) in of_kind("Slab") {
        let p = Props { ctx, name, e };
        let part = (|| -> Result<Option<(Vec<SlabSupport>, tributary::Partition)>, EngineError> {
            let (level, z_slab) = level_elevation(&p, "level")?;
            let t_slab = p.num_or("thickness", 0.0)?.max(0.0);
            let outer = polygon(&p.nums("boundary")?, &format!("Slab {name}")).map_err(input)?;
            let mut holes = Vec::new();
            for (hn, he) in of_kind("SlabOpening") {
                if matches!(he.props.get("host"), Some(Value::Ref(h)) if *h == e.id) {
                    let hp = Props { ctx, name: hn, e: he };
                    holes.push(polygon(&hp.nums("boundary")?, &format!("SlabOpening {hn}")).map_err(input)?);
                }
            }
            let mut support: Vec<SlabSupport> = (0..members.len())
                .filter(|&k| members[k].level == Some(level))
                .map(SlabSupport::Member)
                .collect();
            for (wi, w) in walls.iter().enumerate() {
                // A load-bearing wall supports a slab if it rises from below to the slab soffit/datum.
                if w.load_bearing
                    && w.z_base < z_slab - TOL
                    && w.z_top >= z_slab - t_slab - 0.05
                    && w.z_top <= z_slab + 0.05
                {
                    support.push(SlabSupport::Wall(wi));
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
            let part = tributary::partition(&outer, &holes, &segs);
            Ok(Some((support, part)))
        })();
        let part = part.map_err(|e| e.message().to_string());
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
        slabs.insert(e.id, SlabInfo { part });
    }

    // ---------------------------------------------------------------- area loads
    for (name, e) in of_kind("AreaLoad") {
        let p = Props { ctx, name, e };
        let slab = p.target("host", "Slab")?;
        let q = p.num("pressure")?;
        let case = p.text("case")?;
        let info = &slabs[&slab.id];
        let (support, part) = match &info.part {
            Err(msg) => return Err(EngineError::Input(msg.clone())),
            Ok(None) => {
                return Err(input(format!(
                    "AreaLoad {name}: slab {} has no supporting Beam or load-bearing Wall on its Level",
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
        let w_self_base = w.mass_per_area * 9.81 * h_above;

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
                // Scale wall dead weight by dead-case factor when present, else 1.0.
                let dead_f = ["dead", "D", "DL", "G"]
                    .iter()
                    .find_map(|dc| {
                        let has = c.factors.iter().any(|(n, _)| n.eq_ignore_ascii_case(dc));
                        has.then(|| {
                            c.factors.iter().filter(|(n, _)| n.eq_ignore_ascii_case(dc)).map(|(_, f)| *f).sum::<f64>()
                        })
                    })
                    .unwrap_or(1.0);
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
        "reactions": reaction_rows,
        "tributary": tributary_rows,
        "lintels": lintel_rows,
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

        // Beam receives 12 m^2 * 2 kPa = 24 kN -> reactions sum to 24 kN.
        let total_rz: f64 = out["reactions"].as_array().unwrap().iter().map(|r| r["fz"].as_f64().unwrap()).sum();
        assert!((total_rz - 24e3).abs() <= 1e-4, "expected 24 kN beam reaction, got {total_rz}");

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
        let sum_rz: f64 = out["reactions"].as_array().unwrap().iter().map(|r| r["fz"].as_f64().unwrap()).sum();
        assert!((sum_rz - 9600.0).abs() <= 1e-2, "expected snapped beam total reaction 9600 N, got {sum_rz}");
    }
}
