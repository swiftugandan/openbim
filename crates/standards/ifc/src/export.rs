//! IFC4 export of a [`Document`] (`bim export <dir> --format ifc`).
//!
//! **What is exported.** One `IfcProject` → `IfcSite` → `IfcBuilding` (`IfcRelAggregates`), one
//! `IfcBuildingStorey` per `Level` (aggregated into the building, `Elevation` and placement z equal to
//! the level elevation), and every building element [`bim_model::Model::compile`] builds:
//!
//! | Entity | IFC | Body | Containment |
//! |---|---|---|---|
//! | `Wall` | `IfcWall` + `IfcMaterialLayerSetUsage` of its WallType's `IfcMaterialLayerSet` (left layer first), `Pset_WallCommon` | the wall solid *before* openings (end cuts applied), extruded in the wall frame, plus an `Axis` `Curve2D` centreline | its `level` |
//! | `Opening` | `IfcOpeningElement` voiding its host (`IfcRelVoidsElement`), filled (`IfcRelFillsElement`) by an `IfcDoor` (`Pset_DoorCommon`) or `IfcWindow` (`Pset_WindowCommon`) per `kind` | a box over the opening, through the full wall thickness | filling: the host's storey |
//! | `Slab` | `IfcSlab` (`Pset_SlabCommon`) | the slab solid (SlabOpenings already removed) | its `level` |
//! | `Column` | `IfcColumn` (`Pset_ColumnCommon`, its `Material` as `IfcMaterial`) | the column prism | its `base` level |
//! | `Beam` | `IfcBeam` (`Pset_BeamCommon`, its `Material`) | the beam prism | its `level` |
//! | `Space` | `IfcSpace` (`Pset_SpaceCommon`), placed at its `x y` | none (room geometry is derived) | aggregated into its `level` |
//! | `Furniture` | `IfcFurniture` (typed by its `product` if any) | the furniture cuboid | its `level` |
//! | `Roof` | `IfcRoof` (with `IfcCovering` if `covering` is set) | the roof solid | its `level` |
//! | `Product` | type object by category (`IfcDoorType`, `IfcWindowType`, `IfcFurnitureType`, `IfcCoveringType`, else `IfcBuildingElementProxyType`) with `Pset_ManufacturerTypeInformation` and `openbim_Catalogue`, linked by `IfcRelDefinesByType` | none | none |
//! | finish refs (`finish_left`/`right`/`top`/`bottom`, `covering`) | `IfcCovering` linked to host by `IfcRelCoversBldgElements`, typed by its `Product` | none | its host's storey |
//! | extension `<package>:<Kind>` | `IfcBuildingElementProxy` (`ObjectType` = full kind, property set `<package>_<Kind>`) | its template solid, if any | its `level`, if any |
//! | placed, closed `Shape` (spec/sketch.md) | an occurrence of its `classification` class (`IfcBuildingElementProxy` when absent or not an IFC4 element class; the requested class then goes into `ObjectType`) | an `IfcFacetedBrep` with one `IfcFace` per Shape face (holes as inner bounds, painted faces styled via `IfcStyledItem`), vertices = the Shape's under its `transform`, placed at the world origin | its `level` |
//! | placed, open `Shape` (spec/sketch.md) | `IfcBuildingElementProxy` | an `IfcShellBasedSurfaceModel` of an `IfcOpenShell` with one `IfcFace` per Shape face (painted faces styled via `IfcStyledItem`) | its `level` |
//! | `ComponentDefinition` | the occurrence class's type (`IfcBuildingElementProxyType` by default), GlobalId = the definition's | an `IfcRepresentationMap` with identity `MappingOrigin` and the definition Shape's `IfcFacetedBrep` or `IfcShellBasedSurfaceModel` | none |
//! | `ComponentInstance` | an occurrence of its definition Shape's `classification` class, linked by `IfcRelDefinesByType` | an `IfcMappedItem` referencing the definition's `IfcRepresentationMap` with `MappingTarget` = the instance `transform` | its `level` |
//!
//! **Geometry.** Bodies come from the bim-model meshes, so IFC volumes equal `bim solve` volumes: a
//! mesh that is a vertical prism over a convex plan polygon (walls, columns, beams) becomes an
//! `IfcExtrudedAreaSolid` of that polygon, and so does a slab whose solid is its whole `boundary`
//! extruded (convex or not); any other mesh (e.g. a slab with holes) an `IfcFacetedBrep` of its
//! triangles. Walls carry their unopened solid and the openings
//! are `IfcOpeningElement`s, as IFC intends; since bim-model clips opening boxes to the wall, the
//! wall minus its opening boxes is exactly bim-model's wall solid. Opening boxes are extended a
//! little beyond the wall wherever they reach or cross a wall face, so no subtraction has coplanar
//! faces. Units: metre, square metre, cubic metre, radian.
//!
//! **GlobalIds.** The object exported for entity `e` has GlobalId `guid::compress(e.id)` (storeys
//! their Level's, opening elements their Opening's). Every other rooted object (project, site,
//! building, relationships, property sets, fillings) gets `compress(hash(role, owner id))`, where the
//! owner is the entity it belongs to (for project, site and building: the smallest entity id of
//! the document). Instances are emitted in entity-id order, the header time stamp is fixed and no
//! owner history is written, so the file is a pure function of the document and the output file
//! name: equal documents built in any op order export identical files.

use std::collections::{BTreeMap, HashMap, HashSet};

use bim_doc::{Document, Entity, EntityId, Op, Value};
use bim_model::{Mesh, Model};
use bim_schema::KindRegistry;

use crate::guid;
use crate::model::{Param, StepFile};
use crate::schema::Schema;

/// The `FILE_NAME` time stamp: fixed, so the file depends on the document only.
const TIME_STAMP: &str = "1970-01-01T00:00:00";
/// How far an opening box reaches past a wall face it touches or crosses.
const OPENING_MARGIN: f64 = 0.01;
/// Tolerance for the vertical-prism test of a mesh.
const PRISM_TOL: f64 = 1e-9;
/// Metadata props of a `Product` entity excluded from `openbim_Catalogue` (spec/catalogs.md).
const PRODUCT_META_PROPS: [&str; 6] = ["catalog", "catalog_version", "sku", "category", "name", "manufacturer"];

/// The IFC4 file of `doc` (using only core kinds). `file_name` goes into the `FILE_NAME` header entry.
pub fn export_ifc4(doc: &Document, file_name: &str) -> StepFile {
    export_ifc4_with_kinds(doc, &KindRegistry::core(), file_name)
}

/// [`export_ifc4`] serialised as ISO 10303-21 text.
pub fn export_ifc4_string(doc: &Document, file_name: &str) -> String {
    export_ifc4(doc, file_name).to_step_string()
}

/// The IFC4 file of `doc`, compiling extension kinds declared in `kinds`. `file_name` goes into
/// the `FILE_NAME` header entry.
pub fn export_ifc4_with_kinds(doc: &Document, kinds: &KindRegistry, file_name: &str) -> StepFile {
    let mut x = Exporter::new(doc, kinds, file_name);
    x.run();
    x.f
}

/// [`export_ifc4_with_kinds`] serialised as ISO 10303-21 text.
pub fn export_ifc4_with_kinds_string(doc: &Document, kinds: &KindRegistry, file_name: &str) -> String {
    export_ifc4_with_kinds(doc, kinds, file_name).to_step_string()
}

/// The GlobalId of the object exported for entity `id`.
pub fn entity_guid(id: EntityId) -> String {
    guid::compress(id.0)
}

/// The GlobalId of a derived object: `role` of the entity (or document key) `owner`.
pub fn derived_guid(role: &str, owner: u128) -> String {
    guid::compress(hash128(role, owner))
}

/// FNV-1a (128-bit) over `role`, a separator and `owner` (little endian), then an avalanche so
/// close inputs give unrelated GlobalIds.
fn hash128(role: &str, owner: u128) -> u128 {
    const OFFSET: u128 = 0x6c62272e07bb014262b821756295c58d;
    const PRIME: u128 = (1 << 88) + 0x13b;
    let mut h = OFFSET;
    for b in role.bytes().chain([0xff]).chain(owner.to_le_bytes()) {
        h ^= b as u128;
        h = h.wrapping_mul(PRIME);
    }
    h ^= h >> 67;
    h = h.wrapping_mul(0x9e3779b97f4a7c15f39cc0605cedc835);
    h ^ (h >> 59)
}

// ------------------------------------------------------------------ prop access (as bim-model)

fn entity_name(e: &Entity) -> String {
    bim_model::entity_name(e)
}

/// `key` of `e`, else of its `product` (spec/catalogs.md effective props), as bim-model reads it.
fn prop<'a>(doc: &'a Document, e: &'a Entity, key: &str) -> Option<&'a Value> {
    e.props.get(key).or_else(|| match e.props.get("product") {
        Some(Value::Ref(p)) if *p != e.id => doc.get(*p).and_then(|p| p.props.get(key)),
        _ => None,
    })
}

fn num(doc: &Document, e: &Entity, key: &str) -> Option<f64> {
    match prop(doc, e, key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn text<'a>(doc: &'a Document, e: &'a Entity, key: &str) -> Option<&'a str> {
    match prop(doc, e, key) {
        Some(Value::Text(s)) => Some(s),
        _ => None,
    }
}

fn target<'a>(doc: &'a Document, e: &Entity, key: &str, kind: &str) -> Option<&'a Entity> {
    match e.props.get(key) {
        Some(Value::Ref(id)) => doc.get(*id).filter(|t| t.kind == kind),
        _ => None,
    }
}

fn scalar_text_param(s: &str) -> Param {
    let ty = if s.chars().count() <= 255 { "IfcLabel" } else { "IfcText" };
    Param::typed(ty, Param::string(s.to_string()))
}

fn scalar_value(v: &Value) -> Option<Param> {
    match v {
        Value::Num(x) if x.is_finite() => Some(Param::typed("IfcReal", Param::Real(*x))),
        Value::Text(s) => Some(scalar_text_param(s)),
        Value::Bool(b) => Some(Param::typed("IfcBoolean", Param::boolean(*b))),
        Value::List(_) | Value::Ref(_) | Value::Num(_) => None,
    }
}

/// Converts a decimal angle in degrees to IFC `IfcCompoundPlaneAngleMeasure` `[deg, min, sec, microsec]`.
fn compound_plane_angle(deg: f64) -> Param {
    let sign = if deg < 0.0 { -1i64 } else { 1i64 };
    let total_us = (deg.abs() * 3600.0 * 1_000_000.0).round() as i64;
    let d = total_us / 3_600_000_000;
    let rem = total_us % 3_600_000_000;
    let m = rem / 60_000_000;
    let rem = rem % 60_000_000;
    let s = rem / 1_000_000;
    let us = rem % 1_000_000;
    Param::List(vec![
        Param::Integer(sign * d),
        Param::Integer(if d == 0 { sign * m } else { m }),
        Param::Integer(if d == 0 && m == 0 { sign * s } else { s }),
        Param::Integer(if d == 0 && m == 0 && s == 0 { sign * us } else { us }),
    ])
}

/// Encodes a `bim_doc::Value` into JSON for lossless template-member serialization in `IfcText`.
fn value_to_json(doc: &Document, v: &Value) -> serde_json::Value {
    match v {
        Value::Num(x) => serde_json::json!(x),
        Value::Text(s) => serde_json::Value::String(s.clone()),
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Ref(id) => {
            let mut m = serde_json::Map::new();
            m.insert("ref".into(), serde_json::Value::String(entity_guid(*id)));
            if let Some(target) = doc.get(*id) {
                let _ = target;
            }
            serde_json::Value::Object(m)
        }
        Value::List(items) => serde_json::Value::Array(items.iter().map(|i| value_to_json(doc, i)).collect()),
    }
}

/// Formats a non-negative number of days as an ISO 8601 `IfcDuration` (e.g. `P5D`, `P1.5D`).
fn iso_duration_days(days: f64) -> String {
    let d = days.max(0.0);
    if (d - d.round()).abs() < 1e-9 {
        format!("P{}D", d.round() as u64)
    } else {
        format!("P{d}D")
    }
}

/// Computes local polyline points along a wall centreline with signed sagitta `bulge` (metres).
fn arc_wall_axis_points(len: f64, bulge: f64) -> Vec<[f64; 2]> {
    if !bulge.is_finite() || bulge.abs() <= 1e-6 || len <= 1e-6 {
        return vec![[0.0, 0.0], [len, 0.0]];
    }
    let half = len / 2.0;
    let r = (half * half + bulge * bulge) / (2.0 * bulge.abs());
    let cy = if bulge > 0.0 { bulge - r } else { r + bulge };
    let a0 = (0.0 - cy).atan2(0.0 - half);
    let a1 = (0.0 - cy).atan2(len - half);
    let mut sweep = a1 - a0;
    if bulge > 0.0 {
        while sweep > 0.0 {
            sweep -= std::f64::consts::TAU;
        }
    } else {
        while sweep < 0.0 {
            sweep += std::f64::consts::TAU;
        }
    }
    let segs = 16usize;
    (0..=segs)
        .map(|i| {
            let t = i as f64 / segs as f64;
            let ang = a0 + sweep * t;
            [half + r * ang.cos(), cy + r * ang.sin()]
        })
        .collect()
}

// ------------------------------------------------------------------ plan geometry

