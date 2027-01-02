//! Stratum 1 live parametric solver (`ResolvedParams`): binds `bim-solver`
//! ([`Sketch`], [`Sketch3`], and symbolic [`Expr`] equations) to live BIM
//! elements ahead of footprint and geometry compilation (`spec/schema.md`).
//!
//! Supported bindings (without mutating authored [`Document`] props):
//! - `Wall.grid_a` / `Wall.grid_b`: endpoint anchors projected onto referenced `Grid` lines.
//! - `Constraint` kinds: `coincident`, `parallel`, `perpendicular`, `distance`, `angle`,
//!   `datum`, `align_grid`, and symbolic `expr`.
//!
//! Over-constrained, singular, invalid, degenerate, or inconsistent constraint groups
//! materialize deterministic [`ConflictDiagnostic`] records. Inconsistent or singular
//! groups fall back cleanly to authored coordinates while non-conflicting groups remain
//! solved.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bim_doc::{Document, Entity, EntityId, Value};
use bim_incr::Db;
use bim_solver::{
    parse_equation, solve_exprs, Constraint as SolverConstraint, Constraint3, Expr, Sketch,
    Sketch3, Status, INCONSISTENT_RESIDUAL,
};

use crate::entity_name;
use crate::query::{Catalog, GlobalKindInput, GridAnchoredWallsInput, Record};

/// Magnitude limit matching `bim-crdt` so malformed coordinates cannot overflow to NaN/Inf.
const MAX_MAGNITUDE: f64 = 1e100;

/// Minimum length for a non-degenerate `Grid` reference line (m).
const MIN_GRID_LEN: f64 = 1e-12;

/// A deterministic conflict diagnostic materialized by the Stratum 1 parametric solver
/// (`spec/schema.md`, `ConflictDiagnostic`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ConflictDiagnostic {
    /// Deterministic derived id (`EntityId::derive("conflict:<entity><key>[<target>]")`).
    pub id: EntityId,
    /// Offending entity id (the `Constraint` or anchored `Wall`).
    pub entity: EntityId,
    /// `_name` (else id string) of `entity`.
    pub entity_name: String,
    /// Offending prop key (e.g. `"kind"`, `"expr"`, `"grid_a"`, `"grid_b"`).
    pub key: String,
    /// Optional related target entity id.
    pub target: Option<EntityId>,
    /// Optional `_name` (else id string) of `target`.
    pub target_name: Option<String>,
    /// Stable reason code (`"constraint_unsatisfiable"`, `"constraint_overconstrained"`,
    /// `"constraint_singular"`, `"constraint_invalid_expr"`, `"constraint_degenerate"`).
    pub reason: String,
}

impl ConflictDiagnostic {
    fn new(
        entity: EntityId,
        entity_name: String,
        key: impl Into<String>,
        target: Option<(EntityId, String)>,
        reason: impl Into<String>,
    ) -> Self {
        let key = key.into();
        let (target_id, target_name) = match target {
            Some((id, name)) => (Some(id), Some(name)),
            None => (None, None),
        };
        let seed = match target_id {
            Some(t) => format!("conflict:{entity}{key}{t}"),
            None => format!("conflict:{entity}{key}"),
        };
        Self {
            id: EntityId::derive(&seed),
            entity,
            entity_name,
            key,
            target: target_id,
            target_name,
            reason: reason.into(),
        }
    }
}

/// Output of the Stratum 1 [`crate::query::ResolvedParams`] query.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResolvedParamsData {
    /// Resolved numeric prop overrides keyed by `(entity_id, prop_name)`.
    pub values: BTreeMap<EntityId, BTreeMap<String, f64>>,
    /// Deterministic conflict diagnostics from parametric resolution, sorted by id.
    pub conflicts: Vec<ConflictDiagnostic>,
}

impl ResolvedParamsData {
    /// Returns the solved numeric value for `(id, key)`, if overridden by the solver.
    pub fn get(&self, id: EntityId, key: &str) -> Option<f64> {
        self.values.get(&id).and_then(|m| m.get(key)).copied()
    }

    /// Returns all solved numeric prop overrides for `id`, if any.
    pub fn entity(&self, id: EntityId) -> Option<&BTreeMap<String, f64>> {
        self.values.get(&id)
    }

    /// True if there are neither resolved overrides nor conflict diagnostics.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.conflicts.is_empty()
    }
}

/// Runs the Stratum 1 parametric solver directly against a [`Document`] (without building solids).
pub fn solve_document(doc: &Document) -> ResolvedParamsData {
    let mut constraints: Vec<(String, EntityId)> = Vec::new();
    let mut anchored_walls: Vec<EntityId> = Vec::new();
    let mut name_map: BTreeMap<String, Option<EntityId>> = BTreeMap::new();
    for e in doc.entities() {
        let name = entity_name(e);
        name_map
            .entry(name)
            .and_modify(|slot| *slot = None)
            .or_insert(Some(e.id));
        if e.kind == "Constraint" {
            constraints.push((entity_name(e), e.id));
        } else if e.kind == "Wall" && has_grid_anchor(e) {
            anchored_walls.push(e.id);
        }
    }
    if constraints.is_empty() && anchored_walls.is_empty() {
        return ResolvedParamsData::default();
    }
    constraints.sort();
    anchored_walls.sort();
    let src = DocSource { doc, name_map };
    solve_with_source(&src, &constraints, &anchored_walls)
}

/// True if `Wall` entity `e` sets `grid_a` or `grid_b` to a `Ref`.
pub(crate) fn has_grid_anchor(e: &Entity) -> bool {
    e.kind == "Wall"
        && (matches!(e.props.get("grid_a"), Some(Value::Ref(_)))
            || matches!(e.props.get("grid_b"), Some(Value::Ref(_))))
}

/// Body of the Stratum 1 [`crate::query::ResolvedParams`] query.
/// Reads only raw `Record` inputs, `GlobalKindInput("Constraint")`, `GridAnchoredWallsInput`,
/// and (lazily for `expr` constraints referencing named entities) `Catalog`.
pub(crate) fn resolve(db: &Db) -> ResolvedParamsData {
    let constraints = db.input::<GlobalKindInput>(&"Constraint".to_string()).map(|v| (*v).clone()).unwrap_or_default();
    let anchored_walls = db.input::<GridAnchoredWallsInput>(&()).map(|v| (**v).clone()).unwrap_or_default();
    if constraints.is_empty() && anchored_walls.is_empty() {
        return ResolvedParamsData::default();
    }
    let src = DbSource { db, name_cache: std::cell::RefCell::new(None) };
    solve_with_source(&src, &constraints, &anchored_walls)
}

trait ParamSource {
    fn get(&self, id: EntityId) -> Option<Arc<Entity>>;
    fn resolve_name(&self, name: &str) -> Option<EntityId>;
}

struct DbSource<'a> {
    db: &'a Db,
    name_cache: std::cell::RefCell<Option<BTreeMap<String, Option<EntityId>>>>,
}

impl ParamSource for DbSource<'_> {
    fn get(&self, id: EntityId) -> Option<Arc<Entity>> {
        self.db.input::<Record>(&id)
    }

    fn resolve_name(&self, name: &str) -> Option<EntityId> {
        let mut cache = self.name_cache.borrow_mut();
        let map = cache.get_or_insert_with(|| {
            let catalog = self.db.get::<Catalog>(&());
            let mut m: BTreeMap<String, Option<EntityId>> = BTreeMap::new();
            for list in catalog.by_kind.values() {
                for (n, id) in list {
                    m.entry(n.clone())
                        .and_modify(|slot| {
                            if *slot != Some(*id) {
                                *slot = None;
                            }
                        })
                        .or_insert(Some(*id));
                }
            }
            m
        });
        if let Some(opt) = map.get(name) {
            return *opt;
        }
        let parsed = EntityId::parse(name);
        if self.get(parsed).is_some() {
            return Some(parsed);
        }
        None
    }
}

struct DocSource<'a> {
    doc: &'a Document,
    name_map: BTreeMap<String, Option<EntityId>>,
}

impl ParamSource for DocSource<'_> {
    fn get(&self, id: EntityId) -> Option<Arc<Entity>> {
        self.doc.get(id).map(|e| Arc::new(e.clone()))
    }

    fn resolve_name(&self, name: &str) -> Option<EntityId> {
        if let Some(opt) = self.name_map.get(name) {
            return *opt;
        }
        let parsed = EntityId::parse(name);
        self.doc.get(parsed).map(|_| parsed)
    }
}

// ------------------------------------------------------------------ variable / prop helpers

type VarKey = (EntityId, String);
type PointRef = [VarKey; 2];
type Point3Ref = [VarKey; 3];

