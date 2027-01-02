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
        other => {
            let geom = cx.extension_geometry(other)?;
            crate::extension::extension_element(&e, &geom).map(|m| Built::new(&e, Quantities::None, m))
        }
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
        add(self.a, add(scale(self.u, s), scale(self.left, l)))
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
        }
    }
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
    let layers = thick.iter().enumerate().map(|(i, &lt)| (lt, mats.get(i).copied().flatten())).collect();
    let layer_roles = (0..thick.len()).map(|i| raw_roles.get(i).cloned().flatten()).collect();
    Some(WallPlan2DData { id: e.id, name: entity_name(e), a, b, len, u, left: perp(u), layers, layer_roles, t, h })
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
    // Pad XY by t (covers half-thickness plus generous mitre projection at L/T joins).
    let pad = t;
    Some(SpatialAabb {
        min: [plan.a[0].min(plan.b[0]) - pad, plan.a[1].min(plan.b[1]) - pad, plan.z0],
        max: [plan.a[0].max(plan.b[0]) + pad, plan.a[1].max(plan.b[1]) + pad, plan.z0 + plan.h],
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
    let outer = ring(e.props.get("boundary"))?;
    let bb = poly2d::poly_bbox(&outer);
    Some(SpatialAabb {
        min: [bb[0], bb[1], top - th],
        max: [bb[2], bb[3], top],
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

/// True iff `slab` (priority `slab_priority`) subtracts wall `layer` in 2D.
#[inline]
pub(crate) fn slab_subtracts_layer(role: Option<&str>, layer_priority: f64, slab_priority: f64) -> bool {
    is_outer_leaf_default(role, layer_priority) && (role.is_some() || layer_priority > slab_priority)
}

/// True iff `slab` (priority `slab_priority`) trims wall `layer` at the slab soffit (exact logical
/// negation of [`slab_subtracts_layer`], guaranteeing zero overlap and zero gap).
#[inline]
pub(crate) fn slab_trims_layer(role: Option<&str>, layer_priority: f64, slab_priority: f64) -> bool {
    !slab_subtracts_layer(role, layer_priority, slab_priority)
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
}

/// Output of the acyclic [`crate::query::SlabRawFootprint`] query (zero dependency on walls).
#[derive(Debug, Clone, PartialEq)]
pub struct SlabRawFootprintData {
    pub outer: Vec<[f64; 2]>,
    pub holes: Vec<Vec<[f64; 2]>>,
    pub regions: Vec<Region2D>,
    pub bbox: [f64; 4],
    pub z_bottom: f64,
    pub z_top: f64,
    pub thickness: f64,
    pub join_priority: f64,
}

/// Output of the elevation-independent [`crate::query::SlabCutRegions`] query.
#[derive(Debug, Clone, PartialEq)]
pub struct SlabCutRegionsData {
    pub regions: Vec<Region2D>,
    pub area: f64,
}

/// Output of the elevation-independent [`crate::query::SlabBaseMesh`] query.
/// Vertices carry `z = 0.0` for slab bottom and `z = 1.0` for slab top (stored in `is_top`).
#[derive(Debug, Clone, PartialEq)]
pub struct SlabBaseMeshData {
    pub area: f64,
    pub mesh: Mesh,
    pub is_top: Vec<bool>,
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
/// and join priority with ZERO wall or `Elevation` dependencies.
pub(crate) fn slab_plan_2d(cx: &Cx, id: EntityId) -> Option<SlabPlan2DData> {
    let e = cx.get(id).filter(|e| e.kind == "Slab")?;
    let th = num(cx, &e, "thickness")?;
    let outer = ring(e.props.get("boundary"))?;
    if !(th > 0.0 && th.is_finite()) {
        return None;
    }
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
    Some(SlabRawFootprintData {
        outer: plan.outer.clone(),
        holes: plan.holes.clone(),
        regions: plan.regions.clone(),
        bbox: plan.bbox,
        z_bottom: top - plan.thickness,
        z_top: top,
        thickness: plan.thickness,
        join_priority: plan.join_priority,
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
    let has_outer_leaf = w.layers.iter().enumerate().any(|(i, &(lt, _))| {
        lt > 0.0 && is_outer_leaf_default(w.layer_roles.get(i).and_then(|r| r.as_deref()), mats[i].0.join_priority)
    });
    if !has_outer_leaf {
        return Some(Vec::new());
    }
    let (cuts, ext, _) = wall_join_cuts_2d(cx, &w);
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
        if !is_outer_leaf_default(role, jp) {
            continue;
        }
        let local_poly = wall_plan(&w, lo, hi, ext, &cuts);
        if local_poly.len() < 3 {
            continue;
        }
        let world_poly: Vec<[f64; 2]> = local_poly.into_iter().map(|[s, l]| w.place(s, l)).collect();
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
        z_top: w.z0 + w.h,
        layers: layers.to_vec(),
    })
}

/// Body of [`crate::query::WallBaseSolid`]: builds a wall's solid at `z0 = 0.0` (with exact
/// `(a, b)` Z expressions per vertex) so pure `Level.elevation` edits never re-run `cut_prism`,
/// half-plane clips, layer volumes, or material resolution.
pub(crate) fn wall_base_solid(cx: &Cx, id: EntityId) -> Option<WallBaseSolidData> {
    let e = cx.get(id).filter(|e| e.kind == "Wall")?;
    let plan2d = cx.db.get::<WallPlan2D>(&id).as_ref().clone()?;
    let w = plan2d.as_wall_in(0.0);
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
    let mats = layer_materials(cx, &e, &w);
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
        poly2d::subtract_polygons(&plan.outer, &cutters)
    };
    let area: f64 = regions.iter().map(poly2d::region_area).sum();
    Some(SlabCutRegionsData { regions, area })
}

/// Body of [`crate::query::SlabBaseMesh`]: triangulates [`SlabCutRegions`] at normalized `z ∈ [0, 1]`.
pub(crate) fn slab_base_mesh(cx: &Cx, id: EntityId) -> Option<SlabBaseMeshData> {
    let cut = cx.db.get::<SlabCutRegions>(&id).as_ref().clone()?;
    let mut mesh = Mesh::default();
    for r in &cut.regions {
        let sub = extrude_with_holes(&r.outer, &r.holes, 0.0, 1.0);
        mesh.append(&sub);
    }
    let is_top: Vec<bool> = mesh.positions.iter().map(|p| p.z > 0.5).collect();
    Some(SlabBaseMeshData { area: cut.area, mesh, is_top })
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
    let z_bottom = top - plan.thickness;
    let mut mesh = base.mesh.clone();
    for (p, &is_top) in mesh.positions.iter_mut().zip(&base.is_top) {
        p.z = if is_top { top } else { z_bottom };
    }
    let name = entity_name(e);
    Some((SlabGeom { id: e.id, name, volume: base.area * plan.thickness, area: base.area }, mesh))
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
