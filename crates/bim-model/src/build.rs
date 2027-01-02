//! The per-element solid builders and the one kind-dispatch table ([`element`]) that routes every
//! kind to its builder module:
//!
//! | Kinds | Module |
//! |---|---|
//! | `Wall`, `Slab`, `Column`, `Beam`, `Ramp`, `Segment` | here ([`crate::arch`] ramps, [`crate::segment`]) |
//! | `Opening`, `CurtainWall` | [`crate::fenestration`] |
//! | `Roof`, `RoofPlane`, `Stair`, `StairFlight`, `StairLanding`, `Railing` | [`crate::roof_stair`] |
//! | `Foundation`, `Site` | [`crate::struct_geom`] |
//! | `Furniture` | [`crate::catalog_geom`] |
//! | `Shape`, `ComponentInstance` | [`crate::shape`] |
//! | extension kinds | [`crate::extension`] |
//!
//! Every builder reads the document through a [`Cx`], which records what it reads as dependencies
//! of the executing `bim-incr` query, so the same code serves [`crate::Model::compile`] and the
//! incremental [`crate::Session`]. A builder that assigns no materials gets its element's single
//! resolved material ([`crate::material::element_material`]) on every triangle.

use std::sync::{Arc, OnceLock};

use bim_doc::{Entity, EntityId, Value};
use bim_geom::{Point2, Point3, Polygon, Solid};
use bim_incr::Db;
use bim_spatial::{Aabb as SpatialAabb, RStarTree};

use crate::material::{self, MaterialDef, PartRole};
use crate::mesh::{self, cut_prism, cut_prism_clipped_trimmed, roof_envelope_z, LayerTrimSpec, Mesh, RoofClip, SlabTrimZone, Slot};
use crate::poly2d::{self, Region2D};
use crate::query::{
    Elevation, IntersectingSlabsInput, IntersectingWallsInput, OpeningParams, OpeningsOfInput, Record,
    SlabAutoVoids2D, SlabBaseMesh, SlabCutRegions, SlabOpeningsOfInput, SlabPlan2D, SlabRawFootprint,
    SlabWallCutters, WallBaseSolid, WallJoinsOfInput, WallOuterLeaf2D, WallOuterLeafFootprint,
    WallPlan2D,
};
use crate::{entity_name, CurtainWallGeom, Join, LayerGeom, ModelDiagnostic, RoofGeom, SlabGeom, StairGeom, WallGeom, JOIN_TOL};

/// Read access to the document from inside a query: every entity read is a recorded dependency.
#[derive(Clone, Copy)]
pub(crate) struct Cx<'a> {
    pub db: &'a Db,
}

impl Cx<'_> {
    /// The live entity `id`, if any (a dependency on its record).
    pub fn get(&self, id: EntityId) -> Option<Arc<Entity>> {
        self.db.input::<Record>(&id)
    }

    /// The elevation of Level `id` (a dependency on the [`Elevation`] query, not the whole record).
    pub fn elevation(&self, id: EntityId) -> Option<f64> {
        *self.db.get::<Elevation>(&id)
    }

    /// The resolved numeric override for `(id, key)` from Stratum 1 `ResolvedParams`, if any.
    /// Bypassed in O(1) when [`crate::query::HasParametricInput`] is `false`.
    pub fn resolved_num(&self, id: EntityId, key: &str) -> Option<f64> {
        if self.db.input::<crate::query::HasParametricInput>(&()).as_deref() != Some(&true) {
            return None;
        }
        *self.db.get::<crate::query::ResolvedScalar>(&(id, key.to_string()))
    }

    /// The geometry template of extension kind `kind` (a dependency on [`crate::query::KindGeometry`]).
    pub fn extension_geometry(&self, kind: &str) -> Option<bim_schema::Geometry> {
        (*self.db.get::<crate::query::KindGeometry>(&kind.to_string())).clone()
    }

    /// Optional custom geometry provider hook installed on this session.
    pub fn geometry_provider(&self) -> Option<std::sync::Arc<dyn crate::extension::GeometryProvider>> {
        self.db
            .input::<crate::query::ExtensionProviderInput>(&())
            .map(|h| std::sync::Arc::clone(&h.0))
    }
}

// ------------------------------------------------------------------ prop access

/// `key` of `e`, else of its `product` (spec/catalogs.md effective props).
pub(crate) fn prop(cx: &Cx, e: &Entity, key: &str) -> Option<Value> {
    e.props.get(key).cloned().or_else(|| match e.props.get("product") {
        Some(Value::Ref(p)) if *p != e.id => cx.get(*p).and_then(|p| p.props.get(key).cloned()),
        _ => None,
    })
}

pub(crate) fn num(cx: &Cx, e: &Entity, key: &str) -> Option<f64> {
    if let Some(v) = cx.resolved_num(e.id, key) {
        return Some(v).filter(|x| x.is_finite());
    }
    match prop(cx, e, key) {
        Some(Value::Num(x)) if x.is_finite() => Some(x),
        _ => None,
    }
}

pub(crate) fn num_or(cx: &Cx, e: &Entity, key: &str, default: f64) -> Option<f64> {
    if let Some(v) = cx.resolved_num(e.id, key) {
        return Some(v).filter(|x| x.is_finite());
    }
    match prop(cx, e, key) {
        None => Some(default),
        Some(Value::Num(x)) if x.is_finite() => Some(x),
        _ => None,
    }
}

/// The entity `e.key` refers to, if it is live and of `kind`.
pub(crate) fn target(cx: &Cx, e: &Entity, key: &str, kind: &str) -> Option<Arc<Entity>> {
    match e.props.get(key) {
        Some(Value::Ref(id)) => cx.get(*id).filter(|t| t.kind == kind),
        _ => None,
    }
}

/// The elevation of the Level `e.key` refers to.
pub(crate) fn elevation(cx: &Cx, e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Ref(id)) => cx.elevation(*id),
        _ => None,
    }
}

/// The elevation of entity `id` when it is a Level with a numeric `elevation` (effective props).
pub(crate) fn level_elevation(cx: &Cx, id: EntityId) -> Option<f64> {
    let l = cx.get(id).filter(|l| l.kind == "Level")?;
    num(cx, &l, "elevation")
}