fn finite_num(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Num(x)) if x.is_finite() && x.abs() <= MAX_MAGNITUDE => Some(*x),
        _ => None,
    }
}

fn raw_prop_num(src: &dyn ParamSource, e: &Entity, key: &str) -> Option<f64> {
    if let Some(x) = finite_num(e.props.get(key)) {
        return Some(x);
    }
    if let Some(Value::Ref(pid)) = e.props.get("product") {
        if *pid != e.id {
            if let Some(prod) = src.get(*pid) {
                return finite_num(prod.props.get(key));
            }
        }
    }
    None
}

fn canonical_prop_name<'a>(e: &Entity, prop: &'a str) -> &'a str {
    if is_line_kind(&e.kind) && !e.props.contains_key(prop) {
        match prop {
            "x" => "x1",
            "y" => "y1",
            _ => prop,
        }
    } else {
        prop
    }
}

fn initial_num(src: &dyn ParamSource, e: &Entity, prop: &str) -> Option<f64> {
    let key = canonical_prop_name(e, prop);
    if let Some(x) = raw_prop_num(src, e, key) {
        return Some(x);
    }
    match (e.kind.as_str(), key) {
        ("Point" | "Port", "z") => Some(0.0),
        ("Wall", "base_offset") => Some(0.0),
        ("Beam" | "Furniture", "z_offset") => Some(0.0),
        ("RoofPlane", "eave_elevation") => Some(0.0),
        ("StairFlight", "z") => {
            let Some(Value::Ref(stair_id)) = e.props.get("stair") else { return None };
            let stair = src.get(*stair_id).filter(|s| s.kind == "Stair")?;
            let Some(Value::Ref(base_id)) = stair.props.get("base") else { return None };
            let level = src.get(*base_id).filter(|l| l.kind == "Level")?;
            raw_prop_num(src, &level, "elevation")
        }
        _ => None,
    }
}

fn is_point_kind(kind: &str) -> bool {
    matches!(
        kind,
        "Point" | "Column" | "Chimney" | "Furniture" | "Space" | "Port" | "StairFlight" | "Ramp"
    )
}

fn is_line_kind(kind: &str) -> bool {
    matches!(kind, "Wall" | "Beam" | "CurtainWall" | "Grid" | "SectionMarker")
}

fn point2_vars(src: &dyn ParamSource, e: &Entity) -> Option<(PointRef, [[f64; 2]; 1])> {
    if !is_point_kind(&e.kind) {
        return None;
    }
    let x = initial_num(src, e, "x")?;
    let y = initial_num(src, e, "y")?;
    Some(([(e.id, "x".to_string()), (e.id, "y".to_string())], [[x, y]]))
}

fn point3_vars(src: &dyn ParamSource, e: &Entity) -> Option<(Point3Ref, [f64; 3])> {
    if e.kind != "Point" {
        return None;
    }
    if !e.props.contains_key("z") {
        return None;
    }
    let x = initial_num(src, e, "x")?;
    let y = initial_num(src, e, "y")?;
    let z = raw_prop_num(src, e, "z")?;
    Some((
        [(e.id, "x".to_string()), (e.id, "y".to_string()), (e.id, "z".to_string())],
        [x, y, z],
    ))
}

fn line2_vars(src: &dyn ParamSource, e: &Entity) -> Option<([PointRef; 2], [[f64; 2]; 2])> {
    if !is_line_kind(&e.kind) {
        return None;
    }
    let x1 = initial_num(src, e, "x1")?;
    let y1 = initial_num(src, e, "y1")?;
    let x2 = initial_num(src, e, "x2")?;
    let y2 = initial_num(src, e, "y2")?;
    Some((
        [
            [(e.id, "x1".to_string()), (e.id, "y1".to_string())],
            [(e.id, "x2".to_string()), (e.id, "y2".to_string())],
        ],
        [[x1, y1], [x2, y2]],
    ))
}

struct GridLine {
    p0: [f64; 2],
    u: [f64; 2],
    n: [f64; 2],
}

fn grid_line(src: &dyn ParamSource, g: &Entity) -> Option<GridLine> {
    if g.kind != "Grid" {
        return None;
    }
    let x1 = raw_prop_num(src, g, "x1")?;
    let y1 = raw_prop_num(src, g, "y1")?;
    let x2 = raw_prop_num(src, g, "x2")?;
    let y2 = raw_prop_num(src, g, "y2")?;
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len = dx.hypot(dy);
    if !(len > MIN_GRID_LEN && len.is_finite()) {
        return None;
    }
    let u = [dx / len, dy / len];
    let n = [-u[1], u[0]];
    Some(GridLine { p0: [x1, y1], u, n })
}

/// Symbolic elevation expression of `e` together with the variable that represents
/// `e`'s own adjustable elevation/offset prop (so changing a `Level` updates dependent
/// `base_offset`/`z_offset`/`eave_elevation` values cleanly).
struct DatumBinding {
    expr: Expr,
    vars: Vec<VarKey>,
    owned_var: VarKey,
}

fn datum_binding(src: &dyn ParamSource, e: &Entity) -> Option<DatumBinding> {
    match e.kind.as_str() {
        "Level" | "StairLanding" | "GradingPad" => {
            let _ = initial_num(src, e, "elevation")?;
            let vk = (e.id, "elevation".to_string());
            Some(DatumBinding { expr: Expr::var(0), vars: vec![vk.clone()], owned_var: vk })
        }
        "Point" | "Port" | "StairFlight" => {
            let _ = initial_num(src, e, "z")?;
            let vk = (e.id, "z".to_string());
            Some(DatumBinding { expr: Expr::var(0), vars: vec![vk.clone()], owned_var: vk })
        }
        "Wall" => {
            let Some(Value::Ref(lid)) = e.props.get("level") else { return None };
            let lvl = src.get(*lid).filter(|l| l.kind == "Level")?;
            let _ = initial_num(src, &lvl, "elevation")?;
            let _ = initial_num(src, e, "base_offset")?;
            let v_lvl = (lvl.id, "elevation".to_string());
            let v_off = (e.id, "base_offset".to_string());
            Some(DatumBinding {
                expr: Expr::var(0) + Expr::var(1),
                vars: vec![v_lvl, v_off.clone()],
                owned_var: v_off,
            })
        }
        "Beam" => {
            let Some(Value::Ref(lid)) = e.props.get("level") else { return None };
            let lvl = src.get(*lid).filter(|l| l.kind == "Level")?;
            let _ = initial_num(src, &lvl, "elevation")?;
            let _ = initial_num(src, e, "z_offset")?;
            let v_lvl = (lvl.id, "elevation".to_string());
            let v_off = (e.id, "z_offset".to_string());
            Some(DatumBinding {
                expr: Expr::var(0) - Expr::var(1),
                vars: vec![v_lvl, v_off.clone()],
                owned_var: v_off,
            })
        }
        "Furniture" => {
            let Some(Value::Ref(lid)) = e.props.get("level") else { return None };
            let lvl = src.get(*lid).filter(|l| l.kind == "Level")?;
            let _ = initial_num(src, &lvl, "elevation")?;
            let _ = initial_num(src, e, "z_offset")?;
            let v_lvl = (lvl.id, "elevation".to_string());
            let v_off = (e.id, "z_offset".to_string());
            Some(DatumBinding {
                expr: Expr::var(0) + Expr::var(1),
                vars: vec![v_lvl, v_off.clone()],
                owned_var: v_off,
            })
        }
        "RoofPlane" => {
            let Some(Value::Ref(rid)) = e.props.get("roof") else { return None };
            let roof = src.get(*rid).filter(|r| r.kind == "Roof")?;
            let Some(Value::Ref(lid)) = roof.props.get("level") else { return None };
            let lvl = src.get(*lid).filter(|l| l.kind == "Level")?;
            let _ = initial_num(src, &lvl, "elevation")?;
            let _ = initial_num(src, e, "eave_elevation")?;
            let v_lvl = (lvl.id, "elevation".to_string());
            let v_off = (e.id, "eave_elevation".to_string());
            Some(DatumBinding {
                expr: Expr::var(0) + Expr::var(1),
                vars: vec![v_lvl, v_off.clone()],
                owned_var: v_off,
            })
        }
        _ => None,
    }
}