/// Convex hull (counter-clockwise, no collinear points) of 2D points; Andrew's monotone chain.
fn convex_hull(mut pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let mut hull: Vec<[f64; 2]> = Vec::with_capacity(2 * pts.len());
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &[f64; 2]>> = if pass == 0 { Box::new(pts.iter()) } else { Box::new(pts.iter().rev()) };
        for &p in iter {
            while hull.len() >= start + 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0 {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

fn ring_area(r: &[[f64; 2]]) -> f64 {
    (0..r.len()).map(|i| r[i][0] * r[(i + 1) % r.len()][1] - r[(i + 1) % r.len()][0] * r[i][1]).sum::<f64>() / 2.0
}

/// A local frame in plan: origin `o` (with height `z`), x axis `u` (unit), y axis = `u` turned left.
#[derive(Debug, Clone, Copy)]
struct Frame {
    o: [f64; 3],
    u: [f64; 2],
}

impl Frame {
    fn local(&self, p: [f64; 3]) -> [f64; 3] {
        let (dx, dy) = (p[0] - self.o[0], p[1] - self.o[1]);
        [dx * self.u[0] + dy * self.u[1], -dx * self.u[1] + dy * self.u[0], p[2] - self.o[2]]
    }
}

/// A body in local coordinates.
enum Body {
    /// Counter-clockwise polygon (convex, or a slab's boundary) extruded from `z0` up by `depth`.
    Prism { poly: Vec<[f64; 2]>, z0: f64, depth: f64 },
    /// Counter-clockwise polygon with interior void polygons, extruded from `z0` up by `depth`.
    PrismWithVoids { poly: Vec<[f64; 2]>, holes: Vec<Vec<[f64; 2]>>, z0: f64, depth: f64 },
    /// A closed triangle mesh.
    Brep { points: Vec<[f64; 3]>, triangles: Vec<[u32; 3]> },
    /// A polyhedron or open surface: faces as loops of point indices (outer loop first, then
    /// holes), whether closed (`IfcFacetedBrep` vs `IfcShellBasedSurfaceModel`), and an optional
    /// sRGB colour per face attached as an `IfcStyledItem` on that `IfcFace`.
    Faces { points: Vec<[f64; 3]>, faces: Vec<Vec<Vec<usize>>>, closed: bool, colours: Vec<Option<[u8; 3]>> },
}

/// The body of `mesh` in `frame`: an extrusion when the mesh is a vertical prism over a convex
/// polygon (every vertex at its bottom or top height, and the hull prism has the mesh's volume),
/// else the mesh itself.
fn body_of(mesh: &Mesh, frame: &Frame) -> Option<Body> {
    let points: Vec<[f64; 3]> = mesh.positions.iter().map(|p| frame.local([p.x, p.y, p.z])).collect();
    if mesh.triangles.is_empty() || points.is_empty() {
        return None;
    }
    let zlo = points.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
    let zhi = points.iter().map(|p| p[2]).fold(f64::NEG_INFINITY, f64::max);
    let depth = zhi - zlo;
    let tol = PRISM_TOL * (1.0 + zlo.abs().max(zhi.abs()));
    if depth > 0.0 && points.iter().all(|p| (p[2] - zlo).abs() <= tol || (p[2] - zhi).abs() <= tol) {
        let poly = convex_hull(points.iter().map(|p| [p[0], p[1]]).collect());
        let volume = mesh.volume();
        let hull_volume = ring_area(&poly) * depth;
        if poly.len() >= 3 && (hull_volume - volume).abs() <= PRISM_TOL * volume.abs().max(1.0) * 10.0 {
            return Some(Body::Prism { poly, z0: zlo, depth });
        }
    }
    Some(Body::Brep { points, triangles: mesh.triangles.clone() })
}

/// Converts a compiled `Mesh` with per-triangle `material_ids` into a styled `Body::Faces`
/// (`IfcFacetedBrep` when `closed`, else `IfcShellBasedSurfaceModel`) in `frame`, attaching
/// per-face RGB colours from `materials` via `IfcStyledItem`.
fn styled_brep_of(
    mesh: &Mesh,
    frame: &Frame,
    materials: &[bim_model::MaterialDef],
    closed: bool,
) -> Option<Body> {
    if mesh.triangles.is_empty() || mesh.positions.is_empty() {
        return None;
    }
    let points: Vec<[f64; 3]> = mesh.positions.iter().map(|p| frame.local([p.x, p.y, p.z])).collect();
    let faces: Vec<Vec<Vec<usize>>> = mesh
        .triangles
        .iter()
        .map(|t| vec![vec![t[0] as usize, t[1] as usize, t[2] as usize]])
        .collect();
    let colours: Vec<Option<[u8; 3]>> = (0..mesh.triangles.len())
        .map(|ti| {
            let mid = mesh.material_ids.get(ti).copied().unwrap_or(0) as usize;
            let mat = materials.get(mid)?;
            let c = mat.base_color;
            let to_u8 = |v: f32| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8;
            Some([to_u8(c[0]), to_u8(c[1]), to_u8(c[2])])
        })
        .collect();
    Some(Body::Faces { points, faces, closed, colours })
}

/// A slab whose solid is its `boundary` polygon (minus any interior `SlabOpening` voids) extruded
/// in `frame`, so the IFC keeps the slab and its openings parametric.
fn slab_prism(doc: &Document, e: &Entity, mesh: &Mesh, frame: &Frame) -> Option<Body> {
    let flat: Vec<f64> = match prop(doc, e, "boundary") {
        Some(Value::List(l)) => l.iter().map(|v| if let Value::Num(x) = v { *x } else { f64::NAN }).collect(),
        _ => return None,
    };
    if flat.len() < 6 || flat.len() % 2 != 0 || flat.iter().any(|x| !x.is_finite()) {
        return None;
    }
    let mut poly: Vec<[f64; 2]> = flat.chunks(2).map(|c| [c[0] - frame.o[0], c[1] - frame.o[1]]).collect();
    if frame.u != [1.0, 0.0] {
        return None;
    }
    if ring_area(&poly) < 0.0 {
        poly.reverse();
    }
    let mut holes: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut holes_area = 0.0;
    for so in doc.entities().filter(|o| o.kind == "SlabOpening") {
        if target(doc, so, "host", "Slab").map(|s| s.id) != Some(e.id) {
            continue;
        }
        let Some(Value::List(l)) = so.props.get("boundary") else { continue };
        let hf: Vec<f64> = l.iter().map(|v| if let Value::Num(x) = v { *x } else { f64::NAN }).collect();
        if hf.len() < 6 || hf.len() % 2 != 0 || hf.iter().any(|x| !x.is_finite()) {
            return None;
        }
        let mut h: Vec<[f64; 2]> = hf.chunks(2).map(|c| [c[0] - frame.o[0], c[1] - frame.o[1]]).collect();
        let ha = ring_area(&h);
        if ha.abs() <= PRISM_TOL {
            continue;
        }
        if ha > 0.0 {
            h.reverse();
        }
        holes_area += ha.abs();
        holes.push(h);
    }
    let zs: Vec<f64> = mesh.positions.iter().map(|p| p.z - frame.o[2]).collect();
    let zlo = zs.iter().copied().fold(f64::INFINITY, f64::min);
    let zhi = zs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let depth = zhi - zlo;
    let tol = PRISM_TOL * (1.0 + zlo.abs().max(zhi.abs()));
    if !(depth > 0.0) || zs.iter().any(|z| (z - zlo).abs() > tol && (z - zhi).abs() > tol) {
        return None;
    }
    let volume = mesh.volume();
    let net_area = ring_area(&poly) - holes_area;
    if (net_area * depth - volume).abs() > PRISM_TOL * volume.abs().max(1.0) * 10.0 {
        return None;
    }
    if holes.is_empty() {
        Some(Body::Prism { poly, z0: zlo, depth })
    } else {
        Some(Body::PrismWithVoids { poly, holes, z0: zlo, depth })
    }
}

// ------------------------------------------------------------------ exporter

/// One exported wall: its placement (origin at (x1, y1, base), x along the centreline) and extent.
struct WallOut {
    ifc: u64,
    placement: u64,
    frame: Frame,
    thickness: f64,
    /// Plan extent of the unopened solid along the centreline, and its height.
    s_range: [f64; 2],
    height: f64,
    level: EntityId,
}

struct Storey {
    ifc: u64,
    placement: u64,
    elevation: f64,
    contained: Vec<u64>,
    spaces: Vec<u64>,
}

struct ComponentDefOut {
    type_ifc: u64,
    rep_map: u64,
    occ_class: &'static str,
    object_type: Option<String>,
}

struct Exporter<'a> {
    doc: &'a Document,
    kinds: &'a KindRegistry,
    f: StepFile,
    /// Owner of the project / site / building GlobalIds.
    doc_key: u128,
    body_ctx: u64,
    axis_ctx: u64,
    origin3: u64,
    dir_z: u64,
    dir_x: u64,
    storeys: BTreeMap<EntityId, Storey>,
    materials: HashMap<String, u64>,
    surface_styles: HashMap<[u8; 3], u64>,
    exported_ifcs: BTreeMap<EntityId, u64>,
}

impl<'a> Exporter<'a> {
    fn new(doc: &'a Document, kinds: &'a KindRegistry, file_name: &str) -> Exporter<'a> {
        let f = StepFile::with_schema("IFC4X3_ADD2", file_name, TIME_STAMP, "openbim bim-ifc");
        let doc_key = doc.entities().map(|e| e.id.0).min().unwrap_or(0);
        Exporter {
            doc,
            kinds,
            f,
            doc_key,
            body_ctx: 0,
            axis_ctx: 0,
            origin3: 0,
            dir_z: 0,
            dir_x: 0,
            storeys: BTreeMap::new(),
            materials: HashMap::new(),
            surface_styles: HashMap::new(),
            exported_ifcs: BTreeMap::new(),
        }
    }

    /// Adds an instance by attribute names. The entity and attribute names are compile-time
    /// constants of this module that the IFC4 table holds (the unit tests export every path).
    fn add(&mut self, entity: &str, attrs: &[(&str, Param)]) -> u64 {
        self.f
            .add_entity(&entity.to_ascii_uppercase(), attrs)
            .unwrap_or_else(|e| panic!("bim-ifc export: IFC4 table lacks {entity}: {e}"))
    }

    fn point3(&mut self, p: [f64; 3]) -> u64 {
        self.add("IfcCartesianPoint", &[("Coordinates", Param::reals(p))])
    }
    fn point2(&mut self, p: [f64; 2]) -> u64 {
        self.add("IfcCartesianPoint", &[("Coordinates", Param::reals(p))])
    }
    fn direction(&mut self, d: &[f64]) -> u64 {
        self.add("IfcDirection", &[("DirectionRatios", Param::reals(d.iter().copied()))])
    }

    /// An `IfcAxis2Placement3D` at `p` with x axis `u` in plan (z up).
    fn axis(&mut self, p: [f64; 3], u: [f64; 2]) -> u64 {
        let loc = if p == [0.0; 3] { self.origin3 } else { self.point3(p) };
        let refd = if u == [1.0, 0.0] { self.dir_x } else { self.direction(&[u[0], u[1], 0.0]) };
        let (z, x) = (self.dir_z, refd);
        self.add("IfcAxis2Placement3D", &[("Location", Param::Ref(loc)), ("Axis", Param::Ref(z)), ("RefDirection", Param::Ref(x))])
    }

    fn placement(&mut self, rel_to: Option<u64>, p: [f64; 3], u: [f64; 2]) -> u64 {
        let ax = self.axis(p, u);
        self.add(
            "IfcLocalPlacement",
            &[("PlacementRelTo", rel_to.map_or(Param::Unset, Param::Ref)), ("RelativePlacement", Param::Ref(ax))],
        )
    }

    fn label(s: &str) -> Param {
        Param::string(s)
    }

    fn root(&self, gid: String, name: &str) -> Vec<(&'static str, Param)> {
        vec![("GlobalId", Param::string(gid)), ("Name", Exporter::label(name))]
    }

    fn add_rooted(&mut self, entity: &str, gid: String, name: &str, mut more: Vec<(&'static str, Param)>) -> u64 {
        let mut attrs = self.root(gid, name);
        attrs.append(&mut more);
        self.add(entity, &attrs)
    }

    fn run(&mut self) {
        let doc = self.doc;
        let model = Model::compile_with_kinds(doc, self.kinds);
        let site_ent = doc.entities().find(|e| e.kind == "Site");

        // Shared geometry and the project context.
        self.origin3 = self.point3([0.0; 3]);
        self.dir_z = self.direction(&[0.0, 0.0, 1.0]);
        self.dir_x = self.direction(&[1.0, 0.0, 0.0]);
        let wcs = self.add(
            "IfcAxis2Placement3D",
            &[("Location", Param::Ref(self.origin3)), ("Axis", Param::Ref(self.dir_z)), ("RefDirection", Param::Ref(self.dir_x))],
        );
        let mut ctx_attrs = vec![
            ("ContextType", Param::string("Model")),
            ("CoordinateSpaceDimension", Param::Integer(3)),
            ("Precision", Param::Real(1e-5)),
            ("WorldCoordinateSystem", Param::Ref(wcs)),
        ];
        if let Some(se) = site_ent {
            let angle = num(doc, se, "true_north_angle").unwrap_or(0.0);
            let tn = self.direction(&[-angle.sin(), angle.cos()]);
            ctx_attrs.push(("TrueNorth", Param::Ref(tn)));
        }
        let ctx = self.add("IfcGeometricRepresentationContext", &ctx_attrs);
        self.body_ctx = self.add(
            "IfcGeometricRepresentationSubContext",
            &[
                ("ContextIdentifier", Param::string("Body")),
                ("ContextType", Param::string("Model")),
                ("CoordinateSpaceDimension", Param::Derived),
                ("Precision", Param::Derived),
                ("WorldCoordinateSystem", Param::Derived),
                ("TrueNorth", Param::Derived),
                ("ParentContext", Param::Ref(ctx)),
                ("TargetView", Param::enumeration("MODEL_VIEW")),
            ],
        );
        self.axis_ctx = self.add(
            "IfcGeometricRepresentationSubContext",
            &[
                ("ContextIdentifier", Param::string("Axis")),
                ("ContextType", Param::string("Model")),
                ("CoordinateSpaceDimension", Param::Derived),
                ("Precision", Param::Derived),
                ("WorldCoordinateSystem", Param::Derived),
                ("TrueNorth", Param::Derived),
                ("ParentContext", Param::Ref(ctx)),
                ("TargetView", Param::enumeration("GRAPH_VIEW")),
            ],
        );
        let units: Vec<u64> = [("LENGTHUNIT", "METRE"), ("AREAUNIT", "SQUARE_METRE"), ("VOLUMEUNIT", "CUBIC_METRE"), ("PLANEANGLEUNIT", "RADIAN")]
            .iter()
            .map(|(t, n)| {
                self.add(
                    "IfcSIUnit",
                    &[("Dimensions", Param::Derived), ("UnitType", Param::enumeration(*t)), ("Name", Param::enumeration(*n))],
                )
            })
            .collect();
        let length_unit = units[0];
        let ua = self.add("IfcUnitAssignment", &[("Units", Param::refs(units))]);
        // IFC4X3_ADD2 georeferencing: IfcProjectedCRS + IfcMapConversion.
        if let Some(se) = site_ent {
            let crs_name = text(doc, se, "crs").filter(|s| !s.is_empty());
            let sp = match se.props.get("survey_point") {
                Some(Value::List(l)) if l.len() == 3 => {
                    let nums: Vec<f64> = l.iter().filter_map(|v| if let Value::Num(x) = v { Some(*x) } else { None }).collect();
                    (nums.len() == 3).then_some([nums[0], nums[1], nums[2]])
                }
                _ => None,
            };
            let has_pbp = matches!(se.props.get("project_base_point"), Some(Value::List(l)) if l.len() == 4);
            let has_geo = crs_name.is_some()
                || sp.is_some()
                || has_pbp
                || num(doc, se, "latitude").is_some()
                || num(doc, se, "longitude").is_some()
                || num(doc, se, "true_north_angle").is_some_and(|a| a.abs() > 1e-12);
            if has_geo {
                let mut crs_attrs = vec![("MapUnit", Param::Ref(length_unit))];
                if let Some(cn) = crs_name {
                    crs_attrs.push(("Name", Param::string(cn)));
                } else {
                    crs_attrs.push(("Name", Param::string("EPSG:4326")));
                }
                let projected_crs = self.add("IfcProjectedCRS", &crs_attrs);
                let [eastings, northings, ortho_h] = sp.unwrap_or([0.0, 0.0, num(doc, se, "ground_elevation").unwrap_or(0.0)]);
                let tn_angle = num(doc, se, "true_north_angle").unwrap_or(0.0);
                // True North is CCW from +y by tn_angle, so local +x in (E, N) is (cos θ, -sin θ).
                let x_abs = tn_angle.cos();
                let x_ord = -tn_angle.sin();
                self.add(
                    "IfcMapConversion",
                    &[
                        ("SourceCRS", Param::Ref(ctx)),
                        ("TargetCRS", Param::Ref(projected_crs)),
                        ("Eastings", Param::Real(eastings)),
                        ("Northings", Param::Real(northings)),
                        ("OrthogonalHeight", Param::Real(ortho_h)),
                        ("XAxisAbscissa", Param::Real(x_abs)),
                        ("XAxisOrdinate", Param::Real(x_ord)),
                        ("Scale", Param::Real(1.0)),
                    ],
                );
            }
        }
        let key = self.doc_key;
        let project = self.add_rooted(
            "IfcProject",
            derived_guid("IfcProject", key),
            "Project",
            vec![("RepresentationContexts", Param::refs([ctx])), ("UnitsInContext", Param::Ref(ua))],
        );
        let site_pl = self.placement(None, [0.0; 3], [1.0, 0.0]);
        let site_gid = site_ent.map(|e| entity_guid(e.id)).unwrap_or_else(|| derived_guid("IfcSite", key));
        let site_name = site_ent.and_then(|e| text(doc, e, "name")).unwrap_or("Site");
        let mut site_attrs = vec![
            ("ObjectPlacement", Param::Ref(site_pl)),
            ("CompositionType", Param::enumeration("ELEMENT")),
        ];
        if let Some(se) = site_ent {
            if let Some(lat) = num(doc, se, "latitude") {
                site_attrs.push(("RefLatitude", compound_plane_angle(lat)));
            }
            if let Some(lon) = num(doc, se, "longitude") {
                site_attrs.push(("RefLongitude", compound_plane_angle(lon)));
            }
            if let Some(elev) = num(doc, se, "ground_elevation") {
                site_attrs.push(("RefElevation", Param::Real(elev)));
            }
            if let Some(site_el) = model.element(se.id) {
                let world_frame = Frame { o: [0.0; 3], u: [1.0, 0.0] };
                if let Some(body) = styled_brep_of(&site_el.mesh, &world_frame, &model.materials, site_el.mesh.is_closed()) {
                    let rep = self.shape(body);
                    site_attrs.push(("Representation", Param::Ref(rep)));
                }
            }
        }
        let site = self.add_rooted("IfcSite", site_gid, site_name, site_attrs);
        let mut site_material: Option<(EntityId, u64)> = None;
        if let Some(se) = site_ent {
            let mut sprops = Vec::new();
            let ge = num(doc, se, "ground_elevation").unwrap_or(0.0);
            sprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("ground_elevation")), ("NominalValue", Param::typed("IfcReal", Param::Real(ge)))]));
            for key in ["earth_depth", "true_north_angle", "latitude", "longitude"] {
                if let Some(v) = num(doc, se, key) {
                    sprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                }
            }
            for key in ["name", "display_units", "crs"] {
                if let Some(s) = text(doc, se, key) {
                    sprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", scalar_text_param(s))]));
                }
            }
            for key in ["survey_point", "project_base_point"] {
                if let Some(lv) = se.props.get(key) {
                    if let Some(pid) = self.property_of(key, lv) {
                        sprops.push(pid);
                    }
                }
            }
            self.pset_ids(se.id, site, "openbim_Site", sprops);
            if let Some(m) = target(doc, se, "material", "Material") {
                site_material = Some((m.id, site));
            }
        }
        // GradingPad -> IfcEarthworksFill contained in IfcSite.
        let mut site_contained = Vec::new();
        for gp in doc.entities().filter(|e| e.kind == "GradingPad") {
            let Some(site_ref) = target(doc, gp, "site", "Site") else { continue };
            let Some(elev) = num(doc, gp, "elevation") else { continue };
            let Some(Value::List(bvals)) = gp.props.get("boundary") else { continue };
            let flat: Vec<f64> = bvals.iter().filter_map(|v| match v { Value::Num(x) if x.is_finite() => Some(*x), _ => None }).collect();
            if flat.len() < 6 || flat.len() % 2 != 0 {
                continue;
            }
            let mut poly: Vec<[f64; 2]> = flat.chunks(2).map(|c| [c[0], c[1]]).collect();
            if ring_area(&poly) < 0.0 {
                poly.reverse();
            }
            if ring_area(&poly) <= PRISM_TOL {
                continue;
            }
            let base_ge = num(doc, site_ref, "ground_elevation").unwrap_or(0.0);
            let z0 = base_ge.min(elev - 0.1);
            let depth = (elev - z0).max(0.1);
            let pl = self.placement(Some(site_pl), [0.0; 3], [1.0, 0.0]);
            let shape = self.shape(Body::Prism { poly, z0, depth });
            let gp_ifc = self.add_rooted(
                "IfcEarthworksFill",
                entity_guid(gp.id),
                &entity_name(gp),
                vec![
                    ("ObjectType", Param::string("GradingPad")),
                    ("ObjectPlacement", Param::Ref(pl)),
                    ("Representation", Param::Ref(shape)),
                    ("PredefinedType", Param::enumeration("USERDEFINED")),
                ],
            );
            let mut gp_props = vec![
                self.add("IfcPropertySingleValue", &[("Name", Param::string("site_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(site_ref.id))))]),
                self.add("IfcPropertySingleValue", &[("Name", Param::string("elevation")), ("NominalValue", Param::typed("IfcReal", Param::Real(elev)))]),
            ];
            if let Some(b) = gp.props.get("boundary") {
                if let Some(pid) = self.property_of("boundary", b) {
                    gp_props.push(pid);
                }
            }
            if let Some(bs) = num(doc, gp, "batter_slope") {
                gp_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("batter_slope")), ("NominalValue", Param::typed("IfcReal", Param::Real(bs)))]));
            }
            self.pset_ids(gp.id, gp_ifc, "openbim_GradingPad", gp_props);
            self.exported_ifcs.insert(gp.id, gp_ifc);
            site_contained.push(gp_ifc);
        }
        if !site_contained.is_empty() {
            self.add_rooted(
                "IfcRelContainedInSpatialStructure",
                derived_guid("IfcRelContainedInSpatialStructure/site", key),
                "",
                vec![("RelatedElements", Param::refs(site_contained)), ("RelatingStructure", Param::Ref(site))],
            );
        }
        let bld_pl = self.placement(Some(site_pl), [0.0; 3], [1.0, 0.0]);
        let building = self.add_rooted(
            "IfcBuilding",
            derived_guid("IfcBuilding", key),
            "Building",
            vec![("ObjectPlacement", Param::Ref(bld_pl)), ("CompositionType", Param::enumeration("ELEMENT"))],
        );
        self.aggregate(derived_guid("IfcRelAggregates/project", key), project, vec![site]);
        self.aggregate(derived_guid("IfcRelAggregates/site", key), site, vec![building]);

        // Structural grids (IfcGrid + IfcGridAxis).
        let grids: Vec<&Entity> = doc.entities().filter(|e| e.kind == "Grid").collect();
        if !grids.is_empty() {
            self.export_grid(&grids, bld_pl, building);
        }

        // Storeys, one per Level, aggregated by ascending elevation.
        for e in doc.entities().filter(|e| e.kind == "Level") {
            let elev = num(doc, e, "elevation");
            let z = elev.unwrap_or(0.0);
            let pl = self.placement(Some(bld_pl), [0.0, 0.0, z], [1.0, 0.0]);
            let fallback_name = entity_name(e);
            let storey_name = text(doc, e, "name").filter(|s| !s.is_empty()).unwrap_or(&fallback_name);
            let st = self.add_rooted(
                "IfcBuildingStorey",
                entity_guid(e.id),
                storey_name,
                vec![
                    ("ObjectPlacement", Param::Ref(pl)),
                    ("CompositionType", Param::enumeration("ELEMENT")),
                    ("Elevation", elev.map_or(Param::Unset, Param::Real)),
                ],
            );
            self.storeys.insert(e.id, Storey { ifc: st, placement: pl, elevation: z, contained: Vec::new(), spaces: Vec::new() });
        }
        let mut order: Vec<(f64, EntityId, u64)> = self.storeys.iter().map(|(id, s)| (s.elevation, *id, s.ifc)).collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        if !order.is_empty() {
            self.aggregate(derived_guid("IfcRelAggregates/building", key), building, order.iter().map(|o| o.2).collect());
        }
        let default_level = order.first().map(|o| o.1);

        // Elements.
        let mut unopened = doc.clone();
        let openings: Vec<EntityId> = doc.entities().filter(|e| e.kind == "Opening").map(|e| e.id).collect();
        for id in &openings {
            let _ = unopened.apply(Op::Delete { id: *id });
        }
        let bare = if openings.is_empty() { None } else { Some(Model::compile(&unopened)) };
        let bare = bare.as_ref().unwrap_or(&model);

        let mut comp_defs: BTreeMap<EntityId, ComponentDefOut> = BTreeMap::new();
        let mut comp_occurrences: BTreeMap<EntityId, Vec<u64>> = BTreeMap::new();
        for e in doc.entities().filter(|e| e.kind == "ComponentDefinition") {
            if let Some(out) = self.component_definition(e) {
                comp_defs.insert(e.id, out);
            }
        }

        // Pre-group RoofPlanes by Roof, and StairFlights/StairLandings by Stair.
        let mut roof_planes: BTreeMap<EntityId, Vec<&Entity>> = BTreeMap::new();
        for e in doc.entities().filter(|e| e.kind == "RoofPlane") {
            if let Some(r) = target(doc, e, "roof", "Roof") {
                roof_planes.entry(r.id).or_default().push(e);
            }
        }
        let mut stair_flights: BTreeMap<EntityId, Vec<&Entity>> = BTreeMap::new();
        for e in doc.entities().filter(|e| e.kind == "StairFlight") {
            if let Some(s) = target(doc, e, "stair", "Stair") {
                stair_flights.entry(s.id).or_default().push(e);
            }
        }
        let mut stair_landings: BTreeMap<EntityId, Vec<&Entity>> = BTreeMap::new();
        for e in doc.entities().filter(|e| e.kind == "StairLanding") {
            if let Some(s) = target(doc, e, "stair", "Stair") {
                stair_landings.entry(s.id).or_default().push(e);
            }
        }

        let mut walls: BTreeMap<EntityId, WallOut> = BTreeMap::new();
        let mut walls_by_type: BTreeMap<EntityId, Vec<u64>> = BTreeMap::new();
        let mut by_material: BTreeMap<EntityId, Vec<u64>> = BTreeMap::new();
        if let Some((mid, s_ifc)) = site_material {
            by_material.entry(mid).or_default().push(s_ifc);
        }
        let mut type_occurrences: BTreeMap<EntityId, Vec<u64>> = BTreeMap::new();
        let mut elements: Vec<&bim_model::Element> = model.elements.iter().collect();
        elements.sort_by_key(|el| el.id);
        for el in elements {
            let Some(e) = doc.get(el.id) else { continue };
            match el.kind.as_str() {
                "Wall" => {
                    let Some(mesh) = bare.element(el.id).map(|b| &b.mesh) else { continue };
                    if let Some(w) = self.wall(e, mesh) {
                        if let Some(wt) = target(doc, e, "type", "WallType") {
                            walls_by_type.entry(wt.id).or_default().push(w.ifc);
                        }
                        self.coverings(e, w.ifc, w.placement, w.level, &[("finish_left", "CLADDING"), ("finish_right", "CLADDING")], Some(&w), None, &mut type_occurrences);
                        walls.insert(e.id, w);
                    }
                }
                "Slab" | "Column" | "Beam" | "Furniture" => {
                    let (class, level_key, pset) = match el.kind.as_str() {
                        "Slab" => ("IfcSlab", "level", Some("Pset_SlabCommon")),
                        "Column" => ("IfcColumn", "base", Some("Pset_ColumnCommon")),
                        "Beam" => ("IfcBeam", "level", Some("Pset_BeamCommon")),
                        _ => ("IfcFurniture", "level", None),
                    };
                    let Some(level) = target(doc, e, level_key, "Level").map(|l| l.id) else { continue };
                    let Some((ifc, pl)) = self.simple_element(e, class, level, &el.mesh) else { continue };
                    if let Some(pset) = pset {
                        let mut props = vec![("Reference", Param::typed("IfcIdentifier", Param::string(entity_name(e))))];
                        if class != "IfcSlab" {
                            props.push(("LoadBearing", Param::typed("IfcBoolean", Param::boolean(true))));
                        } else if let Some(fr) = text(doc, e, "fire_rating") {
                            props.push(("FireRating", Param::typed("IfcLabel", Param::string(fr))));
                        }
                        if let Some(m) = target(doc, e, "material", "Material") {
                            by_material.entry(m.id).or_default().push(ifc);
                        }
                        self.pset(e.id, ifc, pset, props);
                    }
                    self.exported_ifcs.insert(e.id, ifc);
                    match el.kind.as_str() {
                        "Slab" => {
                            let is_brep = self.storeys.get(&level).is_some_and(|s| {
                                slab_prism(doc, e, &el.mesh, &Frame { o: [0.0, 0.0, s.elevation], u: [1.0, 0.0] }).is_none()
                            });
                            let has_param = e.props.contains_key("slope")
                                || e.props.contains_key("slope_angle")
                                || e.props.contains_key("vertex_z_offsets")
                                || e.props.contains_key("fire_rating");
                            if is_brep || has_param {
                                let mut s_props = Vec::new();
                                if let Some(b) = e.props.get("boundary") {
                                    if let Some(pid) = self.property_of("boundary", b) {
                                        s_props.push(pid);
                                    }
                                }
                                if let Some(th) = num(doc, e, "thickness") {
                                    s_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("thickness")), ("NominalValue", Param::typed("IfcReal", Param::Real(th)))]));
                                }
                                for key in ["slope", "slope_angle"] {
                                    if let Some(v) = num(doc, e, key) {
                                        s_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                                    }
                                }
                                if let Some(vz) = e.props.get("vertex_z_offsets") {
                                    if let Some(pid) = self.property_of("vertex_z_offsets", vz) {
                                        s_props.push(pid);
                                    }
                                }
                                if let Some(fr) = text(doc, e, "fire_rating") {
                                    s_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("fire_rating")), ("NominalValue", scalar_text_param(fr))]));
                                }
                                let mut sos: Vec<&Entity> = doc
                                    .entities()
                                    .filter(|o| o.kind == "SlabOpening" && target(doc, o, "host", "Slab").map(|s| s.id) == Some(e.id))
                                    .collect();
                                sos.sort_by_key(|o| o.id);
                                for (idx, so) in sos.iter().enumerate() {
                                    if let Some(b) = so.props.get("boundary") {
                                        if let Some(pid) = self.property_of(&format!("opening_{idx}"), b) {
                                            s_props.push(pid);
                                            s_props.push(self.add(
                                                "IfcPropertySingleValue",
                                                &[
                                                    ("Name", Param::string(format!("opening_{idx}_guid"))),
                                                    ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(so.id)))),
                                                ],
                                            ));
                                        }
                                    }
                                }
                                self.pset_ids(e.id, ifc, "openbim_Slab", s_props);
                            }
                            self.coverings(e, ifc, pl, level, &[("finish_top", "FLOORING"), ("finish_bottom", "CEILING")], None, Some(&el.mesh), &mut type_occurrences);
                        }
                        "Furniture" => {
                            if let Some(p) = target(doc, e, "product", "Product") {
                                type_occurrences.entry(p.id).or_default().push(ifc);
                            }
                        }
                        _ => {}
                    }
                }
                "Roof" => {
                    // v1 standalone Roof without RoofPlane children.
                    if !roof_planes.contains_key(&e.id) {
                        let Some(level) = target(doc, e, "level", "Level").map(|l| l.id) else { continue };
                        let Some((ifc, pl)) = self.simple_element(e, "IfcRoof", level, &el.mesh) else { continue };
                        if let Some(m) = target(doc, e, "material", "Material") {
                            by_material.entry(m.id).or_default().push(ifc);
                        }
                        self.coverings(e, ifc, pl, level, &[("covering", "ROOFING")], None, Some(&el.mesh), &mut type_occurrences);
                    }
                }
                "Stair" => {
                    // v1 standalone Stair without StairFlight/StairLanding children.
                    if !stair_flights.contains_key(&e.id) && !stair_landings.contains_key(&e.id) {
                        let Some(level) = target(doc, e, "base", "Level").map(|l| l.id) else { continue };
                        if let Some((ifc, _)) = self.simple_element(e, "IfcStair", level, &el.mesh) {
                            if let Some(m) = target(doc, e, "material", "Material") {
                                by_material.entry(m.id).or_default().push(ifc);
                            }
                        }
                    }
                }
                "Ramp" => {
                    let Some(level) = target(doc, e, "base", "Level").map(|l| l.id) else { continue };
                    if let Some((ifc, _)) = self.simple_element_typed(e, "IfcRamp", "STRAIGHT_RUN_RAMP", level, &el.mesh, None) {
                        if let Some(m) = target(doc, e, "material", "Material") {
                            by_material.entry(m.id).or_default().push(ifc);
                        }
                    }
                }
                "CurtainWall" => {
                    let Some(level) = target(doc, e, "level", "Level").map(|l| l.id) else { continue };
                    let _ = self.simple_element_typed(e, "IfcCurtainWall", "NOTDEFINED", level, &el.mesh, Some(&model.materials));
                }
                "Foundation" => {
                    let level = e.props.get("host").and_then(|v| match v {
                        Value::Ref(hid) => doc.get(*hid).and_then(|h| {
                            target(doc, h, "level", "Level").or_else(|| target(doc, h, "base", "Level")).map(|l| l.id)
                        }),
                        _ => None,
                    }).or(default_level);
                    let Some(level) = level else { continue };
                    let predef = match text(doc, e, "kind").unwrap_or("") {
                        "strip" => "STRIP_FOOTING",
                        "pad" => "PAD_FOOTING",
                        _ => "NOTDEFINED",
                    };
                    if let Some((ifc, _)) = self.simple_element_typed(e, "IfcFooting", predef, level, &el.mesh, None) {
                        if let Some(m) = target(doc, e, "material", "Material") {
                            by_material.entry(m.id).or_default().push(ifc);
                        }
                        let mut fprops = Vec::new();
                        if let Some(k) = text(doc, e, "kind") {
                            fprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("kind")), ("NominalValue", scalar_text_param(k))]));
                        }
                        if let Some(Value::Ref(hid)) = e.props.get("host") {
                            fprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("host_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(*hid))))]));
                        }
                        for key in ["width", "depth", "thickness"] {
                            if let Some(v) = num(doc, e, key) {
                                fprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                            }
                        }
                        self.pset_ids(e.id, ifc, "openbim_Foundation", fprops);
                    }
                }
                "Railing" => {
                    let level = target(doc, e, "level", "Level")
                        .map(|l| l.id)
                        .or_else(|| {
                            target(doc, e, "stair", "Stair")
                                .and_then(|s| target(doc, s, "base", "Level"))
                                .map(|l| l.id)
                        })
                        .or(default_level);
                    let Some(level) = level else { continue };
                    if let Some((ifc, _)) = self.simple_element_typed(e, "IfcRailing", "HANDRAIL", level, &el.mesh, None) {
                        if let Some(m) = target(doc, e, "material", "Material") {
                            by_material.entry(m.id).or_default().push(ifc);
                        }
                        let mut rprops = Vec::new();
                        if let Some(s) = target(doc, e, "stair", "Stair") {
                            rprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("stair_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(s.id))))]));
                        }
                        if let Some(side) = text(doc, e, "side") {
                            rprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("side")), ("NominalValue", scalar_text_param(side))]));
                        }
                        if let Some(path) = e.props.get("path") {
                            if let Some(pid) = self.property_of("path", path) {
                                rprops.push(pid);
                            }
                        }
                        for key in ["height", "post_spacing", "rail_radius"] {
                            if let Some(v) = num(doc, e, key) {
                                rprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                            }
                        }
                        self.pset_ids(e.id, ifc, "openbim_Railing", rprops);
                    }
                }
                "Chimney" => {
                    let level = target(doc, e, "level", "Level").map(|l| l.id).or(default_level);
                    let Some(level) = level else { continue };
                    if let Some((ifc, _)) = self.simple_element_typed(e, "IfcChimney", "NOTDEFINED", level, &el.mesh, Some(&model.materials)) {
                        if let Some(m) = target(doc, e, "material", "Material") {
                            by_material.entry(m.id).or_default().push(ifc);
                        }
                        let mut cprops = Vec::new();
                        if let Some(top_lvl) = target(doc, e, "top", "Level") {
                            cprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("top_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(top_lvl.id))))]));
                        }
                        for key in ["height", "x", "y", "width", "depth", "coping_overhang", "flue_count"] {
                            if let Some(v) = num(doc, e, key) {
                                cprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                            }
                        }
                        if let Some(Value::Bool(fl)) = e.props.get("flashing") {
                            cprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("flashing")), ("NominalValue", Param::typed("IfcBoolean", Param::boolean(*fl)))]));
                        }
                        if let Some(cm) = target(doc, e, "coping_material", "Material") {
                            cprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("coping_material_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(cm.id))))]));
                        }
                        self.pset_ids(e.id, ifc, "openbim_Chimney", cprops);
                        self.exported_ifcs.insert(e.id, ifc);
                    }
                }
                "Shape" => self.shape_element(e),
                "ComponentInstance" => self.component_instance(e, &comp_defs, &mut comp_occurrences),
                _ => {}
            }
        }

        // v3 Roof + RoofPlane (aggregated as IfcSlab with PredefinedType = .ROOF.) + RoofOpening.
        struct RoofExport {
            ifc: u64,
            placement: u64,
            elev: f64,
            planes: Vec<EntityId>,
        }
        struct RoofPlaneExport {
            ifc: u64,
            placement: u64,
            elev: f64,
            z_lo: f64,
            z_hi: f64,
            bbox: [f64; 4],
        }
        let mut roof_exports: BTreeMap<EntityId, RoofExport> = BTreeMap::new();
        let mut rp_exports: BTreeMap<EntityId, RoofPlaneExport> = BTreeMap::new();
        for (roof_id, planes) in &roof_planes {
            let Some(roof_ent) = doc.get(*roof_id) else { continue };
            let Some(level) = target(doc, roof_ent, "level", "Level").map(|l| l.id).or(default_level) else { continue };
            let Some((st_pl, elev)) = self.storeys.get(&level).map(|s| (s.placement, s.elevation)) else { continue };
            let roof_pl = self.placement(Some(st_pl), [0.0; 3], [1.0, 0.0]);
            let is_barrel = planes.iter().any(|rp| num(doc, rp, "vault_radius").is_some());
            let roof_predef = if is_barrel { "BARREL_ROOF" } else { "NOTDEFINED" };
            let roof_ifc = self.add_rooted(
                "IfcRoof",
                entity_guid(roof_ent.id),
                &entity_name(roof_ent),
                vec![
                    ("ObjectType", Param::string("Roof")),
                    ("ObjectPlacement", Param::Ref(roof_pl)),
                    ("PredefinedType", Param::enumeration(roof_predef)),
                ],
            );
            self.exported_ifcs.insert(roof_ent.id, roof_ifc);
            if let Some(st) = self.storeys.get_mut(&level) {
                st.contained.push(roof_ifc);
            }
            if let Some(m) = target(doc, roof_ent, "material", "Material") {
                by_material.entry(m.id).or_default().push(roof_ifc);
            }
            let mut rprops = Vec::new();
            for key in ["fascia_depth", "soffit_width", "bargeboard_depth", "rafter_spacing", "rafter_depth"] {
                if let Some(v) = num(doc, roof_ent, key) {
                    rprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                }
            }
            for key in ["gutter", "ridge_cap", "downpipe"] {
                if let Some(Value::Bool(b)) = roof_ent.props.get(key) {
                    rprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcBoolean", Param::boolean(*b)))]));
                }
            }
            if let Some(fr) = text(doc, roof_ent, "framing") {
                rprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("framing")), ("NominalValue", scalar_text_param(fr))]));
            }
            for key in ["fascia_material", "soffit_material", "gutter_material", "framing_material"] {
                if let Some(m) = target(doc, roof_ent, key, "Material") {
                    rprops.push(self.add(
                        "IfcPropertySingleValue",
                        &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(m.id))))],
                    ));
                }
            }
            self.pset_ids(roof_ent.id, roof_ifc, "openbim_Roof", rprops);
            let frame = Frame { o: [0.0, 0.0, elev], u: [1.0, 0.0] };
            let mut children = Vec::new();
            let mut child_ids = Vec::new();
            for rp in planes {
                let Some(rp_el) = model.element(rp.id) else { continue };
                let body_opt = if rp_el.mesh.parts.len() > 1 {
                    styled_brep_of(&rp_el.mesh, &frame, &model.materials, rp_el.mesh.is_closed())
                } else {
                    body_of(&rp_el.mesh, &frame)
                };
                let Some(body) = body_opt else { continue };
                let pl = self.placement(Some(roof_pl), [0.0; 3], [1.0, 0.0]);
                let shape = self.shape(body);
                let rp_ifc = self.add_rooted(
                    "IfcSlab",
                    entity_guid(rp.id),
                    &entity_name(rp),
                    vec![
                        ("ObjectType", Param::string("RoofPlane")),
                        ("ObjectPlacement", Param::Ref(pl)),
                        ("Representation", Param::Ref(shape)),
                        ("PredefinedType", Param::enumeration("ROOF")),
                    ],
                );
                self.exported_ifcs.insert(rp.id, rp_ifc);
                let mut rp_props = Vec::new();
                if let Some(b) = rp.props.get("boundary") {
                    if let Some(pid) = self.property_of("boundary", b) {
                        rp_props.push(pid);
                    }
                }
                for key in ["slope", "angle", "thickness", "eave_elevation", "ridge_elevation", "anchor_edge", "vault_radius"] {
                    if let Some(v) = num(doc, rp, key) {
                        rp_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                    }
                }
                self.pset_ids(rp.id, rp_ifc, "openbim_RoofPlane", rp_props);
                if let Some((lo, hi)) = rp_el.mesh.bounds() {
                    rp_exports.insert(rp.id, RoofPlaneExport {
                        ifc: rp_ifc,
                        placement: pl,
                        elev,
                        z_lo: lo.z,
                        z_hi: hi.z,
                        bbox: [lo.x, lo.y, hi.x, hi.y],
                    });
                }
                children.push(rp_ifc);
                child_ids.push(rp.id);
            }
            // Export parent Roof shared detailing (ridge caps, downpipes, attic framing) as IfcMember children.
            if let Some(roof_el) = model.element(roof_ent.id) {
                for (pi, part) in roof_el.mesh.parts.iter().enumerate() {
                    let Some(pm) = roof_el.mesh.part_mesh(pi) else { continue };
                    let Some(body) = styled_brep_of(&pm, &frame, &model.materials, pm.is_closed()) else { continue };
                    let (obj_type, predef, tag_suffix) = match part.role {
                        bim_model::PartRole::RoofCover => ("RidgeCap", "NOTDEFINED", "ridge_cap"),
                        bim_model::PartRole::Gutter => ("Downpipe", "NOTDEFINED", "downpipe"),
                        _ => ("RoofFraming", "RAFTER", "framing"),
                    };
                    let pl = self.placement(Some(roof_pl), [0.0; 3], [1.0, 0.0]);
                    let shape = self.shape(body);
                    let mem_name = format!("{}_{}", entity_name(roof_ent), tag_suffix);
                    let mem_ifc = self.add_rooted(
                        "IfcMember",
                        derived_guid(&format!("IfcMember/roof/{tag_suffix}/{pi}"), roof_ent.id.0),
                        &mem_name,
                        vec![
                            ("ObjectType", Param::string(obj_type)),
                            ("ObjectPlacement", Param::Ref(pl)),
                            ("Representation", Param::Ref(shape)),
                            ("PredefinedType", Param::enumeration(predef)),
                        ],
                    );
                    children.push(mem_ifc);
                }
            }
            if !children.is_empty() {
                self.aggregate(derived_guid("IfcRelAggregates/roof", roof_ent.id.0), roof_ifc, children);
            }
            roof_exports.insert(roof_ent.id, RoofExport { ifc: roof_ifc, placement: roof_pl, elev, planes: child_ids });
            let first_mesh = planes.first().and_then(|rp| model.element(rp.id)).map(|el| &el.mesh);
            self.coverings(roof_ent, roof_ifc, roof_pl, level, &[("covering", "ROOFING")], None, first_mesh, &mut type_occurrences);
        }

        // RoofOpening -> IfcOpeningElement voiding IfcSlab.ROOF (or IfcRoof if no overlapping plane).
        for ro in doc.entities().filter(|e| e.kind == "RoofOpening") {
            let Some(Value::Ref(host_id)) = ro.props.get("host") else { continue };
            let Some(Value::List(bvals)) = ro.props.get("boundary") else { continue };
            let flat: Vec<f64> = bvals.iter().filter_map(|v| match v { Value::Num(x) if x.is_finite() => Some(*x), _ => None }).collect();
            if flat.len() < 6 || flat.len() % 2 != 0 {
                continue;
            }
            let mut poly: Vec<[f64; 2]> = flat.chunks(2).map(|c| [c[0], c[1]]).collect();
            if ring_area(&poly) < 0.0 {
                poly.reverse();
            }
            if ring_area(&poly) <= PRISM_TOL {
                continue;
            }
            let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
            for &[x, y] in &poly {
                x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y);
            }
            let (target_ifc, parent_pl, elev, z_lo, z_hi) = if let Some(rp) = rp_exports.get(host_id) {
                (rp.ifc, rp.placement, rp.elev, rp.z_lo, rp.z_hi)
            } else if let Some(rx) = roof_exports.get(host_id) {
                let hit_rp = rx.planes.iter().filter_map(|pid| rp_exports.get(pid)).find(|rp| {
                    x0 <= rp.bbox[2] + 1e-4 && x1 >= rp.bbox[0] - 1e-4 && y0 <= rp.bbox[3] + 1e-4 && y1 >= rp.bbox[1] - 1e-4
                });
                if let Some(rp) = hit_rp {
                    (rp.ifc, rp.placement, rp.elev, rp.z_lo, rp.z_hi)
                } else {
                    (rx.ifc, rx.placement, rx.elev, rx.elev, rx.elev + 4.0)
                }
            } else {
                continue;
            };
            let m = 1.0;
            let z0_loc = (z_lo - elev) - m;
            let depth = (z_hi - z_lo) + 2.0 * m;
            let op_pl = self.placement(Some(parent_pl), [0.0; 3], [1.0, 0.0]);
            let shape = self.shape(Body::Prism { poly, z0: z0_loc, depth });
            let op_ifc = self.add_rooted(
                "IfcOpeningElement",
                entity_guid(ro.id),
                &entity_name(ro),
                vec![
                    ("ObjectType", Param::string("RoofOpening")),
                    ("ObjectPlacement", Param::Ref(op_pl)),
                    ("Representation", Param::Ref(shape)),
                    ("PredefinedType", Param::enumeration("OPENING")),
                ],
            );
            self.add_rooted(
                "IfcRelVoidsElement",
                derived_guid("IfcRelVoidsElement", ro.id.0),
                "",
                vec![("RelatingBuildingElement", Param::Ref(target_ifc)), ("RelatedOpeningElement", Param::Ref(op_ifc))],
            );
            let mut ro_props = Vec::new();
            ro_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("host_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(*host_id))))]));
            if let Some(b) = ro.props.get("boundary") {
                if let Some(pid) = self.property_of("boundary", b) {
                    ro_props.push(pid);
                }
            }
            self.pset_ids(ro.id, op_ifc, "openbim_RoofOpening", ro_props);
        }

        // v2 Stair + StairFlight + StairLanding (IfcSlab with PredefinedType = .LANDING.).
        let mut v2_stairs: Vec<EntityId> = stair_flights.keys().chain(stair_landings.keys()).copied().collect();
        v2_stairs.sort();
        v2_stairs.dedup();
        for stair_id in v2_stairs {
            let Some(stair_ent) = doc.get(stair_id) else { continue };
            let Some(level) = target(doc, stair_ent, "base", "Level").map(|l| l.id).or(default_level) else { continue };
            let Some((st_pl, elev)) = self.storeys.get(&level).map(|s| (s.placement, s.elevation)) else { continue };
            let stair_pl = self.placement(Some(st_pl), [0.0; 3], [1.0, 0.0]);
            let stair_ifc = self.add_rooted(
                "IfcStair",
                entity_guid(stair_ent.id),
                &entity_name(stair_ent),
                vec![
                    ("ObjectType", Param::string("Stair")),
                    ("ObjectPlacement", Param::Ref(stair_pl)),
                    ("PredefinedType", Param::enumeration("STRAIGHT_RUN_STAIR")),
                ],
            );
            if let Some(st) = self.storeys.get_mut(&level) {
                st.contained.push(stair_ifc);
            }
            if let Some(m) = target(doc, stair_ent, "material", "Material") {
                by_material.entry(m.id).or_default().push(stair_ifc);
            }
            let mut st_props = Vec::new();
            if let Some(top_lvl) = target(doc, stair_ent, "top", "Level") {
                st_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("top_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(top_lvl.id))))]));
            }
            if let Some(st_kind) = text(doc, stair_ent, "structure") {
                st_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("structure")), ("NominalValue", scalar_text_param(st_kind))]));
            }
            if let Some(wt) = num(doc, stair_ent, "waist_thickness") {
                st_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("waist_thickness")), ("NominalValue", Param::typed("IfcReal", Param::Real(wt)))]));
            }
            self.pset_ids(stair_ent.id, stair_ifc, "openbim_Stair", st_props);
            let frame = Frame { o: [0.0, 0.0, elev], u: [1.0, 0.0] };
            let mut children = Vec::new();
            if let Some(flights) = stair_flights.get(&stair_id) {
                for fl in flights {
                    let Some(fl_el) = model.element(fl.id) else { continue };
                    let Some(body) = body_of(&fl_el.mesh, &frame) else { continue };
                    let pl = self.placement(Some(stair_pl), [0.0; 3], [1.0, 0.0]);
                    let shape = self.shape(body);
                    let mut attrs = vec![
                        ("ObjectType", Param::string("StairFlight")),
                        ("ObjectPlacement", Param::Ref(pl)),
                        ("Representation", Param::Ref(shape)),
                        ("PredefinedType", Param::enumeration("STRAIGHT")),
                    ];
                    if let Some(r) = num(doc, fl, "riser_count") {
                        let ri = r.round() as i64;
                        if ri > 0 {
                            attrs.push(("NumberOfRisers", Param::Integer(ri)));
                            attrs.push(("NumberOfTreads", Param::Integer((ri - 1).max(0))));
                        }
                    }
                    if let Some(rh) = num(doc, fl, "riser_height") {
                        attrs.push(("RiserHeight", Param::Real(rh)));
                    }
                    if let Some(tr) = num(doc, fl, "tread") {
                        attrs.push(("TreadLength", Param::Real(tr)));
                    }
                    let fl_ifc = self.add_rooted("IfcStairFlight", entity_guid(fl.id), &entity_name(fl), attrs);
                    let mut fl_props = Vec::new();
                    for key in ["x", "y", "z", "angle", "width", "riser_count", "riser_height", "tread"] {
                        if let Some(v) = num(doc, fl, key) {
                            fl_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                        }
                    }
                    self.pset_ids(fl.id, fl_ifc, "openbim_StairFlight", fl_props);
                    children.push(fl_ifc);
                }
            }
            if let Some(landings) = stair_landings.get(&stair_id) {
                for ln in landings {
                    let Some(ln_el) = model.element(ln.id) else { continue };
                    let body_opt = if ln_el.mesh.parts.len() > 1 {
                        styled_brep_of(&ln_el.mesh, &frame, &model.materials, ln_el.mesh.is_closed())
                    } else {
                        body_of(&ln_el.mesh, &frame)
                    };
                    let Some(body) = body_opt else { continue };
                    let pl = self.placement(Some(stair_pl), [0.0; 3], [1.0, 0.0]);
                    let shape = self.shape(body);
                    let ln_ifc = self.add_rooted(
                        "IfcSlab",
                        entity_guid(ln.id),
                        &entity_name(ln),
                        vec![
                            ("ObjectType", Param::string("StairLanding")),
                            ("ObjectPlacement", Param::Ref(pl)),
                            ("Representation", Param::Ref(shape)),
                            ("PredefinedType", Param::enumeration("LANDING")),
                        ],
                    );
                    let mut ln_props = Vec::new();
                    if let Some(b) = ln.props.get("boundary") {
                        if let Some(pid) = self.property_of("boundary", b) {
                            ln_props.push(pid);
                        }
                    }
                    for key in ["elevation", "thickness"] {
                        if let Some(v) = num(doc, ln, key) {
                            ln_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                        }
                    }
                    if let Some(sup) = text(doc, ln, "support") {
                        ln_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("support")), ("NominalValue", scalar_text_param(sup))]));
                    }
                    self.pset_ids(ln.id, ln_ifc, "openbim_StairLanding", ln_props);
                    children.push(ln_ifc);
                }
            }
            if !children.is_empty() {
                self.aggregate(derived_guid("IfcRelAggregates/stair", stair_ent.id.0), stair_ifc, children);
            }
        }

        for (def_id, occs) in &comp_occurrences {
            if let Some(def_out) = comp_defs.get(def_id) {
                self.add_rooted(
                    "IfcRelDefinesByType",
                    derived_guid("IfcRelDefinesByType", def_id.0),
                    "",
                    vec![("RelatedObjects", Param::refs(occs.iter().copied())), ("RelatingType", Param::Ref(def_out.type_ifc))],
                );
            }
        }

        // Openings and their fillings.
        for e in doc.entities().filter(|e| e.kind == "Opening") {
            let Some(host) = target(doc, e, "host", "Wall") else { continue };
            let Some(w) = walls.get(&host.id) else { continue };
            self.opening(e, w, &model, &mut type_occurrences);
        }

        // MEP systems, ports, routed segments, port connectivity and electrical circuits.
        self.export_mep(&model, bld_pl, building, default_level, &mut by_material);

        // Wall materials: one layer set (and usage) per WallType.
        for (wt_id, ifcs) in &walls_by_type {
            let Some(wt) = doc.get(*wt_id) else { continue };
            self.layer_set(doc, wt, ifcs.clone());
        }
        for (m_id, ifcs) in &by_material {
            let Some(m) = doc.get(*m_id) else { continue };
            let name = text(doc, m, "name").map(str::to_string).unwrap_or_else(|| entity_name(m));
            let mat = self.material(&name);
            self.add_rooted(
                "IfcRelAssociatesMaterial",
                derived_guid("IfcRelAssociatesMaterial", m_id.0),
                &name,
                vec![("RelatedObjects", Param::refs(ifcs.clone())), ("RelatingMaterial", Param::Ref(mat))],
            );
        }
        self.export_material_properties(building);

        // Spaces (3D IfcExtrudedAreaSolid + Qto_SpaceBaseQuantities subtracting SlabOpenings).
        self.export_spaces();

        // SectionMarkers and DetailMarkers -> IfcAnnotation with openbim_* psets.
        let mut annotations = Vec::new();
        for sm in doc.entities().filter(|e| e.kind == "SectionMarker") {
            let label = text(doc, sm, "label").map(str::to_string).unwrap_or_else(|| entity_name(sm));
            let pl = self.placement(Some(bld_pl), [0.0; 3], [1.0, 0.0]);
            let mut attrs = vec![
                ("ObjectType", Param::string("SectionMarker")),
                ("ObjectPlacement", Param::Ref(pl)),
                ("PredefinedType", Param::enumeration("SYMBOL")),
            ];
            if let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                (num(doc, sm, "x1"), num(doc, sm, "y1"), num(doc, sm, "x2"), num(doc, sm, "y2"))
            {
                let p0 = self.point2([x1, y1]);
                let p1 = self.point2([x2, y2]);
                let line = self.add("IfcPolyline", &[("Points", Param::refs([p0, p1]))]);
                let ctx = self.axis_ctx;
                let rep = self.add(
                    "IfcShapeRepresentation",
                    &[
                        ("ContextOfItems", Param::Ref(ctx)),
                        ("RepresentationIdentifier", Param::string("Axis")),
                        ("RepresentationType", Param::string("Curve2D")),
                        ("Items", Param::refs([line])),
                    ],
                );
                let shape = self.add("IfcProductDefinitionShape", &[("Representations", Param::refs([rep]))]);
                attrs.push(("Representation", Param::Ref(shape)));
            }
            let ann = self.add_rooted("IfcAnnotation", entity_guid(sm.id), &label, attrs);
            let mut sm_props = Vec::new();
            for key in ["label", "direction", "sheet_ref", "view"] {
                if let Some(s) = text(doc, sm, key) {
                    sm_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", scalar_text_param(s))]));
                }
            }
            for key in ["x1", "y1", "x2", "y2"] {
                if let Some(v) = num(doc, sm, key) {
                    sm_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                }
            }
            self.pset_ids(sm.id, ann, "openbim_SectionMarker", sm_props);
            annotations.push(ann);
        }
        for dm in doc.entities().filter(|e| e.kind == "DetailMarker") {
            let label = text(doc, dm, "label").map(str::to_string).unwrap_or_else(|| entity_name(dm));
            let pl = self.placement(Some(bld_pl), [0.0; 3], [1.0, 0.0]);
            let mut attrs = vec![
                ("ObjectType", Param::string("DetailMarker")),
                ("ObjectPlacement", Param::Ref(pl)),
                ("PredefinedType", Param::enumeration("SYMBOL")),
            ];
            if let (Some(x), Some(y), Some(w), Some(h)) =
                (num(doc, dm, "x"), num(doc, dm, "y"), num(doc, dm, "w"), num(doc, dm, "h"))
            {
                let p0 = self.point2([x, y]);
                let p1 = self.point2([x + w, y]);
                let p2 = self.point2([x + w, y + h]);
                let p3 = self.point2([x, y + h]);
                let rect = self.add("IfcPolyline", &[("Points", Param::refs([p0, p1, p2, p3, p0]))]);
                let ctx = self.axis_ctx;
                let rep = self.add(
                    "IfcShapeRepresentation",
                    &[
                        ("ContextOfItems", Param::Ref(ctx)),
                        ("RepresentationIdentifier", Param::string("Axis")),
                        ("RepresentationType", Param::string("Curve2D")),
                        ("Items", Param::refs([rect])),
                    ],
                );
                let shape = self.add("IfcProductDefinitionShape", &[("Representations", Param::refs([rep]))]);
                attrs.push(("Representation", Param::Ref(shape)));
            }
            let ann = self.add_rooted("IfcAnnotation", entity_guid(dm.id), &label, attrs);
            let mut dm_props = Vec::new();
            for key in ["label", "view", "sheet_ref"] {
                if let Some(s) = text(doc, dm, key) {
                    dm_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", scalar_text_param(s))]));
                }
            }
            for key in ["x", "y", "w", "h", "scale"] {
                if let Some(v) = num(doc, dm, key) {
                    dm_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                }
            }
            self.pset_ids(dm.id, ann, "openbim_DetailMarker", dm_props);
            annotations.push(ann);
        }
        if !annotations.is_empty() {
            self.add_rooted(
                "IfcRelContainedInSpatialStructure",
                derived_guid("IfcRelContainedInSpatialStructure/annotations", key),
                "",
                vec![("RelatedElements", Param::refs(annotations)), ("RelatingStructure", Param::Ref(building))],
            );
        }

        // AssemblyDefinition (IfcElementAssemblyType) & AssemblyInstance (IfcElementAssembly).
        self.export_assemblies(&model, bld_pl, building, default_level);

        // ScheduleTask (IfcTask, IfcTaskTime, IfcRelSequence, IfcRelAssignsToProcess).
        self.export_schedule_tasks();

        // Extension entities (with or without geometry templates).
        for e in doc.entities() {
            if let Some((pkg, short)) = extension_kind(self.kinds, &e.kind) {
                self.extension_element(e, pkg, short, model.element(e.id).map(|el| &el.mesh));
            }
        }

        // Catalogue products as type objects linked to their occurrences.
        for e in doc.entities().filter(|e| e.kind == "Product") {
            self.product(e, type_occurrences.get(&e.id).map(Vec::as_slice).unwrap_or(&[]));
        }

        // Spatial containment.
        let ids: Vec<EntityId> = self.storeys.keys().copied().collect();
        for id in ids {
            let (st, contained, spaces) = {
                let s = &self.storeys[&id];
                (s.ifc, s.contained.clone(), s.spaces.clone())
            };
            if !contained.is_empty() {
                self.add_rooted(
                    "IfcRelContainedInSpatialStructure",
                    derived_guid("IfcRelContainedInSpatialStructure", id.0),
                    "",
                    vec![("RelatedElements", Param::refs(contained)), ("RelatingStructure", Param::Ref(st))],
                );
            }
            if !spaces.is_empty() {
                self.aggregate(derived_guid("IfcRelAggregates/storey", id.0), st, spaces);
            }
        }
    }

    fn aggregate(&mut self, gid: String, parent: u64, children: Vec<u64>) -> u64 {
        self.add_rooted("IfcRelAggregates", gid, "", vec![("RelatingObject", Param::Ref(parent)), ("RelatedObjects", Param::refs(children))])
    }

    fn material(&mut self, name: &str) -> u64 {
        if let Some(&m) = self.materials.get(name) {
            return m;
        }
        let m = self.add("IfcMaterial", &[("Name", Param::string(name))]);
        self.materials.insert(name.to_string(), m);
        m
    }

    /// `Pset_*Common` with the given properties, assigned to `object`.
    fn pset(&mut self, owner: EntityId, object: u64, name: &str, props: Vec<(&str, Param)>) {
        let props: Vec<u64> = props
            .into_iter()
            .map(|(n, v)| self.add("IfcPropertySingleValue", &[("Name", Param::string(n)), ("NominalValue", v)]))
            .collect();
        let ps = self.add_rooted("IfcPropertySet", derived_guid(name, owner.0), name, vec![("HasProperties", Param::refs(props))]);
        self.add_rooted(
            "IfcRelDefinesByProperties",
            derived_guid(&format!("IfcRelDefinesByProperties/{name}"), owner.0),
            "",
            vec![("RelatedObjects", Param::refs([object])), ("RelatingPropertyDefinition", Param::Ref(ps))],
        );
    }

    fn property_of(&mut self, name: &str, value: &Value) -> Option<u64> {
        match value {
            Value::List(items) => {
                let vals: Vec<Param> = items.iter().filter_map(scalar_value).collect();
                if !items.is_empty() && vals.is_empty() {
                    return None;
                }
                let list_param = if vals.is_empty() { Param::Unset } else { Param::List(vals) };
                Some(self.add("IfcPropertyListValue", &[("Name", Param::string(name)), ("ListValues", list_param)]))
            }
            other => {
                let nominal = scalar_value(other)?;
                Some(self.add("IfcPropertySingleValue", &[("Name", Param::string(name)), ("NominalValue", nominal)]))
            }
        }
    }

    /// Creates an `IfcPropertySet` from property instance ids (when non-empty).
    fn make_pset(&mut self, owner: EntityId, name: &str, prop_ids: Vec<u64>) -> Option<u64> {
        if prop_ids.is_empty() {
            return None;
        }
        Some(self.add_rooted("IfcPropertySet", derived_guid(name, owner.0), name, vec![("HasProperties", Param::refs(prop_ids))]))
    }

    /// Creates an `IfcPropertySet` from property instance ids (when non-empty) and assigns it to `object`.
    fn pset_ids(&mut self, owner: EntityId, object: u64, name: &str, prop_ids: Vec<u64>) {
        if let Some(ps) = self.make_pset(owner, name, prop_ids) {
            self.add_rooted(
                "IfcRelDefinesByProperties",
                derived_guid(&format!("IfcRelDefinesByProperties/{name}"), owner.0),
                "",
                vec![("RelatedObjects", Param::refs([object])), ("RelatingPropertyDefinition", Param::Ref(ps))],
            );
        }
    }

    /// Builds an `IfcPropertySet` from a document prop map (skipping `_` keys, `skip` keys and Refs).
    fn pset_from_props(&mut self, owner: EntityId, name: &str, props: &BTreeMap<String, Value>, skip: &[&str]) -> Option<u64> {
        let prop_ids: Vec<u64> = props
            .iter()
            .filter(|(k, _)| !k.starts_with('_') && !skip.contains(&k.as_str()))
            .filter_map(|(k, v)| self.property_of(k, v))
            .collect();
        self.make_pset(owner, name, prop_ids)
    }

    /// Exports an `openbim_Material` `IfcPropertySet` on `building` (and ensures the `IfcMaterial`
    /// exists) for every `Material` entity in the document so physical, PBR optical, and drafting
    /// properties (and original GlobalIds) round-trip identically across STEP and ifcJSON.
    fn export_material_properties(&mut self, building: u64) {
        let doc = self.doc;
        let mats: Vec<&Entity> = doc.entities().filter(|e| e.kind == "Material").collect();
        for m in mats {
            let name = text(doc, m, "name").map(str::to_string).unwrap_or_else(|| entity_name(m));
            let mat_ifc = self.material(&name);
            let mut prop_ids = Vec::new();
            let mut mat_prop_ids = Vec::new();
            let mut push_single = |this: &mut Self, n: &str, v: Param| {
                prop_ids.push(this.add("IfcPropertySingleValue", &[("Name", Param::string(n)), ("NominalValue", v.clone())]));
                mat_prop_ids.push(this.add("IfcPropertySingleValue", &[("Name", Param::string(n)), ("NominalValue", v)]));
            };
            push_single(self, "guid", Param::typed("IfcIdentifier", Param::string(entity_guid(m.id))));
            push_single(self, "name", scalar_text_param(&name));
            for key in [
                "density",
                "conductivity",
                "E",
                "G",
                "fy",
                "fc",
                "bearing_capacity",
                "embodied_carbon",
                "cost_rate",
                "acoustic_rw",
                "solar_absorptance",
                "shgc",
                "join_priority",
                "roughness",
                "metallic",
                "transmission",
                "texture_scale",
            ] {
                if let Some(v) = num(doc, m, key) {
                    push_single(self, key, Param::typed("IfcReal", Param::Real(v)));
                }
            }
            for key in ["texture", "hatch_pattern", "cut_color"] {
                if let Some(s) = text(doc, m, key) {
                    push_single(self, key, scalar_text_param(s));
                }
            }
            if let Some(bc) = m.props.get("base_color") {
                if let Some(pid) = self.property_of("base_color", bc) {
                    prop_ids.push(pid);
                }
                if let Some(pid) = self.property_of("base_color", bc) {
                    mat_prop_ids.push(pid);
                }
            }
            self.pset_ids(m.id, building, "openbim_Material", prop_ids);
            if !mat_prop_ids.is_empty() {
                self.add(
                    "IfcMaterialProperties",
                    &[
                        ("Name", Param::string("openbim_Material")),
                        ("Properties", Param::refs(mat_prop_ids)),
                        ("Material", Param::Ref(mat_ifc)),
                    ],
                );
            }
        }
    }

    /// Exports MEP entities: `MepSystem` (`IfcDistributionSystem`), `Port` (`IfcDistributionPort`),
    /// `Segment` (`IfcPipeSegment` / `IfcDuctSegment` with 3D routed sweep + `Curve3D` axis and
    /// `IfcRelConnectsPorts`), and `Circuit` (`IfcDistributionCircuit`).
    fn export_mep(
        &mut self,
        model: &Model,
        bld_pl: u64,
        building: u64,
        default_level: Option<EntityId>,
        by_material: &mut BTreeMap<EntityId, Vec<u64>>,
    ) {
        let doc = self.doc;

        let service_enum = |svc: &str| -> &'static str {
            match svc {
                "cold_water" => "DOMESTICCOLDWATER",
                "hot_water" => "DOMESTICHOTWATER",
                "drainage" => "DRAINAGE",
                "supply_air" | "return_air" => "VENTILATION",
                "heating" => "HEATING",
                "electrical" => "ELECTRICAL",
                _ => "NOTDEFINED",
            }
        };

        // Track ports used by any Circuit so we can classify electrical ports appropriately.
        let mut circuit_ports: HashSet<EntityId> = HashSet::new();
        for c in doc.entities().filter(|e| e.kind == "Circuit") {
            if let Some(Value::Ref(p)) = c.props.get("panel") {
                circuit_ports.insert(*p);
            }
            if let Some(Value::List(loads)) = c.props.get("loads") {
                for l in loads {
                    if let Value::Ref(p) = l {
                        circuit_ports.insert(*p);
                    }
                }
            }
        }

        // 1. MepSystem -> IfcDistributionSystem.
        let mut sys_ifcs: BTreeMap<EntityId, u64> = BTreeMap::new();
        let mut sys_members: BTreeMap<EntityId, Vec<u64>> = BTreeMap::new();
        for s in doc.entities().filter(|e| e.kind == "MepSystem") {
            let sname = text(doc, s, "name").map(str::to_string).unwrap_or_else(|| entity_name(s));
            let svc = text(doc, s, "service").unwrap_or("");
            let sys_ifc = self.add_rooted(
                "IfcDistributionSystem",
                entity_guid(s.id),
                &sname,
                vec![
                    ("ObjectType", Param::string("MepSystem")),
                    ("PredefinedType", Param::enumeration(service_enum(svc))),
                ],
            );
            let mut sprops = Vec::new();
            if !svc.is_empty() {
                sprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("service")), ("NominalValue", scalar_text_param(svc))]));
            }
            if let Some(med) = text(doc, s, "medium") {
                sprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("medium")), ("NominalValue", scalar_text_param(med))]));
            }
            for key in ["density", "viscosity"] {
                if let Some(v) = num(doc, s, key) {
                    sprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                }
            }
            self.pset_ids(s.id, sys_ifc, "openbim_MepSystem", sprops);
            sys_ifcs.insert(s.id, sys_ifc);
        }

        // 2. Port -> IfcDistributionPort.
        let mut port_info: BTreeMap<EntityId, (u64, [f64; 3], &'static str, &'static str)> = BTreeMap::new();
        for p in doc.entities().filter(|e| e.kind == "Port") {
            let xyz = [
                num(doc, p, "x").unwrap_or(0.0),
                num(doc, p, "y").unwrap_or(0.0),
                num(doc, p, "z").unwrap_or(0.0),
            ];
            let pkind = text(doc, p, "kind").unwrap_or("");
            let flow_dir = match pkind {
                "source" => "SOURCE",
                "sink" => "SINK",
                "junction" => "SOURCEANDSINK",
                _ => "NOTDEFINED",
            };
            let sys_ent = target(doc, p, "system", "MepSystem");
            let svc = sys_ent.and_then(|s| text(doc, s, "service")).unwrap_or("");
            let med = sys_ent.and_then(|s| text(doc, s, "medium")).unwrap_or("");
            let is_elec = circuit_ports.contains(&p.id) || svc == "electrical" || med == "electricity";
            let port_predef = if is_elec {
                "CABLE"
            } else if med == "air" || matches!(svc, "supply_air" | "return_air") {
                "DUCT"
            } else if med == "water" || matches!(svc, "cold_water" | "hot_water" | "drainage" | "heating") {
                "PIPE"
            } else {
                "NOTDEFINED"
            };
            let sys_type = if is_elec { "ELECTRICAL" } else { service_enum(svc) };
            let pl = self.placement(Some(bld_pl), xyz, [1.0, 0.0]);
            let port_ifc = self.add_rooted(
                "IfcDistributionPort",
                entity_guid(p.id),
                &entity_name(p),
                vec![
                    ("ObjectType", Param::string("Port")),
                    ("ObjectPlacement", Param::Ref(pl)),
                    ("FlowDirection", Param::enumeration(flow_dir)),
                    ("PredefinedType", Param::enumeration(port_predef)),
                    ("SystemType", Param::enumeration(sys_type)),
                ],
            );
            let mut pprops = Vec::new();
            if !pkind.is_empty() {
                pprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("kind")), ("NominalValue", scalar_text_param(pkind))]));
            }
            for key in ["flow", "pressure"] {
                if let Some(v) = num(doc, p, key) {
                    pprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                }
            }
            if let Some(s) = sys_ent {
                pprops.push(self.add(
                    "IfcPropertySingleValue",
                    &[("Name", Param::string("system_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(s.id))))],
                ));
                sys_members.entry(s.id).or_default().push(port_ifc);
            }
            self.pset_ids(p.id, port_ifc, "openbim_Port", pprops);
            port_info.insert(p.id, (port_ifc, xyz, port_predef, sys_type));
        }

        // 3. Segment -> IfcPipeSegment / IfcDuctSegment + routed polyline sweep + IfcRelConnectsPorts.
        let mut used_relating: HashSet<u64> = HashSet::new();
        let mut used_related: HashSet<u64> = HashSet::new();
        let mut building_contained: Vec<u64> = Vec::new();

        for seg in doc.entities().filter(|e| e.kind == "Segment") {
            let Some(from_ent) = target(doc, seg, "from", "Port") else { continue };
            let Some(to_ent) = target(doc, seg, "to", "Port") else { continue };
            let Some(&(from_ifc, from_xyz, from_predef, from_systype)) = port_info.get(&from_ent.id) else { continue };
            let Some(&(to_ifc, to_xyz, to_predef, to_systype)) = port_info.get(&to_ent.id) else { continue };

            let sys_ent = target(doc, from_ent, "system", "MepSystem").or_else(|| target(doc, to_ent, "system", "MepSystem"));
            let svc = text(doc, seg, "service").or_else(|| sys_ent.and_then(|s| text(doc, s, "service"))).unwrap_or("");
            let med = sys_ent.and_then(|s| text(doc, s, "medium")).unwrap_or("");
            let shape_kind = text(doc, seg, "shape").unwrap_or("round");
            let is_duct = matches!(svc, "supply_air" | "return_air")
                || (svc.is_empty() && med == "air")
                || (shape_kind == "rect" && !matches!(svc, "cold_water" | "hot_water" | "drainage" | "heating"));
            let class = if is_duct { "IfcDuctSegment" } else { "IfcPipeSegment" };

            // Assemble 3D routed centerline polyline: [from_xyz, ...waypoints, to_xyz].
            let mut route_pts: Vec<[f64; 3]> = vec![from_xyz];
            if let Some(Value::List(wps)) = seg.props.get("waypoints") {
                let coords: Vec<f64> = wps.iter().filter_map(|v| if let Value::Num(x) = v { Some(*x) } else { None }).collect();
                for c in coords.chunks_exact(3) {
                    route_pts.push([c[0], c[1], c[2]]);
                }
            }
            route_pts.push(to_xyz);

            // Pick containing storey (highest storey <= min z, else default_level, else building).
            let min_z = route_pts.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
            let storey_id = self
                .storeys
                .iter()
                .filter(|(_, s)| s.elevation <= min_z + 1e-6)
                .max_by(|a, b| a.1.elevation.total_cmp(&b.1.elevation).then(a.0.cmp(b.0)))
                .map(|(id, _)| *id)
                .or(default_level);
            let (parent_pl, elev) = storey_id
                .and_then(|lid| self.storeys.get(&lid).map(|s| (s.placement, s.elevation)))
                .unwrap_or((bld_pl, 0.0));
            let frame = Frame { o: [0.0, 0.0, elev], u: [1.0, 0.0] };
            let seg_pl = self.placement(Some(parent_pl), [0.0; 3], [1.0, 0.0]);

            let body = model.element(seg.id).and_then(|el| body_of(&el.mesh, &frame));
            let local_route: Vec<[f64; 3]> = route_pts.iter().map(|&p| frame.local(p)).collect();
            let rep = self.segment_shape(body, &local_route);

            let mut attrs = vec![
                ("ObjectType", Param::string("Segment")),
                ("ObjectPlacement", Param::Ref(seg_pl)),
                ("PredefinedType", Param::enumeration("RIGIDSEGMENT")),
            ];
            if let Some(r) = rep {
                attrs.push(("Representation", Param::Ref(r)));
            }
            let seg_ifc = self.add_rooted(class, entity_guid(seg.id), &entity_name(seg), attrs);

            if let Some(lid) = storey_id {
                if let Some(st) = self.storeys.get_mut(&lid) {
                    st.contained.push(seg_ifc);
                }
            } else {
                building_contained.push(seg_ifc);
            }
            if let Some(s) = sys_ent {
                sys_members.entry(s.id).or_default().push(seg_ifc);
            }
            if let Some(m) = target(doc, seg, "material", "Material") {
                by_material.entry(m.id).or_default().push(seg_ifc);
            }

            // Connect ports with IfcRelConnectsPorts while respecting IFC4 [0:1] ConnectedTo / ConnectedFrom.
            let mut nested_ports: Vec<u64> = Vec::new();
            let rel_from = if !used_relating.contains(&from_ifc) {
                from_ifc
            } else {
                let apl = self.placement(Some(bld_pl), from_xyz, [1.0, 0.0]);
                let ap = self.add_rooted(
                    "IfcDistributionPort",
                    derived_guid("IfcDistributionPort/from", seg.id.0),
                    &format!("{}:from", entity_name(seg)),
                    vec![
                        ("ObjectType", Param::string("JunctionPort")),
                        ("ObjectPlacement", Param::Ref(apl)),
                        ("FlowDirection", Param::enumeration("SOURCE")),
                        ("PredefinedType", Param::enumeration(from_predef)),
                        ("SystemType", Param::enumeration(from_systype)),
                    ],
                );
                nested_ports.push(ap);
                ap
            };
            let rel_to = if !used_related.contains(&to_ifc) && to_ifc != rel_from {
                to_ifc
            } else {
                let apl = self.placement(Some(bld_pl), to_xyz, [1.0, 0.0]);
                let ap = self.add_rooted(
                    "IfcDistributionPort",
                    derived_guid("IfcDistributionPort/to", seg.id.0),
                    &format!("{}:to", entity_name(seg)),
                    vec![
                        ("ObjectType", Param::string("JunctionPort")),
                        ("ObjectPlacement", Param::Ref(apl)),
                        ("FlowDirection", Param::enumeration("SINK")),
                        ("PredefinedType", Param::enumeration(to_predef)),
                        ("SystemType", Param::enumeration(to_systype)),
                    ],
                );
                nested_ports.push(ap);
                ap
            };
            if !nested_ports.is_empty() {
                self.add_rooted(
                    "IfcRelNests",
                    derived_guid("IfcRelNests", seg.id.0),
                    "",
                    vec![("RelatingObject", Param::Ref(seg_ifc)), ("RelatedObjects", Param::refs(nested_ports))],
                );
            }
            used_relating.insert(rel_from);
            used_related.insert(rel_to);
            self.add_rooted(
                "IfcRelConnectsPorts",
                derived_guid("IfcRelConnectsPorts", seg.id.0),
                "",
                vec![
                    ("RelatingPort", Param::Ref(rel_from)),
                    ("RelatedPort", Param::Ref(rel_to)),
                    ("RealizingElement", Param::Ref(seg_ifc)),
                ],
            );

            // Parametric segment properties for lossless round-trip.
            let mut seg_props = Vec::new();
            seg_props.push(self.add(
                "IfcPropertySingleValue",
                &[("Name", Param::string("from_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(from_ent.id))))],
            ));
            seg_props.push(self.add(
                "IfcPropertySingleValue",
                &[("Name", Param::string("to_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(to_ent.id))))],
            ));
            seg_props.push(self.add(
                "IfcPropertySingleValue",
                &[("Name", Param::string("shape")), ("NominalValue", scalar_text_param(shape_kind))],
            ));
            for key in ["diameter", "width", "height", "slope", "invert_start", "invert_end", "roughness", "minor_k"] {
                if let Some(v) = num(doc, seg, key) {
                    seg_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                }
            }
            if let Some(fit) = seg.props.get("fittings") {
                if let Some(pid) = self.property_of("fittings", fit) {
                    seg_props.push(pid);
                }
            }
            if !svc.is_empty() {
                seg_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("service")), ("NominalValue", scalar_text_param(svc))]));
            }
            if let Some(wps) = seg.props.get("waypoints") {
                if let Some(pid) = self.property_of("waypoints", wps) {
                    seg_props.push(pid);
                }
            }
            self.pset_ids(seg.id, seg_ifc, "openbim_Segment", seg_props);
            self.exported_ifcs.insert(seg.id, seg_ifc);
        }

        // 3b. Panelboard -> IfcElectricDistributionBoard.
        let mut panelboard_ifcs: BTreeMap<EntityId, u64> = BTreeMap::new();
        for pb in doc.entities().filter(|e| e.kind == "Panelboard") {
            let sys_ent = target(doc, pb, "system", "MepSystem");
            let lvl_ent = target(doc, pb, "level", "Level");
            let storey_id = lvl_ent.map(|l| l.id).or(default_level);
            let (parent_pl, elev) = storey_id
                .and_then(|lid| self.storeys.get(&lid).map(|s| (s.placement, s.elevation)))
                .unwrap_or((bld_pl, 0.0));
            let x = num(doc, pb, "x").unwrap_or(0.0);
            let y = num(doc, pb, "y").unwrap_or(0.0);
            let z = num(doc, pb, "z").unwrap_or(elev);
            let pl = self.placement(Some(parent_pl), [x, y, z - elev], [1.0, 0.0]);
            let body = Body::Prism {
                poly: vec![[-0.3, -0.125], [0.3, -0.125], [0.3, 0.125], [-0.3, 0.125]],
                z0: -0.4,
                depth: 0.8,
            };
            let shape = self.shape(body);
            let pb_ifc = self.add_rooted(
                "IfcElectricDistributionBoard",
                entity_guid(pb.id),
                &entity_name(pb),
                vec![
                    ("ObjectType", Param::string("Panelboard")),
                    ("ObjectPlacement", Param::Ref(pl)),
                    ("Representation", Param::Ref(shape)),
                    ("PredefinedType", Param::enumeration("DISTRIBUTIONBOARD")),
                ],
            );
            if let Some(lid) = storey_id {
                if let Some(st) = self.storeys.get_mut(&lid) {
                    st.contained.push(pb_ifc);
                }
            } else {
                building_contained.push(pb_ifc);
            }
            if let Some(s) = sys_ent {
                sys_members.entry(s.id).or_default().push(pb_ifc);
            }
            let mut pb_props = Vec::new();
            if let Some(s) = sys_ent {
                pb_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("system_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(s.id))))]));
            }
            if let Some(l) = lvl_ent {
                pb_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("level_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(l.id))))]));
            }
            for key in ["x", "y", "z", "voltage", "max_amps", "demand_factor", "phases", "circuit_breaker_amps"] {
                if let Some(v) = num(doc, pb, key) {
                    pb_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                }
            }
            self.pset_ids(pb.id, pb_ifc, "openbim_Panelboard", pb_props);
            panelboard_ifcs.insert(pb.id, pb_ifc);
            self.exported_ifcs.insert(pb.id, pb_ifc);
        }

        if !building_contained.is_empty() {
            self.add_rooted(
                "IfcRelContainedInSpatialStructure",
                derived_guid("IfcRelContainedInSpatialStructure/mep_building", self.doc_key),
                "",
                vec![("RelatedElements", Param::refs(building_contained)), ("RelatingStructure", Param::Ref(building))],
            );
        }

        // 4. Assign system members via IfcRelAssignsToGroup.
        for (sys_id, members) in sys_members {
            if members.is_empty() {
                continue;
            }
            if let Some(&sys_ifc) = sys_ifcs.get(&sys_id) {
                self.add_rooted(
                    "IfcRelAssignsToGroup",
                    derived_guid("IfcRelAssignsToGroup", sys_id.0),
                    "",
                    vec![("RelatedObjects", Param::refs(members)), ("RelatingGroup", Param::Ref(sys_ifc))],
                );
            }
        }

        // 5. Circuit -> IfcDistributionCircuit (referencing Panelboard / IfcElectricDistributionBoard).
        for cir in doc.entities().filter(|e| e.kind == "Circuit") {
            let cir_ifc = self.add_rooted(
                "IfcDistributionCircuit",
                entity_guid(cir.id),
                &entity_name(cir),
                vec![
                    ("ObjectType", Param::string("Circuit")),
                    ("PredefinedType", Param::enumeration("ELECTRICAL")),
                ],
            );
            let mut related_objs: Vec<u64> = Vec::new();
            let mut seen_objs: HashSet<u64> = HashSet::new();
            let mut cprops = Vec::new();
            if let Some(panel) = target(doc, cir, "panel", "Panelboard") {
                cprops.push(self.add(
                    "IfcPropertySingleValue",
                    &[("Name", Param::string("panel_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(panel.id))))],
                ));
                if let Some(&pifc) = panelboard_ifcs.get(&panel.id) {
                    if seen_objs.insert(pifc) {
                        related_objs.push(pifc);
                    }
                }
            }
            if let Some(Value::List(loads)) = cir.props.get("loads") {
                let mut lguids: Vec<Param> = Vec::new();
                for l in loads {
                    if let Value::Ref(lid) = l {
                        lguids.push(Param::typed("IfcIdentifier", Param::string(entity_guid(*lid))));
                        if let Some(&(pifc, _, _, _)) = port_info.get(lid) {
                            if seen_objs.insert(pifc) {
                                related_objs.push(pifc);
                            }
                        }
                    }
                }
                if !lguids.is_empty() {
                    cprops.push(self.add("IfcPropertyListValue", &[("Name", Param::string("load_guids")), ("ListValues", Param::List(lguids))]));
                }
            }
            if let Some(lw) = cir.props.get("load_watts") {
                if let Some(pid) = self.property_of("load_watts", lw) {
                    cprops.push(pid);
                }
            }
            for key in ["voltage", "conductor_area", "resistivity", "length"] {
                if let Some(v) = num(doc, cir, key) {
                    cprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                }
            }
            self.pset_ids(cir.id, cir_ifc, "openbim_Circuit", cprops);
            if !related_objs.is_empty() {
                self.add_rooted(
                    "IfcRelAssignsToGroup",
                    derived_guid("IfcRelAssignsToGroup/circuit", cir.id.0),
                    "",
                    vec![("RelatedObjects", Param::refs(related_objs)), ("RelatingGroup", Param::Ref(cir_ifc))],
                );
            }
        }
    }

    /// Exports `AssemblyDefinition` (`IfcElementAssemblyType`) and `AssemblyInstance`
    /// (`IfcElementAssembly`), preserving template member definitions losslessly.
    fn export_assemblies(&mut self, model: &Model, bld_pl: u64, building: u64, default_level: Option<EntityId>) {
        let doc = self.doc;
        let mut def_ifcs: BTreeMap<EntityId, u64> = BTreeMap::new();
        for def in doc.entities().filter(|e| e.kind == "AssemblyDefinition") {
            let def_name = text(doc, def, "name").map(str::to_string).unwrap_or_else(|| entity_name(def));
            let mut dprops = vec![self.add(
                "IfcPropertySingleValue",
                &[("Name", Param::string("name")), ("NominalValue", scalar_text_param(&def_name))],
            )];
            if let Some(Value::List(members)) = def.props.get("members") {
                let mut mguids = Vec::new();
                for (idx, m) in members.iter().enumerate() {
                    if let Value::Ref(mid) = m {
                        mguids.push(Param::typed("IfcIdentifier", Param::string(entity_guid(*mid))));
                        if let Some(ment) = doc.get(*mid) {
                            let mut pm = serde_json::Map::new();
                            for (k, v) in &ment.props {
                                if !k.starts_with('_') {
                                    pm.insert(k.clone(), value_to_json(doc, v));
                                }
                            }
                            let rec = serde_json::json!({
                                "guid": entity_guid(ment.id),
                                "kind": ment.kind,
                                "props": pm,
                            });
                            dprops.push(self.add(
                                "IfcPropertySingleValue",
                                &[
                                    ("Name", Param::string(format!("member_{idx}"))),
                                    ("NominalValue", Param::typed("IfcText", Param::string(rec.to_string()))),
                                ],
                            ));
                        }
                    }
                }
                if !mguids.is_empty() {
                    dprops.push(self.add("IfcPropertyListValue", &[("Name", Param::string("member_guids")), ("ListValues", Param::List(mguids))]));
                }
            }
            let pset = self.make_pset(def.id, "openbim_AssemblyDefinition", dprops);
            let mut attrs = vec![("PredefinedType", Param::enumeration("NOTDEFINED")), ("Tag", Param::string(entity_name(def)))];
            if let Some(ps) = pset {
                attrs.push(("HasPropertySets", Param::refs([ps])));
            }
            let def_ifc = self.add_rooted("IfcElementAssemblyType", entity_guid(def.id), &def_name, attrs);
            def_ifcs.insert(def.id, def_ifc);
        }

        let mut by_def: BTreeMap<EntityId, Vec<u64>> = BTreeMap::new();
        let mut building_asms = Vec::new();
        for inst in doc.entities().filter(|e| e.kind == "AssemblyInstance") {
            let Some(def) = target(doc, inst, "definition", "AssemblyDefinition") else { continue };
            let lvl_ent = target(doc, inst, "level", "Level");
            let storey_id = lvl_ent.map(|l| l.id).or(default_level);
            let (parent_pl, elev) = storey_id
                .and_then(|lid| self.storeys.get(&lid).map(|s| (s.placement, s.elevation)))
                .unwrap_or((bld_pl, 0.0));
            let pl = self.placement(Some(parent_pl), [0.0; 3], [1.0, 0.0]);
            let def_name = text(doc, def, "name").unwrap_or("Assembly");
            let asm_ifc = self.add_rooted(
                "IfcElementAssembly",
                entity_guid(inst.id),
                &entity_name(inst),
                vec![
                    ("ObjectType", Param::string(def_name)),
                    ("ObjectPlacement", Param::Ref(pl)),
                    ("AssemblyPlace", Param::enumeration("SITE")),
                    ("PredefinedType", Param::enumeration("NOTDEFINED")),
                ],
            );
            // Export expanded instance elements as aggregated child proxies.
            let frame = Frame { o: [0.0, 0.0, elev], u: [1.0, 0.0] };
            let mut children = Vec::new();
            let mut expanded: Vec<&bim_model::Element> = model
                .elements
                .iter()
                .filter(|el| model.element_origins.get(&el.id) == Some(&inst.id))
                .collect();
            expanded.sort_by_key(|el| el.id);
            for (ci, el) in expanded.into_iter().enumerate() {
                let Some(body) = body_of(&el.mesh, &frame) else { continue };
                let cpl = self.placement(Some(pl), [0.0; 3], [1.0, 0.0]);
                let rep = self.shape(body);
                let child_ifc = self.add_rooted(
                    "IfcBuildingElementProxy",
                    derived_guid(&format!("IfcElementAssembly/member/{ci}"), inst.id.0),
                    &el.name,
                    vec![
                        ("ObjectType", Param::string("AssemblyMember")),
                        ("ObjectPlacement", Param::Ref(cpl)),
                        ("Representation", Param::Ref(rep)),
                        ("PredefinedType", Param::enumeration("USERDEFINED")),
                    ],
                );
                children.push(child_ifc);
            }
            if !children.is_empty() {
                self.aggregate(derived_guid("IfcRelAggregates/assembly", inst.id.0), asm_ifc, children);
            }
            let mut iprops = vec![self.add(
                "IfcPropertySingleValue",
                &[("Name", Param::string("definition_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(def.id))))],
            )];
            if let Some(l) = lvl_ent {
                iprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("level_guid")), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(l.id))))]));
            }
            if let Some(tr) = inst.props.get("transform") {
                if let Some(pid) = self.property_of("transform", tr) {
                    iprops.push(pid);
                }
            }
            if let Some(ov) = inst.props.get("overrides") {
                if let Some(pid) = self.property_of("overrides", ov) {
                    iprops.push(pid);
                }
            }
            self.pset_ids(inst.id, asm_ifc, "openbim_AssemblyInstance", iprops);
            if let Some(lid) = storey_id {
                if let Some(st) = self.storeys.get_mut(&lid) {
                    st.contained.push(asm_ifc);
                }
            } else {
                building_asms.push(asm_ifc);
            }
            by_def.entry(def.id).or_default().push(asm_ifc);
            self.exported_ifcs.insert(inst.id, asm_ifc);
        }
        for (def_id, occs) in by_def {
            if let Some(&def_ifc) = def_ifcs.get(&def_id) {
                self.add_rooted(
                    "IfcRelDefinesByType",
                    derived_guid("IfcRelDefinesByType/assembly", def_id.0),
                    "",
                    vec![("RelatedObjects", Param::refs(occs)), ("RelatingType", Param::Ref(def_ifc))],
                );
            }
        }
        if !building_asms.is_empty() {
            self.add_rooted(
                "IfcRelContainedInSpatialStructure",
                derived_guid("IfcRelContainedInSpatialStructure/assemblies", self.doc_key),
                "",
                vec![("RelatedElements", Param::refs(building_asms)), ("RelatingStructure", Param::Ref(building))],
            );
        }
    }

    /// Exports `ScheduleTask` entities as `IfcTask` + `IfcTaskTime`, precedence edges as
    /// `IfcRelSequence`, and `wbs_task` element bindings as `IfcRelAssignsToProcess`.
    fn export_schedule_tasks(&mut self) {
        let doc = self.doc;
        let mut task_ifcs: BTreeMap<EntityId, u64> = BTreeMap::new();
        for task in doc.entities().filter(|e| e.kind == "ScheduleTask") {
            let wbs = text(doc, task, "wbs").map(str::to_string).unwrap_or_else(|| entity_name(task));
            let name = text(doc, task, "name").map(str::to_string).unwrap_or_else(|| entity_name(task));
            let start_day = num(doc, task, "start_day").unwrap_or(0.0);
            let dur_days = num(doc, task, "duration_days").unwrap_or(0.0).max(0.0);
            let task_time = self.add(
                "IfcTaskTime",
                &[
                    ("DurationType", Param::enumeration("WORKTIME")),
                    ("ScheduleDuration", Param::string(iso_duration_days(dur_days))),
                ],
            );
            let task_ifc = self.add_rooted(
                "IfcTask",
                entity_guid(task.id),
                &name,
                vec![
                    ("ObjectType", Param::string("ScheduleTask")),
                    ("Identification", Param::string(wbs.clone())),
                    ("IsMilestone", Param::boolean(dur_days == 0.0)),
                    ("TaskTime", Param::Ref(task_time)),
                    ("PredefinedType", Param::enumeration("CONSTRUCTION")),
                ],
            );
            let mut tprops = vec![
                self.add("IfcPropertySingleValue", &[("Name", Param::string("wbs")), ("NominalValue", scalar_text_param(&wbs))]),
                self.add("IfcPropertySingleValue", &[("Name", Param::string("name")), ("NominalValue", scalar_text_param(&name))]),
                self.add("IfcPropertySingleValue", &[("Name", Param::string("start_day")), ("NominalValue", Param::typed("IfcReal", Param::Real(start_day)))]),
                self.add("IfcPropertySingleValue", &[("Name", Param::string("duration_days")), ("NominalValue", Param::typed("IfcReal", Param::Real(dur_days)))]),
            ];
            if let Some(Value::List(preds)) = task.props.get("predecessors") {
                let pguids: Vec<Param> = preds
                    .iter()
                    .filter_map(|v| match v {
                        Value::Ref(pid) => Some(Param::typed("IfcIdentifier", Param::string(entity_guid(*pid)))),
                        _ => None,
                    })
                    .collect();
                if !pguids.is_empty() {
                    tprops.push(self.add("IfcPropertyListValue", &[("Name", Param::string("predecessor_guids")), ("ListValues", Param::List(pguids))]));
                }
            }
            self.pset_ids(task.id, task_ifc, "openbim_ScheduleTask", tprops);
            task_ifcs.insert(task.id, task_ifc);
        }

        // Predecessor links -> IfcRelSequence.
        for task in doc.entities().filter(|e| e.kind == "ScheduleTask") {
            let Some(&rel_ifc) = task_ifcs.get(&task.id) else { continue };
            if let Some(Value::List(preds)) = task.props.get("predecessors") {
                for (pi, p) in preds.iter().enumerate() {
                    if let Value::Ref(pid) = p {
                        if let Some(&pred_ifc) = task_ifcs.get(pid) {
                            self.add_rooted(
                                "IfcRelSequence",
                                derived_guid(&format!("IfcRelSequence/{pi}"), task.id.0),
                                "",
                                vec![
                                    ("RelatingProcess", Param::Ref(pred_ifc)),
                                    ("RelatedProcess", Param::Ref(rel_ifc)),
                                    ("SequenceType", Param::enumeration("FINISH_START")),
                                ],
                            );
                        }
                    }
                }
            }
        }

        // wbs_task bindings -> IfcRelAssignsToProcess.
        let mut by_task: BTreeMap<EntityId, Vec<u64>> = BTreeMap::new();
        for e in doc.entities() {
            if let Some(Value::Ref(tid)) = e.props.get("wbs_task") {
                if task_ifcs.contains_key(tid) {
                    if let Some(&obj_ifc) = self.exported_ifcs.get(&e.id) {
                        by_task.entry(*tid).or_default().push(obj_ifc);
                    }
                }
            }
        }
        for (tid, objs) in by_task {
            if let Some(&t_ifc) = task_ifcs.get(&tid) {
                self.add_rooted(
                    "IfcRelAssignsToProcess",
                    derived_guid("IfcRelAssignsToProcess", tid.0),
                    "",
                    vec![("RelatedObjects", Param::refs(objs)), ("RelatingProcess", Param::Ref(t_ifc))],
                );
            }
        }
    }

    /// The `Body` and 3D `Axis` (`Curve3D` routed centerline polyline) representations of an MEP segment.
    fn segment_shape(&mut self, body: Option<Body>, route: &[[f64; 3]]) -> Option<u64> {
        let mut reps = Vec::new();
        if let Some(b) = body {
            reps.push(self.body_rep(b));
        }
        if route.len() >= 2 {
            let pts: Vec<u64> = route.iter().map(|&p| self.point3(p)).collect();
            let line = self.add("IfcPolyline", &[("Points", Param::refs(pts))]);
            let ctx = self.axis_ctx;
            let axis_rep = self.add(
                "IfcShapeRepresentation",
                &[
                    ("ContextOfItems", Param::Ref(ctx)),
                    ("RepresentationIdentifier", Param::string("Axis")),
                    ("RepresentationType", Param::string("Curve3D")),
                    ("Items", Param::refs([line])),
                ],
            );
            reps.push(axis_rep);
        }
        if reps.is_empty() {
            return None;
        }
        Some(self.add("IfcProductDefinitionShape", &[("Representations", Param::refs(reps))]))
    }

    /// The `Body` shape representation of `body`.
    fn body_rep(&mut self, body: Body) -> u64 {
        let (item, kind) = match body {
            Body::Prism { poly, z0, depth } => {
                let mut pts: Vec<u64> = poly.iter().map(|&p| self.point2(p)).collect();
                pts.push(pts[0]);
                let line = self.add("IfcPolyline", &[("Points", Param::refs(pts))]);
                let profile =
                    self.add("IfcArbitraryClosedProfileDef", &[("ProfileType", Param::enumeration("AREA")), ("OuterCurve", Param::Ref(line))]);
                let pos = self.axis([0.0, 0.0, z0], [1.0, 0.0]);
                let dz = self.dir_z;
                let solid = self.add(
                    "IfcExtrudedAreaSolid",
                    &[("SweptArea", Param::Ref(profile)), ("Position", Param::Ref(pos)), ("ExtrudedDirection", Param::Ref(dz)), ("Depth", Param::Real(depth))],
                );
                (solid, "SweptSolid")
            }
            Body::PrismWithVoids { poly, holes, z0, depth } => {
                let mut pts: Vec<u64> = poly.iter().map(|&p| self.point2(p)).collect();
                pts.push(pts[0]);
                let outer = self.add("IfcPolyline", &[("Points", Param::refs(pts))]);
                let inner: Vec<u64> = holes
                    .iter()
                    .map(|h| {
                        let mut hpts: Vec<u64> = h.iter().map(|&p| self.point2(p)).collect();
                        hpts.push(hpts[0]);
                        self.add("IfcPolyline", &[("Points", Param::refs(hpts))])
                    })
                    .collect();
                let profile = self.add(
                    "IfcArbitraryProfileDefWithVoids",
                    &[
                        ("ProfileType", Param::enumeration("AREA")),
                        ("OuterCurve", Param::Ref(outer)),
                        ("InnerCurves", Param::refs(inner)),
                    ],
                );
                let pos = self.axis([0.0, 0.0, z0], [1.0, 0.0]);
                let dz = self.dir_z;
                let solid = self.add(
                    "IfcExtrudedAreaSolid",
                    &[("SweptArea", Param::Ref(profile)), ("Position", Param::Ref(pos)), ("ExtrudedDirection", Param::Ref(dz)), ("Depth", Param::Real(depth))],
                );
                (solid, "SweptSolid")
            }
            Body::Brep { points, triangles } => {
                let ids: Vec<u64> = points.iter().map(|&p| self.point3(p)).collect();
                let faces: Vec<u64> = triangles
                    .iter()
                    .map(|t| {
                        let lp = self.add("IfcPolyLoop", &[("Polygon", Param::refs(t.iter().map(|&i| ids[i as usize])))]);
                        let b = self.add("IfcFaceOuterBound", &[("Bound", Param::Ref(lp)), ("Orientation", Param::boolean(true))]);
                        self.add("IfcFace", &[("Bounds", Param::refs([b]))])
                    })
                    .collect();
                let shell = self.add("IfcClosedShell", &[("CfsFaces", Param::refs(faces))]);
                (self.add("IfcFacetedBrep", &[("Outer", Param::Ref(shell))]), "Brep")
            }
            Body::Faces { points, faces, closed, colours } => {
                let mut ids: Vec<Option<u64>> = vec![None; points.len()];
                let mut faces_out = Vec::with_capacity(faces.len());
                for (fi, face) in faces.iter().enumerate() {
                    let mut bounds = Vec::with_capacity(face.len());
                    for (k, lp) in face.iter().enumerate() {
                        let pts: Vec<u64> = lp
                            .iter()
                            .map(|&i| match ids[i] {
                                Some(id) => id,
                                None => {
                                    let id = self.point3(points[i]);
                                    ids[i] = Some(id);
                                    id
                                }
                            })
                            .collect();
                        let poly = self.add("IfcPolyLoop", &[("Polygon", Param::refs(pts))]);
                        let class = if k == 0 { "IfcFaceOuterBound" } else { "IfcFaceBound" };
                        bounds.push(self.add(class, &[("Bound", Param::Ref(poly)), ("Orientation", Param::boolean(true))]));
                    }
                    let face_ifc = self.add("IfcFace", &[("Bounds", Param::refs(bounds))]);
                    if let Some(rgb) = colours.get(fi).copied().flatten() {
                        let style = self.surface_style(rgb);
                        self.add("IfcStyledItem", &[("Item", Param::Ref(face_ifc)), ("Styles", Param::refs([style]))]);
                    }
                    faces_out.push(face_ifc);
                }
                if closed {
                    let shell = self.add("IfcClosedShell", &[("CfsFaces", Param::refs(faces_out))]);
                    (self.add("IfcFacetedBrep", &[("Outer", Param::Ref(shell))]), "Brep")
                } else {
                    let shell = self.add("IfcOpenShell", &[("CfsFaces", Param::refs(faces_out))]);
                    (self.add("IfcShellBasedSurfaceModel", &[("SbsmBoundary", Param::refs([shell]))]), "SurfaceModel")
                }
            }
        };
        let ctx = self.body_ctx;
        self.add(
            "IfcShapeRepresentation",
            &[
                ("ContextOfItems", Param::Ref(ctx)),
                ("RepresentationIdentifier", Param::string("Body")),
                ("RepresentationType", Param::string(kind)),
                ("Items", Param::refs([item])),
            ],
        )
    }

    fn surface_style(&mut self, rgb: [u8; 3]) -> u64 {
        if let Some(&id) = self.surface_styles.get(&rgb) {
            return id;
        }
        let colour = self.add(
            "IfcColourRgb",
            &[
                ("Red", Param::Real(f64::from(rgb[0]) / 255.0)),
                ("Green", Param::Real(f64::from(rgb[1]) / 255.0)),
                ("Blue", Param::Real(f64::from(rgb[2]) / 255.0)),
            ],
        );
        let shading = self.add("IfcSurfaceStyleShading", &[("SurfaceColour", Param::Ref(colour))]);
        let style = self.add("IfcSurfaceStyle", &[("Side", Param::enumeration("BOTH")), ("Styles", Param::refs([shading]))]);
        self.surface_styles.insert(rgb, style);
        style
    }

    /// The body representation of `body`.
    fn shape(&mut self, body: Body) -> u64 {
        let rep = self.body_rep(body);
        self.add("IfcProductDefinitionShape", &[("Representations", Param::refs([rep]))])
    }

    /// The `Body` and `Axis` (`Curve2D` centreline from `(0, 0)` to `(len, 0)` in the wall's
    /// local frame) representations of a parametric wall.
    fn wall_shape(&mut self, body: Body, len: f64, arc_bulge: f64) -> u64 {
        let body_rep = self.body_rep(body);
        let pts: Vec<u64> = arc_wall_axis_points(len, arc_bulge).into_iter().map(|p| self.point2(p)).collect();
        let line = self.add("IfcPolyline", &[("Points", Param::refs(pts))]);
        let ctx = self.axis_ctx;
        let axis_rep = self.add(
            "IfcShapeRepresentation",
            &[
                ("ContextOfItems", Param::Ref(ctx)),
                ("RepresentationIdentifier", Param::string("Axis")),
                ("RepresentationType", Param::string("Curve2D")),
                ("Items", Param::refs([line])),
            ],
        );
        self.add("IfcProductDefinitionShape", &[("Representations", Param::refs([body_rep, axis_rep]))])
    }

    /// A slab, column, beam, roof or furniture item: placed at its storey, body from its mesh in storey coordinates.
    fn simple_element(&mut self, e: &Entity, class: &str, level: EntityId, mesh: &Mesh) -> Option<(u64, u64)> {
        let (st_pl, elev) = self.storeys.get(&level).map(|s| (s.placement, s.elevation))?;
        let frame = Frame { o: [0.0, 0.0, elev], u: [1.0, 0.0] };
        let body = match class {
            "IfcSlab" => slab_prism(self.doc, e, mesh, &frame),
            _ => None,
        };
        let body = match body {
            Some(b) => b,
            None => body_of(mesh, &frame)?,
        };
        let pl = self.placement(Some(st_pl), [0.0; 3], [1.0, 0.0]);
        let shape = self.shape(body);
        let ifc = self.add_rooted(
            class,
            entity_guid(e.id),
            &entity_name(e),
            vec![
                ("ObjectType", Param::string(e.kind.clone())),
                ("ObjectPlacement", Param::Ref(pl)),
                ("Representation", Param::Ref(shape)),
                ("PredefinedType", Param::enumeration(if class == "IfcSlab" { "FLOOR" } else { "NOTDEFINED" })),
            ],
        );
        self.storeys.get_mut(&level)?.contained.push(ifc);
        Some((ifc, pl))
    }

    /// Like [`simple_element`] with an explicit `PredefinedType` and optional `materials` for
    /// styled per-face `IfcFacetedBrep` output (e.g., `IfcCurtainWall` mullions + glass).
    fn simple_element_typed(
        &mut self,
        e: &Entity,
        class: &str,
        predefined: &str,
        level: EntityId,
        mesh: &Mesh,
        materials: Option<&[bim_model::MaterialDef]>,
    ) -> Option<(u64, u64)> {
        let (st_pl, elev) = self.storeys.get(&level).map(|s| (s.placement, s.elevation))?;
        let frame = Frame { o: [0.0, 0.0, elev], u: [1.0, 0.0] };
        let body = match materials {
            Some(mats) => styled_brep_of(mesh, &frame, mats, true)?,
            None => body_of(mesh, &frame)?,
        };
        let pl = self.placement(Some(st_pl), [0.0; 3], [1.0, 0.0]);
        let shape = self.shape(body);
        let ifc = self.add_rooted(
            class,
            entity_guid(e.id),
            &entity_name(e),
            vec![
                ("ObjectType", Param::string(e.kind.clone())),
                ("ObjectPlacement", Param::Ref(pl)),
                ("Representation", Param::Ref(shape)),
                ("PredefinedType", Param::enumeration(predefined)),
            ],
        );
        self.storeys.get_mut(&level)?.contained.push(ifc);
        Some((ifc, pl))
    }

    /// Exports `Grid` entities as a single `IfcGrid` with `IfcGridAxis` UAxes/VAxes,
    /// contained in `building`.
    fn export_grid(&mut self, grids: &[&Entity], bld_pl: u64, building: u64) {
        let doc = self.doc;
        let mut u_axes = Vec::new();
        let mut v_axes = Vec::new();
        let mut axis_tags: Vec<Param> = Vec::new();
        let mut axis_guids: Vec<Param> = Vec::new();
        for g in grids {
            let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                (num(doc, g, "x1"), num(doc, g, "y1"), num(doc, g, "x2"), num(doc, g, "y2"))
            else {
                continue;
            };
            let tag = text(doc, g, "label").map(str::to_string).unwrap_or_else(|| entity_name(g));
            let p0 = self.point2([x1, y1]);
            let p1 = self.point2([x2, y2]);
            let curve = self.add("IfcPolyline", &[("Points", Param::refs([p0, p1]))]);
            let axis = self.add(
                "IfcGridAxis",
                &[("AxisTag", Param::string(tag.clone())), ("AxisCurve", Param::Ref(curve)), ("SameSense", Param::boolean(true))],
            );
            axis_tags.push(scalar_text_param(&tag));
            axis_guids.push(Param::typed("IfcIdentifier", Param::string(entity_guid(g.id))));
            if (x2 - x1).abs() >= (y2 - y1).abs() {
                v_axes.push(axis);
            } else {
                u_axes.push(axis);
            }
        }
        if u_axes.is_empty() && v_axes.is_empty() {
            return;
        }
        if u_axes.is_empty() {
            let a = if v_axes.len() >= 2 { v_axes.pop().unwrap() } else { v_axes[0] };
            u_axes.push(a);
        } else if v_axes.is_empty() {
            let a = if u_axes.len() >= 2 { u_axes.pop().unwrap() } else { u_axes[0] };
            v_axes.push(a);
        }
        let pl = self.placement(Some(bld_pl), [0.0; 3], [1.0, 0.0]);
        let key = self.doc_key;
        let grid = self.add_rooted(
            "IfcGrid",
            derived_guid("IfcGrid", key),
            "Grid",
            vec![
                ("ObjectPlacement", Param::Ref(pl)),
                ("UAxes", Param::refs(u_axes)),
                ("VAxes", Param::refs(v_axes)),
                ("PredefinedType", Param::enumeration("RECTANGULAR")),
            ],
        );
        if !axis_guids.is_empty() {
            let p_tags = self.add("IfcPropertyListValue", &[("Name", Param::string("axis_tags")), ("ListValues", Param::List(axis_tags))]);
            let p_guids = self.add("IfcPropertyListValue", &[("Name", Param::string("axis_guids")), ("ListValues", Param::List(axis_guids))]);
            self.pset_ids(EntityId(key), grid, "openbim_Grid", vec![p_tags, p_guids]);
        }
        self.add_rooted(
            "IfcRelContainedInSpatialStructure",
            derived_guid("IfcRelContainedInSpatialStructure/grid", key),
            "",
            vec![("RelatedElements", Param::refs([grid])), ("RelatingStructure", Param::Ref(building))],
        );
    }

    /// A placed `Shape` (spec/sketch.md): when closed, an occurrence of its `classification` class
    /// (`IfcBuildingElementProxy` when absent or not an IFC4 element class) with an
    /// `IfcFacetedBrep`; when open, an `IfcBuildingElementProxy` with an
    /// `IfcShellBasedSurfaceModel`. One `IfcFace` per Shape face (painted faces carry an
    /// `IfcStyledItem`), vertices under the Shape's `transform`, placed at the world origin.
    fn shape_element(&mut self, e: &Entity) {
        let Ok(shape) = bim_sketch::Shape::from_entity(e) else { return };
        if shape.faces.is_empty() {
            return;
        }
        let Some(m) = parse_transform(e) else { return };
        let closed = shape.is_closed();
        let body = shape_body(self.doc, &shape, &m, closed);
        let (class, object_type) = shape_class(self.doc, e, closed);
        let pl = self.world_origin_placement(e);
        let rep = self.shape(body);
        let mut attrs = vec![("ObjectPlacement", Param::Ref(pl)), ("Representation", Param::Ref(rep))];
        if let Some(ot) = object_type {
            attrs.insert(0, ("ObjectType", Param::string(ot)));
        }
        let ifc = self.add_rooted(class, entity_guid(e.id), &entity_name(e), attrs);
        self.contain_in_level(e, ifc);
    }

    /// A `ComponentDefinition`: its occurrence class's type (`IfcBuildingElementProxyType` by
    /// default) carrying the definition's GlobalId and an `IfcRepresentationMap` whose
    /// `MappingOrigin` is the identity placement.
    fn component_definition(&mut self, def: &Entity) -> Option<ComponentDefOut> {
        let shape_ent = target(self.doc, def, "shape", "Shape")?;
        let shape = bim_sketch::Shape::from_entity(shape_ent).ok()?;
        if shape.faces.is_empty() {
            return None;
        }
        let ms = parse_transform(shape_ent)?;
        let closed = shape.is_closed();
        let body = shape_body(self.doc, &shape, &ms, closed);
        let mapped_rep = self.body_rep(body);
        let mapping_origin = self.axis([0.0; 3], [1.0, 0.0]);
        let rep_map = self.add(
            "IfcRepresentationMap",
            &[("MappingOrigin", Param::Ref(mapping_origin)), ("MappedRepresentation", Param::Ref(mapped_rep))],
        );
        let (occ_class, object_type) = shape_class(self.doc, shape_ent, closed);
        let (type_class, mut attrs) = element_type_for(occ_class);
        attrs.push(("RepresentationMaps", Param::refs([rep_map])));
        attrs.push(("Tag", Param::string(entity_name(def))));
        let name = text(self.doc, def, "name").map(str::to_string).unwrap_or_else(|| entity_name(def));
        let type_ifc = self.add_rooted(type_class, entity_guid(def.id), &name, attrs);
        Some(ComponentDefOut { type_ifc, rep_map, occ_class, object_type })
    }

    /// A `ComponentInstance`: an occurrence of its definition Shape's class whose `Body` is an
    /// `IfcMappedItem` of the definition's `IfcRepresentationMap` under the instance `transform`.
    fn component_instance(
        &mut self,
        e: &Entity,
        comp_defs: &BTreeMap<EntityId, ComponentDefOut>,
        comp_occurrences: &mut BTreeMap<EntityId, Vec<u64>>,
    ) {
        let Some(def) = target(self.doc, e, "definition", "ComponentDefinition") else { return };
        let Some(def_out) = comp_defs.get(&def.id) else { return };
        let Some(m) = parse_transform(e) else { return };
        let Some(op) = self.cartesian_transform(&m) else { return };
        let mapped_item = self.add(
            "IfcMappedItem",
            &[("MappingSource", Param::Ref(def_out.rep_map)), ("MappingTarget", Param::Ref(op))],
        );
        let ctx = self.body_ctx;
        let rep = self.add(
            "IfcShapeRepresentation",
            &[
                ("ContextOfItems", Param::Ref(ctx)),
                ("RepresentationIdentifier", Param::string("Body")),
                ("RepresentationType", Param::string("MappedRepresentation")),
                ("Items", Param::refs([mapped_item])),
            ],
        );
        let shape = self.add("IfcProductDefinitionShape", &[("Representations", Param::refs([rep]))]);
        let pl = self.world_origin_placement(e);
        let mut attrs = vec![("ObjectPlacement", Param::Ref(pl)), ("Representation", Param::Ref(shape))];
        if let Some(ot) = &def_out.object_type {
            attrs.insert(0, ("ObjectType", Param::string(ot.clone())));
        }
        let ifc = self.add_rooted(def_out.occ_class, entity_guid(e.id), &entity_name(e), attrs);
        self.contain_in_level(e, ifc);
        comp_occurrences.entry(def.id).or_default().push(ifc);
    }

    fn world_origin_placement(&mut self, e: &Entity) -> u64 {
        let storey = target(self.doc, e, "level", "Level").and_then(|l| self.storeys.get(&l.id).map(|s| (s.placement, s.elevation)));
        match storey {
            Some((st_pl, elev)) => self.placement(Some(st_pl), [0.0, 0.0, -elev], [1.0, 0.0]),
            None => self.placement(None, [0.0; 3], [1.0, 0.0]),
        }
    }

    fn contain_in_level(&mut self, e: &Entity, ifc: u64) {
        if let Some(l) = target(self.doc, e, "level", "Level").map(|l| l.id) {
            if let Some(s) = self.storeys.get_mut(&l) {
                s.contained.push(ifc);
            }
        }
    }

    /// Converts an orthogonal affine column-major 4×4 matrix into an
    /// `IfcCartesianTransformationOperator3D` (or `nonUniform` when axis scales differ).
    fn cartesian_transform(&mut self, m: &[f64; 16]) -> Option<u64> {
        if m[3].abs() > 1e-12 || m[7].abs() > 1e-12 || m[11].abs() > 1e-12 || (m[15] - 1.0).abs() > 1e-12 {
            return None;
        }
        let c0 = [m[0], m[1], m[2]];
        let c1 = [m[4], m[5], m[6]];
        let c2 = [m[8], m[9], m[10]];
        let len = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let (sx, sy, sz) = (len(c0), len(c1), len(c2));
        if !(sx > 0.0 && sy > 0.0 && sz > 0.0) {
            return None;
        }
        let a1 = [c0[0] / sx, c0[1] / sx, c0[2] / sx];
        let a2 = [c1[0] / sy, c1[1] / sy, c1[2] / sy];
        let a3 = [c2[0] / sz, c2[1] / sz, c2[2] / sz];
        if dot(a1, a2).abs() > 1e-9 || dot(a1, a3).abs() > 1e-9 || dot(a2, a3).abs() > 1e-9 {
            return None;
        }
        let d1 = if a1 == [1.0, 0.0, 0.0] { self.dir_x } else { self.direction(&a1) };
        let d2 = self.direction(&a2);
        let d3 = if a3 == [0.0, 0.0, 1.0] { self.dir_z } else { self.direction(&a3) };
        let loc = if [m[12], m[13], m[14]] == [0.0; 3] { self.origin3 } else { self.point3([m[12], m[13], m[14]]) };
        let uniform = (sx - sy).abs() <= 1e-12 * sx.max(sy).max(1.0) && (sx - sz).abs() <= 1e-12 * sx.max(sz).max(1.0);
        if uniform {
            Some(self.add(
                "IfcCartesianTransformationOperator3D",
                &[
                    ("Axis1", Param::Ref(d1)),
                    ("Axis2", Param::Ref(d2)),
                    ("LocalOrigin", Param::Ref(loc)),
                    ("Scale", Param::Real(sx)),
                    ("Axis3", Param::Ref(d3)),
                ],
            ))
        } else {
            Some(self.add(
                "IfcCartesianTransformationOperator3DnonUniform",
                &[
                    ("Axis1", Param::Ref(d1)),
                    ("Axis2", Param::Ref(d2)),
                    ("LocalOrigin", Param::Ref(loc)),
                    ("Scale", Param::Real(sx)),
                    ("Axis3", Param::Ref(d3)),
                    ("Scale2", Param::Real(sy)),
                    ("Scale3", Param::Real(sz)),
                ],
            ))
        }
    }

    /// A wall in its own frame: origin at (x1, y1, base), x along the centreline.
    fn wall(&mut self, e: &Entity, mesh: &Mesh) -> Option<WallOut> {
        let doc = self.doc;
        let level = target(doc, e, "level", "Level")?.id;
        let (st_pl, elev) = self.storeys.get(&level).map(|s| (s.placement, s.elevation))?;
        let (x1, y1, x2, y2) = (num(doc, e, "x1")?, num(doc, e, "y1")?, num(doc, e, "x2")?, num(doc, e, "y2")?);
        let len = ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
        let u = [(x2 - x1) / len, (y2 - y1) / len];
        let wt = target(doc, e, "type", "WallType")?;
        let thickness: f64 = match wt.props.get("layer_thickness") {
            Some(Value::List(l)) => l.iter().map(|v| if let Value::Num(x) = v { *x } else { 0.0 }).sum(),
            _ => return None,
        };
        let zb = mesh.positions.iter().map(|p| p.z).fold(f64::INFINITY, f64::min);
        let frame = Frame { o: [x1, y1, zb], u };
        let body = body_of(mesh, &frame)?;
        let (s_range, height) = match &body {
            Body::Prism { poly, depth, .. } | Body::PrismWithVoids { poly, depth, .. } => (
                [poly.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min), poly.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max)],
                *depth,
            ),
            Body::Brep { points, .. } | Body::Faces { points, .. } => (
                [points.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min), points.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max)],
                points.iter().map(|p| p[2]).fold(f64::NEG_INFINITY, f64::max),
            ),
        };
        let is_brep = matches!(body, Body::Brep { .. } | Body::Faces { .. });
        let arc_bulge = num(doc, e, "arc_bulge").unwrap_or(0.0);
        let pl = self.placement(Some(st_pl), [x1, y1, zb - elev], u);
        let shape = self.wall_shape(body, len, arc_bulge);
        let ifc = self.add_rooted(
            "IfcWall",
            entity_guid(e.id),
            &entity_name(e),
            vec![
                ("ObjectType", Param::string(entity_name(wt))),
                ("ObjectPlacement", Param::Ref(pl)),
                ("Representation", Param::Ref(shape)),
                ("PredefinedType", Param::enumeration("STANDARD")),
            ],
        );
        self.exported_ifcs.insert(e.id, ifc);
        self.storeys.get_mut(&level)?.contained.push(ifc);
        let mut common = vec![("Reference", Param::typed("IfcIdentifier", Param::string(entity_name(wt))))];
        if let Some(fr) = text(doc, e, "fire_rating") {
            common.push(("FireRating", Param::typed("IfcLabel", Param::string(fr))));
        }
        self.pset(e.id, ifc, "Pset_WallCommon", common);
        let has_param = e.props.contains_key("arc_bulge")
            || e.props.contains_key("slant_angle")
            || e.props.contains_key("top_profile")
            || e.props.contains_key("top_attach")
            || e.props.contains_key("grid_a")
            || e.props.contains_key("grid_b")
            || e.props.contains_key("fire_rating");
        if is_brep || wt.props.contains_key("layer_role") || has_param {
            let mut w_props = Vec::new();
            for (key, val) in [
                ("x1", x1),
                ("y1", y1),
                ("x2", x2),
                ("y2", y2),
                ("height", num(doc, e, "height").unwrap_or(height)),
                ("base_offset", num(doc, e, "base_offset").unwrap_or(0.0)),
            ] {
                w_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(val)))]));
            }
            for key in ["arc_bulge", "slant_angle"] {
                if let Some(v) = num(doc, e, key) {
                    w_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
                }
            }
            if let Some(tp) = e.props.get("top_profile") {
                if let Some(pid) = self.property_of("top_profile", tp) {
                    w_props.push(pid);
                }
            }
            if let Some(Value::List(ta)) = e.props.get("top_attach") {
                let guids: Vec<Param> = ta
                    .iter()
                    .filter_map(|v| match v {
                        Value::Ref(rid) => Some(Param::typed("IfcIdentifier", Param::string(entity_guid(*rid)))),
                        _ => None,
                    })
                    .collect();
                if !guids.is_empty() {
                    w_props.push(self.add("IfcPropertyListValue", &[("Name", Param::string("top_attach_guids")), ("ListValues", Param::List(guids))]));
                }
            }
            for (prop_key, out_key) in [("grid_a", "grid_a_guid"), ("grid_b", "grid_b_guid")] {
                if let Some(g) = target(doc, e, prop_key, "Grid") {
                    w_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(out_key)), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(g.id))))]));
                }
            }
            if let Some(fr) = text(doc, e, "fire_rating") {
                w_props.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("fire_rating")), ("NominalValue", scalar_text_param(fr))]));
            }
            if let Some(lr) = wt.props.get("layer_role") {
                if let Some(pid) = self.property_of("layer_role", lr) {
                    w_props.push(pid);
                }
            }
            self.pset_ids(e.id, ifc, "openbim_Wall", w_props);
        }
        Some(WallOut { ifc, placement: pl, frame, thickness, s_range, height, level })
    }

    /// An opening of a wall: the void box, the voids relationship and its 3D door or window.
    fn opening(&mut self, e: &Entity, w: &WallOut, model: &Model, type_occurrences: &mut BTreeMap<EntityId, Vec<u64>>) {
        let doc = self.doc;
        let (Some(offset), Some(width), Some(sill), Some(height)) =
            (num(doc, e, "offset"), num(doc, e, "width"), num(doc, e, "sill"), num(doc, e, "height"))
        else {
            return;
        };
        if !(width > 0.0) || !(height > 0.0) {
            return;
        }
        // The box in wall coordinates, pushed past every wall face it reaches.
        let m = OPENING_MARGIN;
        let eps = 1e-9 * (1.0 + w.s_range[1].abs().max(w.height));
        let s0 = if offset <= w.s_range[0] + eps { offset.min(w.s_range[0]) - m } else { offset };
        let s1 = if offset + width >= w.s_range[1] - eps { (offset + width).max(w.s_range[1]) + m } else { offset + width };
        let z0 = if sill <= eps { sill.min(0.0) - m } else { sill };
        let z1 = if sill + height >= w.height - eps { (sill + height).max(w.height) + m } else { sill + height };
        let half = w.thickness / 2.0 + m;
        let name = entity_name(e);
        let pl = self.placement(Some(w.placement), [offset, 0.0, sill], [1.0, 0.0]);
        let body = Body::Prism {
            poly: vec![[s0 - offset, -half], [s1 - offset, -half], [s1 - offset, half], [s0 - offset, half]],
            z0: z0 - sill,
            depth: z1 - z0,
        };
        let shape = self.shape(body);
        let op = self.add_rooted(
            "IfcOpeningElement",
            entity_guid(e.id),
            &name,
            vec![
                ("ObjectPlacement", Param::Ref(pl)),
                ("Representation", Param::Ref(shape)),
                ("PredefinedType", Param::enumeration("OPENING")),
            ],
        );
        self.add_rooted(
            "IfcRelVoidsElement",
            derived_guid("IfcRelVoidsElement", e.id.0),
            "",
            vec![("RelatingBuildingElement", Param::Ref(w.ifc)), ("RelatedOpeningElement", Param::Ref(op))],
        );
        let kind = text(doc, e, "kind").unwrap_or("");
        let (class, pset) = match kind {
            "door" => ("IfcDoor", "Pset_DoorCommon"),
            "window" => ("IfcWindow", "Pset_WindowCommon"),
            _ => return,
        };
        let fpl = self.placement(Some(pl), [0.0; 3], [1.0, 0.0]);
        let mut attrs = vec![
            ("ObjectType", Param::string(kind)),
            ("ObjectPlacement", Param::Ref(fpl)),
            ("OverallHeight", Param::Real(height)),
            ("OverallWidth", Param::Real(width)),
        ];
        let fill_frame = Frame {
            o: [w.frame.o[0] + offset * w.frame.u[0], w.frame.o[1] + offset * w.frame.u[1], w.frame.o[2] + sill],
            u: w.frame.u,
        };
        if let Some(op_el) = model.element(e.id) {
            if let Some(fill_body) = styled_brep_of(&op_el.mesh, &fill_frame, &model.materials, true) {
                let fill_rep = self.shape(fill_body);
                attrs.push(("Representation", Param::Ref(fill_rep)));
            }
        }
        attrs.push(("PredefinedType", Param::enumeration(if class == "IfcDoor" { "DOOR" } else { "WINDOW" })));
        if class == "IfcDoor" {
            if let Some(sw) = text(doc, e, "swing") {
                let op_type = match sw {
                    "left_in" | "left_out" => "SINGLE_SWING_LEFT",
                    "right_in" | "right_out" => "SINGLE_SWING_RIGHT",
                    "double" => "DOUBLE_DOOR_SINGLE_SWING",
                    "sliding" => "SLIDING_TO_LEFT",
                    _ => "NOTDEFINED",
                };
                attrs.push(("OperationType", Param::enumeration(op_type)));
            }
        }
        let tag_opt = text(doc, e, "tag").filter(|s| !s.is_empty());
        if let Some(tag) = tag_opt {
            attrs.push(("Tag", Param::string(tag)));
        }
        let fill = self.add_rooted(class, derived_guid(class, e.id.0), &name, attrs);
        self.add_rooted(
            "IfcRelFillsElement",
            derived_guid("IfcRelFillsElement", e.id.0),
            "",
            vec![("RelatingOpeningElement", Param::Ref(op)), ("RelatedBuildingElement", Param::Ref(fill))],
        );
        if let Some(st) = self.storeys.get_mut(&w.level) {
            st.contained.push(fill);
        }
        let reference = match prop(doc, e, "product") {
            Some(Value::Ref(p)) => doc.get(*p).map(entity_name).unwrap_or_else(|| name.clone()),
            _ => name.clone(),
        };
        let mut ocommon = vec![("Reference", Param::typed("IfcIdentifier", Param::string(reference)))];
        if let Some(fr) = text(doc, e, "fire_rating") {
            ocommon.push(("FireRating", Param::typed("IfcLabel", Param::string(fr))));
        }
        self.pset(e.id, fill, pset, ocommon);
        // Parametric opening props (tag, swing, panel_style, open_angle, mullions, frame/sill/lintel dims, materials, fire_rating).
        let mut oprops = Vec::new();
        for key in ["tag", "swing", "panel_style", "fire_rating"] {
            if let Some(s) = text(doc, e, key) {
                oprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", scalar_text_param(s))]));
            }
        }
        for key in ["open_angle", "glazing_ratio", "mullions_x", "mullions_y", "frame_width", "frame_depth", "sill_projection", "lintel_height"] {
            if let Some(v) = num(doc, e, key) {
                oprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcReal", Param::Real(v)))]));
            }
        }
        for key in ["casement_sash", "lintel"] {
            if let Some(Value::Bool(b)) = prop(doc, e, key) {
                oprops.push(self.add("IfcPropertySingleValue", &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcBoolean", Param::boolean(*b)))]));
            }
        }
        for key in ["frame_material", "leaf_material", "glass_material", "sill_material", "lintel_material"] {
            if let Some(m) = target(doc, e, key, "Material") {
                oprops.push(self.add(
                    "IfcPropertySingleValue",
                    &[("Name", Param::string(key)), ("NominalValue", Param::typed("IfcIdentifier", Param::string(entity_guid(m.id))))],
                ));
            }
        }
        self.pset_ids(e.id, fill, "openbim_Opening", oprops);
        if let Some(p) = target(doc, e, "product", "Product") {
            type_occurrences.entry(p.id).or_default().push(fill);
        }
    }

    /// The WallType's layer set (left layer first) and its usage, associated with its walls.
    /// Layer names are each referenced `Material`'s `name` (`layer_material` is `List[Ref Material]`).
    fn layer_set(&mut self, doc: &Document, wt: &Entity, walls: Vec<u64>) {
        let thick: Vec<f64> = match wt.props.get("layer_thickness") {
            Some(Value::List(l)) => l.iter().map(|v| if let Value::Num(x) = v { *x } else { 0.0 }).collect(),
            _ => return,
        };
        let names: Vec<String> = match wt.props.get("layer_material") {
            Some(Value::List(l)) => l
                .iter()
                .map(|v| match v {
                    Value::Ref(id) => match doc.get(*id).filter(|m| m.kind == "Material") {
                        Some(m) => text(doc, m, "name").map(str::to_string).unwrap_or_else(|| entity_name(m)),
                        None => String::new(),
                    },
                    _ => String::new(),
                })
                .collect(),
            _ => Vec::new(),
        };
        let total: f64 = thick.iter().sum();
        let layers: Vec<u64> = thick
            .iter()
            .enumerate()
            .map(|(i, &t)| {
                let name = names.get(i).cloned().unwrap_or_default();
                let mat = self.material(&name);
                self.add("IfcMaterialLayer", &[("Material", Param::Ref(mat)), ("LayerThickness", Param::Real(t)), ("Name", Param::string(name))])
            })
            .collect();
        let wt_name = entity_name(wt);
        let set = self.add("IfcMaterialLayerSet", &[("MaterialLayers", Param::refs(layers)), ("LayerSetName", Param::string(wt_name.clone()))]);
        // Layers run from the left face (+y in the wall frame) towards −y.
        let usage = self.add(
            "IfcMaterialLayerSetUsage",
            &[
                ("ForLayerSet", Param::Ref(set)),
                ("LayerSetDirection", Param::enumeration("AXIS2")),
                ("DirectionSense", Param::enumeration("NEGATIVE")),
                ("OffsetFromReferenceLine", Param::Real(total / 2.0)),
            ],
        );
        self.add_rooted(
            "IfcRelAssociatesMaterial",
            derived_guid("IfcRelAssociatesMaterial", wt.id.0),
            &wt_name,
            vec![("RelatedObjects", Param::refs(walls)), ("RelatingMaterial", Param::Ref(usage))],
        );
    }

    /// Exports all `Space` entities with derived 3D `IfcExtrudedAreaSolid` room geometry and
    /// `Qto_SpaceBaseQuantities` (subtracting overlapping `SlabOpening`s on the same level).
    fn export_spaces(&mut self) {
        let doc = self.doc;
        let mut by_level: BTreeMap<EntityId, Vec<&Entity>> = BTreeMap::new();
        for e in doc.entities().filter(|e| e.kind == "Space") {
            if let Some(level) = target(doc, e, "level", "Level").map(|l| l.id) {
                by_level.entry(level).or_default().push(e);
            }
        }
        for (level, spaces) in by_level {
            let Some(st_pl) = self.storeys.get(&level).map(|s| s.placement) else { continue };
            let mut level_walls: Vec<([f64; 2], [f64; 2], f64)> = Vec::new();
            let mut min_wall_h = f64::INFINITY;
            for w in doc.entities().filter(|e| e.kind == "Wall") {
                if target(doc, w, "level", "Level").map(|l| l.id) != Some(level) {
                    continue;
                }
                let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                    (num(doc, w, "x1"), num(doc, w, "y1"), num(doc, w, "x2"), num(doc, w, "y2"))
                else {
                    continue;
                };
                let thick: f64 = target(doc, w, "type", "WallType")
                    .and_then(|wt| match wt.props.get("layer_thickness") {
                        Some(Value::List(l)) => Some(l.iter().map(|v| if let Value::Num(x) = v { *x } else { 0.0 }).sum()),
                        _ => None,
                    })
                    .unwrap_or(0.0);
                level_walls.push(([x1, y1], [x2, y2], thick / 2.0));
                if let Some(h) = num(doc, w, "height").filter(|&h| h > 0.0) {
                    min_wall_h = min_wall_h.min(h);
                }
            }
            let space_h = if min_wall_h.is_finite() && min_wall_h > 0.0 { min_wall_h } else { 3.0 };

            let mut slab_openings: Vec<Vec<[f64; 2]>> = Vec::new();
            for so in doc.entities().filter(|e| e.kind == "SlabOpening") {
                let Some(slab) = target(doc, so, "host", "Slab") else { continue };
                if target(doc, slab, "level", "Level").map(|l| l.id) != Some(level) {
                    continue;
                }
                if let Some(Value::List(l)) = so.props.get("boundary") {
                    let flat: Vec<f64> = l.iter().filter_map(|v| if let Value::Num(x) = v { Some(*x) } else { None }).collect();
                    if flat.len() >= 6 && flat.len() % 2 == 0 {
                        slab_openings.push(flat.chunks(2).map(|c| [c[0], c[1]]).collect());
                    }
                }
            }

            let pts: Vec<[f64; 2]> = spaces
                .iter()
                .map(|e| [num(doc, e, "x").unwrap_or(0.0), num(doc, e, "y").unwrap_or(0.0)])
                .collect();
            let rooms = bim_model::drawing::space_rooms(&level_walls, &slab_openings, &pts);

            for (idx, e) in spaces.iter().enumerate() {
                let [x, y] = pts[idx];
                let pl = self.placement(Some(st_pl), [x, y, 0.0], [1.0, 0.0]);
                let long = text(doc, e, "name").map(str::to_string);
                let usage = text(doc, e, "use").map(str::to_string);
                let mut attrs = vec![
                    ("ObjectType", usage.map_or(Param::Unset, Param::string)),
                    ("ObjectPlacement", Param::Ref(pl)),
                    ("LongName", long.map_or(Param::Unset, Param::string)),
                    ("CompositionType", Param::enumeration("ELEMENT")),
                    ("PredefinedType", Param::enumeration("SPACE")),
                ];
                let room_info = rooms.get(idx).and_then(|r| r.as_ref());
                if let Some((poly, _, _)) = room_info {
                    let mut local_poly: Vec<[f64; 2]> = poly.iter().map(|p| [p[0] - x, p[1] - y]).collect();
                    if ring_area(&local_poly) < 0.0 {
                        local_poly.reverse();
                    }
                    if local_poly.len() >= 3 {
                        let rep = self.shape(Body::Prism { poly: local_poly, z0: 0.0, depth: space_h });
                        attrs.push(("Representation", Param::Ref(rep)));
                    }
                }
                let sp = self.add_rooted("IfcSpace", entity_guid(e.id), &entity_name(e), attrs);
                if let Some(s) = self.storeys.get_mut(&level) {
                    s.spaces.push(sp);
                }
                let props = vec![("Reference", Param::typed("IfcIdentifier", Param::string(entity_name(e))))];
                self.pset(e.id, sp, "Pset_SpaceCommon", props);
                if let Some((_, gross_area, net_area)) = room_info {
                    let q_h = self.add("IfcQuantityLength", &[("Name", Param::string("Height")), ("LengthValue", Param::Real(space_h))]);
                    let q_ga = self.add("IfcQuantityArea", &[("Name", Param::string("GrossFloorArea")), ("AreaValue", Param::Real(*gross_area))]);
                    let q_na = self.add("IfcQuantityArea", &[("Name", Param::string("NetFloorArea")), ("AreaValue", Param::Real(*net_area))]);
                    let q_gv = self.add("IfcQuantityVolume", &[("Name", Param::string("GrossVolume")), ("VolumeValue", Param::Real(gross_area * space_h))]);
                    let q_nv = self.add("IfcQuantityVolume", &[("Name", Param::string("NetVolume")), ("VolumeValue", Param::Real(net_area * space_h))]);
                    let qto = self.add_rooted(
                        "IfcElementQuantity",
                        derived_guid("Qto_SpaceBaseQuantities", e.id.0),
                        "Qto_SpaceBaseQuantities",
                        vec![("Quantities", Param::refs([q_h, q_ga, q_na, q_gv, q_nv]))],
                    );
                    self.add_rooted(
                        "IfcRelDefinesByProperties",
                        derived_guid("IfcRelDefinesByProperties/Qto_SpaceBaseQuantities", e.id.0),
                        "",
                        vec![("RelatedObjects", Param::refs([sp])), ("RelatingPropertyDefinition", Param::Ref(qto))],
                    );
                }
            }
        }
    }

    /// Creates one `IfcCovering` per finish reference on `host`, contained in `level`, linked to
    /// `host_ifc` by `IfcRelCoversBldgElements` and recorded against each referenced `Product`.
    #[allow(clippy::too_many_arguments)]
    fn coverings(
        &mut self,
        host: &Entity,
        host_ifc: u64,
        host_pl: u64,
        level: EntityId,
        slots: &[(&str, &str)],
        wall: Option<&WallOut>,
        host_mesh: Option<&Mesh>,
        type_occurrences: &mut BTreeMap<EntityId, Vec<u64>>,
    ) {
        let doc = self.doc;
        let elev = self.storeys.get(&level).map(|s| s.elevation).unwrap_or(0.0);
        let mut created = Vec::new();
        for &(slot, default_predefined) in slots {
            let Some(prod) = target(doc, host, slot, "Product") else { continue };
            let predefined = match text(doc, prod, "category").unwrap_or("") {
                "wall_finish" => "CLADDING",
                "floor_finish" => "FLOORING",
                "ceiling_finish" => "CEILING",
                "roof_covering" => "ROOFING",
                _ => default_predefined,
            };
            let cov_t = num(doc, prod, "thickness").filter(|&t| t > 0.0).unwrap_or(0.015);
            let cov_body = if let Some(w) = wall {
                let (y0, y1) = if slot == "finish_left" {
                    (w.thickness / 2.0, w.thickness / 2.0 + cov_t)
                } else {
                    (-w.thickness / 2.0 - cov_t, -w.thickness / 2.0)
                };
                if w.s_range[1] > w.s_range[0] && w.height > 0.0 {
                    Some(Body::Prism {
                        poly: vec![[w.s_range[0], y0], [w.s_range[1], y0], [w.s_range[1], y1], [w.s_range[0], y1]],
                        z0: 0.0,
                        depth: w.height,
                    })
                } else {
                    None
                }
            } else if let Some(Value::List(l)) = host.props.get("boundary") {
                let flat: Vec<f64> = l.iter().filter_map(|v| if let Value::Num(x) = v { Some(*x) } else { None }).collect();
                if flat.len() >= 6 && flat.len() % 2 == 0 {
                    let mut poly: Vec<[f64; 2]> = flat.chunks(2).map(|c| [c[0], c[1]]).collect();
                    if ring_area(&poly) < 0.0 {
                        poly.reverse();
                    }
                    let z0 = if slot == "finish_bottom" {
                        -num(doc, host, "thickness").unwrap_or(0.2) - cov_t
                    } else {
                        0.0
                    };
                    Some(Body::Prism { poly, z0, depth: cov_t })
                } else {
                    None
                }
            } else if let Some(m) = host_mesh {
                let (mut xlo, mut ylo, mut zhi) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY);
                let (mut xhi, mut yhi) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
                for p in &m.positions {
                    xlo = xlo.min(p.x);
                    ylo = ylo.min(p.y);
                    xhi = xhi.max(p.x);
                    yhi = yhi.max(p.y);
                    zhi = zhi.max(p.z - elev);
                }
                if xhi > xlo && yhi > ylo && zhi.is_finite() {
                    Some(Body::Prism {
                        poly: vec![[xlo, ylo], [xhi, ylo], [xhi, yhi], [xlo, yhi]],
                        z0: zhi,
                        depth: cov_t,
                    })
                } else {
                    None
                }
            } else {
                None
            };
            let pl = self.placement(Some(host_pl), [0.0; 3], [1.0, 0.0]);
            let name = format!("{}:{slot}", entity_name(host));
            let mut attrs = vec![("ObjectPlacement", Param::Ref(pl)), ("PredefinedType", Param::enumeration(predefined))];
            if let Some(body) = cov_body {
                let rep = self.shape(body);
                attrs.push(("Representation", Param::Ref(rep)));
            }
            let cov = self.add_rooted(
                "IfcCovering",
                derived_guid(&format!("IfcCovering/{slot}"), host.id.0),
                &name,
                attrs,
            );
            if let Some(st) = self.storeys.get_mut(&level) {
                st.contained.push(cov);
            }
            type_occurrences.entry(prod.id).or_default().push(cov);
            created.push(cov);
        }
        if !created.is_empty() {
            self.add_rooted(
                "IfcRelCoversBldgElements",
                derived_guid("IfcRelCoversBldgElements", host.id.0),
                "",
                vec![("RelatingBuildingElement", Param::Ref(host_ifc)), ("RelatedCoverings", Param::refs(created))],
            );
        }
    }

    /// Exports an extension entity (`<package>:<Kind>`) as `IfcBuildingElementProxy` with
    /// `ObjectType` = full kind, optional solid, optional storey containment and `<package>_<Kind>` pset.
    fn extension_element(&mut self, e: &Entity, pkg: &str, short: &str, mesh: Option<&Mesh>) {
        let doc = self.doc;
        let level = target(doc, e, "level", "Level").map(|l| l.id);
        let storey = level.and_then(|l| self.storeys.get(&l).map(|s| (s.placement, s.elevation)));
        let mut attrs = vec![
            ("ObjectType", Param::string(e.kind.clone())),
            ("PredefinedType", Param::enumeration("USERDEFINED")),
        ];
        if let Some(m) = mesh {
            let (pl, elev) = match storey {
                Some((st_pl, elev)) => (self.placement(Some(st_pl), [0.0; 3], [1.0, 0.0]), elev),
                None => (self.placement(None, [0.0; 3], [1.0, 0.0]), 0.0),
            };
            let frame = Frame { o: [0.0, 0.0, elev], u: [1.0, 0.0] };
            attrs.push(("ObjectPlacement", Param::Ref(pl)));
            if let Some(body) = body_of(m, &frame) {
                let shape = self.shape(body);
                attrs.push(("Representation", Param::Ref(shape)));
            }
        } else if let Some((st_pl, _)) = storey {
            let pl = self.placement(Some(st_pl), [0.0; 3], [1.0, 0.0]);
            attrs.push(("ObjectPlacement", Param::Ref(pl)));
        }
        let ifc = self.add_rooted("IfcBuildingElementProxy", entity_guid(e.id), &entity_name(e), attrs);
        if let (Some(l), Some(_)) = (level, storey) {
            if let Some(s) = self.storeys.get_mut(&l) {
                s.contained.push(ifc);
            }
        }
        let pset_name = format!("{pkg}_{short}");
        if let Some(ps) = self.pset_from_props(e.id, &pset_name, &e.props, &[]) {
            self.add_rooted(
                "IfcRelDefinesByProperties",
                derived_guid(&format!("IfcRelDefinesByProperties/{pset_name}"), e.id.0),
                "",
                vec![("RelatedObjects", Param::refs([ifc])), ("RelatingPropertyDefinition", Param::Ref(ps))],
            );
        }
    }

    /// Exports a `Product` as its category's IFC4 type object with
    /// `Pset_ManufacturerTypeInformation` and `openbim_Catalogue`, linked to `occurrences` by
    /// `IfcRelDefinesByType`.
    fn product(&mut self, e: &Entity, occurrences: &[u64]) {
        let doc = self.doc;
        let pid = entity_name(e);
        let name = text(doc, e, "name").map(str::to_string).unwrap_or_else(|| pid.clone());
        let mut mti_ids = Vec::new();
        if let Some(m) = text(doc, e, "manufacturer") {
            mti_ids.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("Manufacturer")), ("NominalValue", scalar_text_param(m))]));
        }
        if let Some(s) = text(doc, e, "sku") {
            mti_ids.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("ModelReference")), ("NominalValue", scalar_text_param(s))]));
        }
        mti_ids.push(self.add("IfcPropertySingleValue", &[("Name", Param::string("ModelLabel")), ("NominalValue", scalar_text_param(&name))]));
        let mut pset_ids = Vec::new();
        if let Some(ps) = self.make_pset(e.id, "Pset_ManufacturerTypeInformation", mti_ids) {
            pset_ids.push(ps);
        }
        if let Some(ps) = self.pset_from_props(e.id, "openbim_Catalogue", &e.props, &PRODUCT_META_PROPS) {
            pset_ids.push(ps);
        }
        let (class, mut attrs): (&str, Vec<(&'static str, Param)>) = match text(doc, e, "category").unwrap_or("") {
            "door" => ("IfcDoorType", vec![("PredefinedType", Param::enumeration("DOOR")), ("OperationType", Param::enumeration("NOTDEFINED"))]),
            "window" => ("IfcWindowType", vec![("PredefinedType", Param::enumeration("WINDOW")), ("PartitioningType", Param::enumeration("NOTDEFINED"))]),
            "furniture" => ("IfcFurnitureType", vec![("AssemblyPlace", Param::enumeration("NOTDEFINED")), ("PredefinedType", Param::enumeration("NOTDEFINED"))]),
            "wall_finish" => ("IfcCoveringType", vec![("PredefinedType", Param::enumeration("CLADDING"))]),
            "floor_finish" => ("IfcCoveringType", vec![("PredefinedType", Param::enumeration("FLOORING"))]),
            "ceiling_finish" => ("IfcCoveringType", vec![("PredefinedType", Param::enumeration("CEILING"))]),
            "roof_covering" => ("IfcCoveringType", vec![("PredefinedType", Param::enumeration("ROOFING"))]),
            _ => ("IfcBuildingElementProxyType", vec![("PredefinedType", Param::enumeration("NOTDEFINED"))]),
        };
        if !pset_ids.is_empty() {
            attrs.push(("HasPropertySets", Param::refs(pset_ids)));
        }
        attrs.push(("Tag", Param::string(pid)));
        let type_ifc = self.add_rooted(class, entity_guid(e.id), &name, attrs);
        if !occurrences.is_empty() {
            self.add_rooted(
                "IfcRelDefinesByType",
                derived_guid("IfcRelDefinesByType", e.id.0),
                "",
                vec![("RelatedObjects", Param::refs(occurrences.iter().copied())), ("RelatingType", Param::Ref(type_ifc))],
            );
        }
    }
}