pub(crate) fn num_list(v: Option<&Value>) -> Option<Vec<f64>> {
    match v {
        Some(Value::List(items)) => items
            .iter()
            .map(|x| match x {
                Value::Num(x) if x.is_finite() => Some(*x),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

/// A flat `[x0, y0, x1, y1, …]` list as a ring: closing duplicate and repeated points dropped,
/// collinear points removed, counter-clockwise. `None` if fewer than 3 points or no area.
pub(crate) fn ring(v: Option<&Value>) -> Option<Vec<[f64; 2]>> {
    let flat = num_list(v)?;
    if flat.len() % 2 != 0 {
        return None;
    }
    let pts: Vec<[f64; 2]> = flat.chunks(2).map(|c| [c[0], c[1]]).collect();
    let mut pts = mesh::dedup_ring(pts);
    // Remove exactly collinear vertices (they would only produce degenerate cap triangles).
    loop {
        let n = pts.len();
        if n < 3 {
            return None;
        }
        let k = (0..n).find(|&i| {
            let (a, b, c) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
            bim_geom::orient2d(p2(a), p2(b), p2(c)) == 0.0
        });
        match k {
            Some(i) => {
                pts.remove(i);
            }
            None => break,
        }
    }
    let a = mesh::ring_area(&pts);
    if !(a.abs() > 0.0) {
        return None;
    }
    if a < 0.0 {
        pts.reverse();
    }
    Some(pts)
}

fn p2(p: [f64; 2]) -> Point2 {
    Point2::new(p[0], p[1])
}

// ------------------------------------------------------------------ the built element

/// The quantities of a built element, by kind.
#[derive(Debug, Clone, PartialEq)]
pub enum Quantities {
    Wall(WallGeom),
    Slab(SlabGeom),
    CurtainWall(CurtainWallGeom),
    Stair(StairGeom),
    Roof(RoofGeom),
    /// Columns, beams, ramps, furniture, Shapes, ComponentInstances and Openings report no quantities.
    None,
}

/// The result of one entity's solid query: its mesh (possibly empty, e.g. a wall its openings
/// consume entirely), a lazily constructed half-edge [`Solid`], its name and kind, and its quantities.
#[derive(Debug)]
pub struct Built {
    pub id: EntityId,
    /// The entity's `_name` (else its id string).
    pub name: String,
    /// The entity kind (`Wall`, `Opening`, `Slab`, …).
    pub kind: String,
    pub quantities: Quantities,
    /// The combined mesh; `mesh.material_ids` / `mesh.parts` index [`Built::materials`].
    pub mesh: Mesh,
    /// The element's local material palette.
    pub materials: Vec<MaterialDef>,
    /// Non-fatal diagnostics associated with this element.
    pub diagnostics: Vec<ModelDiagnostic>,
    solid_cache: OnceLock<Solid>,
}

impl Clone for Built {
    fn clone(&self) -> Self {
        let solid_cache = OnceLock::new();
        if let Some(s) = self.solid_cache.get() {
            let _ = solid_cache.set(s.clone());
        }
        Self {
            id: self.id,
            name: self.name.clone(),
            kind: self.kind.clone(),
            quantities: self.quantities.clone(),
            mesh: self.mesh.clone(),
            materials: self.materials.clone(),
            diagnostics: self.diagnostics.clone(),
            solid_cache,
        }
    }
}

impl PartialEq for Built {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.name == other.name
            && self.kind == other.kind
            && self.quantities == other.quantities
            && self.mesh == other.mesh
            && self.materials == other.materials
            && self.diagnostics == other.diagnostics
    }
}

impl Built {
    /// A built element whose materials are assigned by the dispatch table (single material).
    pub(crate) fn new(e: &Entity, quantities: Quantities, mesh: Mesh) -> Built {
        Built::with_materials(e, quantities, mesh, Vec::new())
    }

    /// A built element with its own palette: `mesh.material_ids` and `mesh.parts` index `materials`.
    pub(crate) fn with_materials(e: &Entity, quantities: Quantities, mesh: Mesh, materials: Vec<MaterialDef>) -> Built {
        Built {
            id: e.id,
            name: entity_name(e),
            kind: e.kind.clone(),
            quantities,
            mesh,
            materials,
            diagnostics: Vec::new(),
            solid_cache: OnceLock::new(),
        }
    }

    /// The mesh as a lazily constructed half-edge [`Solid`].
    pub fn solid(&self) -> &Solid {
        self.solid_cache.get_or_init(|| self.mesh.to_solid())
    }
}

/// Builds entity `id` (the body of the [`crate::query::ElementSolid`] query). `None` when the entity is
/// missing, of a kind without a solid, or cannot be built from its props. The one kind-dispatch
/// table of the crate (see the module docs).
pub(crate) fn element(cx: &Cx, id: EntityId) -> Option<Built> {
    let e = cx.get(id)?;
    let mut built = match e.kind.as_str() {
        "Wall" => wall(cx, &e),
        "Slab" => slab(cx, &e).map(|(geom, mesh)| Built::new(&e, Quantities::Slab(geom), mesh)),
        "Column" => column(cx, &e).map(|m| Built::new(&e, Quantities::None, m)),
        "Beam" => beam(cx, &e).map(|m| Built::new(&e, Quantities::None, m)),
        "Ramp" => crate::arch::ramp(cx, &e).map(|m| Built::new(&e, Quantities::None, m)),
        "Segment" => crate::segment::segment_element(cx, &e).map(|m| Built::new(&e, Quantities::None, m)),
        "Opening" | "CurtainWall" => crate::fenestration::build(cx, &e),
        "Roof" | "RoofPlane" | "Chimney" | "Stair" | "StairFlight" | "StairLanding" | "Railing" => crate::roof_stair::build(cx, &e),
        "Foundation" | "Site" => crate::struct_geom::build(cx, &e),
        "Furniture" => crate::catalog_geom::furniture_built(cx, &e),
        "Shape" | "ComponentInstance" => crate::shape::shape_element(cx, &e).map(|m| Built::new(&e, Quantities::None, m)),
        other => crate::extension::build_extension_element(cx, &e, other),
    }?;
    finish_materials(cx, &e, &mut built);
    Some(built)
}

/// Gives a built element without a palette its single resolved material, and makes sure every
/// triangle has a material id and lies in exactly one part.
fn finish_materials(cx: &Cx, e: &Entity, b: &mut Built) {
    let n = b.mesh.triangles.len();
    if b.materials.is_empty() {
        b.materials.push(material::element_material(cx, e));
        let role = match e.kind.as_str() {
            "Site" => PartRole::Terrain,
            "Foundation" => PartRole::Footing,
            _ => PartRole::Solid,
        };
        b.mesh.set_single_part(role, 0);
        return;
    }
    let covered = b.mesh.parts.iter().map(|p| (p.tri_end - p.tri_start) as usize).sum::<usize>();
    if b.mesh.material_ids.len() != n || covered != n {
        b.mesh.set_single_part(PartRole::Solid, 0);
    }
}

// ------------------------------------------------------------------ walls

/// Discretized circular arc centerline defined by signed sagitta `bulge` (spec/schema.md).
#[derive(Debug, Clone, PartialEq)]
pub struct ArcSpec {
    pub bulge: f64,
    pub center: [f64; 2],
    pub radius: f64,
    pub alpha0: f64,
    /// `-1.0` for positive bulge (center on `-left`), `+1.0` for negative bulge (center on `+left`).
    pub sign: f64,
    pub theta: f64,
    pub arc_len: f64,
    pub segs: usize,
}

impl ArcSpec {
    /// Builds an [`ArcSpec`] from chord endpoints `(a, b)`, chord length `len`, left normal `left`,
    /// wall total thickness `t`, and signed sagitta `bulge`. Returns `Err(reason)` if degenerate.
    pub(crate) fn from_chord(a: [f64; 2], b: [f64; 2], len: f64, left: [f64; 2], t: f64, bulge: f64) -> Result<Self, String> {
        if !bulge.is_finite() {
            return Err("arc_bulge must be finite".to_string());
        }
        if !(len > 1e-9) {
            return Err("cannot curve a zero-length wall".to_string());
        }
        if bulge.abs() > 1.5 * len {
            return Err(format!("|arc_bulge| ({:.3} m) exceeds 1.5× chord length ({:.3} m)", bulge.abs(), len));
        }
        let c = 0.5 * len;
        let abs_b = bulge.abs();
        let radius = (c * c + abs_b * abs_b) / (2.0 * abs_b);
        if !radius.is_finite() || radius <= 0.5 * t + 1e-4 {
            return Err(format!("arc radius ({radius:.4} m) is too small for wall thickness ({t:.4} m)"));
        }
        let d = (abs_b * abs_b - c * c) / (2.0 * bulge);
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        let center = add(mid, scale(left, d));
        let alpha0 = (a[1] - center[1]).atan2(a[0] - center[0]);
        let sign = if bulge > 0.0 { -1.0 } else { 1.0 };
        let theta = 4.0 * (abs_b / c).atan();
        let arc_len = radius * theta;
        if !(arc_len.is_finite() && arc_len > 1e-9 && theta.is_finite()) {
            return Err("degenerate arc_bulge".to_string());
        }
        let segs = ((theta / 0.025).ceil() as usize).clamp(16, 128);
        Ok(ArcSpec { bulge, center, radius, alpha0, sign, theta, arc_len, segs })
    }

    #[inline]
    pub(crate) fn eval_s_l(&self, s: f64, l: f64) -> [f64; 2] {
        let alpha = self.alpha0 + self.sign * (s / self.radius);
        let r = self.radius - self.sign * l;
        [self.center[0] + r * alpha.cos(), self.center[1] + r * alpha.sin()]
    }

    /// World-space bounding box of the centerline arc padded by `pad`.
    pub(crate) fn bbox(&self, pad: f64) -> [f64; 4] {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for k in 0..=self.segs {
            let p = self.eval_s_l(self.arc_len * (k as f64 / self.segs as f64), 0.0);
            x0 = x0.min(p[0]);
            x1 = x1.max(p[0]);
            y0 = y0.min(p[1]);
            y1 = y1.max(p[1]);
        }
        [x0 - pad, y0 - pad, x1 + pad, y1 + pad]
    }

    /// Projects world point `pt` onto the arc, returning `(s_clamped, signed_l, point_on_arc, left_normal)`.
    pub(crate) fn project_world(&self, pt: [f64; 2]) -> (f64, f64, [f64; 2], [f64; 2]) {
        let dx = pt[0] - self.center[0];
        let dy = pt[1] - self.center[1];
        let dist = dx.hypot(dy);
        let alpha = dy.atan2(dx);
        let tau = std::f64::consts::TAU;
        let mut delta = (self.sign * (alpha - self.alpha0)).rem_euclid(tau);
        if delta > self.theta {
            // Pick whichever endpoint of the arc is angularly closer.
            let d_end = delta - self.theta;
            let d_start = tau - delta;
            delta = if d_start < d_end { 0.0 } else { self.theta };
        }
        let s = delta * self.radius;
        let l = self.sign * (self.radius - dist);
        let on = self.eval_s_l(s, 0.0);
        let a_s = self.alpha0 + self.sign * (s / self.radius);
        let left_n = [-self.sign * a_s.cos(), -self.sign * a_s.sin()];
        (s, l, on, left_n)
    }
}

/// One piecewise linear segment of `Wall.top_profile` over normalized parameter `[t0, t1] ⊆ [0, 1]`.
#[derive(Debug, Clone, PartialEq)]
pub struct TopSeg {
    pub t0: f64,
    pub t1: f64,
    pub h0: f64,
    pub h1: f64,
}

/// Validated piecewise wall top profile covering `[0, 1]` (supports gable peaks and vertical steps).
#[derive(Debug, Clone, PartialEq)]
pub struct TopProfileSpec {
    pub segments: Vec<TopSeg>,
    pub max_h: f64,
}

impl TopProfileSpec {
    pub(crate) fn parse(v: &Value) -> Result<Self, String> {
        let flat = num_list(Some(v)).ok_or_else(|| "top_profile must be a list of finite numbers".to_string())?;
        if flat.len() < 4 || flat.len() % 2 != 0 {
            return Err("top_profile must contain at least two (t, h) pairs".to_string());
        }
        let mut pairs: Vec<(f64, f64)> = Vec::with_capacity(flat.len() / 2);
        let mut prev_t = -1.0_f64;
        for c in flat.chunks_exact(2) {
            let (t, h) = (c[0], c[1]);
            if !(0.0..=1.0).contains(&t) {
                return Err(format!("top_profile t={t} must lie in [0, 1]"));
            }
            if t < prev_t - 1e-12 {
                return Err("top_profile t values must be non-decreasing".to_string());
            }
            if !(h >= 0.0 && h.is_finite()) {
                return Err(format!("top_profile h={h} must be finite and non-negative"));
            }
            pairs.push((t, h));
            prev_t = t;
        }
        let mut segments = Vec::new();
        if pairs[0].0 > 1e-12 {
            segments.push(TopSeg { t0: 0.0, t1: pairs[0].0, h0: pairs[0].1, h1: pairs[0].1 });
        }
        for w in pairs.windows(2) {
            if w[1].0 > w[0].0 + 1e-12 {
                segments.push(TopSeg { t0: w[0].0, t1: w[1].0, h0: w[0].1, h1: w[1].1 });
            }
        }
        if pairs.last().unwrap().0 < 1.0 - 1e-12 {
            let last = *pairs.last().unwrap();
            segments.push(TopSeg { t0: last.0, t1: 1.0, h0: last.1, h1: last.1 });
        }
        let max_h = segments.iter().map(|s| s.h0.max(s.h1)).fold(0.0_f64, f64::max);
        if segments.is_empty() || !(max_h > 1e-6) {
            return Err("top_profile must span a non-zero length with positive height".to_string());
        }
        Ok(TopProfileSpec { segments, max_h })
    }

    /// Evaluates linear `(h_start, h_end)` on `[ta, tb]` lying inside a single segment (chosen by midpoint).
    pub(crate) fn segment_heights(&self, ta: f64, tb: f64) -> (f64, f64) {
        let tm = 0.5 * (ta + tb);
        let seg = self
            .segments
            .iter()
            .find(|s| tm >= s.t0 - 1e-12 && tm <= s.t1 + 1e-12)
            .unwrap_or_else(|| if tm < 0.5 { &self.segments[0] } else { self.segments.last().unwrap() });
        let span = (seg.t1 - seg.t0).max(1e-18);
        let fa = ((ta - seg.t0) / span).clamp(0.0, 1.0);
        let fb = ((tb - seg.t0) / span).clamp(0.0, 1.0);
        (seg.h0 + fa * (seg.h1 - seg.h0), seg.h0 + fb * (seg.h1 - seg.h0))
    }

    pub(crate) fn eval_h_left(&self, t: f64) -> f64 {
        let seg = self
            .segments
            .iter()
            .rev()
            .find(|s| t >= s.t0 - 1e-12 && t <= s.t1 + 1e-12)
            .unwrap_or(&self.segments[0]);
        let span = (seg.t1 - seg.t0).max(1e-18);
        let f = ((t - seg.t0) / span).clamp(0.0, 1.0);
        seg.h0 + f * (seg.h1 - seg.h0)
    }

    pub(crate) fn eval_h_right(&self, t: f64) -> f64 {
        let seg = self
            .segments
            .iter()
            .find(|s| t >= s.t0 - 1e-12 && t <= s.t1 + 1e-12)
            .unwrap_or_else(|| self.segments.last().unwrap());
        let span = (seg.t1 - seg.t0).max(1e-18);
        let f = ((t - seg.t0) / span).clamp(0.0, 1.0);
        seg.h0 + f * (seg.h1 - seg.h0)
    }

    /// Minimum profile height across `[ta, tb]`.
    pub(crate) fn min_height_on(&self, ta: f64, tb: f64) -> f64 {
        let mut h_min = f64::INFINITY;
        for seg in &self.segments {
            if seg.t1 < ta - 1e-12 || seg.t0 > tb + 1e-12 {
                continue;
            }
            let span = (seg.t1 - seg.t0).max(1e-18);
            let fa = ((ta.max(seg.t0) - seg.t0) / span).clamp(0.0, 1.0);
            let fb = ((tb.min(seg.t1) - seg.t0) / span).clamp(0.0, 1.0);
            let ha = seg.h0 + fa * (seg.h1 - seg.h0);
            let hb = seg.h0 + fb * (seg.h1 - seg.h0);
            h_min = h_min.min(ha).min(hb);
        }
        if h_min.is_finite() { h_min } else { 0.0 }
    }
}

/// Validates `slant_angle` (rad tilt from vertical).
pub(crate) fn validate_slant_angle(angle: f64) -> Result<f64, String> {
    if !angle.is_finite() {
        return Err("slant_angle must be finite".to_string());
    }
    if angle.abs() > 1.4 {
        return Err(format!("|slant_angle| ({:.3} rad) exceeds maximum allowed tilt (1.400 rad)", angle.abs()));
    }
    Ok(if angle.abs() <= 1e-9 { 0.0 } else { angle })
}

/// A wall's parsed inputs: plan line, layers, thickness, base and height.
#[derive(Debug, Clone, PartialEq)]
pub struct WallIn {
    pub id: EntityId,
    pub name: String,
    pub a: [f64; 2],
    pub b: [f64; 2],
    pub len: f64,
    pub u: [f64; 2],
    pub left: [f64; 2],
    /// `(layer_thickness[i], layer_material[i])`: the thickness and the referenced `Material` id
    /// (`None` when the entry is missing or not a Ref).
    pub layers: Vec<(f64, Option<EntityId>)>,
    /// `WallType.layer_role[i]` aligned with `layers` (`None` when omitted or empty).
    pub layer_roles: Vec<Option<String>>,
    pub t: f64,
    pub z0: f64,
    pub h: f64,
    pub arc: Option<ArcSpec>,
    pub slant_angle: f64,
    pub top_profile: Option<TopProfileSpec>,
}

impl WallIn {
    pub(crate) fn end(&self, k: usize) -> [f64; 2] {
        if k == 0 {
            self.a
        } else {
            self.b
        }
    }
    fn inward(&self, k: usize) -> [f64; 2] {
        if k == 0 {
            self.u
        } else {
            [-self.u[0], -self.u[1]]
        }
    }
    /// `pt` lies on the open interior of the centreline (within [`JOIN_TOL`]).
    pub(crate) fn on_interior(&self, pt: [f64; 2]) -> bool {
        let v = sub(pt, self.a);
        let s = dot(v, self.u);
        dot(v, self.left).abs() <= JOIN_TOL && s > JOIN_TOL && s < self.len - JOIN_TOL
    }
    /// The model point of local coordinates `(s along u from (x1,y1), l along left)`.
    pub(crate) fn place(&self, s: f64, l: f64) -> [f64; 2] {
        match &self.arc {
            Some(arc) => arc.eval_s_l(s, l),
            None => add(self.a, add(scale(self.u, s), scale(self.left, l))),
        }
    }
    /// The model point of local curvilinear `(s, l, dz)` including `slant_angle` horizontal shear.
    pub(crate) fn place_slanted(&self, s: f64, l: f64, dz: f64) -> [f64; 2] {
        let l_eff = l + dz * self.slant_angle.tan();
        self.place(s, l_eff)
    }
    /// Effective wall length along its centerline (arc length when curved).
    pub(crate) fn path_len(&self) -> f64 {
        self.arc.as_ref().map_or(self.len, |a| a.arc_len)
    }
    /// Effective maximum height of this wall (peak of `top_profile` if present).
    pub(crate) fn max_h(&self) -> f64 {
        self.top_profile.as_ref().map_or(self.h, |p| p.max_h)
    }
    /// True if this wall uses curved (`arc_bulge`), slanted (`slant_angle`), or piecewise (`top_profile`) geometry.
    pub(crate) fn is_general(&self) -> bool {
        self.arc.is_some() || self.slant_angle.abs() > 1e-9 || self.top_profile.is_some()
    }
    /// Layer lateral extent `(lo, hi)` (`layer 0` on left at `+t/2`).
    pub(crate) fn layer_bounds(&self, i: usize) -> (f64, f64) {
        let mut top = self.t / 2.0;
        for l in &self.layers[..i] {
            top -= l.0;
        }
        (top - self.layers[i].0, top)
    }
}

pub(crate) fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}
fn add(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] + b[0], a[1] + b[1]]
}
fn scale(a: [f64; 2], k: f64) -> [f64; 2] {
    [a[0] * k, a[1] * k]
}
pub(crate) fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn perp(a: [f64; 2]) -> [f64; 2] {
    [-a[1], a[0]]
}

/// Intersection of the lines `p + s·d` and `q + r·e`, `None` when (nearly) parallel.
fn line_intersect(p: [f64; 2], d: [f64; 2], q: [f64; 2], e: [f64; 2]) -> Option<[f64; 2]> {
    let det = -d[0] * e[1] + e[0] * d[1];
    if det.abs() < 1e-12 {
        return None;
    }
    let w = sub(q, p);
    let s = (-w[0] * e[1] + e[0] * w[1]) / det;
    Some(add(p, scale(d, s)))
}

/// Elevation-independent parsed inputs of a Wall (body of [`crate::query::WallPlan2D`]).
#[derive(Debug, Clone, PartialEq)]
pub struct WallPlan2DData {
    pub id: EntityId,
    pub name: String,
    pub a: [f64; 2],
    pub b: [f64; 2],
    pub len: f64,
    pub u: [f64; 2],
    pub left: [f64; 2],
    pub layers: Vec<(f64, Option<EntityId>)>,
    pub layer_roles: Vec<Option<String>>,
    pub t: f64,
    pub h: f64,
    pub arc: Option<ArcSpec>,
    pub slant_angle: f64,
    pub top_profile: Option<TopProfileSpec>,
}

impl WallPlan2DData {
    fn as_wall_in(&self, z0: f64) -> WallIn {
        WallIn {
            id: self.id,
            name: self.name.clone(),
            a: self.a,
            b: self.b,
            len: self.len,
            u: self.u,
            left: self.left,
            layers: self.layers.clone(),
            layer_roles: self.layer_roles.clone(),
            t: self.t,
            z0,
            h: self.h,
            arc: self.arc.clone(),
            slant_angle: self.slant_angle,
            top_profile: self.top_profile.clone(),
        }
    }
}

/// Validates optional v4 Wall properties (`arc_bulge`, `slant_angle`, `top_profile`) for diagnostics.
pub(crate) fn diagnose_wall_v4(cx: &Cx, e: &Entity) -> Option<ModelDiagnostic> {
    let name = entity_name(e);
    let make = |code: &str, prop: &str, msg: String| ModelDiagnostic {
        entity: name.clone(),
        code: code.to_string(),
        prop: Some(prop.to_string()),
        message: msg,
    };
    if let (Some(x1), Some(y1), Some(x2), Some(y2)) = (num(cx, e, "x1"), num(cx, e, "y1"), num(cx, e, "x2"), num(cx, e, "y2")) {
        let len = (x2 - x1).hypot(y2 - y1);
        let u = if len > 1e-9 { [(x2 - x1) / len, (y2 - y1) / len] } else { [1.0, 0.0] };
        let t = target(cx, e, "type", "WallType")
            .and_then(|wt| num_list(wt.props.get("layer_thickness")))
            .map(|xs| xs.into_iter().sum::<f64>())
            .unwrap_or(0.0);
        if let Some(bv) = e.props.get("arc_bulge") {
            match bv {
                Value::Num(b) if b.abs() <= 1e-9 => {}
                Value::Num(b) => {
                    if let Err(msg) = ArcSpec::from_chord([x1, y1], [x2, y2], len, perp(u), t, *b) {
                        return Some(make("geom.invalid_arc_bulge", "arc_bulge", format!("Wall `{name}`: {msg}")));
                    }
                }
                _ => return Some(make("geom.invalid_arc_bulge", "arc_bulge", format!("Wall `{name}`: arc_bulge must be a finite number"))),
            }
        }
    }
    if let Some(sv) = e.props.get("slant_angle") {
        match sv {
            Value::Num(a) => {
                if let Err(msg) = validate_slant_angle(*a) {
                    return Some(make("geom.invalid_slant_angle", "slant_angle", format!("Wall `{name}`: {msg}")));
                }
            }
            _ => return Some(make("geom.invalid_slant_angle", "slant_angle", format!("Wall `{name}`: slant_angle must be a finite number"))),
        }
    }
    if let Some(pv) = e.props.get("top_profile") {
        if let Err(msg) = TopProfileSpec::parse(pv) {
            return Some(make("geom.invalid_top_profile", "top_profile", format!("Wall `{name}`: {msg}")));
        }
    }
    None
}