/// A compiled constraint ready for connected-component decomposition and solving.
#[derive(Clone)]
enum RawSpec {
    Coincident2(PointRef, PointRef),
    Coincident3(Point3Ref, Point3Ref),
    Distance2(PointRef, PointRef, f64),
    Distance3(Point3Ref, Point3Ref, f64),
    PerpDistLineToPoint {
        line: [PointRef; 2],
        pt: PointRef,
        dist: f64,
        side: f64,
    },
    ParallelLineOffset {
        a: [PointRef; 2],
        b: [PointRef; 2],
        signed_offset: f64,
    },
    MidpointDistance {
        a: [PointRef; 2],
        b: [PointRef; 2],
        dist: f64,
    },
    Parallel2([PointRef; 2], [PointRef; 2]),
    Perpendicular2([PointRef; 2], [PointRef; 2]),
    Angle2([PointRef; 2], [PointRef; 2], f64),
    OnLine {
        pt: PointRef,
        p0: [f64; 2],
        n: [f64; 2],
        offset: f64,
    },
    ExprEq {
        expr: Expr,
        vars: Vec<VarKey>,
    },
}

struct RawConstraint {
    diag_entity: EntityId,
    diag_entity_name: String,
    diag_key: String,
    diag_target: Option<(EntityId, String)>,
    all_vars: Vec<VarKey>,
    free_vars: Vec<VarKey>,
    spec: RawSpec,
}

impl RawConstraint {
    fn is_pure_sketch2(&self) -> bool {
        matches!(
            self.spec,
            RawSpec::Coincident2(..)
                | RawSpec::Distance2(..)
                | RawSpec::Parallel2(..)
                | RawSpec::Perpendicular2(..)
                | RawSpec::Angle2(..)
        )
    }

    fn is_pure_sketch3(&self) -> bool {
        matches!(self.spec, RawSpec::Coincident3(..) | RawSpec::Distance3(..))
    }

    fn conflict(&self, reason: &str) -> ConflictDiagnostic {
        ConflictDiagnostic::new(
            self.diag_entity,
            self.diag_entity_name.clone(),
            self.diag_key.clone(),
            self.diag_target.clone(),
            reason,
        )
    }
}

fn push_point(v: &mut Vec<VarKey>, p: &PointRef) {
    v.push(p[0].clone());
    v.push(p[1].clone());
}

fn push_line(v: &mut Vec<VarKey>, l: &[PointRef; 2]) {
    push_point(v, &l[0]);
    push_point(v, &l[1]);
}

fn closest_endpoint_pair(pa: [[f64; 2]; 2], pb: [[f64; 2]; 2]) -> (usize, usize) {
    let mut best = (0, 0);
    let mut best_d2 = f64::INFINITY;
    for (i, a) in pa.iter().enumerate() {
        for (j, b) in pb.iter().enumerate() {
            let d2 = (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);
            if d2 < best_d2 {
                best_d2 = d2;
                best = (i, j);
            }
        }
    }
    best
}

fn closest_endpoint_to_point(pa: [[f64; 2]; 2], pt: [f64; 2]) -> usize {
    let d0 = (pa[0][0] - pt[0]).powi(2) + (pa[0][1] - pt[1]).powi(2);
    let d1 = (pa[1][0] - pt[0]).powi(2) + (pa[1][1] - pt[1]).powi(2);
    if d0 <= d1 { 0 } else { 1 }
}

fn free_pair_vars(
    ent_a: &Entity,
    vars_a: Vec<VarKey>,
    ent_b: &Entity,
    vars_b: Vec<VarKey>,
) -> Vec<VarKey> {
    match (ent_a.kind == "Grid", ent_b.kind == "Grid") {
        (true, false) => vars_b,
        (false, true) => vars_a,
        (true, true) => vars_b,
        (false, false) => {
            let mut out = vars_a;
            out.extend(vars_b);
            out
        }
    }
}

fn collect_grid_anchors(
    src: &dyn ParamSource,
    anchored_walls: &[EntityId],
    constraints: &mut Vec<RawConstraint>,
    conflicts: &mut Vec<ConflictDiagnostic>,
    initials: &mut BTreeMap<VarKey, f64>,
) {
    for &wid in anchored_walls {
        let Some(wall) = src.get(wid).filter(|e| e.kind == "Wall") else { continue };
        let wname = entity_name(&wall);
        for (prop_key, x_key, y_key) in [("grid_a", "x1", "y1"), ("grid_b", "x2", "y2")] {
            let Some(Value::Ref(gid)) = wall.props.get(prop_key) else { continue };
            let Some(grid) = src.get(*gid) else { continue };
            if grid.kind != "Grid" {
                continue;
            }
            let Some(gl) = grid_line(src, &grid) else {
                conflicts.push(ConflictDiagnostic::new(
                    wall.id,
                    wname.clone(),
                    prop_key,
                    Some((grid.id, entity_name(&grid))),
                    "constraint_degenerate",
                ));
                continue;
            };
            let (Some(x), Some(y)) = (initial_num(src, &wall, x_key), initial_num(src, &wall, y_key))
            else {
                continue;
            };
            let pt = [(wall.id, x_key.to_string()), (wall.id, y_key.to_string())];
            initials.entry(pt[0].clone()).or_insert(x);
            initials.entry(pt[1].clone()).or_insert(y);
            let vars = vec![pt[0].clone(), pt[1].clone()];
            constraints.push(RawConstraint {
                diag_entity: wall.id,
                diag_entity_name: wname.clone(),
                diag_key: prop_key.to_string(),
                diag_target: Some((grid.id, entity_name(&grid))),
                all_vars: vars.clone(),
                free_vars: vars,
                spec: RawSpec::OnLine { pt, p0: gl.p0, n: gl.n, offset: 0.0 },
            });
        }
    }
}