/// Returns `(package, Kind)` when `kind` is an extension kind declared in `kinds`, or `None` otherwise.
fn extension_kind<'a, 'b>(kinds: &'a KindRegistry, kind: &'b str) -> Option<(&'a str, &'b str)> {
    let def = kinds.kind(kind)?;
    let pkg = def.package.as_deref()?;
    let short = kind.strip_prefix(pkg).and_then(|s| s.strip_prefix(':')).filter(|s| !s.is_empty())?;
    Some((pkg, short))
}

const IDENTITY: [f64; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

fn parse_transform(e: &Entity) -> Option<[f64; 16]> {
    match e.props.get("transform") {
        None => Some(IDENTITY),
        Some(Value::List(l)) if l.len() == 16 => {
            let mut m = [0.0; 16];
            for (k, v) in l.iter().enumerate() {
                match v {
                    Value::Num(x) if x.is_finite() => m[k] = *x,
                    _ => return None,
                }
            }
            Some(m)
        }
        Some(_) => None,
    }
}

fn shape_body(doc: &Document, shape: &bim_sketch::Shape, m: &[f64; 16], closed: bool) -> Body {
    let points: Vec<[f64; 3]> = shape
        .vertices
        .iter()
        .map(|p| {
            let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
            let w = if w != 0.0 && w.is_finite() { w } else { 1.0 };
            [
                (m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12]) / w,
                (m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13]) / w,
                (m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14]) / w,
            ]
        })
        .collect();
    let det = m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2]) + m[8] * (m[1] * m[6] - m[5] * m[2]);
    let faces: Vec<Vec<Vec<usize>>> = shape
        .faces
        .iter()
        .map(|f| f.loops.iter().map(|lp| if det < 0.0 { lp.iter().rev().copied().collect() } else { lp.clone() }).collect())
        .collect();
    let colours: Vec<Option<[u8; 3]>> = shape
        .faces
        .iter()
        .map(|f| {
            let pid = shape.product(f.id)?;
            let prod = doc.get(pid).filter(|p| p.kind == "Product")?;
            crate::colour::parse_css_colour(text(doc, prod, "colour")?)
        })
        .collect();
    Body::Faces { points, faces, closed, colours }
}