/// The elevation-independent parsed inputs of Wall `e` (no dependency on `Elevation`).
pub(crate) fn wall_plan_2d(cx: &Cx, e: &Entity) -> Option<WallPlan2DData> {
    let (x1, y1, x2, y2) = (num(cx, e, "x1")?, num(cx, e, "y1")?, num(cx, e, "x2")?, num(cx, e, "y2")?);
    let h = num(cx, e, "height")?;
    let wt = target(cx, e, "type", "WallType")?;
    let thick = num_list(wt.props.get("layer_thickness"))?;
    // `layer_material` is strictly `List[Ref Material]` when present (spec/schema.md v3);
    // bare strings or non-Ref items invalidate the WallType.
    let mats: Vec<Option<EntityId>> = match wt.props.get("layer_material") {
        None => Vec::new(),
        Some(Value::List(m)) => {
            let mut out = Vec::with_capacity(m.len());
            for v in m {
                let Value::Ref(id) = v else { return None };
                if let Some(target_ent) = cx.get(*id) {
                    if target_ent.kind != "Material" {
                        return None;
                    }
                }
                out.push(Some(*id));
            }
            out
        }
        Some(_) => return None,
    };
    let raw_roles: Vec<Option<String>> = match wt.props.get("layer_role") {
        Some(Value::List(items)) => items
            .iter()
            .map(|v| match v {
                Value::Text(s) if !s.trim().is_empty() => Some(s.trim().to_ascii_lowercase()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if thick.iter().any(|&t| t < 0.0) {
        return None;
    }
    let t: f64 = thick.iter().sum();
    let (a, b) = ([x1, y1], [x2, y2]);
    let len = dot(sub(b, a), sub(b, a)).sqrt();
    if !(len > 1e-9) || !(t > 0.0) || !(h > 0.0) || !t.is_finite() {
        return None;
    }
    let u = scale(sub(b, a), 1.0 / len);
    let left = perp(u);
    let arc = match prop(cx, e, "arc_bulge") {
        None => None,
        Some(Value::Num(bv)) if bv.is_finite() && bv.abs() <= 1e-9 => None,
        Some(Value::Num(bv)) => Some(ArcSpec::from_chord(a, b, len, left, t, bv).ok()?),
        Some(_) => return None,
    };
    let slant_angle = match prop(cx, e, "slant_angle") {
        None => 0.0,
        Some(Value::Num(av)) => validate_slant_angle(av).ok()?,
        Some(_) => return None,
    };
    let top_profile = match e.props.get("top_profile") {
        None => None,
        Some(pv) => Some(TopProfileSpec::parse(pv).ok()?),
    };
    let layers = thick.iter().enumerate().map(|(i, &lt)| (lt, mats.get(i).copied().flatten())).collect();
    let layer_roles = (0..thick.len()).map(|i| raw_roles.get(i).cloned().flatten()).collect();
    Some(WallPlan2DData {
        id: e.id,
        name: entity_name(e),
        a,
        b,
        len,
        u,
        left,
        layers,
        layer_roles,
        t,
        h,
        arc,
        slant_angle,
        top_profile,
    })
}

/// The parsed inputs of Wall `e` (the body of the [`crate::query::WallInput`] query): combines
/// [`WallPlan2D`] with its level's elevation and `base_offset`.
pub(crate) fn wall_in(cx: &Cx, e: &Entity) -> Option<WallIn> {
    let plan = cx.db.get::<WallPlan2D>(&e.id).as_ref().clone()?;
    let z0 = elevation(cx, e, "level")? + num_or(cx, e, "base_offset", 0.0)?;
    if !z0.is_finite() {
        return None;
    }
    Some(plan.as_wall_in(z0))
}

/// A kept half-plane `n · (p − origin) ≥ 0`.
type Cut = ([f64; 2], [f64; 2]);

/// The joins at one wall end, as indices into a wall list.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct EndJoins {
    /// The through wall, when the end lies on the interior of another wall's centreline (the
    /// first such wall in name order).
    pub t: Option<usize>,
    /// The walls with an endpoint at this end, as `(wall, its end)`, in name order.
    pub l: Vec<(usize, usize)>,
}

impl EndJoins {
    /// The join reported for this end: the T-join if any, else the last L partner.
    fn primary(&self) -> Option<(char, usize)> {
        self.t.map(|o| ('T', o)).or_else(|| self.l.last().map(|&(o, _)| ('L', o)))
    }
}

/// Plan line and vertical extent of a valid wall (excludes thickness/layers so thickness edits
/// never invalidate wall joins).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WallPlan {
    pub id: EntityId,
    pub name: String,
    pub a: [f64; 2],
    pub b: [f64; 2],
    pub len: f64,
    pub u: [f64; 2],
    pub left: [f64; 2],
    pub z0: f64,
    pub h: f64,
}

impl WallPlan {
    #[inline]
    pub fn end(&self, k: usize) -> [f64; 2] {
        if k == 0 {
            self.a
        } else {
            self.b
        }
    }

    #[inline]
    pub fn on_interior(&self, pt: [f64; 2]) -> bool {
        let v = sub(pt, self.a);
        let s = dot(v, self.u);
        dot(v, self.left).abs() <= JOIN_TOL && s > JOIN_TOL && s < self.len - JOIN_TOL
    }

    #[inline]
    pub fn aabb(&self) -> SpatialAabb {
        wall_plan_aabb(self.a, self.b, self.z0, self.h)
    }

    #[inline]
    pub fn query_aabb(&self) -> SpatialAabb {
        let pad = join_pad(self.a[0].abs().max(self.a[1].abs()).max(self.b[0].abs()).max(self.b[1].abs()));
        SpatialAabb {
            min: [self.a[0].min(self.b[0]) - pad, self.a[1].min(self.b[1]) - pad, self.z0],
            max: [self.a[0].max(self.b[0]) + pad, self.a[1].max(self.b[1]) + pad, self.z0 + self.h],
        }
    }

    #[inline]
    pub fn end_query_aabb(&self, k: usize) -> SpatialAabb {
        let p = self.end(k);
        wall_end_query_aabb(p, self.z0, self.h)
    }
}

#[inline]
fn join_pad(coord_mag: f64) -> f64 {
    JOIN_TOL + (coord_mag * 1e-12).max(1e-9)
}

#[inline]
pub(crate) fn wall_plan_aabb(a: [f64; 2], b: [f64; 2], z0: f64, h: f64) -> SpatialAabb {
    SpatialAabb {
        min: [a[0].min(b[0]), a[1].min(b[1]), z0],
        max: [a[0].max(b[0]), a[1].max(b[1]), z0 + h],
    }
}

#[inline]
pub(crate) fn wall_end_query_aabb(p: [f64; 2], z0: f64, h: f64) -> SpatialAabb {
    let pad = join_pad(p[0].abs().max(p[1].abs()));
    SpatialAabb {
        min: [p[0] - pad, p[1] - pad, z0],
        max: [p[0] + pad, p[1] + pad, z0 + h],
    }
}

#[inline]
pub(crate) fn z_overlaps_range(az0: f64, ah: f64, bz0: f64, bh: f64) -> bool {
    az0.max(bz0) < (az0 + ah).min(bz0 + bh) - JOIN_TOL
}

/// Computes `WallPlan` directly from `doc` (optionally overlaid with Stratum 1 `resolved`
/// overrides) without recording query deps (used by `Session`'s incremental spatial join index).
/// Matches [`wall_in`]'s exact validity rules.
pub(crate) fn wall_plan_from_doc(
    doc: &bim_doc::Document,
    id: EntityId,
    resolved: Option<&crate::parametric::ResolvedParamsData>,
) -> Option<WallPlan> {
    let e = doc.get(id).filter(|e| e.kind == "Wall")?;
    fn prop_doc<'a>(doc: &'a bim_doc::Document, ent: &'a Entity, key: &str) -> Option<&'a Value> {
        ent.props.get(key).or_else(|| match ent.props.get("product") {
            Some(Value::Ref(p)) if *p != ent.id => doc.get(*p).and_then(|pr| pr.props.get(key)),
            _ => None,
        })
    }
    let num_doc = |ent: &Entity, key: &str| -> Option<f64> {
        if let Some(v) = resolved.and_then(|r| r.get(ent.id, key)) {
            return Some(v).filter(|x| x.is_finite());
        }
        match prop_doc(doc, ent, key) {
            Some(Value::Num(x)) if x.is_finite() => Some(*x),
            _ => None,
        }
    };
    let num_or_doc = |ent: &Entity, key: &str, default: f64| -> Option<f64> {
        if let Some(v) = resolved.and_then(|r| r.get(ent.id, key)) {
            return Some(v).filter(|x| x.is_finite());
        }
        match prop_doc(doc, ent, key) {
            None => Some(default),
            Some(Value::Num(x)) if x.is_finite() => Some(*x),
            _ => None,
        }
    };
    let (x1, y1, x2, y2) = (num_doc(e, "x1")?, num_doc(e, "y1")?, num_doc(e, "x2")?, num_doc(e, "y2")?);
    let h = num_doc(e, "height")?;
    let level_id = match e.props.get("level") {
        Some(Value::Ref(lid)) => *lid,
        _ => return None,
    };
    let lvl = doc.get(level_id).filter(|l| l.kind == "Level")?;
    let z0 = num_doc(lvl, "elevation")? + num_or_doc(e, "base_offset", 0.0)?;
    let wt_id = match e.props.get("type") {
        Some(Value::Ref(tid)) => *tid,
        _ => return None,
    };
    let wt = doc.get(wt_id).filter(|t| t.kind == "WallType")?;
    let thick = num_list(wt.props.get("layer_thickness"))?;
    match wt.props.get("layer_material") {
        None => {}
        Some(Value::List(m)) => {
            for v in m {
                let Value::Ref(mid) = v else { return None };
                if let Some(target_ent) = doc.get(*mid) {
                    if target_ent.kind != "Material" {
                        return None;
                    }
                }
            }
        }
        Some(_) => return None,
    }
    if thick.iter().any(|&t| t < 0.0) {
        return None;
    }
    let t: f64 = thick.iter().sum();
    let (a, b) = ([x1, y1], [x2, y2]);
    let len = dot(sub(b, a), sub(b, a)).sqrt();
    if !(len > 1e-9) || !(t > 0.0) || !(h > 0.0) || !z0.is_finite() || !t.is_finite() {
        return None;
    }
    let u = scale(sub(b, a), 1.0 / len);
    Some(WallPlan { id: e.id, name: entity_name(e), a, b, len, u, left: perp(u), z0, h })
}

/// 3D AABB of a valid `Wall` including lateral half-thickness padding (plus small margin for
/// mitred end projections), computed directly from `doc` (plus optional Stratum 1 `resolved`
/// overrides) for `Session`'s `WallSlabIndex`.
pub(crate) fn wall_aabb_from_doc(
    doc: &bim_doc::Document,
    id: EntityId,
    resolved: Option<&crate::parametric::ResolvedParamsData>,
) -> Option<SpatialAabb> {
    let e = doc.get(id).filter(|e| e.kind == "Wall")?;
    let plan = wall_plan_from_doc(doc, id, resolved)?;
    let wt_id = match e.props.get("type") {
        Some(Value::Ref(tid)) => *tid,
        _ => return None,
    };
    let wt = doc.get(wt_id).filter(|t| t.kind == "WallType")?;
    let thick = num_list(wt.props.get("layer_thickness"))?;
    let t: f64 = thick.iter().sum();
    if !(t > 0.0 && t.is_finite()) {
        return None;
    }
    let slant_pad = match e.props.get("slant_angle") {
        Some(Value::Num(a)) if a.is_finite() && a.abs() <= 1.4 => {
            let max_h = e
                .props
                .get("top_profile")
                .and_then(|pv| TopProfileSpec::parse(pv).ok())
                .map_or(plan.h, |tp| tp.max_h);
            max_h * a.tan().abs()
        }
        _ => 0.0,
    };
    let top_h = e
        .props
        .get("top_profile")
        .and_then(|pv| TopProfileSpec::parse(pv).ok())
        .map_or(plan.h, |tp| tp.max_h);
    // Pad XY by t + slant shear (covers half-thickness plus generous mitre projection at L/T joins).
    let pad = t + slant_pad;
    if let Some(Value::Num(bulge)) = e.props.get("arc_bulge") {
        if bulge.is_finite() && bulge.abs() > 1e-9 {
            if let Ok(arc) = ArcSpec::from_chord(plan.a, plan.b, plan.len, plan.left, t, *bulge) {
                let bb = arc.bbox(pad);
                return Some(SpatialAabb {
                    min: [bb[0], bb[1], plan.z0],
                    max: [bb[2], bb[3], plan.z0 + top_h],
                });
            }
        }
    }
    Some(SpatialAabb {
        min: [plan.a[0].min(plan.b[0]) - pad, plan.a[1].min(plan.b[1]) - pad, plan.z0],
        max: [plan.a[0].max(plan.b[0]) + pad, plan.a[1].max(plan.b[1]) + pad, plan.z0 + top_h],
    })
}

/// 3D AABB of a valid `Slab` computed directly from `doc` (plus optional Stratum 1 `resolved`
/// overrides) for `Session`'s `WallSlabIndex`.
pub(crate) fn slab_aabb_from_doc(
    doc: &bim_doc::Document,
    id: EntityId,
    resolved: Option<&crate::parametric::ResolvedParamsData>,
) -> Option<SpatialAabb> {
    let e = doc.get(id).filter(|e| e.kind == "Slab")?;
    let level_id = match e.props.get("level") {
        Some(Value::Ref(lid)) => *lid,
        _ => return None,
    };
    let lvl = doc.get(level_id).filter(|l| l.kind == "Level")?;
    let top = if let Some(v) = resolved.and_then(|r| r.get(lvl.id, "elevation")) {
        if v.is_finite() { v } else { return None }
    } else {
        match lvl.props.get("elevation") {
            Some(Value::Num(x)) if x.is_finite() => *x,
            _ => return None,
        }
    };
    let th = if let Some(v) = resolved.and_then(|r| r.get(e.id, "thickness")) {
        if v.is_finite() && v > 0.0 { v } else { return None }
    } else {
        match e.props.get("thickness") {
            Some(Value::Num(x)) if x.is_finite() && *x > 0.0 => *x,
            _ => return None,
        }
    };
    let (outer, offs) = ring_with_vertex_offsets(e.props.get("boundary"), e.props.get("vertex_z_offsets")).ok()?;
    let bb = poly2d::poly_bbox(&outer);
    let slope = match e.props.get("slope") {
        Some(Value::Num(s)) if s.is_finite() => *s,
        _ => 0.0,
    };
    let slope_angle = match e.props.get("slope_angle") {
        Some(Value::Num(a)) if a.is_finite() => *a,
        _ => 0.0,
    };
    let slope_spec = (slope.abs() > 1e-12).then(|| SlabSlopeSpec::from_outer(&outer, slope, slope_angle));
    let mut z_lo = f64::INFINITY;
    let mut z_hi = f64::NEG_INFINITY;
    for (i, &p) in outer.iter().enumerate() {
        let zs = slope_spec.as_ref().map_or(0.0, |s| s.eval(p[0], p[1]));
        let zo = offs.as_ref().map_or(0.0, |o| o[i]);
        let zt = top + zs + zo;
        z_lo = z_lo.min(zt - th);
        z_hi = z_hi.max(zt);
    }
    Some(SpatialAabb {
        min: [bb[0], bb[1], z_lo],
        max: [bb[2], bb[3], z_hi],
    })
}

/// Whether two walls overlap vertically (touching only at a shared horizontal plane does not overlap).
fn z_overlaps(a: &WallIn, b: &WallIn) -> bool {
    z_overlaps_range(a.z0, a.h, b.z0, b.h)
}

/// The joins of every wall of `walls` (in that order, normally by name) at both ends,
/// accelerated by an R*-tree bulk load with exact deterministic tie-breaking by wall index.
pub(crate) fn find_joins(walls: &[Arc<WallIn>]) -> Vec<[EndJoins; 2]> {
    if walls.is_empty() {
        return Vec::new();
    }
    let entries: Vec<(SpatialAabb, usize)> = walls
        .iter()
        .enumerate()
        .map(|(i, w)| (wall_plan_aabb(w.a, w.b, w.z0, w.h), i))
        .collect();
    let tree = RStarTree::bulk_load(entries);
    let mut cands: Vec<usize> = Vec::new();
    walls
        .iter()
        .enumerate()
        .map(|(wi, w)| {
            [0, 1].map(|k| {
                let p = w.end(k);
                let q = wall_end_query_aabb(p, w.z0, w.h);
                cands.clear();
                for &oi in tree.query_intersects(&q) {
                    if oi != wi {
                        cands.push(oi);
                    }
                }
                cands.sort_unstable();
                let mut j = EndJoins::default();
                for &oi in &cands {
                    let o = &walls[oi];
                    if !z_overlaps(w, o) {
                        continue;
                    }
                    for ko in 0..2 {
                        let d = sub(o.end(ko), p);
                        if dot(d, d).sqrt() <= JOIN_TOL {
                            j.l.push((oi, ko));
                        }
                    }
                    if j.t.is_none() && o.on_interior(p) {
                        j.t = Some(oi);
                    }
                }
                j
            })
        })
        .collect()
}

/// The side (±1) of the through wall `o`'s centreline that a wall leaving it in direction `d` lies on.
fn side_of(o: &WallIn, d: [f64; 2]) -> f64 {
    if dot(o.left, d) > 0.0 {
        1.0
    } else {
        -1.0
    }
}

/// The half-planes cutting end `k` of `w`. Without a through wall: the mitre with the last L
/// partner. With one: the facing face of the through wall, plus the mitre with every L partner on
/// the same side of it (partners across it are already separated from this wall by it). The
/// mitre between two walls is the same line seen from either side, so the walls abutting a
/// through wall at one point are pairwise disjoint and disjoint from it.
fn end_cuts(w: &WallIn, k: usize, j: &EndJoins, walls: &[Arc<WallIn>]) -> Vec<Cut> {
    let d1 = w.inward(k);
    let Some(ti) = j.t else {
        return j.l.last().map(|&(oi, ko)| mitre_cut(w, k, &walls[oi], ko)).into_iter().collect();
    };
    let tw = &walls[ti];
    let side = side_of(tw, d1);
    let n = scale(tw.left, side);
    let mut cuts = vec![(n, add(w.end(k), scale(n, tw.t / 2.0)))];
    for &(oi, ko) in &j.l {
        if side_of(tw, walls[oi].inward(ko)) == side {
            cuts.push(mitre_cut(w, k, &walls[oi], ko));
        }
    }
    cuts
}

/// The kept half-plane of end `k` of `w` at its L-join with end `ko` of `o`: bounded by the plane
/// through the intersections of the outer faces and of the inner faces, or square at the shared
/// endpoint when the walls are in line.
fn mitre_cut(w: &WallIn, k: usize, o: &WallIn, ko: usize) -> Cut {
    let p = w.end(k);
    let d1 = w.inward(k);
    let square = (d1, p);
    let d2 = o.inward(ko);
    let (n1, n2) = (perp(d1), perp(d2));
    let s1 = if dot(n1, d2) > 0.0 { 1.0 } else { -1.0 };
    let s2 = if dot(n2, d1) > 0.0 { 1.0 } else { -1.0 };
    let inner = line_intersect(add(p, scale(n1, s1 * w.t / 2.0)), d1, add(p, scale(n2, s2 * o.t / 2.0)), d2);
    let outer = line_intersect(add(p, scale(n1, -s1 * w.t / 2.0)), d1, add(p, scale(n2, -s2 * o.t / 2.0)), d2);
    let (Some(inner), Some(outer)) = (inner, outer) else { return square };
    let m = sub(outer, inner);
    let mut nm = perp(m);
    if !(dot(nm, nm) > 1e-24) {
        return square;
    }
    if dot(nm, d1) < 0.0 {
        nm = scale(nm, -1.0);
    }
    (nm, inner)
}

/// The wall's plan polygon between lateral offsets `lo..hi` (left positive), in local
/// coordinates `(s along u from (x1,y1), l along left)`, clipped by the end cuts.
fn wall_plan(w: &WallIn, lo: f64, hi: f64, ext: [f64; 2], cuts: &[Cut]) -> Vec<[f64; 2]> {
    let (s0, s1) = (-ext[0], w.len + ext[1]);
    let mut poly = vec![[s0, lo], [s1, lo], [s1, hi], [s0, hi]];
    for &(n, origin) in cuts {
        let c = dot(n, sub(w.a, origin));
        poly = mesh::clip_half_plane(&poly, c, dot(n, w.u), dot(n, w.left));
        if poly.len() < 3 {
            return Vec::new();
        }
    }
    poly
}

/// An opening's own props (the body of the [`OpeningParams`] query): `sill` and `height` relative
/// to the host wall's base.
#[derive(Debug, Clone, PartialEq)]
pub struct OpeningIn {
    pub host: EntityId,
    pub offset: f64,
    pub width: f64,
    pub sill: f64,
    pub height: f64,
}

pub(crate) fn opening_in(cx: &Cx, op: &Entity) -> Option<OpeningIn> {
    let Some(Value::Ref(host)) = op.props.get("host") else { return None };
    let offset = num(cx, op, "offset")?;
    let width = num(cx, op, "width")?;
    let sill = num(cx, op, "sill")?;
    let height = num(cx, op, "height")?;
    if !(width > 0.0) || !(height > 0.0) {
        return None;
    }
    Some(OpeningIn { host: *host, offset, width, sill, height })
}

impl OpeningIn {
    pub(crate) fn slot(&self, w: &WallIn) -> Slot {
        Slot { s0: self.offset, s1: self.offset + self.width, z0: w.z0 + self.sill, z1: w.z0 + self.sill + self.height }
    }
}

/// A wall's joins by entity id (the per-wall projection of the global join query).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WallJoins {
    /// At the (x1,y1) end and the (x2,y2) end: the through wall and the L partners `(wall, end)`.
    pub ends: [(Option<EntityId>, Vec<(EntityId, usize)>); 2],
    /// The walls that abut this wall at a T-join (it is their through wall).
    pub abutters: Vec<EntityId>,
}

impl WallJoins {
    /// Every wall joined to this one, each once, in order of first mention.
    pub fn partners(&self) -> Vec<EntityId> {
        let mut out: Vec<EntityId> = Vec::new();
        let mut push = |id: EntityId| {
            if !out.contains(&id) {
                out.push(id);
            }
        };
        for (t, l) in &self.ends {
            if let Some(t) = t {
                push(*t);
            }
            for (o, _) in l {
                push(*o);
            }
        }
        for a in &self.abutters {
            push(*a);
        }
        out
    }
}

/// Moves a mesh built in the wall's local `(s, l, z)` frame into the model.
pub(crate) fn place_wall_mesh(w: &WallIn, mut mesh: Mesh) -> Mesh {
    for p in &mut mesh.positions {
        let g = w.place(p.x, p.y);
        *p = Point3::new(g[0], g[1], p.z);
    }
    mesh
}

/// Everything a wall's solids are cut from: its inputs, end cuts, strip extensions, opening slots,
/// attached roof clips, diagnostics, and the joins it reports.
pub(crate) struct WallFrame {
    pub w: Arc<WallIn>,
    cuts: Vec<Cut>,
    ext: [f64; 2],
    pub slots: Vec<Slot>,
    pub roofs: Vec<RoofClip>,
    pub diagnostics: Vec<ModelDiagnostic>,
    joins: [Option<Join>; 2],
}

impl WallFrame {
    /// The plan polygon of the strip between lateral offsets `lo..hi` (local `(s, l)`).
    fn plan(&self, lo: f64, hi: f64) -> Vec<[f64; 2]> {
        wall_plan(&self.w, lo, hi, self.ext, &self.cuts)
    }

    /// The lateral extent `(lo, hi)` of layer `i` (layer 0 on the left, at `+t/2`), accumulated
    /// exactly as the quantities always were (top minus each thickness in turn).
    fn layer_extent(&self, i: usize) -> (f64, f64) {
        let mut top = self.w.t / 2.0;
        for l in &self.w.layers[..i] {
            top -= l.0;
        }
        (top - self.w.layers[i].0, top)
    }
}

/// The frame of Wall `e`. Reads the wall's inputs, its joins, the inputs of every joined wall (so
/// an edit to a joined wall reaches it), its openings' params, and any attached roofs.
pub(crate) fn wall_frame(cx: &Cx, e: &Entity) -> Option<WallFrame> {
    let db = cx.db;
    let w = db.get::<crate::query::WallInput>(&e.id).as_ref().clone()?;
    let joins = db.input::<WallJoinsOfInput>(&e.id).map(|j| (**j).clone()).unwrap_or_default();

    // The joined walls, each read once (a dependency whether or not its geometry is used).
    let mut partners: Vec<Arc<WallIn>> = Vec::new();
    let index_of = |id: EntityId, partners: &mut Vec<Arc<WallIn>>| -> Option<usize> {
        let p = db.get::<crate::query::WallInput>(&id).as_ref().clone()?;
        if let Some(i) = partners.iter().position(|q| q.id == id) {
            return Some(i);
        }
        partners.push(p);
        Some(partners.len() - 1)
    };
    let mut ends: [EndJoins; 2] = [EndJoins::default(), EndJoins::default()];
    for k in 0..2 {
        let (t, l) = &joins.ends[k];
        ends[k].t = t.and_then(|id| index_of(id, &mut partners));
        ends[k].l = l.iter().filter_map(|&(id, ko)| index_of(id, &mut partners).map(|i| (i, ko))).collect();
    }
    for a in &joins.abutters {
        index_of(*a, &mut partners);
    }
    let tmax = partners.iter().map(|p| p.t).fold(w.t, f64::max);

    let mut cuts = Vec::new();
    let mut ext = [0.0, 0.0];
    let mut jout = [None, None];
    for k in 0..2 {
        if let Some((kind, oi)) = ends[k].primary() {
            cuts.extend(end_cuts(&w, k, &ends[k], &partners));
            ext[k] = 4.0 * tmax + 1.0;
            let other = partners[oi].id;
            jout[k] = Some(if kind == 'L' { Join::L(other) } else { Join::T(other) });
        }
    }
    let roofs = crate::roof_stair::wall_roof_clips(cx, e, &w);
    let mut slots: Vec<Slot> = Vec::new();
    let mut diagnostics: Vec<ModelDiagnostic> = Vec::new();
    if let Some(ops) = db.input::<OpeningsOfInput>(&e.id) {
        let full_plan = if roofs.is_empty() {
            Vec::new()
        } else {
            wall_plan(&w, -w.t / 2.0, w.t / 2.0, ext, &cuts)
        };
        for op_id in ops.iter() {
            let Some(p) = db.get::<OpeningParams>(op_id).as_ref().clone() else { continue };
            let slot = p.slot(&w);
            slots.push(slot);
            if !roofs.is_empty() && full_plan.len() >= 3 {
                let mut op_poly = mesh::clip_half_plane(&full_plan, -slot.s0, 1.0, 0.0);
                op_poly = mesh::clip_half_plane(&op_poly, slot.s1, -1.0, 0.0);
                if op_poly.len() >= 3 {
                    let mut min_roof_z = f64::INFINITY;
                    for pt in &op_poly {
                        if let Some(rz) = roof_envelope_z(&roofs, pt[0], pt[1]) {
                            min_roof_z = min_roof_z.min(rz);
                        }
                    }
                    // Also sample midpoints/domain intersections across the opening span for valleys.
                    for k in 0..=8 {
                        let sm = slot.s0 + (slot.s1 - slot.s0) * (k as f64 / 8.0);
                        for &lm in &[-w.t / 2.0, 0.0, w.t / 2.0] {
                            if let Some(rz) = roof_envelope_z(&roofs, sm, lm) {
                                min_roof_z = min_roof_z.min(rz);
                            }
                        }
                    }
                    if min_roof_z.is_finite() && slot.z1 > min_roof_z + 1e-6 {
                        let op_name = cx.get(*op_id).map(|oe| entity_name(&oe)).unwrap_or_else(|| op_id.to_string());
                        diagnostics.push(ModelDiagnostic {
                            entity: op_name.clone(),
                            code: "arch.opening.roof_pierce".to_string(),
                            prop: Some("height".to_string()),
                            message: format!(
                                "diagnostic: Opening `{}` on Wall `{}` pierces attached roof underside (opening top {:.3} m exceeds roof underside {:.3} m)",
                                op_name, w.name, slot.z1, min_roof_z
                            ),
                        });
                    } else if slot.z1 > w.z0 + w.h + 1e-6 {
                        let op_name = cx.get(*op_id).map(|oe| entity_name(&oe)).unwrap_or_else(|| op_id.to_string());
                        diagnostics.push(ModelDiagnostic {
                            entity: op_name.clone(),
                            code: "geom.opening_exceeds_wall".to_string(),
                            prop: Some("height".to_string()),
                            message: format!(
                                "diagnostic: Opening `{}` on Wall `{}` exceeds wall top (opening top {:.3} m exceeds wall top {:.3} m)",
                                op_name, w.name, slot.z1, w.z0 + w.h
                            ),
                        });
                    }
                }
            } else if slot.z1 > w.z0 + w.h + 1e-6 {
                let op_name = cx.get(*op_id).map(|oe| entity_name(&oe)).unwrap_or_else(|| op_id.to_string());
                diagnostics.push(ModelDiagnostic {
                    entity: op_name.clone(),
                    code: "geom.opening_exceeds_wall".to_string(),
                    prop: Some("height".to_string()),
                    message: format!(
                        "diagnostic: Opening `{}` on Wall `{}` exceeds wall top (opening top {:.3} m exceeds wall top {:.3} m)",
                        op_name, w.name, slot.z1, w.z0 + w.h
                    ),
                });
            }
        }
    }
    Some(WallFrame { w, cuts, ext, slots, roofs, diagnostics, joins: jout })
}

/// The resolved material of each layer of `w` (`layer_material[i]`, else the finish product on
/// that face for the outermost layers, else the built-in layer default), with the `Material` id
/// when `layer_material[i]` names a live `Material`.
fn layer_materials(cx: &Cx, e: &Entity, w: &WallIn) -> Vec<(MaterialDef, Option<EntityId>)> {
    let n = w.layers.len();
    w.layers
        .iter()
        .enumerate()
        .map(|(i, &(_, mat))| {
            let explicit = mat.map(Value::Ref);
            let mut finishes: Vec<&str> = Vec::new();
            if i == 0 {
                finishes.push("finish_left");
            }
            if i + 1 == n {
                finishes.push("finish_right");
            }
            let def = material::resolve_value(cx, e, explicit.as_ref(), &finishes, PartRole::WallLayer(i));
            let id = def.id.filter(|id| Some(*id) == mat);
            (def, id)
        })
        .collect()
}

fn wall_u_value(w: &WallIn, mats: &[(MaterialDef, Option<EntityId>)]) -> Option<f64> {
    if w.layers.is_empty() || w.layers.len() != mats.len() {
        return None;
    }
    let mut resistance = 0.0;
    for ((lt, _), (def, mat_id)) in w.layers.iter().zip(mats) {
        (*mat_id)?;
        let lambda = def.conductivity.filter(|&l| l > 0.0 && l.is_finite())?;
        if !(*lt >= 0.0 && lt.is_finite()) {
            return None;
        }
        resistance += lt / lambda;
    }
    Some(1.0 / (0.13 + resistance + 0.04))
}

/// Whether a layer is treated as a continuous outer leaf when no slab priority override applies
/// (`layer_role` in `{"cladding","cavity","insulation"}`, or `join_priority > 600.0` when omitted).
#[inline]
pub(crate) fn is_outer_leaf_default(role: Option<&str>, join_priority: f64) -> bool {
    match role {
        Some("cladding" | "cavity" | "insulation") => true,
        Some("core" | "finish_int") => false,
        _ => join_priority > 600.0,
    }
}

/// True iff `slab` (priority `slab_priority`) subtracts wall `layer` in 2D (`layer_role` in
/// `{"cladding","cavity","insulation"}` or `layer_priority > slab_priority`).
#[inline]
pub(crate) fn slab_subtracts_layer(role: Option<&str>, layer_priority: f64, slab_priority: f64) -> bool {
    matches!(role, Some("cladding" | "cavity" | "insulation")) || layer_priority > slab_priority
}

/// True iff `slab` (priority `slab_priority`) trims wall `layer` at the slab soffit (exact logical
/// negation of [`slab_subtracts_layer`], guaranteeing zero overlap and zero gap).
#[inline]
pub(crate) fn slab_trims_layer(role: Option<&str>, layer_priority: f64, slab_priority: f64) -> bool {
    !slab_subtracts_layer(role, layer_priority, slab_priority)
}

/// Planar slope definition for `Slab.slope` + `Slab.slope_angle`, anchored at the minimum
/// projection point along `(cos slope_angle, sin slope_angle)` so `z_rel >= 0` across the slab.
#[derive(Debug, Clone, PartialEq)]
pub struct SlabSlopeSpec {
    pub slope: f64,
    pub slope_angle: f64,
    pub x_ref: f64,
    pub y_ref: f64,
    pub gx: f64,
    pub gy: f64,
}

impl SlabSlopeSpec {
    pub(crate) fn from_outer(outer: &[[f64; 2]], slope: f64, slope_angle: f64) -> Self {
        let (ca, sa) = (slope_angle.cos(), slope_angle.sin());
        let (mut min_proj, mut x_ref, mut y_ref) = (f64::INFINITY, outer[0][0], outer[0][1]);
        for &[x, y] in outer {
            let p = x * ca + y * sa;
            if p < min_proj {
                min_proj = p;
                x_ref = x;
                y_ref = y;
            }
        }
        SlabSlopeSpec {
            slope,
            slope_angle,
            x_ref,
            y_ref,
            gx: slope * ca,
            gy: slope * sa,
        }
    }

    #[inline]
    pub fn eval(&self, x: f64, y: f64) -> f64 {
        self.gx * (x - self.x_ref) + self.gy * (y - self.y_ref)
    }
}

/// Triangulated per-vertex elevation offset field for `Slab.vertex_z_offsets`.
#[derive(Debug, Clone, PartialEq)]
pub struct SlabVertexOffsets {
    pub vertices: Vec<[f64; 2]>,
    pub offsets: Vec<f64>,
    pub tris: Vec<[usize; 3]>,
}

impl SlabVertexOffsets {
    pub(crate) fn from_ccw(outer: Vec<[f64; 2]>, offsets: Vec<f64>) -> Option<Self> {
        if outer.len() < 3 || outer.len() != offsets.len() {
            return None;
        }
        let tris = if outer.len() == 4 && is_convex_ccw_2d(&outer) {
            vec![[0, 1, 2], [0, 2, 3]]
        } else {
            Polygon::new(outer.iter().map(|&q| p2(q)).collect()).triangulate()
        };
        if tris.is_empty() {
            return None;
        }
        Some(SlabVertexOffsets { vertices: outer, offsets, tris })
    }

    pub fn eval(&self, x: f64, y: f64) -> f64 {
        // Exact vertex match first.
        for (i, &v) in self.vertices.iter().enumerate() {
            if (v[0] - x).hypot(v[1] - y) <= 1e-9 {
                return self.offsets[i];
            }
        }
        // Barycentric lookup inside the canonical triangulation.
        for &[i0, i1, i2] in &self.tris {
            let (a, b, c) = (self.vertices[i0], self.vertices[i1], self.vertices[i2]);
            let v0x = b[0] - a[0];
            let v0y = b[1] - a[1];
            let v1x = c[0] - a[0];
            let v1y = c[1] - a[1];
            let denom = v0x * v1y - v1x * v0y;
            if denom.abs() <= 1e-18 {
                continue;
            }
            let vx = x - a[0];
            let vy = y - a[1];
            let u = (vx * v1y - v1x * vy) / denom;
            let v = (v0x * vy - vx * v0y) / denom;
            let w = 1.0 - u - v;
            if u >= -1e-6 && v >= -1e-6 && w >= -1e-6 {
                return w * self.offsets[i0] + u * self.offsets[i1] + v * self.offsets[i2];
            }
        }
        // Nearest vertex fallback (handles tiny boundary tolerance drift).
        self.vertices
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                let da = (a[0] - x).hypot(a[1] - y);
                let db = (b[0] - x).hypot(b[1] - y);
                da.total_cmp(&db)
            })
            .map_or(0.0, |(i, _)| self.offsets[i])
    }
}