fn collect_constraint(
    src: &dyn ParamSource,
    c: &Entity,
    cname: &str,
    constraints: &mut Vec<RawConstraint>,
    conflicts: &mut Vec<ConflictDiagnostic>,
    initials: &mut BTreeMap<VarKey, f64>,
) {
    let kind = match c.props.get("kind") {
        Some(Value::Text(k)) => k.as_str(),
        _ => return,
    };
    let ref_a = match c.props.get("a") {
        Some(Value::Ref(id)) => *id,
        _ => return,
    };
    let ent_a = match src.get(ref_a) {
        Some(e) => e,
        None => return,
    };
    let ref_b = match c.props.get("b") {
        Some(Value::Ref(id)) => Some(*id),
        _ => None,
    };
    let ent_b = match ref_b {
        Some(bid) => src.get(bid),
        None => None,
    };
    // Skip binary constraints whose explicit `b` ref is dangling (reported by `dangling_ref`).
    if ref_b.is_some() && ent_b.is_none() && kind != "expr" {
        return;
    }

    match kind {
        "coincident" => {
            let Some(ent_b) = ent_b else { return };
            if let (Some((pa, va)), Some((pb, vb))) = (point3_vars(src, &ent_a), point3_vars(src, &ent_b)) {
                for (vk, val) in pa.iter().zip(va).chain(pb.iter().zip(vb)) {
                    initials.entry(vk.clone()).or_insert(val);
                }
                let va_keys = pa.to_vec();
                let vb_keys = pb.to_vec();
                let mut all_vars = va_keys.clone();
                all_vars.extend(vb_keys.clone());
                let free_vars = free_pair_vars(&ent_a, va_keys, &ent_b, vb_keys);
                constraints.push(RawConstraint {
                    diag_entity: c.id,
                    diag_entity_name: cname.to_string(),
                    diag_key: "kind".to_string(),
                    diag_target: None,
                    all_vars,
                    free_vars,
                    spec: RawSpec::Coincident3(pa, pb),
                });
            } else if let (Some((pa, va)), Some((pb, vb))) = (point2_vars(src, &ent_a), point2_vars(src, &ent_b)) {
                initials.entry(pa[0].clone()).or_insert(va[0][0]);
                initials.entry(pa[1].clone()).or_insert(va[0][1]);
                initials.entry(pb[0].clone()).or_insert(vb[0][0]);
                initials.entry(pb[1].clone()).or_insert(vb[0][1]);
                let va_keys = pa.to_vec();
                let vb_keys = pb.to_vec();
                let mut all_vars = va_keys.clone();
                all_vars.extend(vb_keys.clone());
                let free_vars = free_pair_vars(&ent_a, va_keys, &ent_b, vb_keys);
                constraints.push(RawConstraint {
                    diag_entity: c.id,
                    diag_entity_name: cname.to_string(),
                    diag_key: "kind".to_string(),
                    diag_target: None,
                    all_vars,
                    free_vars,
                    spec: RawSpec::Coincident2(pa, pb),
                });
            } else if let (Some((la, va)), Some((lb, vb))) = (line2_vars(src, &ent_a), line2_vars(src, &ent_b)) {
                let (ia, ib) = closest_endpoint_pair(va, vb);
                let pa = la[ia].clone();
                let pb = lb[ib].clone();
                initials.entry(pa[0].clone()).or_insert(va[ia][0]);
                initials.entry(pa[1].clone()).or_insert(va[ia][1]);
                initials.entry(pb[0].clone()).or_insert(vb[ib][0]);
                initials.entry(pb[1].clone()).or_insert(vb[ib][1]);
                let va_keys = pa.to_vec();
                let vb_keys = pb.to_vec();
                let mut all_vars = va_keys.clone();
                all_vars.extend(vb_keys.clone());
                let free_vars = free_pair_vars(&ent_a, va_keys, &ent_b, vb_keys);
                constraints.push(RawConstraint {
                    diag_entity: c.id,
                    diag_entity_name: cname.to_string(),
                    diag_key: "kind".to_string(),
                    diag_target: None,
                    all_vars,
                    free_vars,
                    spec: RawSpec::Coincident2(pa, pb),
                });
            } else if let (Some((pa, va)), Some((lb, vb))) = (point2_vars(src, &ent_a), line2_vars(src, &ent_b)) {
                if ent_b.kind == "Grid" {
                    let Some(gl) = grid_line(src, &ent_b) else {
                        conflicts.push(ConflictDiagnostic::new(
                            c.id,
                            cname.to_string(),
                            "b",
                            Some((ent_b.id, entity_name(&ent_b))),
                            "constraint_degenerate",
                        ));
                        return;
                    };
                    initials.entry(pa[0].clone()).or_insert(va[0][0]);
                    initials.entry(pa[1].clone()).or_insert(va[0][1]);
                    let vars = pa.to_vec();
                    constraints.push(RawConstraint {
                        diag_entity: c.id,
                        diag_entity_name: cname.to_string(),
                        diag_key: "kind".to_string(),
                        diag_target: Some((ent_b.id, entity_name(&ent_b))),
                        all_vars: vars.clone(),
                        free_vars: vars,
                        spec: RawSpec::OnLine { pt: pa, p0: gl.p0, n: gl.n, offset: 0.0 },
                    });
                } else {
                    let ib = closest_endpoint_to_point(vb, va[0]);
                    let pb = lb[ib].clone();
                    initials.entry(pa[0].clone()).or_insert(va[0][0]);
                    initials.entry(pa[1].clone()).or_insert(va[0][1]);
                    initials.entry(pb[0].clone()).or_insert(vb[ib][0]);
                    initials.entry(pb[1].clone()).or_insert(vb[ib][1]);
                    let va_keys = pa.to_vec();
                    let vb_keys = pb.to_vec();
                    let mut all_vars = va_keys.clone();
                    all_vars.extend(vb_keys.clone());
                    let free_vars = free_pair_vars(&ent_a, va_keys, &ent_b, vb_keys);
                    constraints.push(RawConstraint {
                        diag_entity: c.id,
                        diag_entity_name: cname.to_string(),
                        diag_key: "kind".to_string(),
                        diag_target: None,
                        all_vars,
                        free_vars,
                        spec: RawSpec::Coincident2(pa, pb),
                    });
                }
            } else if let (Some((la, va)), Some((pb, vb))) = (line2_vars(src, &ent_a), point2_vars(src, &ent_b)) {
                if ent_a.kind == "Grid" {
                    let Some(gl) = grid_line(src, &ent_a) else {
                        conflicts.push(ConflictDiagnostic::new(
                            c.id,
                            cname.to_string(),
                            "a",
                            Some((ent_a.id, entity_name(&ent_a))),
                            "constraint_degenerate",
                        ));
                        return;
                    };
                    initials.entry(pb[0].clone()).or_insert(vb[0][0]);
                    initials.entry(pb[1].clone()).or_insert(vb[0][1]);
                    let vars = pb.to_vec();
                    constraints.push(RawConstraint {
                        diag_entity: c.id,
                        diag_entity_name: cname.to_string(),
                        diag_key: "kind".to_string(),
                        diag_target: Some((ent_a.id, entity_name(&ent_a))),
                        all_vars: vars.clone(),
                        free_vars: vars,
                        spec: RawSpec::OnLine { pt: pb, p0: gl.p0, n: gl.n, offset: 0.0 },
                    });
                } else {
                    let ia = closest_endpoint_to_point(va, vb[0]);
                    let pa = la[ia].clone();
                    initials.entry(pa[0].clone()).or_insert(va[ia][0]);
                    initials.entry(pa[1].clone()).or_insert(va[ia][1]);
                    initials.entry(pb[0].clone()).or_insert(vb[0][0]);
                    initials.entry(pb[1].clone()).or_insert(vb[0][1]);
                    let va_keys = pa.to_vec();
                    let vb_keys = pb.to_vec();
                    let mut all_vars = va_keys.clone();
                    all_vars.extend(vb_keys.clone());
                    let free_vars = free_pair_vars(&ent_a, va_keys, &ent_b, vb_keys);
                    constraints.push(RawConstraint {
                        diag_entity: c.id,
                        diag_entity_name: cname.to_string(),
                        diag_key: "kind".to_string(),
                        diag_target: None,
                        all_vars,
                        free_vars,
                        spec: RawSpec::Coincident2(pa, pb),
                    });
                }
            }
        }
        "distance" => {
            let Some(ent_b) = ent_b else { return };
            let Some(dist) = finite_num(c.props.get("value")) else { return };
            if let (Some((pa, va)), Some((pb, vb))) = (point3_vars(src, &ent_a), point3_vars(src, &ent_b)) {
                for (vk, val) in pa.iter().zip(va).chain(pb.iter().zip(vb)) {
                    initials.entry(vk.clone()).or_insert(val);
                }
                let va_keys = pa.to_vec();
                let vb_keys = pb.to_vec();
                let mut all_vars = va_keys.clone();
                all_vars.extend(vb_keys.clone());
                let free_vars = free_pair_vars(&ent_a, va_keys, &ent_b, vb_keys);
                constraints.push(RawConstraint {
                    diag_entity: c.id,
                    diag_entity_name: cname.to_string(),
                    diag_key: "kind".to_string(),
                    diag_target: None,
                    all_vars,
                    free_vars,
                    spec: RawSpec::Distance3(pa, pb, dist),
                });
            } else if let (Some((pa, va)), Some((pb, vb))) = (point2_vars(src, &ent_a), point2_vars(src, &ent_b)) {
                initials.entry(pa[0].clone()).or_insert(va[0][0]);
                initials.entry(pa[1].clone()).or_insert(va[0][1]);
                initials.entry(pb[0].clone()).or_insert(vb[0][0]);
                initials.entry(pb[1].clone()).or_insert(vb[0][1]);
                let va_keys = pa.to_vec();
                let vb_keys = pb.to_vec();
                let mut all_vars = va_keys.clone();
                all_vars.extend(vb_keys.clone());
                let free_vars = free_pair_vars(&ent_a, va_keys, &ent_b, vb_keys);
                constraints.push(RawConstraint {
                    diag_entity: c.id,
                    diag_entity_name: cname.to_string(),
                    diag_key: "kind".to_string(),
                    diag_target: None,
                    all_vars,
                    free_vars,
                    spec: RawSpec::Distance2(pa, pb, dist),
                });
            } else if let (Some((la, va)), Some((lb, vb))) = (line2_vars(src, &ent_a), line2_vars(src, &ent_b)) {
                for (pt, val) in la.iter().zip(va).chain(lb.iter().zip(vb)) {
                    initials.entry(pt[0].clone()).or_insert(val[0]);
                    initials.entry(pt[1].clone()).or_insert(val[1]);
                }
                let mut va_keys = Vec::with_capacity(4);
                push_line(&mut va_keys, &la);
                let mut vb_keys = Vec::with_capacity(4);
                push_line(&mut vb_keys, &lb);
                let mut all_vars = va_keys.clone();
                all_vars.extend(vb_keys.clone());
                let free_vars = free_pair_vars(&ent_a, va_keys, &ent_b, vb_keys);

                let ua = [va[1][0] - va[0][0], va[1][1] - va[0][1]];
                let ub = [vb[1][0] - vb[0][0], vb[1][1] - vb[0][1]];
                let la_len = ua[0].hypot(ua[1]);
                let lb_len = ub[0].hypot(ub[1]);
                let is_parallel = la_len > MIN_GRID_LEN
                    && lb_len > MIN_GRID_LEN
                    && ((ua[0] * ub[1] - ua[1] * ub[0]).abs() / (la_len * lb_len)) < 0.2;
                let spec = if is_parallel {
                    let n = [-ua[1] / la_len, ua[0] / la_len];
                    let mid_b = [0.5 * (vb[0][0] + vb[1][0]), 0.5 * (vb[0][1] + vb[1][1])];
                    let signed = (mid_b[0] - va[0][0]) * n[0] + (mid_b[1] - va[0][1]) * n[1];
                    let sign = if signed < 0.0 { -1.0 } else { 1.0 };
                    RawSpec::ParallelLineOffset { a: la, b: lb, signed_offset: sign * dist }
                } else {
                    RawSpec::MidpointDistance { a: la, b: lb, dist }
                };
                constraints.push(RawConstraint {
                    diag_entity: c.id,
                    diag_entity_name: cname.to_string(),
                    diag_key: "kind".to_string(),
                    diag_target: None,
                    all_vars,
                    free_vars,
                    spec,
                });
            } else if let (Some((la, va)), Some((pb, vb))) = (line2_vars(src, &ent_a), point2_vars(src, &ent_b)) {
                record_line_point_dist(src, c, cname, &ent_a, la, va, &ent_b, pb, vb[0], dist, constraints, initials);
            } else if let (Some((pa, va)), Some((lb, vb))) = (point2_vars(src, &ent_a), line2_vars(src, &ent_b)) {
                record_line_point_dist(src, c, cname, &ent_b, lb, vb, &ent_a, pa, va[0], dist, constraints, initials);
            }
        }
        "parallel" | "perpendicular" | "angle" => {
            let Some(ent_b) = ent_b else { return };
            let angle_val = if kind == "angle" {
                let Some(theta) = finite_num(c.props.get("value")) else { return };
                Some(theta)
            } else {
                None
            };
            let (Some((la, va)), Some((lb, vb))) = (line2_vars(src, &ent_a), line2_vars(src, &ent_b)) else {
                return;
            };
            for (pt, val) in la.iter().zip(va).chain(lb.iter().zip(vb)) {
                initials.entry(pt[0].clone()).or_insert(val[0]);
                initials.entry(pt[1].clone()).or_insert(val[1]);
            }
            let mut va_keys = Vec::with_capacity(4);
            push_line(&mut va_keys, &la);
            let mut vb_keys = Vec::with_capacity(4);
            push_line(&mut vb_keys, &lb);
            let mut all_vars = va_keys.clone();
            all_vars.extend(vb_keys.clone());
            let free_vars = free_pair_vars(&ent_a, va_keys, &ent_b, vb_keys);
            let spec = match kind {
                "parallel" => RawSpec::Parallel2(la, lb),
                "perpendicular" => RawSpec::Perpendicular2(la, lb),
                _ => RawSpec::Angle2(la, lb, angle_val.unwrap_or(0.0)),
            };
            constraints.push(RawConstraint {
                diag_entity: c.id,
                diag_entity_name: cname.to_string(),
                diag_key: "kind".to_string(),
                diag_target: None,
                all_vars,
                free_vars,
                spec,
            });
        }
        "datum" => {
            let offset = match c.props.get("value") {
                None => 0.0,
                Some(v) => match finite_num(Some(v)) {
                    Some(x) => x,
                    None => return,
                },
            };
            if let Some(ent_b) = ent_b {
                let (Some(da), Some(db)) = (datum_binding(src, &ent_a), datum_binding(src, &ent_b)) else {
                    return;
                };
                // Record initial values for every referenced scalar variable.
                for vk in da.vars.iter().chain(&db.vars) {
                    if let Some(ent) = src.get(vk.0) {
                        if let Some(val) = initial_num(src, &ent, &vk.1) {
                            initials.entry(vk.clone()).or_insert(val);
                        }
                    }
                }
                // Direction: if one side is a Level and the other is not, the Level drives the element;
                // otherwise `a` drives `b` (matching `b.elevation = a.elevation + value`).
                let (driver, driven) = if ent_a.kind != "Level" && ent_b.kind == "Level" {
                    (db, da)
                } else {
                    (da, db)
                };
                let mut vars: Vec<VarKey> = Vec::new();
                let mut map_idx = |vk: &VarKey| -> usize {
                    if let Some(idx) = vars.iter().position(|existing| existing == vk) {
                        idx
                    } else {
                        let idx = vars.len();
                        vars.push(vk.clone());
                        idx
                    }
                };
                let driven_map: Vec<usize> = driven.vars.iter().map(&mut map_idx).collect();
                let driver_map: Vec<usize> = driver.vars.iter().map(&mut map_idx).collect();
                let e_driven = driven.expr.remap_vars(&driven_map);
                let e_driver = driver.expr.remap_vars(&driver_map);
                let eq = e_driven - (e_driver + Expr::constant(offset));
                constraints.push(RawConstraint {
                    diag_entity: c.id,
                    diag_entity_name: cname.to_string(),
                    diag_key: "kind".to_string(),
                    diag_target: None,
                    all_vars: vars.clone(),
                    free_vars: vec![driven.owned_var],
                    spec: RawSpec::ExprEq { expr: eq, vars },
                });
            } else {
                let Some(da) = datum_binding(src, &ent_a) else { return };
                for vk in &da.vars {
                    if let Some(ent) = src.get(vk.0) {
                        if let Some(val) = initial_num(src, &ent, &vk.1) {
                            initials.entry(vk.clone()).or_insert(val);
                        }
                    }
                }
                let eq = da.expr - Expr::constant(offset);
                constraints.push(RawConstraint {
                    diag_entity: c.id,
                    diag_entity_name: cname.to_string(),
                    diag_key: "kind".to_string(),
                    diag_target: None,
                    all_vars: da.vars.clone(),
                    free_vars: vec![da.owned_var],
                    spec: RawSpec::ExprEq { expr: eq, vars: da.vars },
                });
            }
        }
        "align_grid" => {
            let Some(ent_b) = ent_b else { return };
            let offset = match c.props.get("value") {
                None => 0.0,
                Some(v) => match finite_num(Some(v)) {
                    Some(x) => x,
                    None => return,
                },
            };
            let (elem, grid, grid_key) = if ent_b.kind == "Grid" {
                (&ent_a, &ent_b, "b")
            } else if ent_a.kind == "Grid" {
                (&ent_b, &ent_a, "a")
            } else {
                return;
            };
            let Some(gl) = grid_line(src, grid) else {
                conflicts.push(ConflictDiagnostic::new(
                    c.id,
                    cname.to_string(),
                    grid_key,
                    Some((grid.id, entity_name(grid))),
                    "constraint_degenerate",
                ));
                return;
            };
            if let Some((pt, val)) = point2_vars(src, elem) {
                initials.entry(pt[0].clone()).or_insert(val[0][0]);
                initials.entry(pt[1].clone()).or_insert(val[0][1]);
                let vars = pt.to_vec();
                constraints.push(RawConstraint {
                    diag_entity: c.id,
                    diag_entity_name: cname.to_string(),
                    diag_key: "kind".to_string(),
                    diag_target: Some((grid.id, entity_name(grid))),
                    all_vars: vars.clone(),
                    free_vars: vars,
                    spec: RawSpec::OnLine { pt, p0: gl.p0, n: gl.n, offset },
                });
            } else if let Some((line, val)) = line2_vars(src, elem) {
                let dx = val[1][0] - val[0][0];
                let dy = val[1][1] - val[0][1];
                let len = dx.hypot(dy);
                let align_both = if len > MIN_GRID_LEN {
                    let u = [dx / len, dy / len];
                    (u[0] * gl.u[0] + u[1] * gl.u[1]).abs()
                        >= (u[0] * gl.n[0] + u[1] * gl.n[1]).abs()
                } else {
                    true
                };
                if align_both {
                    for (end_idx, pt) in line.into_iter().enumerate() {
                        initials.entry(pt[0].clone()).or_insert(val[end_idx][0]);
                        initials.entry(pt[1].clone()).or_insert(val[end_idx][1]);
                        let vars = pt.to_vec();
                        constraints.push(RawConstraint {
                            diag_entity: c.id,
                            diag_entity_name: cname.to_string(),
                            diag_key: "kind".to_string(),
                            diag_target: Some((grid.id, entity_name(grid))),
                            all_vars: vars.clone(),
                            free_vars: vars,
                            spec: RawSpec::OnLine { pt, p0: gl.p0, n: gl.n, offset },
                        });
                    }
                } else {
                    let d0 = ((val[0][0] - gl.p0[0]) * gl.n[0] + (val[0][1] - gl.p0[1]) * gl.n[1] - offset).abs();
                    let d1 = ((val[1][0] - gl.p0[0]) * gl.n[0] + (val[1][1] - gl.p0[1]) * gl.n[1] - offset).abs();
                    let idx = if d0 <= d1 { 0 } else { 1 };
                    let pt = line[idx].clone();
                    initials.entry(pt[0].clone()).or_insert(val[idx][0]);
                    initials.entry(pt[1].clone()).or_insert(val[idx][1]);
                    let vars = pt.to_vec();
                    constraints.push(RawConstraint {
                        diag_entity: c.id,
                        diag_entity_name: cname.to_string(),
                        diag_key: "kind".to_string(),
                        diag_target: Some((grid.id, entity_name(grid))),
                        all_vars: vars.clone(),
                        free_vars: vars,
                        spec: RawSpec::OnLine { pt, p0: gl.p0, n: gl.n, offset },
                    });
                }
            }
        }
        "expr" => {
            let Some(Value::Text(text)) = c.props.get("expr") else { return };
            let parsed = match parse_equation(text) {
                Ok(p) => p,
                Err(_) => {
                    conflicts.push(ConflictDiagnostic::new(
                        c.id,
                        cname.to_string(),
                        "expr",
                        None,
                        "constraint_invalid_expr",
                    ));
                    return;
                }
            };
            let mut var_keys: Vec<VarKey> = Vec::with_capacity(parsed.vars.len());
            let mut target_key: Option<VarKey> = None;
            let mut all_grid = !parsed.vars.is_empty();
            for token in &parsed.vars {
                let Some((eid, prop_name)) = resolve_expr_var(src, &ent_a, ent_b.as_deref(), token) else {
                    conflicts.push(ConflictDiagnostic::new(
                        c.id,
                        cname.to_string(),
                        "expr",
                        None,
                        "constraint_invalid_expr",
                    ));
                    return;
                };
                let Some(ent) = src.get(eid) else {
                    conflicts.push(ConflictDiagnostic::new(
                        c.id,
                        cname.to_string(),
                        "expr",
                        None,
                        "constraint_invalid_expr",
                    ));
                    return;
                };
                let canon_prop = canonical_prop_name(&ent, &prop_name).to_string();
                let Some(val) = initial_num(src, &ent, &canon_prop) else {
                    conflicts.push(ConflictDiagnostic::new(
                        c.id,
                        cname.to_string(),
                        "expr",
                        Some((eid, entity_name(&ent))),
                        "constraint_invalid_expr",
                    ));
                    return;
                };
                if ent.kind != "Grid" {
                    all_grid = false;
                }
                let vk = (eid, canon_prop);
                initials.entry(vk.clone()).or_insert(val);
                if parsed.lhs_target.as_deref() == Some(token.as_str()) {
                    target_key = Some(vk.clone());
                }
                var_keys.push(vk);
            }
            let free_vars: Vec<VarKey> = if let Some(tk) = target_key {
                vec![tk]
            } else if var_keys.is_empty() {
                Vec::new()
            } else if all_grid {
                var_keys.clone()
            } else {
                var_keys
                    .iter()
                    .filter(|vk| src.get(vk.0).is_some_and(|e| e.kind != "Grid"))
                    .cloned()
                    .collect()
            };
            constraints.push(RawConstraint {
                diag_entity: c.id,
                diag_entity_name: cname.to_string(),
                diag_key: "expr".to_string(),
                diag_target: None,
                all_vars: var_keys.clone(),
                free_vars,
                spec: RawSpec::ExprEq { expr: parsed.expr, vars: var_keys },
            });
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn record_line_point_dist(
    _src: &dyn ParamSource,
    c: &Entity,
    cname: &str,
    ent_line: &Entity,
    line: [PointRef; 2],
    lv: [[f64; 2]; 2],
    ent_pt: &Entity,
    pt: PointRef,
    pv: [f64; 2],
    dist: f64,
    constraints: &mut Vec<RawConstraint>,
    initials: &mut BTreeMap<VarKey, f64>,
) {
    for (p, v) in line.iter().zip(lv) {
        initials.entry(p[0].clone()).or_insert(v[0]);
        initials.entry(p[1].clone()).or_insert(v[1]);
    }
    initials.entry(pt[0].clone()).or_insert(pv[0]);
    initials.entry(pt[1].clone()).or_insert(pv[1]);
    let mut vl = Vec::with_capacity(4);
    push_line(&mut vl, &line);
    let vp = pt.to_vec();
    let mut all_vars = vl.clone();
    all_vars.extend(vp.clone());
    let free_vars = free_pair_vars(ent_line, vl, ent_pt, vp);
    let ux = lv[1][0] - lv[0][0];
    let uy = lv[1][1] - lv[0][1];
    let len = ux.hypot(uy);
    let side = if len > MIN_GRID_LEN {
        let nx = -uy / len;
        let ny = ux / len;
        if (pv[0] - lv[0][0]) * nx + (pv[1] - lv[0][1]) * ny < 0.0 {
            -1.0
        } else {
            1.0
        }
    } else {
        1.0
    };
    constraints.push(RawConstraint {
        diag_entity: c.id,
        diag_entity_name: cname.to_string(),
        diag_key: "kind".to_string(),
        diag_target: None,
        all_vars,
        free_vars,
        spec: RawSpec::PerpDistLineToPoint { line, pt, dist, side },
    });
}

fn resolve_expr_var(
    src: &dyn ParamSource,
    ent_a: &Entity,
    ent_b: Option<&Entity>,
    token: &str,
) -> Option<(EntityId, String)> {
    if let Some((prefix, prop)) = token.split_once('.') {
        let eid = match prefix {
            "a" => ent_a.id,
            "b" => ent_b?.id,
            other => src.resolve_name(other)?,
        };
        Some((eid, prop.to_string()))
    } else {
        // Bare variable name resolves as a property on `a` (e.g. `x = 2.0`).
        Some((ent_a.id, token.to_string()))
    }
}

    // Clean bare-variable check: handled inside resolve_expr_var.

// ------------------------------------------------------------------ solving

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

fn solve_with_source(
    src: &dyn ParamSource,
    constraint_ids: &[(String, EntityId)],
    anchored_walls: &[EntityId],
) -> ResolvedParamsData {
    let mut constraints: Vec<RawConstraint> = Vec::new();
    let mut conflicts: Vec<ConflictDiagnostic> = Vec::new();
    let mut initials: BTreeMap<VarKey, f64> = BTreeMap::new();

    collect_grid_anchors(src, anchored_walls, &mut constraints, &mut conflicts, &mut initials);
    for (cname, cid) in constraint_ids {
        let Some(c) = src.get(*cid).filter(|e| e.kind == "Constraint") else { continue };
        collect_constraint(src, &c, cname, &mut constraints, &mut conflicts, &mut initials);
    }

    if constraints.is_empty() {
        conflicts.sort();
        conflicts.dedup_by_key(|d| d.id);
        return ResolvedParamsData { values: BTreeMap::new(), conflicts };
    }

    // Index all free variables deterministically; fixed driver variables do NOT union components.
    let mut free_var_set: BTreeSet<VarKey> = BTreeSet::new();
    for c in &constraints {
        for vk in &c.free_vars {
            free_var_set.insert(vk.clone());
        }
    }
    let free_list: Vec<VarKey> = free_var_set.iter().cloned().collect();
    let free_idx: BTreeMap<VarKey, usize> =
        free_list.iter().enumerate().map(|(i, vk)| (vk.clone(), i)).collect();

    let mut parent: Vec<usize> = (0..free_list.len()).collect();
    let mut const_only: Vec<usize> = Vec::new();
    let mut comp_of_con: Vec<Option<usize>> = Vec::with_capacity(constraints.len());

    for (ci, c) in constraints.iter().enumerate() {
        let fvs: Vec<usize> = c
            .all_vars
            .iter()
            .filter_map(|vk| free_idx.get(vk).copied())
            .collect();
        if fvs.is_empty() {
            const_only.push(ci);
            comp_of_con.push(None);
            continue;
        }
        let r0 = find(&mut parent, fvs[0]);
        for &v in &fvs[1..] {
            let rv = find(&mut parent, v);
            if rv != r0 {
                let (lo, hi) = if rv < r0 { (rv, r0) } else { (r0, rv) };
                parent[hi] = lo;
            }
        }
        comp_of_con.push(Some(fvs[0]));
    }

    // Evaluate zero-free-var constraints directly.
    for ci in const_only {
        let c = &constraints[ci];
        if let RawSpec::ExprEq { ref expr, ref vars } = c.spec {
            let vals: Vec<f64> = vars.iter().map(|vk| initials.get(vk).copied().unwrap_or(0.0)).collect();
            let r = expr.eval(&vals);
            if !(r.is_finite() && r.abs() <= INCONSISTENT_RESIDUAL) {
                conflicts.push(c.conflict("constraint_unsatisfiable"));
            }
        }
    }

    // Group constraints by connected component root (sorted deterministically).
    let mut comps: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (ci, root_seed) in comp_of_con.into_iter().enumerate() {
        if let Some(seed) = root_seed {
            let root = find(&mut parent, seed);
            comps.entry(root).or_default().push(ci);
        }
    }

    let mut values: BTreeMap<EntityId, BTreeMap<String, f64>> = BTreeMap::new();

    for con_indices in comps.values() {
        let all_sketch2 = con_indices.iter().all(|&ci| constraints[ci].is_pure_sketch2());
        let all_sketch3 = con_indices.iter().all(|&ci| constraints[ci].is_pure_sketch3());
        if all_sketch2 {
            solve_sketch2_component(con_indices, &constraints, &free_var_set, &initials, &mut values, &mut conflicts);
        } else if all_sketch3 {
            solve_sketch3_component(con_indices, &constraints, &free_var_set, &initials, &mut values, &mut conflicts);
        } else {
            solve_expr_component(con_indices, &constraints, &free_var_set, &initials, &mut values, &mut conflicts);
        }
    }

    conflicts.sort();
    conflicts.dedup_by_key(|d| d.id);
    ResolvedParamsData { values, conflicts }
}

fn record_solved(
    values: &mut BTreeMap<EntityId, BTreeMap<String, f64>>,
    vk: &VarKey,
    val: f64,
) {
    if !val.is_finite() {
        return;
    }
    values.entry(vk.0).or_default().insert(vk.1.clone(), val);
}

fn solve_sketch2_component(
    con_indices: &[usize],
    constraints: &[RawConstraint],
    free_vars: &BTreeSet<VarKey>,
    initials: &BTreeMap<VarKey, f64>,
    values: &mut BTreeMap<EntityId, BTreeMap<String, f64>>,
    conflicts: &mut Vec<ConflictDiagnostic>,
) {
    let mut sketch = Sketch::new();
    let mut pt_ids: BTreeMap<PointRef, bim_solver::PointId> = BTreeMap::new();
    let mut fixed_pts: BTreeSet<PointRef> = BTreeSet::new();

    let mut get_pt = |p: &PointRef| -> bim_solver::PointId {
        if let Some(&pid) = pt_ids.get(p) {
            return pid;
        }
        let x0 = initials.get(&p[0]).copied().unwrap_or(0.0);
        let y0 = initials.get(&p[1]).copied().unwrap_or(0.0);
        let pid = sketch.add_point(x0, y0);
        pt_ids.insert(p.clone(), pid);
        if !free_vars.contains(&p[0]) && !free_vars.contains(&p[1]) {
            sketch.add(SolverConstraint::Fix(pid, x0, y0));
            fixed_pts.insert(p.clone());
        }
        pid
    };

    let mut pending: Vec<SolverConstraint> = Vec::with_capacity(con_indices.len());
    for &ci in con_indices {
        match &constraints[ci].spec {
            RawSpec::Coincident2(a, b) => {
                let (pa, pb) = (get_pt(a), get_pt(b));
                pending.push(SolverConstraint::Coincident(pa, pb));
            }
            RawSpec::Distance2(a, b, d) => {
                let (pa, pb) = (get_pt(a), get_pt(b));
                pending.push(SolverConstraint::Distance(pa, pb, *d));
            }
            RawSpec::Parallel2(a, b) => {
                let (a0, a1, b0, b1) = (get_pt(&a[0]), get_pt(&a[1]), get_pt(&b[0]), get_pt(&b[1]));
                pending.push(SolverConstraint::Parallel(a0, a1, b0, b1));
            }
            RawSpec::Perpendicular2(a, b) => {
                let (a0, a1, b0, b1) = (get_pt(&a[0]), get_pt(&a[1]), get_pt(&b[0]), get_pt(&b[1]));
                pending.push(SolverConstraint::Perpendicular(a0, a1, b0, b1));
            }
            RawSpec::Angle2(a, b, theta) => {
                let (a0, a1, b0, b1) = (get_pt(&a[0]), get_pt(&a[1]), get_pt(&b[0]), get_pt(&b[1]));
                pending.push(SolverConstraint::Angle(a0, a1, b0, b1, *theta));
            }
            _ => unreachable!("non-2D constraint in solve_sketch2_component"),
        }
    }
    drop(get_pt);
    for c in pending {
        sketch.add(c);
    }

    let report = sketch.solve();
    if !report.residual.is_finite() {
        for &ci in con_indices {
            conflicts.push(constraints[ci].conflict("constraint_singular"));
        }
        return;
    }
    match report.status {
        Status::Inconsistent => {
            for &ci in con_indices {
                conflicts.push(constraints[ci].conflict("constraint_unsatisfiable"));
            }
            return;
        }
        Status::OverConstrained => {
            for &ci in con_indices {
                conflicts.push(constraints[ci].conflict("constraint_overconstrained"));
            }
        }
        Status::WellConstrained | Status::UnderConstrained => {}
    }
    for (pr, pid) in pt_ids {
        if fixed_pts.contains(&pr) {
            continue;
        }
        let (x, y) = sketch.point(pid);
        if x.is_finite() && y.is_finite() {
            if free_vars.contains(&pr[0]) {
                record_solved(values, &pr[0], x);
            }
            if free_vars.contains(&pr[1]) {
                record_solved(values, &pr[1], y);
            }
        }
    }
}

fn solve_sketch3_component(
    con_indices: &[usize],
    constraints: &[RawConstraint],
    free_vars: &BTreeSet<VarKey>,
    initials: &BTreeMap<VarKey, f64>,
    values: &mut BTreeMap<EntityId, BTreeMap<String, f64>>,
    conflicts: &mut Vec<ConflictDiagnostic>,
) {
    let mut sketch = Sketch3::new();
    let mut pt_ids: BTreeMap<Point3Ref, bim_solver::Point3Id> = BTreeMap::new();
    let mut fixed_pts: BTreeSet<Point3Ref> = BTreeSet::new();

    let mut get_pt = |p: &Point3Ref| -> bim_solver::Point3Id {
        if let Some(&pid) = pt_ids.get(p) {
            return pid;
        }
        let x0 = initials.get(&p[0]).copied().unwrap_or(0.0);
        let y0 = initials.get(&p[1]).copied().unwrap_or(0.0);
        let z0 = initials.get(&p[2]).copied().unwrap_or(0.0);
        let pid = sketch.add_point3(x0, y0, z0);
        pt_ids.insert(p.clone(), pid);
        if !free_vars.contains(&p[0]) && !free_vars.contains(&p[1]) && !free_vars.contains(&p[2]) {
            for (normal, offset) in [
                ([1.0, 0.0, 0.0], x0),
                ([0.0, 1.0, 0.0], y0),
                ([0.0, 0.0, 1.0], z0),
            ] {
                let d = sketch.add_datum(bim_solver::Plane { normal, offset });
                sketch.add(Constraint3::OnDatum(pid, d));
            }
            fixed_pts.insert(p.clone());
        }
        pid
    };

    let mut pending: Vec<Constraint3> = Vec::with_capacity(con_indices.len());
    for &ci in con_indices {
        match &constraints[ci].spec {
            RawSpec::Coincident3(a, b) => {
                let (pa, pb) = (get_pt(a), get_pt(b));
                pending.push(Constraint3::Coincident3(pa, pb));
            }
            RawSpec::Distance3(a, b, d) => {
                let (pa, pb) = (get_pt(a), get_pt(b));
                pending.push(Constraint3::Distance3(pa, pb, *d));
            }
            _ => unreachable!("non-3D constraint in solve_sketch3_component"),
        }
    }
    drop(get_pt);
    for c in pending {
        sketch.add(c);
    }

    let report = sketch.solve();
    let any_nan = report.subsystems.iter().any(|s| !s.residual.is_finite());
    let any_inconsistent = report.subsystems.iter().any(|s| s.status == Status::Inconsistent);
    let any_over = report.subsystems.iter().any(|s| s.status == Status::OverConstrained);
    if any_nan {
        for &ci in con_indices {
            conflicts.push(constraints[ci].conflict("constraint_singular"));
        }
        return;
    }
    if any_inconsistent {
        for &ci in con_indices {
            conflicts.push(constraints[ci].conflict("constraint_unsatisfiable"));
        }
        return;
    }
    if any_over {
        for &ci in con_indices {
            conflicts.push(constraints[ci].conflict("constraint_overconstrained"));
        }
    }
    for (pr, pid) in pt_ids {
        if fixed_pts.contains(&pr) {
            continue;
        }
        let (x, y, z) = sketch.point3(pid);
        if x.is_finite() && y.is_finite() && z.is_finite() {
            for (k, v) in [(0, x), (1, y), (2, z)] {
                if free_vars.contains(&pr[k]) {
                    record_solved(values, &pr[k], v);
                }
            }
        }
    }
}

fn solve_expr_component(
    con_indices: &[usize],
    constraints: &[RawConstraint],
    free_vars: &BTreeSet<VarKey>,
    initials: &BTreeMap<VarKey, f64>,
    values: &mut BTreeMap<EntityId, BTreeMap<String, f64>>,
    conflicts: &mut Vec<ConflictDiagnostic>,
) {
    let mut comp_vars: Vec<VarKey> = Vec::new();
    let mut var_idx: BTreeMap<VarKey, usize> = BTreeMap::new();
    let mut intern = |vk: &VarKey| -> usize {
        if let Some(&i) = var_idx.get(vk) {
            return i;
        }
        let i = comp_vars.len();
        comp_vars.push(vk.clone());
        var_idx.insert(vk.clone(), i);
        i
    };

    let mut eqs: Vec<Expr> = Vec::new();
    let mut pending_expr_eqs: Vec<(&Expr, &[VarKey])> = Vec::new();
    for &ci in con_indices {
        match &constraints[ci].spec {
            RawSpec::ExprEq { expr, vars } => {
                for vk in vars {
                    intern(vk);
                }
                pending_expr_eqs.push((expr, vars));
            }
            RawSpec::Coincident2(a, b) => {
                let (ax, ay) = (Expr::var(intern(&a[0])), Expr::var(intern(&a[1])));
                let (bx, by) = (Expr::var(intern(&b[0])), Expr::var(intern(&b[1])));
                eqs.push(ax - bx);
                eqs.push(ay - by);
            }
            RawSpec::Distance2(a, b, d) => {
                let (ax, ay) = (Expr::var(intern(&a[0])), Expr::var(intern(&a[1])));
                let (bx, by) = (Expr::var(intern(&b[0])), Expr::var(intern(&b[1])));
                let dx = bx - ax;
                let dy = by - ay;
                eqs.push((dx.clone() * dx + dy.clone() * dy).sqrt() - Expr::constant(*d));
            }
            RawSpec::Coincident3(a, b) => {
                for k in 0..3 {
                    let va = Expr::var(intern(&a[k]));
                    let vb = Expr::var(intern(&b[k]));
                    eqs.push(va - vb);
                }
            }
            RawSpec::Distance3(a, b, d) => {
                let dx = Expr::var(intern(&b[0])) - Expr::var(intern(&a[0]));
                let dy = Expr::var(intern(&b[1])) - Expr::var(intern(&a[1]));
                let dz = Expr::var(intern(&b[2])) - Expr::var(intern(&a[2]));
                eqs.push((dx.clone() * dx + dy.clone() * dy + dz.clone() * dz).sqrt() - Expr::constant(*d));
            }
            RawSpec::PerpDistLineToPoint { line, pt, dist, side } => {
                let (ax, ay) = (Expr::var(intern(&line[0][0])), Expr::var(intern(&line[0][1])));
                let (bx, by) = (Expr::var(intern(&line[1][0])), Expr::var(intern(&line[1][1])));
                let (px, py) = (Expr::var(intern(&pt[0])), Expr::var(intern(&pt[1])));
                let ux = bx - ax.clone();
                let uy = by - ay.clone();
                let len = (ux.clone() * ux.clone() + uy.clone() * uy.clone()).sqrt();
                let signed = (px - ax) * (-uy) + (py - ay) * ux;
                eqs.push(signed / len - Expr::constant(*side * *dist));
            }
            RawSpec::ParallelLineOffset { a, b, signed_offset } => {
                let (ax0, ay0) = (Expr::var(intern(&a[0][0])), Expr::var(intern(&a[0][1])));
                let (ax1, ay1) = (Expr::var(intern(&a[1][0])), Expr::var(intern(&a[1][1])));
                let ux = ax1 - ax0.clone();
                let uy = ay1 - ay0.clone();
                let len = (ux.clone() * ux.clone() + uy.clone() * uy.clone()).sqrt();
                for pt in b {
                    let (px, py) = (Expr::var(intern(&pt[0])), Expr::var(intern(&pt[1])));
                    let signed = (px - ax0.clone()) * (-uy.clone()) + (py - ay0.clone()) * ux.clone();
                    eqs.push(signed / len.clone() - Expr::constant(*signed_offset));
                }
            }
            RawSpec::MidpointDistance { a, b, dist } => {
                let half = Expr::constant(0.5);
                let amx = (Expr::var(intern(&a[0][0])) + Expr::var(intern(&a[1][0]))) * half.clone();
                let amy = (Expr::var(intern(&a[0][1])) + Expr::var(intern(&a[1][1]))) * half.clone();
                let bmx = (Expr::var(intern(&b[0][0])) + Expr::var(intern(&b[1][0]))) * half.clone();
                let bmy = (Expr::var(intern(&b[0][1])) + Expr::var(intern(&b[1][1]))) * half;
                let dx = bmx - amx;
                let dy = bmy - amy;
                eqs.push((dx.clone() * dx + dy.clone() * dy).sqrt() - Expr::constant(*dist));
            }
            RawSpec::Parallel2(a, b) => {
                let ux = Expr::var(intern(&a[1][0])) - Expr::var(intern(&a[0][0]));
                let uy = Expr::var(intern(&a[1][1])) - Expr::var(intern(&a[0][1]));
                let vx = Expr::var(intern(&b[1][0])) - Expr::var(intern(&b[0][0]));
                let vy = Expr::var(intern(&b[1][1])) - Expr::var(intern(&b[0][1]));
                let norms = (ux.clone() * ux.clone() + uy.clone() * uy.clone()).sqrt()
                    * (vx.clone() * vx.clone() + vy.clone() * vy.clone()).sqrt();
                eqs.push((ux * vy - uy * vx) / norms);
            }
            RawSpec::Perpendicular2(a, b) => {
                let ux = Expr::var(intern(&a[1][0])) - Expr::var(intern(&a[0][0]));
                let uy = Expr::var(intern(&a[1][1])) - Expr::var(intern(&a[0][1]));
                let vx = Expr::var(intern(&b[1][0])) - Expr::var(intern(&b[0][0]));
                let vy = Expr::var(intern(&b[1][1])) - Expr::var(intern(&b[0][1]));
                let norms = (ux.clone() * ux.clone() + uy.clone() * uy.clone()).sqrt()
                    * (vx.clone() * vx.clone() + vy.clone() * vy.clone()).sqrt();
                eqs.push((ux * vx + uy * vy) / norms);
            }
            RawSpec::Angle2(a, b, theta) => {
                let ux = Expr::var(intern(&a[1][0])) - Expr::var(intern(&a[0][0]));
                let uy = Expr::var(intern(&a[1][1])) - Expr::var(intern(&a[0][1]));
                let vx = Expr::var(intern(&b[1][0])) - Expr::var(intern(&b[0][0]));
                let vy = Expr::var(intern(&b[1][1])) - Expr::var(intern(&b[0][1]));
                let norms = (ux.clone() * ux.clone() + uy.clone() * uy.clone()).sqrt()
                    * (vx.clone() * vx.clone() + vy.clone() * vy.clone()).sqrt();
                let (s, c) = theta.sin_cos();
                // Pick whichever equation has stronger local slope (avoids singular zero derivative).
                if s.abs() >= c.abs() {
                    eqs.push((ux * vx + uy * vy) / norms - Expr::constant(c));
                } else {
                    eqs.push((ux * vy - uy * vx) / norms - Expr::constant(s));
                }
            }
            RawSpec::OnLine { pt, p0, n, offset } => {
                let px = Expr::var(intern(&pt[0]));
                let py = Expr::var(intern(&pt[1]));
                eqs.push(
                    Expr::constant(n[0]) * (px - Expr::constant(p0[0]))
                        + Expr::constant(n[1]) * (py - Expr::constant(p0[1]))
                        - Expr::constant(*offset),
                );
            }
        }
    }

    let mut vals: Vec<f64> = comp_vars.iter().map(|vk| initials.get(vk).copied().unwrap_or(0.0)).collect();
    let fixed: Vec<bool> = comp_vars.iter().map(|vk| !free_vars.contains(vk)).collect();

    for (expr, local_vars) in pending_expr_eqs {
        let mapping: Vec<usize> = local_vars.iter().map(|vk| var_idx[vk]).collect();
        eqs.push(expr.remap_vars(&mapping));
    }

    let report = solve_exprs(&mut vals, &fixed, &eqs);
    if !report.residual.is_finite() || vals.iter().any(|v| !v.is_finite()) {
        for &ci in con_indices {
            conflicts.push(constraints[ci].conflict("constraint_singular"));
        }
        return;
    }
    match report.status {
        Status::Inconsistent => {
            for &ci in con_indices {
                conflicts.push(constraints[ci].conflict("constraint_unsatisfiable"));
            }
            return;
        }
        Status::OverConstrained => {
            for &ci in con_indices {
                conflicts.push(constraints[ci].conflict("constraint_overconstrained"));
            }
        }
        Status::WellConstrained | Status::UnderConstrained => {}
    }
    for (i, vk) in comp_vars.iter().enumerate() {
        if !fixed[i] {
            record_solved(values, vk, vals[i]);
        }
    }
}