fn shape_class(doc: &Document, e: &Entity, closed: bool) -> (&'static str, Option<String>) {
    let requested = text(doc, e, "classification");
    let class = if closed {
        requested
            .and_then(|c| Schema::Ifc4.entity(c))
            .filter(|d| !d.is_abstract && Schema::Ifc4.is_subtype_of(d.name, "IfcElement") && !Schema::Ifc4.is_subtype_of(d.name, "IfcFeatureElement"))
            .map_or("IfcBuildingElementProxy", |d| d.name)
    } else {
        "IfcBuildingElementProxy"
    };
    let object_type = requested.filter(|c| !c.eq_ignore_ascii_case(class)).map(str::to_string);
    (class, object_type)
}

fn element_type_for(class: &str) -> (&'static str, Vec<(&'static str, Param)>) {
    match class {
        "IfcBeam" | "IfcBeamStandardCase" => ("IfcBeamType", vec![("PredefinedType", Param::enumeration("NOTDEFINED"))]),
        "IfcColumn" | "IfcColumnStandardCase" => ("IfcColumnType", vec![("PredefinedType", Param::enumeration("NOTDEFINED"))]),
        "IfcCovering" => ("IfcCoveringType", vec![("PredefinedType", Param::enumeration("NOTDEFINED"))]),
        "IfcDoor" | "IfcDoorStandardCase" => {
            ("IfcDoorType", vec![("PredefinedType", Param::enumeration("NOTDEFINED")), ("OperationType", Param::enumeration("NOTDEFINED"))])
        }
        "IfcFurnishingElement" => ("IfcFurnishingElementType", vec![]),
        "IfcFurniture" => {
            ("IfcFurnitureType", vec![("AssemblyPlace", Param::enumeration("NOTDEFINED")), ("PredefinedType", Param::enumeration("NOTDEFINED"))])
        }
        "IfcMember" | "IfcMemberStandardCase" => ("IfcMemberType", vec![("PredefinedType", Param::enumeration("NOTDEFINED"))]),
        "IfcPlate" | "IfcPlateStandardCase" => ("IfcPlateType", vec![("PredefinedType", Param::enumeration("NOTDEFINED"))]),
        "IfcSlab" | "IfcSlabElementedCase" | "IfcSlabStandardCase" => ("IfcSlabType", vec![("PredefinedType", Param::enumeration("NOTDEFINED"))]),
        "IfcWall" | "IfcWallElementedCase" | "IfcWallStandardCase" => ("IfcWallType", vec![("PredefinedType", Param::enumeration("NOTDEFINED"))]),
        "IfcWindow" | "IfcWindowStandardCase" => {
            ("IfcWindowType", vec![("PredefinedType", Param::enumeration("NOTDEFINED")), ("PartitioningType", Param::enumeration("NOTDEFINED"))])
        }
        _ => ("IfcBuildingElementProxyType", vec![("PredefinedType", Param::enumeration("NOTDEFINED"))]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hull_drops_interior_and_collinear_points() {
        let h = convex_hull(vec![[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [2.0, 1.0], [1.0, 0.5], [0.0, 1.0]]);
        assert_eq!(h, vec![[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [0.0, 1.0]]);
        assert!((ring_area(&h) - 2.0).abs() < 1e-15);
    }

    #[test]
    fn derived_guids_are_distinct_and_stable() {
        let a = derived_guid("IfcRelVoidsElement", 7);
        assert_eq!(a, derived_guid("IfcRelVoidsElement", 7));
        assert_ne!(a, derived_guid("IfcRelVoidsElement", 8));
        assert_ne!(a, derived_guid("IfcRelFillsElement", 7));
        assert_eq!(a.len(), 22);
        assert_eq!(entity_guid(EntityId(0)), "0000000000000000000000");
    }

    fn n(x: f64) -> Value {
        Value::Num(x)
    }
    fn r(s: &str) -> Value {
        Value::Ref(EntityId::derive(s))
    }
    fn list(xs: &[f64]) -> Value {
        Value::List(xs.iter().map(|&x| Value::Num(x)).collect())
    }

    /// A small building: two L-joined walls (one with a door, one with a window), a slab with a
    /// hole, a column, a beam and a space on two levels.
    fn entities() -> Vec<(&'static str, &'static str, Vec<(&'static str, Value)>)> {
        let t = |s: &str| Value::Text(s.into());
        vec![
            ("L0", "Level", vec![("elevation", n(0.0))]),
            ("L1", "Level", vec![("elevation", n(3.0))]),
            ("M_BRICK", "Material", vec![("name", t("Brick"))]),
            ("M_BLOCK", "Material", vec![("name", t("Block"))]),
            ("WT", "WallType", vec![("layer_thickness", list(&[0.1, 0.2])), ("layer_material", Value::List(vec![r("M_BRICK"), r("M_BLOCK")]))]),
            ("M", "Material", vec![("name", t("Steel"))]),
            // Walls stop at L1 slab soffit (2.8 m) so this fixture exercises parametric SweptSolid/voided slab export without T15.1 priority trimming.
            ("W1", "Wall", vec![("level", r("L0")), ("type", r("WT")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(5.0)), ("y2", n(0.0)), ("height", n(2.8))]),
            ("W2", "Wall", vec![("level", r("L0")), ("type", r("WT")), ("x1", n(5.0)), ("y1", n(0.0)), ("x2", n(5.0)), ("y2", n(4.0)), ("height", n(2.8))]),
            ("D", "Opening", vec![("host", r("W1")), ("kind", t("door")), ("offset", n(1.0)), ("sill", n(0.0)), ("width", n(0.9)), ("height", n(2.1))]),
            ("N", "Opening", vec![("host", r("W2")), ("kind", t("window")), ("offset", n(1.0)), ("sill", n(1.0)), ("width", n(1.0)), ("height", n(1.0))]),
            ("S", "Slab", vec![("level", r("L1")), ("boundary", list(&[0.0, 0.0, 5.0, 0.0, 5.0, 4.0, 0.0, 4.0])), ("thickness", n(0.2))]),
            ("H", "SlabOpening", vec![("host", r("S")), ("boundary", list(&[1.0, 1.0, 2.0, 1.0, 2.0, 2.0, 1.0, 2.0]))]),
            ("C", "Column", vec![("x", n(2.0)), ("y", n(2.0)), ("base", r("L0")), ("top", r("L1")), ("section_b", n(0.3)), ("section_h", n(0.3)), ("material", r("M"))]),
            ("B", "Beam", vec![("level", r("L1")), ("x1", n(0.0)), ("y1", n(2.0)), ("x2", n(5.0)), ("y2", n(2.0)), ("section_b", n(0.2)), ("section_h", n(0.4)), ("material", r("M"))]),
            ("SP", "Space", vec![("level", r("L0")), ("x", n(2.0)), ("y", n(2.0)), ("name", t("Hall"))]),
        ]
    }

    fn build(creates_first_reversed: bool) -> Document {
        let mut doc = Document::new();
        let ents = entities();
        let mut ops = Vec::new();
        if creates_first_reversed {
            for (name, kind, _) in ents.iter().rev() {
                ops.push(Op::Create { id: EntityId::derive(name), kind: kind.to_string() });
            }
            for (name, _, props) in ents.iter().rev() {
                for (k, v) in props.iter().rev() {
                    ops.push(Op::Set { id: EntityId::derive(name), key: k.to_string(), value: v.clone() });
                }
            }
        } else {
            for (name, kind, props) in &ents {
                ops.push(Op::Create { id: EntityId::derive(name), kind: kind.to_string() });
                for (k, v) in props {
                    ops.push(Op::Set { id: EntityId::derive(name), key: k.to_string(), value: v.clone() });
                }
            }
        }
        for (name, _, _) in &ents {
            ops.push(Op::Set { id: EntityId::derive(name), key: "_name".into(), value: Value::Text(name.to_string()) });
        }
        for op in ops {
            doc.apply(op).unwrap();
        }
        doc
    }

    fn by_guid<'a>(f: &'a StepFile, id: &str) -> crate::Entity<'a> {
        let g = entity_guid(EntityId::derive(id));
        f.entities_of("IfcRoot").find(|e| e.get_str("GlobalId") == Some(g.as_str())).unwrap_or_else(|| panic!("no {id}"))
    }

    #[test]
    fn exports_hierarchy_elements_relationships_and_psets() {
        let text = export_ifc4_string(&build(false), "t.ifc");
        let f = StepFile::parse_str(&text).unwrap();
        assert_eq!(f.schema(), Schema::Ifc4);
        for (cls, k) in [("IfcProject", 1), ("IfcSite", 1), ("IfcBuilding", 1), ("IfcBuildingStorey", 2), ("IfcWall", 2), ("IfcSlab", 1),
            ("IfcColumn", 1), ("IfcBeam", 1), ("IfcOpeningElement", 2), ("IfcRelVoidsElement", 2), ("IfcRelFillsElement", 2),
            ("IfcDoor", 1), ("IfcWindow", 1), ("IfcSpace", 1), ("IfcMaterialLayerSet", 1)]
        {
            assert_eq!(f.entities_of(cls).count(), k, "{cls}");
        }
        // Entity GlobalIds, unique over IfcRoot.
        assert!(by_guid(&f, "L1").is_a("IfcBuildingStorey"));
        assert_eq!(by_guid(&f, "L1").get_f64("Elevation"), Some(3.0));
        assert!(by_guid(&f, "W1").is_a("IfcWall") && by_guid(&f, "D").is_a("IfcOpeningElement") && by_guid(&f, "SP").is_a("IfcSpace"));
        let mut gids: Vec<&str> = f.entities_of("IfcRoot").filter_map(|e| e.get_str("GlobalId")).collect();
        let total = gids.len();
        gids.sort();
        gids.dedup();
        assert_eq!(gids.len(), total);
        // Opening D voids W1 and is filled by a door.
        let d = by_guid(&f, "D").id();
        let voids = f.entities_of("IfcRelVoidsElement").find(|r| r.get_ref("RelatedOpeningElement") == Some(d)).unwrap();
        assert_eq!(voids.get_ref("RelatingBuildingElement"), Some(by_guid(&f, "W1").id()));
        let fills = f.entities_of("IfcRelFillsElement").find(|r| r.get_ref("RelatingOpeningElement") == Some(d)).unwrap();
        assert!(fills.get_entity("RelatedBuildingElement").unwrap().is_a("IfcDoor"));
        // Every element carries its Pset_<Class>Common.
        let psets: Vec<(u64, String)> = f
            .entities_of("IfcRelDefinesByProperties")
            .flat_map(|r| {
                let name = r.get_entity("RelatingPropertyDefinition").and_then(|p| p.get_str("Name").map(str::to_string)).unwrap();
                r.get_refs("RelatedObjects").into_iter().map(move |o| (o, name.clone()))
            })
            .collect();
        for (id, pset) in [("W1", "Pset_WallCommon"), ("S", "Pset_SlabCommon"), ("C", "Pset_ColumnCommon"), ("B", "Pset_BeamCommon"), ("SP", "Pset_SpaceCommon")] {
            assert!(psets.contains(&(by_guid(&f, id).id(), pset.to_string())), "{id} {pset}");
        }
        let door = f.entities_of("IfcDoor").next().unwrap().id();
        assert!(psets.contains(&(door, "Pset_DoorCommon".to_string())));
        // Wall layers left first; the slab with an interior hole is a parametric voided extrusion,
        // walls/column/beam/openings are extrusions, and the 3D door & window are faceted breps.
        let set = f.entities_of("IfcMaterialLayerSet").next().unwrap();
        let t: Vec<f64> = set.get_entities("MaterialLayers").iter().map(|l| l.get_f64("LayerThickness").unwrap()).collect();
        assert_eq!(t, vec![0.1, 0.2]);
        assert_eq!(f.entities_of("IfcArbitraryProfileDefWithVoids").count(), 1);
        assert_eq!(f.entities_of("IfcFacetedBrep").count(), 2);
        assert_eq!(f.entities_of("IfcExtrudedAreaSolid").count(), 2 + 1 + 1 + 1 + 2);
    }

    #[test]
    fn output_does_not_depend_on_op_order() {
        assert_eq!(export_ifc4_string(&build(false), "x.ifc"), export_ifc4_string(&build(true), "x.ifc"));
    }

    #[test]
    fn wall_extrusion_matches_the_unopened_solid() {
        let f = StepFile::parse_str(&export_ifc4_string(&build(false), "t.ifc")).unwrap();
        // W1 runs 0..5 along x, mitred at x = 5 with W2: the profile spans the full wall length
        // (the door is not cut into it) and the depth is the wall height.
        let w1 = by_guid(&f, "W1");
        let rep = w1.get_entity("Representation").unwrap().get_entities("Representations")[0];
        let solid = rep.get_entities("Items")[0];
        assert!(solid.is_a("IfcExtrudedAreaSolid"));
        assert_eq!(solid.get_f64("Depth"), Some(2.8));
        let line = solid.get_entity("SweptArea").unwrap().get_entity("OuterCurve").unwrap();
        let pts: Vec<Vec<f64>> = line.get_entities("Points").iter().map(|p| p.get_f64s("Coordinates")).collect();
        assert_eq!(pts.first(), pts.last());
        let area = ring_area(&pts[..pts.len() - 1].iter().map(|p| [p[0], p[1]]).collect::<Vec<_>>());
        let model = Model::compile(&build(false));
        let mut bare = build(false);
        for id in ["D", "N"] {
            bare.apply(Op::Delete { id: EntityId::derive(id) }).unwrap();
        }
        let v = Model::compile(&bare).walls.iter().find(|w| w.name == "W1").unwrap().volume;
        assert!((area * 2.8 - v).abs() < 1e-9, "{area} {v}");
        assert!(model.walls.iter().find(|w| w.name == "W1").unwrap().volume < v);
    }

    #[test]
    fn exports_products_furniture_roofs_finishes_and_extensions() {
        let dir = std::env::temp_dir().join(format!("bim-ifc-t58-{}", std::process::id()));
        let pkg_dir = dir.join("plugins").join("fire");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("trade.json"),
            r#"{"package":"fire","version":"1.0.0","abi":"openbim:trade@1.0.0","kinds":{
                "fire:Sprinkler":{"props":{"level":"ref","x":"num","y":"num","z":"num","head":"text","concealed":"bool","tags":"list"},
                                  "geometry":{"box":{"centre":["x","y","z"],"size":[0.1,0.1,0.1]}}},
                "fire:Pump":{"props":{"duty":"num","model":"text","standby":"bool"}}
            }}"#,
        )
        .unwrap();
        let kinds = KindRegistry::load(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let t = |s: &str| Value::Text(s.into());
        let ents = vec![
            ("L0", "Level", vec![("elevation", n(0.0))]),
            ("M_CONC", "Material", vec![("name", t("Concrete"))]),
            ("WT", "WallType", vec![("layer_thickness", list(&[0.2])), ("layer_material", Value::List(vec![r("M_CONC")]))]),
            ("acme:D", "Product", vec![("catalog", t("acme")), ("catalog_version", t("1")), ("sku", t("D")), ("category", t("door")), ("name", t("Door")), ("manufacturer", t("Acme")), ("width", n(0.9)), ("height", n(2.0))]),
            ("acme:W", "Product", vec![("catalog", t("acme")), ("catalog_version", t("1")), ("sku", t("W")), ("category", t("window")), ("name", t("Win")), ("manufacturer", t("Acme")), ("width", n(1.2)), ("height", n(1.0))]),
            ("acme:F", "Product", vec![("catalog", t("acme")), ("catalog_version", t("1")), ("sku", t("F")), ("category", t("furniture")), ("name", t("Sofa")), ("manufacturer", t("Acme")), ("size", list(&[2.0, 0.9, 0.8]))]),
            ("acme:WF", "Product", vec![("catalog", t("acme")), ("catalog_version", t("1")), ("sku", t("WF")), ("category", t("wall_finish")), ("name", t("Paint")), ("manufacturer", t("Acme")), ("coats", n(2.0))]),
            ("acme:FF", "Product", vec![("catalog", t("acme")), ("catalog_version", t("1")), ("sku", t("FF")), ("category", t("floor_finish")), ("name", t("Oak")), ("manufacturer", t("Acme")), ("thickness", n(0.014))]),
            ("acme:CF", "Product", vec![("catalog", t("acme")), ("catalog_version", t("1")), ("sku", t("CF")), ("category", t("ceiling_finish")), ("name", t("Plaster")), ("manufacturer", t("Acme")), ("fire_rated", Value::Bool(false))]),
            ("acme:RF", "Product", vec![("catalog", t("acme")), ("catalog_version", t("1")), ("sku", t("RF")), ("category", t("roof_covering")), ("name", t("Slate")), ("manufacturer", t("Acme")), ("mass", n(25.0))]),
            ("acme:X", "Product", vec![("catalog", t("acme")), ("catalog_version", t("1")), ("sku", t("X")), ("category", t("sanitary")), ("name", t("WC")), ("manufacturer", t("Acme")), ("flush", n(4.5))]),
            ("W1", "Wall", vec![("level", r("L0")), ("type", r("WT")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(6.0)), ("y2", n(0.0)), ("height", n(3.0)), ("finish_left", r("acme:WF")), ("finish_right", r("acme:WF"))]),
            ("O1", "Opening", vec![("host", r("W1")), ("kind", t("door")), ("offset", n(1.0)), ("sill", n(0.0)), ("product", r("acme:D"))]),
            ("S1", "Slab", vec![("level", r("L0")), ("boundary", list(&[0.0, 0.0, 4.0, 0.0, 4.0, 4.0, 0.0, 4.0])), ("thickness", n(0.2)), ("finish_top", r("acme:FF")), ("finish_bottom", r("acme:CF"))]),
            ("R1", "Roof", vec![("level", r("L0")), ("boundary", list(&[5.0, 0.0, 8.0, 0.0, 8.0, 3.0, 5.0, 3.0])), ("slope", n(0.3)), ("angle", n(0.0)), ("thickness", n(0.2)), ("covering", r("acme:RF"))]),
            ("F1", "Furniture", vec![("level", r("L0")), ("x", n(2.0)), ("y", n(2.0)), ("angle", n(0.0)), ("product", r("acme:F"))]),
            ("SP1", "fire:Sprinkler", vec![("level", r("L0")), ("x", n(1.0)), ("y", n(1.0)), ("z", n(2.5)), ("head", t("pendant")), ("concealed", Value::Bool(true)), ("tags", Value::List(vec![t("a"), t("b")]))]),
            ("PM1", "fire:Pump", vec![("duty", n(12.5)), ("model", t("FP-200")), ("standby", Value::Bool(true))]),
        ];
        let mut doc = Document::new();
        for (name, kind, props) in &ents {
            doc.apply(Op::Create { id: EntityId::derive(name), kind: kind.to_string() }).unwrap();
            doc.apply(Op::Set { id: EntityId::derive(name), key: "_name".into(), value: Value::Text(name.to_string()) }).unwrap();
            for (k, v) in props {
                doc.apply(Op::Set { id: EntityId::derive(name), key: k.to_string(), value: v.clone() }).unwrap();
            }
        }

        let step = export_ifc4_with_kinds_string(&doc, &kinds, "t58.ifc");
        let f = StepFile::parse_str(&step).unwrap();
        assert_eq!(f.entities_of("IfcDoorType").count(), 1);
        assert_eq!(f.entities_of("IfcWindowType").count(), 1);
        assert_eq!(f.entities_of("IfcFurnitureType").count(), 1);
        assert_eq!(f.entities_of("IfcCoveringType").count(), 4);
        assert_eq!(f.entities_of("IfcBuildingElementProxyType").count(), 1);
        assert_eq!(f.entities_of("IfcFurniture").count(), 1);
        assert_eq!(f.entities_of("IfcRoof").count(), 1);
        assert_eq!(f.entities_of("IfcCovering").count(), 5);
        assert_eq!(f.entities_of("IfcRelCoversBldgElements").count(), 3);
        assert_eq!(f.entities_of("IfcBuildingElementProxy").count(), 2);
        assert_eq!(f.entities_of("IfcPropertyListValue").count(), 2); // size on Sofa + tags on Sprinkler
        // Unreferenced products (window, sanitary) have no IfcRelDefinesByType.
        assert_eq!(f.entities_of("IfcRelDefinesByType").count(), 6);
        assert_eq!(by_guid(&f, "acme:F").get_str("Tag"), Some("acme:F"));
        assert_eq!(by_guid(&f, "acme:F").get_str("Name"), Some("Sofa"));
        assert_eq!(by_guid(&f, "SP1").get_str("ObjectType"), Some("fire:Sprinkler"));
        assert_eq!(by_guid(&f, "PM1").get_str("ObjectType"), Some("fire:Pump"));
        assert!(by_guid(&f, "PM1").get_ref("Representation").is_none());
        assert!(by_guid(&f, "SP1").get_ref("Representation").is_some());
        // No custom Pset_* names (only *Common and ManufacturerTypeInformation).
        for ps in f.entities_of("IfcPropertySet") {
            let name = ps.get_str("Name").unwrap_or("");
            if name.starts_with("Pset_") {
                assert!(name.ends_with("Common") || name == "Pset_ManufacturerTypeInformation", "{name}");
            }
        }
        // Unique GlobalIds.
        let mut gids: Vec<&str> = f.entities_of("IfcRoot").filter_map(|e| e.get_str("GlobalId")).collect();
        let total = gids.len();
        gids.sort();
        gids.dedup();
        assert_eq!(gids.len(), total);
    }

    #[test]
    fn exports_shapes_open_surfaces_paint_and_components() {
        let mut doc = Document::new();
        let t = |s: &str| Value::Text(s.into());
        for (name, colour) in [("p:red", "red"), ("p:hex", "#336699")] {
            let id = EntityId::derive(name);
            doc.apply(Op::Create { id, kind: "Product".into() }).unwrap();
            doc.apply(Op::Set { id, key: "_name".into(), value: t(name) }).unwrap();
            doc.apply(Op::Set { id, key: "category".into(), value: t("wall_finish") }).unwrap();
            doc.apply(Op::Set { id, key: "name".into(), value: t(colour) }).unwrap();
            doc.apply(Op::Set { id, key: "colour".into(), value: t(colour) }).unwrap();
        }
        let cmds = r#"{"schema": 4, "commands": [
            {"op": "rect", "shape": "BOX", "corner": [0, 0, 0], "u": [2, 0, 0], "v": [0, 1, 0]},
            {"op": "pushpull", "shape": "BOX", "face": 1, "distance": 1},
            {"op": "rect", "shape": "CSH", "corner": [0, 0, 0], "u": [1, 0, 0], "v": [0, 1, 0]},
            {"op": "pushpull", "shape": "CSH", "face": 1, "distance": 1},
            {"op": "rect", "shape": "SURF", "corner": [5, 0, 0], "u": [2, 0, 0], "v": [0, 0, 1]}
        ]}"#;
        for op in bim_sketch::run(&doc, cmds).unwrap() {
            doc.apply(op).unwrap();
        }
        let sketch2 = r#"{"schema": 4, "commands": [
            {"op": "paint", "shape": "BOX", "faces": [1], "product": "p:red"},
            {"op": "paint", "shape": "BOX", "faces": [2], "product": "p:hex"},
            {"op": "make_component", "shape": "CSH", "definition": "D1", "instance": "I1", "name": "Chair"}
        ]}"#;
        for op in bim_sketch::run(&doc, sketch2).unwrap() {
            doc.apply(op).unwrap();
        }
        doc.apply(Op::Set { id: EntityId::derive("CSH"), key: "classification".into(), value: t("IfcFurniture") }).unwrap();
        let i2 = EntityId::derive("I2");
        doc.apply(Op::Create { id: i2, kind: "ComponentInstance".into() }).unwrap();
        doc.apply(Op::Set { id: i2, key: "_name".into(), value: t("I2") }).unwrap();
        doc.apply(Op::Set { id: i2, key: "definition".into(), value: r("D1") }).unwrap();
        doc.apply(Op::Set { id: i2, key: "transform".into(), value: list(&[2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 3.0, 0.0, 4.0, 5.0, 6.0, 1.0]) }).unwrap();
        // Unused component definition with open shape.
        let d2 = EntityId::derive("D2");
        doc.apply(Op::Create { id: d2, kind: "ComponentDefinition".into() }).unwrap();
        doc.apply(Op::Set { id: d2, key: "_name".into(), value: t("D2") }).unwrap();
        doc.apply(Op::Set { id: d2, key: "name".into(), value: t("Panel") }).unwrap();
        let open_def = EntityId::derive("OS");
        for op in bim_sketch::run(&doc, r#"{"schema":4,"commands":[{"op":"rect","shape":"OS","corner":[0,0,0],"u":[1,0,0],"v":[0,1,0]}]}"#).unwrap() {
            doc.apply(op).unwrap();
        }
        doc.apply(Op::Set { id: d2, key: "shape".into(), value: Value::Ref(open_def) }).unwrap();

        let step = export_ifc4_string(&doc, "t59.ifc");
        let f = StepFile::parse_str(&step).unwrap();
        // Definition shapes are not placed as occurrences.
        assert!(!f.entities_of("IfcProduct").any(|e| e.get_str("GlobalId") == Some(&entity_guid(EntityId::derive("CSH")))));
        assert!(!f.entities_of("IfcProduct").any(|e| e.get_str("GlobalId") == Some(&entity_guid(open_def))));
        // Closed Shape -> IfcFacetedBrep, open Shape -> IfcShellBasedSurfaceModel.
        assert_eq!(f.entities_of("IfcShellBasedSurfaceModel").count(), 2); // SURF + D2's map
        assert_eq!(f.entities_of("IfcOpenShell").count(), 2);
        let surf = by_guid(&f, "SURF");
        assert!(surf.is_a("IfcBuildingElementProxy"));
        let surf_rep = surf.get_entity("Representation").unwrap().get_entities("Representations")[0];
        assert_eq!(surf_rep.get_str("RepresentationType"), Some("SurfaceModel"));
        assert!(surf_rep.get_entities("Items")[0].is_a("IfcShellBasedSurfaceModel"));
        // Painted faces carry IfcStyledItem -> IfcSurfaceStyle -> IfcSurfaceStyleShading -> IfcColourRgb.
        assert_eq!(f.entities_of("IfcStyledItem").count(), 2);
        let mut rgbs: Vec<[f64; 3]> = f
            .entities_of("IfcStyledItem")
            .map(|si| {
                let face = si.get_entity("Item").unwrap();
                assert!(face.is_a("IfcFace"));
                let st = si.get_entities("Styles")[0];
                let sh = st.get_entities("Styles")[0];
                let c = sh.get_entity("SurfaceColour").unwrap();
                [c.get_f64("Red").unwrap(), c.get_f64("Green").unwrap(), c.get_f64("Blue").unwrap()]
            })
            .collect();
        rgbs.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert_eq!(rgbs, vec![[0x33 as f64 / 255.0, 0x66 as f64 / 255.0, 0x99 as f64 / 255.0], [1.0, 0.0, 0.0]]);
        // Component definitions and instances.
        let d1_ifc = by_guid(&f, "D1");
        assert!(d1_ifc.is_a("IfcFurnitureType"));
        assert_eq!(d1_ifc.get_str("Name"), Some("Chair"));
        let d2_ifc = by_guid(&f, "D2");
        assert!(d2_ifc.is_a("IfcBuildingElementProxyType"));
        assert_eq!(f.entities_of("IfcRepresentationMap").count(), 2);
        let map1 = d1_ifc.get_entities("RepresentationMaps")[0].id();
        let i1_ifc = by_guid(&f, "I1");
        let i2_ifc = by_guid(&f, "I2");
        assert!(i1_ifc.is_a("IfcFurniture"));
        assert!(i2_ifc.is_a("IfcFurniture"));
        let mi1 = i1_ifc.get_entity("Representation").unwrap().get_entities("Representations")[0].get_entities("Items")[0];
        let mi2 = i2_ifc.get_entity("Representation").unwrap().get_entities("Representations")[0].get_entities("Items")[0];
        assert!(mi1.is_a("IfcMappedItem") && mi2.is_a("IfcMappedItem"));
        assert_eq!(mi1.get_ref("MappingSource"), Some(map1));
        assert_eq!(mi2.get_ref("MappingSource"), Some(map1));
        assert!(mi1.get_entity("MappingTarget").unwrap().is_a("IfcCartesianTransformationOperator3D"));
        assert!(mi2.get_entity("MappingTarget").unwrap().is_a("IfcCartesianTransformationOperator3DnonUniform"));
        let rel = f.entities_of("IfcRelDefinesByType").find(|r| r.get_ref("RelatingType") == Some(d1_ifc.id())).unwrap();
        let mut related = rel.get_refs("RelatedObjects");
        related.sort();
        let mut want = vec![i1_ifc.id(), i2_ifc.id()];
        want.sort();
        assert_eq!(related, want);
        // Unique GlobalIds.
        let mut gids: Vec<&str> = f.entities_of("IfcRoot").filter_map(|e| e.get_str("GlobalId")).collect();
        let total = gids.len();
        gids.sort();
        gids.dedup();
        assert_eq!(gids.len(), total);
    }
}