fn is_convex_ccw_2d(poly: &[[f64; 2]]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    for i in 0..n {
        let (a, b, c) = (poly[i], poly[(i + 1) % n], poly[(i + 2) % n]);
        if (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]) < -1e-11 {
            return false;
        }
    }
    true
}

/// Parses a slab boundary keeping exact correspondence with optional `vertex_z_offsets`
/// (reversing offsets too if a CW ring is normalized to CCW).
fn ring_with_vertex_offsets(
    boundary_v: Option<&Value>,
    offsets_v: Option<&Value>,
) -> Result<(Vec<[f64; 2]>, Option<Vec<f64>>), String> {
    let flat = num_list(boundary_v).ok_or_else(|| "missing valid boundary".to_string())?;
    if flat.len() < 6 || flat.len() % 2 != 0 {
        return Err("boundary must have at least 3 XY pairs".to_string());
    }
    let mut pts: Vec<[f64; 2]> = flat.chunks(2).map(|c| [c[0], c[1]]).collect();
    let close = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).abs() <= 1e-12 && (a[1] - b[1]).abs() <= 1e-12;
    let mut dedup: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for p in pts.drain(..) {
        if dedup.last().map_or(true, |&q| !close(p, q)) {
            dedup.push(p);
        }
    }
    while dedup.len() > 1 && close(dedup[0], dedup[dedup.len() - 1]) {
        dedup.pop();
    }
    if dedup.len() < 3 {
        return Err("degenerate boundary with fewer than 3 unique vertices".to_string());
    }
    let mut offsets: Option<Vec<f64>> = None;
    if let Some(ov) = offsets_v {
        let list = num_list(Some(ov)).ok_or_else(|| "vertex_z_offsets must be a list of finite numbers".to_string())?;
        if list.len() != dedup.len() {
            return Err(format!(
                "vertex_z_offsets length ({}) must match boundary vertex count ({})",
                list.len(),
                dedup.len()
            ));
        }
        offsets = Some(list);
    }
    // Only strip collinear vertices when vertex_z_offsets is unset (preserving user offset indices).
    if offsets.is_none() {
        loop {
            let n = dedup.len();
            if n < 3 {
                return Err("degenerate boundary".to_string());
            }
            let k = (0..n).find(|&i| {
                let (a, b, c) = (dedup[(i + n - 1) % n], dedup[i], dedup[(i + 1) % n]);
                bim_geom::orient2d(p2(a), p2(b), p2(c)) == 0.0
            });
            match k {
                Some(i) => {
                    dedup.remove(i);
                }
                None => break,
            }
        }
    }
    let a = mesh::ring_area(&dedup);
    if !(a.abs() > 0.0) {
        return Err("boundary has zero area".to_string());
    }
    if a < 0.0 {
        dedup.reverse();
        if let Some(ref mut o) = offsets {
            o.reverse();
        }
    }
    Ok((dedup, offsets))
}

/// Validates optional v4 Slab properties (`vertex_z_offsets`, `slope`, `slope_angle`) for diagnostics.
pub(crate) fn diagnose_slab_v4(cx: &Cx, e: &Entity) -> Option<ModelDiagnostic> {
    let name = entity_name(e);
    let _ = cx;
    if let Err(msg) = ring_with_vertex_offsets(e.props.get("boundary"), e.props.get("vertex_z_offsets")) {
        if e.props.contains_key("vertex_z_offsets") && msg.contains("vertex_z_offsets") {
            return Some(ModelDiagnostic {
                entity: name.clone(),
                code: "geom.invalid_vertex_z_offsets".to_string(),
                prop: Some("vertex_z_offsets".to_string()),
                message: format!("Slab `{name}`: {msg}"),
            });
        }
    }
    None
}

/// Output of the elevation-independent [`crate::query::SlabPlan2D`] query.
#[derive(Debug, Clone, PartialEq)]
pub struct SlabPlan2DData {
    pub outer: Vec<[f64; 2]>,
    pub holes: Vec<Vec<[f64; 2]>>,
    pub regions: Vec<Region2D>,
    pub bbox: [f64; 4],
    pub thickness: f64,
    pub join_priority: f64,
    pub slope: Option<SlabSlopeSpec>,
    pub vertex_offsets: Option<SlabVertexOffsets>,
}

impl SlabPlan2DData {
    #[inline]
    pub fn top_rel_at(&self, x: f64, y: f64) -> f64 {
        let zs = self.slope.as_ref().map_or(0.0, |s| s.eval(x, y));
        let zo = self.vertex_offsets.as_ref().map_or(0.0, |o| o.eval(x, y));
        zs + zo
    }
}

/// Output of the acyclic [`crate::query::SlabRawFootprint`] query (zero dependency on walls).
#[derive(Debug, Clone, PartialEq)]
pub struct SlabRawFootprintData {
    pub outer: Vec<[f64; 2]>,
    pub holes: Vec<Vec<[f64; 2]>>,
    pub regions: Vec<Region2D>,
    pub bbox: [f64; 4],
    pub z_level: f64,
    pub z_bottom: f64,
    pub z_top: f64,
    pub thickness: f64,
    pub join_priority: f64,
    pub slope: Option<SlabSlopeSpec>,
    pub vertex_offsets: Option<SlabVertexOffsets>,
}

impl SlabRawFootprintData {
    /// Returns the world Z top elevation of this slab at `(x, y)` if `(x, y)` lies inside the raw
    /// slab footprint (`outer \ holes`), or `None` otherwise.
    pub(crate) fn top_z_at(&self, x: f64, y: f64) -> Option<f64> {
        if x < self.bbox[0] - 1e-6 || x > self.bbox[2] + 1e-6 || y < self.bbox[1] - 1e-6 || y > self.bbox[3] + 1e-6 {
            return None;
        }
        let inside = self.regions.iter().any(|r| poly2d::region_contains_parts(&r.outer, &r.holes, [x, y]));
        if !inside {
            return None;
        }
        let zs = self.slope.as_ref().map_or(0.0, |s| s.eval(x, y));
        let zo = self.vertex_offsets.as_ref().map_or(0.0, |o| o.eval(x, y));
        Some(self.z_level + zs + zo)
    }
}

/// Output of the elevation-independent [`crate::query::SlabCutRegions`] query.
#[derive(Debug, Clone, PartialEq)]
pub struct SlabCutRegionsData {
    pub regions: Vec<Region2D>,
    pub area: f64,
}

/// Output of the elevation-independent [`crate::query::SlabBaseMesh`] query.
/// Vertices carry `z = 0.0` for slab bottom and `z = 1.0` for slab top (stored in `is_top`), plus
/// optional per-vertex relative top elevation offset `z_rel` for sloped/stepped slabs.
#[derive(Debug, Clone, PartialEq)]
pub struct SlabBaseMeshData {
    pub area: f64,
    pub mesh: Mesh,
    pub is_top: Vec<bool>,
    pub z_rel: Option<Vec<f64>>,
}

/// One continuous outer-leaf layer footprint in world XY coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct WallOuterLeafLayer {
    pub index: usize,
    pub role: Option<String>,
    pub join_priority: f64,
    pub poly_world: Vec<[f64; 2]>,
    pub bbox: [f64; 4],
}

/// Output of the acyclic [`crate::query::WallOuterLeafFootprint`] query (zero dependency on slabs).
#[derive(Debug, Clone, PartialEq)]
pub struct WallOuterLeafData {
    pub z_bottom: f64,
    pub z_top: f64,
    pub slant_angle: f64,
    pub layers: Vec<WallOuterLeafLayer>,
}

/// Elevation-independent base solid of a wall without roofs or slab trims (body of
/// [`crate::query::WallBaseSolid`]). Each vertex stores `(a, b)` so rigid Z placement evaluates
/// `p.z = (z0 + a) + b` bit-for-bit identically to `cut_prism`.
#[derive(Debug, Clone, PartialEq)]
pub struct WallBaseSolidData {
    pub id: EntityId,
    pub name: String,
    pub volume: f64,
    pub thickness: f64,
    pub side_area: f64,
    pub u_value: Option<f64>,
    pub layers: Vec<LayerGeom>,
    pub joins: [Option<Join>; 2],
    pub palette: Vec<MaterialDef>,
    pub mesh: Mesh,
    pub z_expr: Vec<(f64, f64)>,
    /// Openings whose top exceeds the wall height: `(opening_name, sill, height)`.
    pub exceeding_openings: Vec<(String, f64, f64)>,
    pub wall_height: f64,
}

/// Body of [`crate::query::SlabPlan2D`]: parses `Slab` boundary minus `SlabOpening`s, thickness,
/// slope, vertex offsets, and join priority with ZERO wall or `Elevation` dependencies.
pub(crate) fn slab_plan_2d(cx: &Cx, id: EntityId) -> Option<SlabPlan2DData> {
    let e = cx.get(id).filter(|e| e.kind == "Slab")?;
    let th = num(cx, &e, "thickness")?;
    let (outer, raw_offsets) = ring_with_vertex_offsets(e.props.get("boundary"), e.props.get("vertex_z_offsets")).ok()?;
    if !(th > 0.0 && th.is_finite()) {
        return None;
    }
    let slope_val = num_or(cx, &e, "slope", 0.0)?;
    let slope_angle = num_or(cx, &e, "slope_angle", 0.0)?;
    let slope = (slope_val.abs() > 1e-12).then(|| SlabSlopeSpec::from_outer(&outer, slope_val, slope_angle));
    let vertex_offsets = match raw_offsets {
        Some(offs) => Some(SlabVertexOffsets::from_ccw(outer.clone(), offs)?),
        None => None,
    };
    let openings: Vec<Arc<Entity>> = cx
        .db
        .input::<SlabOpeningsOfInput>(&id)
        .map(|v| v.iter().filter_map(|o| cx.get(*o)).collect())
        .unwrap_or_default();
    let holes: Vec<Vec<[f64; 2]>> = openings.iter().filter_map(|o| ring(o.props.get("boundary"))).collect();
    let regions = if holes.is_empty() {
        poly2d::normalize_ccw(outer.clone())
            .map(|r| vec![Region2D { outer: r, holes: Vec::new() }])
            .unwrap_or_default()
    } else {
        poly2d::subtract_polygons(&outer, &holes)
    };
    let mat = material::element_material(cx, &e);
    let bbox = poly2d::poly_bbox(&outer);
    Some(SlabPlan2DData {
        outer,
        holes,
        regions,
        bbox,
        thickness: th,
        join_priority: mat.join_priority,
        slope,
        vertex_offsets,
    })
}

/// Body of [`crate::query::SlabRawFootprint`]: wraps [`SlabPlan2D`] with its level elevation.
pub(crate) fn slab_raw_footprint(cx: &Cx, id: EntityId) -> Option<SlabRawFootprintData> {
    let e = cx.get(id).filter(|e| e.kind == "Slab")?;
    let top = elevation(cx, &e, "level")?;
    if !top.is_finite() {
        return None;
    }
    let plan = cx.db.get::<SlabPlan2D>(&id).as_ref().clone()?;
    let (mut z_lo, mut z_hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for &[x, y] in &plan.outer {
        let zt = top + plan.top_rel_at(x, y);
        z_lo = z_lo.min(zt - plan.thickness);
        z_hi = z_hi.max(zt);
    }
    if !(z_lo.is_finite() && z_hi.is_finite()) {
        z_lo = top - plan.thickness;
        z_hi = top;
    }
    Some(SlabRawFootprintData {
        outer: plan.outer.clone(),
        holes: plan.holes.clone(),
        regions: plan.regions.clone(),
        bbox: plan.bbox,
        z_level: top,
        z_bottom: z_lo,
        z_top: z_hi,
        thickness: plan.thickness,
        join_priority: plan.join_priority,
        slope: plan.slope.clone(),
        vertex_offsets: plan.vertex_offsets.clone(),
    })
}

/// Computes end cuts, strip extension, and primary joins from `WallPlan2D` + `WallJoins` only.
fn wall_join_cuts_2d(cx: &Cx, w: &WallIn) -> (Vec<Cut>, [f64; 2], [Option<Join>; 2]) {
    let db = cx.db;
    let joins = db.input::<WallJoinsOfInput>(&w.id).map(|j| (**j).clone()).unwrap_or_default();
    let mut partners: Vec<Arc<WallIn>> = Vec::new();
    let index_of = |id: EntityId, partners: &mut Vec<Arc<WallIn>>| -> Option<usize> {
        let p = db.get::<WallPlan2D>(&id).as_ref().clone()?.as_wall_in(0.0);
        if let Some(i) = partners.iter().position(|q| q.id == id) {
            return Some(i);
        }
        partners.push(Arc::new(p));
        Some(partners.len() - 1)
    };
    let mut ends: [EndJoins; 2] = [EndJoins::default(), EndJoins::default()];
    for k in 0..2 {
        let (t, l) = &joins.ends[k];
        ends[k].t = t.and_then(|id| index_of(id, &mut partners));
        ends[k].l = l.iter().filter_map(|&(id, ko)| index_of(id, &mut partners).map(|i| (i, ko))).collect();
    }
    for a in &joins.abutters {
        index_of(*a, &mut partners);
    }
    let tmax = partners.iter().map(|p| p.t).fold(w.t, f64::max);
    let mut cuts = Vec::new();
    let mut ext = [0.0, 0.0];
    let mut jout = [None, None];
    for k in 0..2 {
        if let Some((kind, oi)) = ends[k].primary() {
            cuts.extend(end_cuts(w, k, &ends[k], &partners));
            ext[k] = 4.0 * tmax + 1.0;
            let other = partners[oi].id;
            jout[k] = Some(if kind == 'L' { Join::L(other) } else { Join::T(other) });
        }
    }
    (cuts, ext, jout)
}

/// Body of [`crate::query::WallOuterLeaf2D`]: elevation-independent continuous outer-leaf layer
/// polygons in world XY coordinates from `WallPlan2D` + `WallJoins` with ZERO slab or `Elevation`
/// dependencies.
pub(crate) fn wall_outer_leaf_2d(cx: &Cx, id: EntityId) -> Option<Vec<WallOuterLeafLayer>> {
    let e = cx.get(id).filter(|e| e.kind == "Wall")?;
    let plan2d = cx.db.get::<WallPlan2D>(&id).as_ref().clone()?;
    let w = plan2d.as_wall_in(0.0);
    let mats = layer_materials(cx, &e, &w);
    let has_any = w.layers.iter().enumerate().any(|(i, &(lt, _))| {
        lt > 0.0 && (is_outer_leaf_default(w.layer_roles.get(i).and_then(|r| r.as_deref()), mats[i].0.join_priority) || mats[i].0.join_priority > 0.0)
    });
    if !has_any {
        return Some(Vec::new());
    }
    let (cuts, ext, _) = if w.arc.is_some() {
        (Vec::new(), [0.0, 0.0], [None, None])
    } else {
        wall_join_cuts_2d(cx, &w)
    };
    let mut layers = Vec::new();
    let mut top = w.t / 2.0;
    for (i, &(lt, _)) in w.layers.iter().enumerate() {
        let lo = top - lt;
        let hi = top;
        top = lo;
        if !(lt > 0.0) {
            continue;
        }
        let role = w.layer_roles.get(i).and_then(|r| r.as_deref());
        let jp = mats[i].0.join_priority;
        if !is_outer_leaf_default(role, jp) && !(jp > 0.0) {
            continue;
        }
        let world_poly: Vec<[f64; 2]> = if let Some(arc) = &w.arc {
            let mut ring_pts = Vec::with_capacity((arc.segs + 1) * 2);
            for k in 0..=arc.segs {
                let s = arc.arc_len * (k as f64 / arc.segs as f64);
                ring_pts.push(arc.eval_s_l(s, lo));
            }
            for k in (0..=arc.segs).rev() {
                let s = arc.arc_len * (k as f64 / arc.segs as f64);
                ring_pts.push(arc.eval_s_l(s, hi));
            }
            ring_pts
        } else {
            let local_poly = wall_plan(&w, lo, hi, ext, &cuts);
            if local_poly.len() < 3 {
                continue;
            }
            local_poly.into_iter().map(|[s, l]| w.place(s, l)).collect()
        };
        let Some(ccw) = poly2d::normalize_ccw(world_poly) else { continue };
        let bbox = poly2d::poly_bbox(&ccw);
        layers.push(WallOuterLeafLayer {
            index: i,
            role: role.map(str::to_string),
            join_priority: jp,
            poly_world: ccw,
            bbox,
        });
    }
    Some(layers)
}

/// Body of [`crate::query::WallOuterLeafFootprint`]: wraps [`WallOuterLeaf2D`] with vertical span.
pub(crate) fn wall_outer_leaf_footprint(cx: &Cx, id: EntityId) -> Option<WallOuterLeafData> {
    let w = cx.db.get::<crate::query::WallInput>(&id).as_ref().clone()?;
    let layers = cx.db.get::<WallOuterLeaf2D>(&id).as_ref().clone()?;
    Some(WallOuterLeafData {
        z_bottom: w.z0,
        z_top: w.z0 + w.max_h(),
        slant_angle: w.slant_angle,
        layers: layers.to_vec(),
    })
}

/// Merges sorted coordinates closer than `1e-7`, keeping the first of each run.
fn merge_levels_local(mut v: Vec<f64>) -> Vec<f64> {
    v.retain(|x| x.is_finite());
    v.sort_by(|a, b| a.total_cmp(b));
    let mut out: Vec<f64> = Vec::with_capacity(v.len());
    for x in v {
        if out.last().map_or(true, |&y| x - y > 1e-7) {
            out.push(x);
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WCell {
    Empty,
    Full,
    Rise,
    Fall,
}

/// Structured curvilinear `(s, l, z)` cell-complex wall builder supporting `arc_bulge`,
/// `slant_angle` (exact Cavalieri volume via horizontal shear), piecewise `top_profile`
/// (gable/stepped tops), multi-layer `WallType` palettes, and openings along arc length.
/// Guaranteed closed outward 2-manifold by face-cancellation construction.
fn build_general_wall_grid(
    w: &WallIn,
    slots: &[Slot],
    mats: &[(MaterialDef, Option<EntityId>)],
    only_layer: Option<usize>,
) -> (f64, Mesh, Vec<LayerGeom>, Vec<MaterialDef>) {
    let total_len = w.path_len();
    // Build ascending lateral layer bounds `l_bounds[0] = -t/2 .. l_bounds[L] = +t/2`.
    let mut l_bounds: Vec<f64> = Vec::new();
    let mut orig_layers: Vec<usize> = Vec::new();
    if let Some(i) = only_layer {
        let (lo, hi) = w.layer_bounds(i);
        if hi - lo > 1e-9 {
            l_bounds.push(lo);
            l_bounds.push(hi);
            orig_layers.push(i);
        }
    } else {
        let mut cursor = -0.5 * w.t;
        l_bounds.push(cursor);
        for i in (0..w.layers.len()).rev() {
            let lt = w.layers[i].0;
            if lt > 1e-9 {
                cursor += lt;
                l_bounds.push(cursor);
                orig_layers.push(i);
            }
        }
        if let Some(last) = l_bounds.last_mut() {
            *last = 0.5 * w.t;
        }
    }
    let n_l = orig_layers.len();
    if n_l == 0 || !(total_len > 1e-9) {
        return (0.0, Mesh::default(), Vec::new(), Vec::new());
    }

    let mut s_breaks = vec![0.0, total_len];
    if let Some(arc) = &w.arc {
        for k in 1..arc.segs {
            s_breaks.push(total_len * (k as f64 / arc.segs as f64));
        }
    }
    if let Some(tp) = &w.top_profile {
        for seg in &tp.segments {
            s_breaks.push(seg.t0 * total_len);
            s_breaks.push(seg.t1 * total_len);
        }
    }
    for sl in slots {
        s_breaks.push(sl.s0.clamp(0.0, total_len));
        s_breaks.push(sl.s1.clamp(0.0, total_len));
    }
    let mut s_vals = merge_levels_local(s_breaks);
    if s_vals.len() < 2 {
        return (0.0, Mesh::default(), Vec::new(), Vec::new());
    }

    let mut z_breaks = vec![0.0];
    if let Some(tp) = &w.top_profile {
        for seg in &tp.segments {
            z_breaks.push(seg.h0.max(0.0));
            z_breaks.push(seg.h1.max(0.0));
        }
        for sl in slots {
            let ta = (sl.s0 / total_len).clamp(0.0, 1.0);
            let tb = (sl.s1 / total_len).clamp(0.0, 1.0);
            z_breaks.push(tp.eval_h_left(ta).max(0.0));
            z_breaks.push(tp.eval_h_right(ta).max(0.0));
            z_breaks.push(tp.eval_h_left(tb).max(0.0));
            z_breaks.push(tp.eval_h_right(tb).max(0.0));
        }
    } else {
        z_breaks.push(w.h);
    }
    for sl in slots {
        z_breaks.push((sl.z0 - w.z0).max(0.0));
        z_breaks.push((sl.z1 - w.z0).max(0.0));
    }
    let zs = merge_levels_local(z_breaks);
    if zs.len() < 2 {
        return (0.0, Mesh::default(), Vec::new(), Vec::new());
    }

    if let Some(tp) = &w.top_profile {
        let mut extra_s = Vec::new();
        for seg in &tp.segments {
            if (seg.h1 - seg.h0).abs() > 1e-7 {
                let hlo = seg.h0.min(seg.h1);
                let hhi = seg.h0.max(seg.h1);
                for &zv in &zs {
                    if zv > hlo + 1e-7 && zv < hhi - 1e-7 {
                        let f = (zv - seg.h0) / (seg.h1 - seg.h0);
                        extra_s.push((seg.t0 + f * (seg.t1 - seg.t0)) * total_len);
                    }
                }
            }
        }
        s_vals.extend(extra_s);
        s_vals = merge_levels_local(s_vals);
    }

    let n_s = s_vals.len() - 1;
    let n_z = zs.len() - 1;
    let snap_z = |h: f64| -> usize {
        zs.iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| (**a - h).abs().total_cmp(&(**b - h).abs()))
            .map_or(0, |(i, _)| i)
    };

    // Classify every `(j, k)` cell (`Empty`, `Full`, `Rise`, `Fall`).
    let mut cells = vec![vec![WCell::Empty; n_z]; n_s];
    for j in 0..n_s {
        let (s0, s1) = (s_vals[j], s_vals[j + 1]);
        let sm = 0.5 * (s0 + s1);
        let (kl, kr) = if let Some(tp) = &w.top_profile {
            let (hl, hr) = tp.segment_heights((s0 / total_len).clamp(0.0, 1.0), (s1 / total_len).clamp(0.0, 1.0));
            (snap_z(hl), snap_z(hr))
        } else {
            (n_z, n_z)
        };
        for k in 0..n_z {
            let zm = 0.5 * (zs[k] + zs[k + 1]);
            let in_slot = slots
                .iter()
                .any(|sl| sl.s0 <= sm && sm <= sl.s1 && (sl.z0 - w.z0) <= zm && zm <= (sl.z1 - w.z0));
            if in_slot {
                continue;
            }
            if kl.min(kr) >= k + 1 {
                cells[j][k] = WCell::Full;
            } else if kl == k && kr >= k + 1 {
                cells[j][k] = WCell::Rise;
            } else if kr == k && kl >= k + 1 {
                cells[j][k] = WCell::Fall;
            }
        }
    }

    // Intern grid vertices lazily so unused opening/empty vertices are never emitted.
    let stride_l = n_z + 1;
    let stride_s = (n_l + 1) * stride_l;
    let mut vids = vec![u32::MAX; (n_s + 1) * stride_s];
    let mut positions: Vec<Point3> = Vec::new();
    let mut vid = |i: usize, li: usize, k: usize| -> u32 {
        let slot = i * stride_s + li * stride_l + k;
        if vids[slot] == u32::MAX {
            let dz = zs[k];
            let p = w.place_slanted(s_vals[i], l_bounds[li], dz);
            positions.push(Point3::new(p[0], p[1], w.z0 + dz));
            vids[slot] = (positions.len() - 1) as u32;
        }
        vids[slot]
    };

    let mut pal: Vec<MaterialDef> = Vec::new();
    let mut layer_mat: Vec<u32> = Vec::with_capacity(mats.len());
    for (def, _) in mats {
        let k = pal.iter().position(|d| d == def).unwrap_or_else(|| {
            pal.push(def.clone());
            pal.len() - 1
        });
        layer_mat.push(k as u32);
    }

    let mut triangles: Vec<[u32; 3]> = Vec::new();
    let mut tri_meta: Vec<(PartRole, u32)> = Vec::new();
    let mut push_tri = |tri: [u32; 3], li: usize| {
        if tri[0] != tri[1] && tri[1] != tri[2] && tri[0] != tri[2] {
            let orig_i = orig_layers[li];
            triangles.push(tri);
            tri_meta.push((PartRole::WallLayer(orig_i), layer_mat[orig_i]));
        }
    };

    let covers_left = |c: WCell| matches!(c, WCell::Full | WCell::Fall);
    let covers_right = |c: WCell| matches!(c, WCell::Full | WCell::Rise);

    for j in 0..n_s {
        for k in 0..n_z {
            let c = cells[j][k];
            if c == WCell::Empty {
                continue;
            }
            let below_full = k > 0 && cells[j][k - 1] == WCell::Full;
            let above_nonempty = k + 1 < n_z && cells[j][k + 1] != WCell::Empty;
            let left_cov = j > 0 && covers_right(cells[j - 1][k]);
            let right_cov = j + 1 < n_s && covers_left(cells[j + 1][k]);

            for li in 0..n_l {
                let v00 = vid(j, li, k);
                let v10 = vid(j + 1, li, k);
                let v11 = vid(j + 1, li + 1, k);
                let v01 = vid(j, li + 1, k);
                let v00t = vid(j, li, k + 1);
                let v10t = vid(j + 1, li, k + 1);
                let v11t = vid(j + 1, li + 1, k + 1);
                let v01t = vid(j, li + 1, k + 1);

                // Bottom face (-z)
                if !below_full {
                    push_tri([v00, v01, v11], li);
                    push_tri([v00, v11, v10], li);
                }
                // Top face (+z flat or sloped)
                match c {
                    WCell::Full => {
                        if !above_nonempty {
                            push_tri([v00t, v10t, v11t], li);
                            push_tri([v00t, v11t, v01t], li);
                        }
                    }
                    WCell::Rise => {
                        push_tri([v00, v10t, v11t], li);
                        push_tri([v00, v11t, v01], li);
                    }
                    WCell::Fall => {
                        push_tri([v00t, v10, v11], li);
                        push_tri([v00t, v11, v01t], li);
                    }
                    WCell::Empty => {}
                }
                // Front face (-l) only on outer right face of wall.
                if li == 0 {
                    match c {
                        WCell::Full => {
                            push_tri([v00, v10, v10t], li);
                            push_tri([v00, v10t, v00t], li);
                        }
                        WCell::Rise => push_tri([v00, v10, v10t], li),
                        WCell::Fall => push_tri([v00, v10, v00t], li),
                        WCell::Empty => {}
                    }
                }
                // Back face (+l) only on outer left face of wall.
                if li + 1 == n_l {
                    match c {
                        WCell::Full => {
                            push_tri([v11, v01, v01t], li);
                            push_tri([v11, v01t, v11t], li);
                        }
                        WCell::Rise => push_tri([v11, v01, v11t], li),
                        WCell::Fall => push_tri([v11, v01, v01t], li),
                        WCell::Empty => {}
                    }
                }
                // Left end face (-s)
                if covers_left(c) && !left_cov {
                    push_tri([v01, v00, v00t], li);
                    push_tri([v01, v00t, v01t], li);
                }
                // Right end face (+s)
                if covers_right(c) && !right_cov {
                    push_tri([v10, v11, v11t], li);
                    push_tri([v10, v11t, v10t], li);
                }
            }
        }
    }

    let mut mesh = Mesh::new(positions, triangles);
    if !mesh.triangles.is_empty() {
        if mesh.volume() < 0.0 {
            for tr in &mut mesh.triangles {
                tr.swap(1, 2);
            }
        }
        mesh.assign_parts(|ti| tri_meta[ti]);
    }
    let vol = mesh.volume().max(0.0);

    let mut layer_geoms = Vec::with_capacity(w.layers.len());
    if only_layer.is_none() {
        if w.layers.len() == 1 {
            let (def, material_id) = &mats[0];
            let name = if material_id.is_some() { def.name.clone() } else { String::new() };
            layer_geoms.push(LayerGeom { material: name, material_id: *material_id, thickness: w.layers[0].0, volume: vol });
        } else {
            for (i, &(lt, _)) in w.layers.iter().enumerate() {
                let lv = if lt > 1e-9 {
                    let (v_i, _, _, _) = build_general_wall_grid(w, slots, mats, Some(i));
                    v_i
                } else {
                    0.0
                };
                let (def, material_id) = &mats[i];
                let name = if material_id.is_some() { def.name.clone() } else { String::new() };
                layer_geoms.push(LayerGeom { material: name, material_id: *material_id, thickness: lt, volume: lv });
            }
        }
    }
    (vol, mesh, layer_geoms, pal)
}

/// Body of [`crate::query::WallBaseSolid`]: builds a wall's solid at `z0 = 0.0` (with exact
/// `(a, b)` Z expressions per vertex) so pure `Level.elevation` edits never re-run `cut_prism`,
/// half-plane clips, layer volumes, or material resolution.
pub(crate) fn wall_base_solid(cx: &Cx, id: EntityId) -> Option<WallBaseSolidData> {
    let e = cx.get(id).filter(|e| e.kind == "Wall")?;
    let plan2d = cx.db.get::<WallPlan2D>(&id).as_ref().clone()?;
    let w = plan2d.as_wall_in(0.0);
    let mats = layer_materials(cx, &e, &w);
    if w.is_general() {
        let mut slots: Vec<Slot> = Vec::new();
        let mut exceeding_openings: Vec<(String, f64, f64)> = Vec::new();
        let mut z_candidates: Vec<(f64, f64, f64)> = vec![(0.0, 0.0, 0.0), (w.h, 0.0, w.h)];
        let total_len = w.path_len();
        if let Some(ops) = cx.db.input::<OpeningsOfInput>(&id) {
            for op_id in ops.iter() {
                let Some(p) = cx.db.get::<OpeningParams>(op_id).as_ref().clone() else { continue };
                slots.push(p.slot(&w));
                z_candidates.push((p.sill, p.sill, 0.0));
                z_candidates.push((p.sill + p.height, p.sill, p.height));
                let top_lim = if let Some(tp) = &w.top_profile {
                    let ta = (p.offset / total_len).clamp(0.0, 1.0);
                    let tb = ((p.offset + p.width) / total_len).clamp(0.0, 1.0);
                    tp.min_height_on(ta, tb)
                } else {
                    w.h
                };
                if p.sill + p.height > top_lim + 1e-6 {
                    let op_name = cx.get(*op_id).map(|oe| entity_name(&oe)).unwrap_or_else(|| op_id.to_string());
                    exceeding_openings.push((op_name, p.sill, p.height));
                }
            }
        }
        let (volume, mesh, layers, palette) = build_general_wall_grid(&w, &slots, &mats, None);
        let z_expr: Vec<(f64, f64)> = mesh
            .positions
            .iter()
            .map(|p| {
                z_candidates
                    .iter()
                    .find(|&&(val, _, _)| p.z == val)
                    .map(|&(_, a, b)| (a, b))
                    .unwrap_or((p.z, 0.0))
            })
            .collect();
        return Some(WallBaseSolidData {
            id: w.id,
            name: w.name.clone(),
            volume,
            thickness: w.t,
            side_area: volume / w.t,
            u_value: wall_u_value(&w, &mats),
            layers,
            joins: [None, None],
            palette,
            mesh,
            z_expr,
            exceeding_openings,
            wall_height: w.max_h(),
        });
    }
    let (cuts, ext, joins) = wall_join_cuts_2d(cx, &w);
    let mut slots: Vec<Slot> = Vec::new();
    let mut z_candidates: Vec<(f64, f64, f64)> = vec![(0.0, 0.0, 0.0), (w.h, 0.0, w.h)];
    let mut exceeding_openings: Vec<(String, f64, f64)> = Vec::new();
    if let Some(ops) = cx.db.input::<OpeningsOfInput>(&id) {
        for op_id in ops.iter() {
            let Some(p) = cx.db.get::<OpeningParams>(op_id).as_ref().clone() else { continue };
            slots.push(p.slot(&w));
            z_candidates.push((p.sill, p.sill, 0.0));
            z_candidates.push((p.sill + p.height, p.sill, p.height));
            if p.sill + p.height > w.h + 1e-6 {
                let op_name = cx.get(*op_id).map(|oe| entity_name(&oe)).unwrap_or_else(|| op_id.to_string());
                exceeding_openings.push((op_name, p.sill, p.height));
            }
        }
    }
    let layer_extent = |i: usize| -> (f64, f64) {
        let mut top = w.t / 2.0;
        for l in &w.layers[..i] {
            top -= l.0;
        }
        (top - w.layers[i].0, top)
    };
    let plan = wall_plan(&w, -w.t / 2.0, w.t / 2.0, ext, &cuts);
    let (volume, mut local) = cut_prism(&plan, 0.0, w.h, &slots, true);
    let u_value = wall_u_value(&w, &mats);
    let mut layers = Vec::with_capacity(w.layers.len());
    let palette: Vec<MaterialDef>;
    if w.layers.len() == 1 {
        let (def, material_id) = mats.into_iter().next().unwrap();
        let name = if material_id.is_some() { def.name.clone() } else { String::new() };
        layers.push(LayerGeom { material: name, material_id, thickness: w.layers[0].0, volume });
        local.set_single_part(PartRole::WallLayer(0), 0);
        palette = vec![def];
    } else {
        for (i, &(lt, _)) in w.layers.iter().enumerate() {
            let (lo, hi) = layer_extent(i);
            let (v, _) = cut_prism(&wall_plan(&w, lo, hi, ext, &cuts), 0.0, w.h, &slots, false);
            let (def, material_id) = &mats[i];
            let name = if material_id.is_some() { def.name.clone() } else { String::new() };
            layers.push(LayerGeom { material: name, material_id: *material_id, thickness: lt, volume: v });
        }
        let extents: Vec<(f64, f64)> = (0..w.layers.len()).map(layer_extent).collect();
        let layer_of = |l: f64| -> usize {
            extents.iter().position(|&(lo, hi)| hi > lo && l >= lo && l <= hi).unwrap_or_else(|| {
                if l > 0.0 {
                    extents.iter().position(|&(lo, hi)| hi > lo).unwrap_or(0)
                } else {
                    extents.iter().rposition(|&(lo, hi)| hi > lo).unwrap_or(0)
                }
            })
        };
        let tri_layer: Vec<usize> = local
            .triangles
            .iter()
            .map(|t| layer_of(t.iter().map(|&i| local.positions[i as usize].y).sum::<f64>() / 3.0))
            .collect();
        let mut pal: Vec<MaterialDef> = Vec::new();
        let mut layer_mat: Vec<u32> = Vec::with_capacity(mats.len());
        for (def, _) in &mats {
            let k = pal.iter().position(|d| d == def).unwrap_or_else(|| {
                pal.push(def.clone());
                pal.len() - 1
            });
            layer_mat.push(k as u32);
        }
        local.assign_parts(|i| (PartRole::WallLayer(tri_layer[i]), layer_mat[tri_layer[i]]));
        palette = pal;
    }
    let z_expr: Vec<(f64, f64)> = local
        .positions
        .iter()
        .map(|p| {
            z_candidates
                .iter()
                .find(|&&(val, _, _)| p.z == val)
                .map(|&(_, a, b)| (a, b))
                .unwrap_or((p.z, 0.0))
        })
        .collect();
    let mesh = place_wall_mesh(&w, local);
    Some(WallBaseSolidData {
        id: w.id,
        name: w.name,
        volume,
        thickness: w.t,
        side_area: volume / w.t,
        u_value,
        layers,
        joins,
        palette,
        mesh,
        z_expr,
        exceeding_openings,
        wall_height: w.h,
    })
}

/// Builds per-layer slab trim zones for wall `f` from `IntersectingSlabsInput` + `SlabRawFootprint`.
fn wall_layer_trim_spec(cx: &Cx, f: &WallFrame, mats: &[(MaterialDef, Option<EntityId>)]) -> Option<LayerTrimSpec> {
    let slabs = cx.db.input::<IntersectingSlabsInput>(&f.w.id)?;
    if slabs.is_empty() {
        return None;
    }
    let layer_extents: Vec<(f64, f64)> = (0..f.w.layers.len()).map(|i| f.layer_extent(i)).collect();
    let mut trims: Vec<Vec<SlabTrimZone>> = vec![Vec::new(); f.w.layers.len()];
    let w = &f.w;
    let to_local = |pt: [f64; 2]| -> [f64; 2] {
        let d = sub(pt, w.a);
        [dot(d, w.u), dot(d, w.left)]
    };
    let mut any = false;
    for &sid in slabs.iter() {
        let Some(sr) = cx.db.get::<SlabRawFootprint>(&sid).as_ref().clone() else { continue };
        if !(sr.z_bottom < w.z0 + w.h - JOIN_TOL && sr.z_top > w.z0 + JOIN_TOL) {
            continue;
        }
        // Convert slab raw regions (outer minus SlabOpenings) into wall-local (s, l).
        let local_regions: Vec<(Vec<[f64; 2]>, Vec<Vec<[f64; 2]>>)> = sr
            .regions
            .iter()
            .map(|r| {
                (
                    r.outer.iter().map(|&p| to_local(p)).collect(),
                    r.holes.iter().map(|h| h.iter().map(|&p| to_local(p)).collect()).collect(),
                )
            })
            .collect();
        if local_regions.is_empty() {
            continue;
        }
        for i in 0..w.layers.len() {
            if !(w.layers[i].0 > 0.0) {
                continue;
            }
            let role = w.layer_roles.get(i).and_then(|r| r.as_deref());
            if !slab_trims_layer(role, mats[i].0.join_priority, sr.join_priority) {
                continue;
            }
            for (outer, holes) in &local_regions {
                trims[i].push(SlabTrimZone {
                    outer: outer.clone(),
                    holes: holes.clone(),
                    z0: sr.z_bottom,
                    z1: sr.z_top,
                });
                any = true;
            }
        }
    }
    any.then_some(LayerTrimSpec { layer_extents, trims })
}

/// The wall's solid and quantities: its plan strip clipped by the end cuts of its joins, extruded
/// (and clipped to any attached roof underside envelope and priority-trimmed slabs), minus its
/// openings — one combined outer-skin mesh whose triangles carry the material of the layer they
/// lie in (parts [`PartRole::WallLayer`]). Per-layer solids are built lazily by
/// [`crate::query::WallLayers`].
fn wall(cx: &Cx, e: &Entity) -> Option<Built> {
    let w = cx.db.get::<crate::query::WallInput>(&e.id).as_ref().clone()?;
    if w.is_general() {
        let base = cx.db.get::<WallBaseSolid>(&e.id).as_ref().clone()?;
        let mut mesh = base.mesh.clone();
        for (p, &(a, b)) in mesh.positions.iter_mut().zip(&base.z_expr) {
            p.z = (w.z0 + a) + b;
        }
        let geom = WallGeom {
            id: base.id,
            name: base.name.clone(),
            volume: base.volume,
            thickness: base.thickness,
            side_area: base.side_area,
            u_value: base.u_value,
            layers: base.layers.clone(),
            joins: base.joins,
        };
        let mut built = Built::with_materials(e, Quantities::Wall(geom), mesh, base.palette.clone());
        for (op_name, sill, height) in &base.exceeding_openings {
            built.diagnostics.push(ModelDiagnostic {
                entity: op_name.clone(),
                code: "geom.opening_exceeds_wall".to_string(),
                prop: Some("height".to_string()),
                message: format!(
                    "diagnostic: Opening `{}` on Wall `{}` exceeds wall top/profile (opening top {:.3} m)",
                    op_name, base.name, (w.z0 + sill) + height
                ),
            });
        }
        return Some(built);
    }
    let roofs = crate::roof_stair::wall_roof_clips(cx, e, &w);
    let has_slabs = cx.db.input::<IntersectingSlabsInput>(&e.id).is_some_and(|s| !s.is_empty());
    // Fast path for rigid Z shifts: when no roofs or overlapping slabs affect this wall, reuse the
    // elevation-independent `WallBaseSolid` and evaluate exact per-vertex Z expressions.
    if roofs.is_empty() && !has_slabs {
        // Record direct partner plan dependencies so `RecomputeStats::solids` reports joined walls
        // consistently with the full path (zero extra geometry work on rigid Z shifts).
        if let Some(joins) = cx.db.input::<WallJoinsOfInput>(&e.id) {
            for (t, l) in &joins.ends {
                if let Some(tid) = t {
                    let _ = cx.db.get::<WallPlan2D>(tid);
                }
                for (lid, _) in l {
                    let _ = cx.db.get::<WallPlan2D>(lid);
                }
            }
            for aid in &joins.abutters {
                let _ = cx.db.get::<WallPlan2D>(aid);
            }
        }
        let base = cx.db.get::<WallBaseSolid>(&e.id).as_ref().clone()?;
        let mut mesh = base.mesh.clone();
        for (p, &(a, b)) in mesh.positions.iter_mut().zip(&base.z_expr) {
            p.z = (w.z0 + a) + b;
        }
        let geom = WallGeom {
            id: base.id,
            name: base.name.clone(),
            volume: base.volume,
            thickness: base.thickness,
            side_area: base.side_area,
            u_value: base.u_value,
            layers: base.layers.clone(),
            joins: base.joins,
        };
        let mut built = Built::with_materials(e, Quantities::Wall(geom), mesh, base.palette.clone());
        for (op_name, sill, height) in &base.exceeding_openings {
            built.diagnostics.push(ModelDiagnostic {
                entity: op_name.clone(),
                code: "geom.opening_exceeds_wall".to_string(),
                prop: Some("height".to_string()),
                message: format!(
                    "diagnostic: Opening `{}` on Wall `{}` exceeds wall top (opening top {:.3} m exceeds wall top {:.3} m)",
                    op_name, base.name, (w.z0 + sill) + height, w.z0 + base.wall_height
                ),
            });
        }
        return Some(built);
    }

    let f = wall_frame(cx, e)?;
    let w = &f.w;
    let plan = f.plan(-w.t / 2.0, w.t / 2.0);
    let mats = layer_materials(cx, e, w);
    let trim_spec = wall_layer_trim_spec(cx, &f, &mats);
    let (volume, mut local) = cut_prism_clipped_trimmed(&plan, w.z0, w.h, &f.slots, &f.roofs, trim_spec.as_ref(), true);
    let u_value = wall_u_value(w, &mats);
    let mut layers = Vec::with_capacity(w.layers.len());
    let palette: Vec<MaterialDef>;
    if w.layers.len() == 1 {
        let (def, material_id) = mats.into_iter().next().unwrap();
        let name = if material_id.is_some() { def.name.clone() } else { String::new() };
        layers.push(LayerGeom { material: name, material_id, thickness: w.layers[0].0, volume });
        local.set_single_part(PartRole::WallLayer(0), 0);
        palette = vec![def];
    } else {
        for (i, &(lt, _)) in w.layers.iter().enumerate() {
            let (lo, hi) = f.layer_extent(i);
            let single_trim = trim_spec.as_ref().and_then(|ts| {
                if ts.trims[i].is_empty() {
                    None
                } else {
                    Some(LayerTrimSpec {
                        layer_extents: vec![(lo, hi)],
                        trims: vec![ts.trims[i].clone()],
                    })
                }
            });
            let (v, _) = cut_prism_clipped_trimmed(&f.plan(lo, hi), w.z0, w.h, &f.slots, &f.roofs, single_trim.as_ref(), false);
            let (def, material_id) = &mats[i];
            let name = if material_id.is_some() { def.name.clone() } else { String::new() };
            layers.push(LayerGeom { material: name, material_id: *material_id, thickness: lt, volume: v });
        }
        // Skin triangles by the layer their centroid lies in (local l; layer 0 at +t/2).
        let extents: Vec<(f64, f64)> = (0..w.layers.len()).map(|i| f.layer_extent(i)).collect();
        let layer_of = |l: f64| -> usize {
            extents.iter().position(|&(lo, hi)| hi > lo && l >= lo && l <= hi).unwrap_or_else(|| {
                if l > 0.0 {
                    extents.iter().position(|&(lo, hi)| hi > lo).unwrap_or(0)
                } else {
                    extents.iter().rposition(|&(lo, hi)| hi > lo).unwrap_or(0)
                }
            })
        };
        let tri_layer: Vec<usize> = local
            .triangles
            .iter()
            .map(|t| layer_of(t.iter().map(|&i| local.positions[i as usize].y).sum::<f64>() / 3.0))
            .collect();
        let mut pal: Vec<MaterialDef> = Vec::new();
        let mut layer_mat: Vec<u32> = Vec::with_capacity(mats.len());
        for (def, _) in &mats {
            let k = pal.iter().position(|d| d == def).unwrap_or_else(|| {
                pal.push(def.clone());
                pal.len() - 1
            });
            layer_mat.push(k as u32);
        }
        local.assign_parts(|i| (PartRole::WallLayer(tri_layer[i]), layer_mat[tri_layer[i]]));
        palette = pal;
    }
    let geom = WallGeom {
        id: w.id,
        name: w.name.clone(),
        volume,
        thickness: w.t,
        side_area: volume / w.t,
        u_value,
        layers,
        joins: f.joins,
    };
    let mut built = Built::with_materials(e, Quantities::Wall(geom), place_wall_mesh(w, local), palette);
    built.diagnostics = f.diagnostics;
    Some(built)
}

/// One wall layer's own solid (an entry of [`crate::query::WallLayers`]).
#[derive(Debug, Clone, PartialEq)]
pub struct LayerSolid {
    /// The layer index (WallType order, left first).
    pub index: usize,
    /// The resolved material.
    pub material: MaterialDef,
    /// The referenced `Material` entity (`layer_material[index]`), when it is a live one.
    pub material_id: Option<EntityId>,
    pub thickness: f64,
    /// Exact volume after end cuts, openings, roof clips, and slab trimming.
    pub volume: f64,
    /// Closed outward-oriented mesh (single part [`PartRole::WallLayer`]`(index)`, material id 0),
    /// empty for a zero-thickness layer.
    pub mesh: Mesh,
}

/// The per-layer solids of Wall `id`: exact mitred prisms per layer minus the opening boxes (and
/// clipped to any attached roof envelope and priority-trimmed slabs), each a closed 2-manifold;
/// their volumes sum to the wall volume.
pub(crate) fn wall_layers(cx: &Cx, id: EntityId) -> Option<Vec<LayerSolid>> {
    let e = cx.get(id).filter(|e| e.kind == "Wall")?;
    let w = cx.db.get::<crate::query::WallInput>(&id).as_ref().clone()?;
    if w.is_general() {
        let mats = layer_materials(cx, &e, &w);
        let mut slots = Vec::new();
        if let Some(ops) = cx.db.input::<OpeningsOfInput>(&id) {
            for op_id in ops.iter() {
                if let Some(p) = cx.db.get::<OpeningParams>(op_id).as_ref().clone() {
                    slots.push(p.slot(&w));
                }
            }
        }
        let mut out = Vec::with_capacity(w.layers.len());
        for (i, &(lt, _)) in w.layers.iter().enumerate() {
            let (volume, mut mesh, _, _) = build_general_wall_grid(&w, &slots, &mats, Some(i));
            mesh.set_single_part(PartRole::WallLayer(i), 0);
            let (material, material_id) = mats[i].clone();
            out.push(LayerSolid { index: i, material, material_id, thickness: lt, volume, mesh });
        }
        return Some(out);
    }
    let f = wall_frame(cx, &e)?;
    let mats = layer_materials(cx, &e, &f.w);
    let trim_spec = wall_layer_trim_spec(cx, &f, &mats);
    let mut out = Vec::with_capacity(f.w.layers.len());
    for (i, &(lt, _)) in f.w.layers.iter().enumerate() {
        let (lo, hi) = f.layer_extent(i);
        let single_trim = trim_spec.as_ref().and_then(|ts| {
            if ts.trims[i].is_empty() {
                None
            } else {
                Some(LayerTrimSpec {
                    layer_extents: vec![(lo, hi)],
                    trims: vec![ts.trims[i].clone()],
                })
            }
        });
        let (volume, local) = cut_prism_clipped_trimmed(&f.plan(lo, hi), f.w.z0, f.w.h, &f.slots, &f.roofs, single_trim.as_ref(), true);
        let mut mesh = place_wall_mesh(&f.w, local);
        mesh.set_single_part(PartRole::WallLayer(i), 0);
        let (material, material_id) = mats[i].clone();
        out.push(LayerSolid { index: i, material, material_id, thickness: lt, volume, mesh });
    }
    Some(out)
}

// ------------------------------------------------------------------ columns and beams

pub(crate) fn column(cx: &Cx, e: &Entity) -> Option<Mesh> {
    let (x, y) = (num(cx, e, "x")?, num(cx, e, "y")?);
    let (zb, zt) = (elevation(cx, e, "base")?, elevation(cx, e, "top")?);
    let (b, h) = (num(cx, e, "section_b")?, num(cx, e, "section_h")?);
    if !(b > 0.0) || !(h > 0.0) || !(zt > zb) {
        return None;
    }
    let poly = [[x - b / 2.0, y - h / 2.0], [x + b / 2.0, y - h / 2.0], [x + b / 2.0, y + h / 2.0], [x - b / 2.0, y + h / 2.0]];
    let (_, m) = cut_prism(&poly, zb, zt - zb, &[], true);
    Some(m).filter(|m| !m.triangles.is_empty())
}

fn beam(cx: &Cx, e: &Entity) -> Option<Mesh> {
    let (x1, y1, x2, y2) = (num(cx, e, "x1")?, num(cx, e, "y1")?, num(cx, e, "x2")?, num(cx, e, "y2")?);
    let top = elevation(cx, e, "level")? - num_or(cx, e, "z_offset", 0.0)?;
    let (b, h) = (num(cx, e, "section_b")?, num(cx, e, "section_h")?);
    let (a, c) = ([x1, y1], [x2, y2]);
    let len = dot(sub(c, a), sub(c, a)).sqrt();
    if !(len > 1e-9) || !(b > 0.0) || !(h > 0.0) {
        return None;
    }
    let lf = scale(perp(scale(sub(c, a), 1.0 / len)), b / 2.0);
    let poly = [sub(a, lf), sub(c, lf), add(c, lf), add(a, lf)];
    let (_, m) = cut_prism(&poly, top - h, h, &[], true);
    Some(m).filter(|m| !m.triangles.is_empty())
}

// ------------------------------------------------------------------ slabs

/// Body of [`crate::query::SlabWallCutters`]: returns only the 2D outer-leaf polygons that
/// currently subtract from `Slab` `id`, enabling early cutoff on pure Z shifts.
/// When a continuous outer leaf belongs to a slanted wall, expands the cutter along the slab's
/// vertical overlap band so zero exterior slab slivers poke past the outer masonry.
pub(crate) fn slab_wall_cutters(cx: &Cx, id: EntityId) -> Vec<Vec<[f64; 2]>> {
    let Some(raw) = cx.db.get::<SlabRawFootprint>(&id).as_ref().clone() else {
        return Vec::new();
    };
    let mut wall_cutters: Vec<Vec<[f64; 2]>> = Vec::new();
    if let Some(walls) = cx.db.input::<IntersectingWallsInput>(&id) {
        for &wid in walls.iter() {
            let Some(wf) = cx.db.get::<WallOuterLeafFootprint>(&wid).as_ref().clone() else { continue };
            if wf.layers.is_empty() || !(wf.z_bottom < raw.z_top - JOIN_TOL && wf.z_top > raw.z_bottom + JOIN_TOL) {
                continue;
            }
            for layer in &wf.layers {
                if !slab_subtracts_layer(layer.role.as_deref(), layer.join_priority, raw.join_priority) {
                    continue;
                }
                if poly2d::bbox_overlaps(layer.bbox, raw.bbox, 1e-6) {
                    wall_cutters.push(layer.poly_world.clone());
                }
            }
        }
    }
    wall_cutters
}

/// Removes exact collinear points and 180-degree hairpin spike vertices (e.g. a 1-ULP edge
/// mismatch on a rotated exterior wall leaving a zero-area needle poking out to the cladding face).
fn strip_collinear_and_hairpins(mut ring: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    loop {
        let n = ring.len();
        if n <= 3 {
            return ring;
        }
        let drop_idx = (0..n).find(|&i| {
            let a = ring[(i + n - 1) % n];
            let b = ring[i];
            let c = ring[(i + 1) % n];
            let (ux, uy) = (b[0] - a[0], b[1] - a[1]);
            let (vx, vy) = (c[0] - b[0], c[1] - b[1]);
            let lu = ux.hypot(uy);
            let lv = vx.hypot(vy);
            if lu <= 1e-12 || lv <= 1e-12 {
                return true;
            }
            let cross = (ux * vy - uy * vx).abs();
            let dot = ux * vx + uy * vy;
            // True collinear point (dot > 0) or 180-deg hairpin spike (dot < 0) with zero area.
            cross <= 1e-9 * lu * lv && (dot >= 0.0 || 0.5 * cross <= 1e-9)
        });
        match drop_idx {
            Some(i) => {
                ring.remove(i);
            }
            None => return ring,
        }
    }
}

/// Drops razor-thin sliver regions and zero-area hairpin spikes left behind by outer-leaf
/// cladding subtraction.
fn filter_slivers(regions: Vec<Region2D>, has_wall_cutters: bool) -> Vec<Region2D> {
    regions
        .into_iter()
        .filter_map(|mut r| {
            if has_wall_cutters {
                r.outer = strip_collinear_and_hairpins(r.outer);
                r.holes = r
                    .holes
                    .into_iter()
                    .map(strip_collinear_and_hairpins)
                    .filter(|h| h.len() >= 3)
                    .collect();
            }
            if r.outer.len() < 3 {
                return None;
            }
            let area = poly2d::region_area(&r);
            if !(area > 1e-8 && area.is_finite()) {
                return None;
            }
            if has_wall_cutters {
                let n = r.outer.len();
                let perim: f64 = (0..n)
                    .map(|i| {
                        let (a, b) = (r.outer[i], r.outer[(i + 1) % n]);
                        (b[0] - a[0]).hypot(b[1] - a[1])
                    })
                    .sum();
                if perim > 1e-9 && (2.0 * area / perim) < 1e-4 {
                    return None;
                }
            }
            Some(r)
        })
        .collect()
}

/// Body of [`crate::query::SlabCutRegions`]: subtracts [`SlabWallCutters`] and Stratum 2
/// [`SlabAutoVoids2D`] from [`SlabPlan2D`] in 2D prior to extrusion.
pub(crate) fn slab_cut_regions(cx: &Cx, id: EntityId) -> Option<SlabCutRegionsData> {
    let plan = cx.db.get::<SlabPlan2D>(&id).as_ref().clone()?;
    let wall_cutters = cx.db.get::<SlabWallCutters>(&id);
    let auto_voids = cx.db.get::<SlabAutoVoids2D>(&id);
    let regions = if wall_cutters.is_empty() && auto_voids.is_empty() {
        plan.regions.clone()
    } else {
        let mut cutters: Vec<Vec<[f64; 2]>> =
            Vec::with_capacity(plan.holes.len() + wall_cutters.len() + auto_voids.len());
        cutters.extend(plan.holes.iter().cloned());
        cutters.extend(wall_cutters.iter().cloned());
        cutters.extend(auto_voids.iter().cloned());
        filter_slivers(poly2d::subtract_polygons(&plan.outer, &cutters), !wall_cutters.is_empty())
    };
    let area: f64 = regions.iter().map(poly2d::region_area).sum();
    Some(SlabCutRegionsData { regions, area })
}

/// Body of [`crate::query::SlabBaseMesh`]: triangulates [`SlabCutRegions`] at normalized `z ∈ [0, 1]`,
/// recording per-vertex `z_rel` offsets when planar `slope` or `vertex_z_offsets` are present.
pub(crate) fn slab_base_mesh(cx: &Cx, id: EntityId) -> Option<SlabBaseMeshData> {
    let plan = cx.db.get::<SlabPlan2D>(&id).as_ref().clone()?;
    let cut = cx.db.get::<SlabCutRegions>(&id).as_ref().clone()?;
    let has_rel = plan.slope.is_some() || plan.vertex_offsets.is_some();
    let mut mesh = Mesh::default();
    if has_rel && cut.regions.len() == 1 && cut.regions[0].holes.is_empty() && plan.vertex_offsets.is_some() {
        // Use the canonical triangulation of the outer ring so quad diagonal folds stay exact.
        let r = &cut.regions[0];
        let sub = extrude_with_holes_canonical(&r.outer, &[], 0.0, 1.0);
        mesh.append(&sub);
    } else {
        for r in &cut.regions {
            let sub = extrude_with_holes(&r.outer, &r.holes, 0.0, 1.0);
            mesh.append(&sub);
        }
    }
    let is_top: Vec<bool> = mesh.positions.iter().map(|p| p.z > 0.5).collect();
    let z_rel = has_rel.then(|| mesh.positions.iter().map(|p| plan.top_rel_at(p.x, p.y)).collect());
    Some(SlabBaseMeshData { area: cut.area, mesh, is_top, z_rel })
}

fn extrude_with_holes_canonical(outer: &[[f64; 2]], holes: &[Vec<[f64; 2]>], z0: f64, z1: f64) -> Mesh {
    if holes.is_empty() && outer.len() == 4 && is_convex_ccw_2d(outer) {
        let mut positions = Vec::with_capacity(8);
        for &p in outer {
            positions.push(Point3::new(p[0], p[1], z0));
        }
        for &p in outer {
            positions.push(Point3::new(p[0], p[1], z1));
        }
        let triangles = vec![
            [0, 2, 1], [0, 3, 2],
            [4, 5, 6], [4, 6, 7],
            [0, 1, 5], [0, 5, 4],
            [1, 2, 6], [1, 6, 5],
            [2, 3, 7], [2, 7, 6],
            [3, 0, 4], [3, 4, 7],
        ];
        return Mesh::new(positions, triangles);
    }
    extrude_with_holes(outer, holes, z0, z1)
}

fn slab(cx: &Cx, e: &Entity) -> Option<(SlabGeom, Mesh)> {
    let top = elevation(cx, e, "level")?;
    if !top.is_finite() {
        return None;
    }
    // Track intersecting walls so `RecomputeStats::solids` reports overlapping wall-slab pairs
    // even when `SlabWallCutters` / `SlabBaseMesh` cut off (zero boolean/triangulation recompute).
    if let Some(walls) = cx.db.input::<IntersectingWallsInput>(&e.id) {
        for &wid in walls.iter() {
            let _ = cx.db.get::<WallOuterLeafFootprint>(&wid);
        }
    }
    let plan = cx.db.get::<SlabPlan2D>(&e.id).as_ref().clone()?;
    let base = cx.db.get::<SlabBaseMesh>(&e.id).as_ref().clone()?;
    let mut mesh = base.mesh.clone();
    if let Some(z_rel) = &base.z_rel {
        for ((p, &is_top), &zr) in mesh.positions.iter_mut().zip(&base.is_top).zip(z_rel) {
            let zt = top + zr;
            p.z = if is_top { zt } else { zt - plan.thickness };
        }
    } else {
        let z_bottom = top - plan.thickness;
        for (p, &is_top) in mesh.positions.iter_mut().zip(&base.is_top) {
            p.z = if is_top { top } else { z_bottom };
        }
    }
    let volume = if base.z_rel.is_some() {
        mesh.volume().abs()
    } else {
        base.area * plan.thickness
    };
    let name = entity_name(e);
    Some((SlabGeom { id: e.id, name, volume, area: base.area }, mesh))
}

/// Extrusion between `z0 < z1` of a counter-clockwise outer ring with clockwise (or CCW) holes
/// lying strictly inside it and apart from each other.
fn extrude_with_holes(outer: &[[f64; 2]], holes: &[Vec<[f64; 2]>], z0: f64, z1: f64) -> Mesh {
    if holes.is_empty() && outer.len() == 4 {
        let convex = (0..4).all(|i| {
            let a = outer[i];
            let b = outer[(i + 1) % 4];
            let c = outer[(i + 2) % 4];
            (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]) > 0.0
        });
        if convex {
            let mut positions = Vec::with_capacity(8);
            for &p in outer {
                positions.push(Point3::new(p[0], p[1], z0));
            }
            for &p in outer {
                positions.push(Point3::new(p[0], p[1], z1));
            }
            let triangles = vec![
                [0, 2, 1], [0, 3, 2], // bottom -z
                [4, 5, 6], [4, 6, 7], // top +z
                [0, 1, 5], [0, 5, 4],
                [1, 2, 6], [1, 6, 5],
                [2, 3, 7], [2, 7, 6],
                [3, 0, 4], [3, 4, 7],
            ];
            return Mesh::new(positions, triangles);
        }
    }
    let norm_holes: Vec<Vec<[f64; 2]>> = holes
        .iter()
        .filter_map(|h| poly2d::normalize_ccw(h.clone()))
        .collect();
    let poly = Polygon::with_holes(
        outer.iter().map(|&q| p2(q)).collect(),
        norm_holes.iter().map(|h| h.iter().map(|&q| p2(q)).collect()).collect(),
    );
    let flat = poly.vertices();
    let n = flat.len() as u32;
    let mut mesh = Mesh::default();
    for &z in &[z0, z1] {
        mesh.positions.extend(flat.iter().map(|p| Point3::new(p.x, p.y, z)));
    }
    for t in poly.triangulate() {
        let [a, b, c] = t.map(|i| i as u32);
        mesh.triangles.push([a + n, b + n, c + n]); // top, +z
        mesh.triangles.push([a, c, b]); // bottom, −z
    }
    // Sides: material on the left of each ring as traversed (outer CCW, holes CW).
    let mut start = 0u32;
    let mut rings: Vec<(u32, usize, bool)> = vec![(0, outer.len(), false)];
    start += outer.len() as u32;
    for h in &norm_holes {
        rings.push((start, h.len(), true));
        start += h.len() as u32;
    }
    for (s, len, reverse) in rings {
        let mut idx: Vec<u32> = (s..s + len as u32).collect();
        if reverse {
            idx.reverse();
        }
        for i in 0..len {
            let (a, b) = (idx[i], idx[(i + 1) % len]);
            mesh.triangles.push([a, b, b + n]);
            mesh.triangles.push([a, b + n, a + n]);
        }
    }
    mesh
}
