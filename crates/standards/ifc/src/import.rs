//! IFC4 / IFC2X3 import into document entities (`bim import <dir> <file.ifc>`, spec/cli.md).
//!
//! [`import_ifc`] maps a parsed [`StepFile`] to a list of [`ImportedEntity`]s (kind and props, in
//! creation order); the CLI turns them into ops. The mapping is a pure function of the file.
//!
//! **Identity.** An entity made from an IFC object has the 128 bits of the object's GlobalId as
//! its id, spelled as a 26-character ULID (so `bim export` reproduces the GlobalId, T5.2).
//! Entities the import derives (WallTypes, SlabOpenings from profile voids) get seeds that are
//! functions of their content or of their owner's id.
//!
//! **Units and placements.** Lengths are converted to metres from the project's length unit
//! (`IfcSIUnit` with any prefix, or an `IfcConversionBasedUnit` such as the foot); area and
//! volume units likewise for quantities and property values of those measures. Every
//! `IfcLocalPlacement` chain is resolved to a world transform; representation items are resolved
//! through `IfcMappedItem`s (`MappingTarget ∘ MappingOrigin`).
//!
//! **Mapping.**
//!
//! | IFC | Entity |
//! |---|---|
//! | `IfcBuildingStorey` | `Level`, `elevation` = the storey's world z (its `Elevation` when it has no placement) |
//! | `IfcWall` whose body is one vertical extrusion of a rectangle, a mitred quadrilateral/trapezoid, or a convex wall strip matching its `Axis` `Curve2D` | `Wall` (centreline from `Axis` when present, else the midline between parallel faces, with T-joined ends flush with a through wall's face extended to its centreline) with a `WallType` of its material layers (left layer first) |
//! | `IfcSlab` whose body is one vertical extrusion whose top lies at a storey's elevation | `Slab` (`boundary` counter-clockwise; profile voids become `SlabOpening`s) |
//! | `IfcColumn`: one vertical extrusion of an axis-aligned rectangle from one storey's elevation to another's | `Column` |
//! | `IfcBeam`: one horizontal extrusion of a rectangle with a horizontal and a vertical side (or one vertical extrusion of a rectangle) | `Beam` |
//! | `IfcOpeningElement` voiding an imported Wall with a box through its full thickness | `Opening` (`kind` door/window from its `IfcDoor`/`IfcWindow` filling (or subtype), which is not imported separately; an opening without such a filling is a `door` when it starts at the wall's base (`sill` 0) and a `window` otherwise, with a warning) |
//! | `IfcOpeningElement` voiding an imported Slab with a vertical prism through it | `SlabOpening` |
//! | `IfcSpace` | `Space` (`x y` a point inside its footprint, `name` its LongName, else its Name) |
//! | any other element, or one of the above whose body is not such an extrusion, or a Wall / Slab with an opening that is not such a box / prism, or a Column / Beam with openings | `Shape` (spec/sketch.md): `classification` = its IFC class, `level` = its storey, faces = its body's faces in its placement frame, with the bodies of its openings subtracted, `transform` = its placement |
//!
//! Classes are matched with their subtypes (`IfcWallStandardCase`, `IfcColumnStandardCase`,
//! `IfcDoorStandardCase`, …; see [`Schema::is_subtype_of`]).
//!
//! Shape faces come from extrusions (polygonal profiles; circles and arcs are tessellated),
//! faceted breps, shell- and face-based surface models, IFC4 triangulated / polygonal face sets,
//! `IfcBlock`s and boolean results (`IfcBooleanResult`, `IfcBooleanClippingResult`, `IfcCsgSolid`)
//! of those, evaluated with `bim_geom::boolean`: an `IfcHalfSpaceSolid` operand (on an `IfcPlane`)
//! becomes a box covering the other operand on the material side of the plane (`AgreementFlag`
//! true: the side the plane normal points away from), an `IfcPolygonalBoundedHalfSpace` that box
//! intersected with its boundary's prism. An element's openings are subtracted from its body the
//! same way when it becomes a Shape; those openings are not imported on their own (their fillings
//! are imported as elements in their own right). Vertices are shared by exact coordinates, a face
//! that is not planar within 1e-9 m is split into triangles fanned from its first vertex, and
//! closed shells are oriented outwards.
//!
//! Every element keeps its `Name` as the prop `name` and its property sets (occurrence over type)
//! as props `<PsetName>.<PropName>`: labels, texts and identifiers → Text, numeric measures and
//! integers → Num, IfcBoolean (and a definite IfcLogical) → Bool, enumerated and list values →
//! List; element quantities likewise as `<QtoName>.<QuantityName>`.
//!
//! **Invalid files.** A `FILE_SCHEMA` other than IFC4 (`IFC4`, `IFC4_ADD1`, `IFC4_ADD2`,
//! `IFC4_ADD2_TC1`) or IFC2X3 (`IFC2X3`, `IFC2X3_TC1`), and a reference to an instance the file
//! does not define anywhere under a product's placement or representation, make the whole file an
//! [`ImportError`].
//!
//! What cannot be mapped (curved sweeps, booleans the kernel cannot evaluate, unbounded results,
//! openings whose host is not imported) is skipped with a warning in [`Imported::warnings`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use bim_doc::{EntityId, Value};
use bim_geom::{boolean, BoolOp, Point3, Solid};
use bim_sketch::geom::{newell, Plane};
use bim_sketch::shape::clean_loop;
use bim_sketch::{Face, Shape};

use crate::guid;
use crate::model::{Param, StepFile};
use crate::schema::Schema;
use crate::typed::Entity;
use crate::writer::format_real;

/// Geometric equality (metres) for placement and profile tests.
const LEN_TOL: f64 = 1e-9;
/// Tolerance on unit-vector components (parallel / perpendicular tests).
const DIR_TOL: f64 = 1e-9;
/// How close a height must be to a storey elevation to sit on that Level (metres).
const LEVEL_TOL: f64 = 1e-6;
/// spec/sketch.md: every Shape face is planar within this distance.
const PLANAR_TOL: f64 = 1e-9;
/// Segments of a tessellated circle profile.
const CIRCLE_SEGMENTS: usize = 32;
/// Nesting limit for placements and mapped representations (cycle guard).
const MAX_DEPTH: usize = 64;

/// One entity the import creates (or updates, when the project already has it).
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedEntity {
    /// The name the entity is written with: its id's ULID, or a seed for derived entities.
    pub seed: String,
    pub id: EntityId,
    pub kind: String,
    pub props: Vec<(String, Value)>,
}

/// The result of [`import_ifc`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Imported {
    /// In creation order (Levels first; a WallType before its first Wall).
    pub entities: Vec<ImportedEntity>,
    /// What was skipped or approximated, one line each.
    pub warnings: Vec<String>,
}

/// Why a file cannot be imported at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportError(pub String);

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ImportError {}

/// The `FILE_SCHEMA` identifiers the import reads.
const READ_SCHEMAS: [(&str, Schema); 11] = [
    ("IFC4X3_ADD2", Schema::Ifc4),
    ("IFC4X3_ADD2_TC1", Schema::Ifc4),
    ("IFC4X3_ADD1", Schema::Ifc4),
    ("IFC4X3_TC1", Schema::Ifc4),
    ("IFC4X3", Schema::Ifc4),
    ("IFC4", Schema::Ifc4),
    ("IFC4_ADD1", Schema::Ifc4),
    ("IFC4_ADD2", Schema::Ifc4),
    ("IFC4_ADD2_TC1", Schema::Ifc4),
    ("IFC2X3", Schema::Ifc2x3),
    ("IFC2X3_TC1", Schema::Ifc2x3),
];

/// The schema of a `FILE_SCHEMA` identifier the import reads (exact, case-insensitive).
fn read_schema(id: &str) -> Option<Schema> {
    let id = id.trim();
    READ_SCHEMAS.iter().find(|(s, _)| s.eq_ignore_ascii_case(id)).map(|(_, s)| *s)
}

/// Maps an IFC4X3, IFC4 or IFC2X3 file to document entities. A file whose `FILE_SCHEMA` is none of
/// these, or whose products' placements or representations refer to undefined instances, is an error;
/// everything else imports what it can (see the module docs).
pub fn import_ifc(file: &StepFile) -> Result<Imported, ImportError> {
    let ids = file.schema_identifiers();
    if ids.is_empty() || !ids.iter().all(|s| read_schema(s) == Some(file.schema())) {
        let names: Vec<&str> = READ_SCHEMAS.iter().map(|(s, _)| *s).collect();
        return Err(ImportError(format!("unsupported FILE_SCHEMA {ids:?}: bim imports IFC4X3, IFC4 and IFC2X3 ({})", names.join(", "))));
    }
    check_references(file)?;
    let mut im = Importer::new(file);
    im.run();
    Ok(Imported { entities: im.out, warnings: im.warnings })
}

/// Every instance reachable from a product's placement or representation exists.
fn check_references(file: &StepFile) -> Result<(), ImportError> {
    fn refs(p: &Param, out: &mut Vec<u64>) {
        match p {
            Param::Ref(id) => out.push(*id),
            Param::List(items) => items.iter().for_each(|i| refs(i, out)),
            Param::Typed(_, inner) => refs(inner, out),
            _ => {}
        }
    }
    let schema = file.schema();
    let mut seen: HashSet<u64> = HashSet::new();
    let mut stack: Vec<(u64, u64)> = Vec::new();
    for inst in file.instances() {
        if !schema.is_subtype_of(&inst.entity, "IfcProduct") {
            continue;
        }
        let mut ids = Vec::new();
        for k in [P_PLACEMENT, P_REPRESENTATION] {
            if let Some(p) = inst.params.get(k) {
                refs(p, &mut ids);
            }
        }
        stack.extend(ids.into_iter().map(|r| (r, inst.id)));
        while let Some((id, from)) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(target) = file.get(id) else {
                let holder = file.get(from).map(|i| i.entity.as_str()).unwrap_or("?");
                return Err(ImportError(format!("#{from} ({holder}) refers to #{id}, which the file does not define (product #{} {})", inst.id, inst.entity)));
            };
            let mut ids = Vec::new();
            target.params.iter().for_each(|p| refs(p, &mut ids));
            stack.extend(ids.into_iter().map(|r| (r, id)));
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ linear algebra

type V3 = [f64; 3];
type V2 = [f64; 2];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: V3) -> Option<V3> {
    let n = norm(a);
    (n > 1e-300 && n.is_finite()).then(|| scale(a, 1.0 / n))
}
fn dot2(a: V2, b: V2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn sub2(a: V2, b: V2) -> V2 {
    [a[0] - b[0], a[1] - b[1]]
}
fn cross2(a: V2, b: V2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn perp(a: V2) -> V2 {
    [-a[1], a[0]]
}

/// An affine map `p ↦ m·p + t` (`m` row-major).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Xf {
    m: [[f64; 3]; 3],
    t: V3,
}

impl Xf {
    const ID: Xf = Xf { m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] };

    /// The map whose columns are `x`, `y`, `z` and whose origin is `t`.
    fn from_axes(x: V3, y: V3, z: V3, t: V3) -> Xf {
        Xf { m: [[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]], t }
    }
    fn dir(&self, d: V3) -> V3 {
        let m = &self.m;
        [
            m[0][0] * d[0] + m[0][1] * d[1] + m[0][2] * d[2],
            m[1][0] * d[0] + m[1][1] * d[1] + m[1][2] * d[2],
            m[2][0] * d[0] + m[2][1] * d[1] + m[2][2] * d[2],
        ]
    }
    fn apply(&self, p: V3) -> V3 {
        add(self.dir(p), self.t)
    }
    /// `self ∘ inner`.
    fn then(&self, inner: &Xf) -> Xf {
        let mut m = [[0.0; 3]; 3];
        for (r, row) in m.iter_mut().enumerate() {
            for (c, x) in row.iter_mut().enumerate() {
                *x = (0..3).map(|k| self.m[r][k] * inner.m[k][c]).sum();
            }
        }
        Xf { m, t: self.apply(inner.t) }
    }
    /// The inverse map, `None` when the linear part is singular.
    fn inverse(&self) -> Option<Xf> {
        let m = &self.m;
        let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
        if !(det.abs() > 1e-300) || !det.is_finite() {
            return None;
        }
        let c = |r0: usize, r1: usize, c0: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
        let inv = [
            [c(1, 2, 1, 2) / det, -c(0, 2, 1, 2) / det, c(0, 1, 1, 2) / det],
            [-c(1, 2, 0, 2) / det, c(0, 2, 0, 2) / det, -c(0, 1, 0, 2) / det],
            [c(1, 2, 0, 1) / det, -c(0, 2, 0, 1) / det, c(0, 1, 0, 1) / det],
        ];
        let lin = Xf { m: inv, t: [0.0; 3] };
        let t = lin.dir(self.t);
        Some(Xf { m: inv, t: [-t[0], -t[1], -t[2]] })
    }
    /// The 16 numbers of the Shape `transform` prop (column-major 4×4).
    fn column_major(&self) -> [f64; 16] {
        let m = &self.m;
        [
            m[0][0], m[1][0], m[2][0], 0.0, m[0][1], m[1][1], m[2][1], 0.0, m[0][2], m[1][2], m[2][2], 0.0, self.t[0], self.t[1],
            self.t[2], 1.0,
        ]
    }
}

// ------------------------------------------------------------------ plan polygons

fn signed_area(p: &[V2]) -> f64 {
    (0..p.len()).map(|i| cross2(p[i], p[(i + 1) % p.len()])).sum::<f64>() / 2.0
}

/// Drops consecutive (and closing) duplicate points.
fn dedup2(p: &mut Vec<V2>, tol: f64) {
    let mut out: Vec<V2> = Vec::with_capacity(p.len());
    for &q in p.iter() {
        if out.last().is_none_or(|l| (l[0] - q[0]).abs() > tol || (l[1] - q[1]).abs() > tol) {
            out.push(q);
        }
    }
    while out.len() > 1 {
        let (f, l) = (out[0], out[out.len() - 1]);
        if (f[0] - l[0]).abs() <= tol && (f[1] - l[1]).abs() <= tol {
            out.pop();
        } else {
            break;
        }
    }
    *p = out;
}

/// Drops vertices on the straight line between their neighbours.
fn drop_collinear(p: &[V2]) -> Vec<V2> {
    let mut pts = p.to_vec();
    loop {
        let n = pts.len();
        if n < 4 {
            return pts;
        }
        let ext = pts.iter().map(|q| q[0].abs().max(q[1].abs())).fold(1.0, f64::max);
        let k = (0..n).find(|&i| {
            let (a, b, c) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
            let (ab, bc) = (sub2(b, a), sub2(c, b));
            let len = (dot2(ab, ab).sqrt()) * (dot2(bc, bc).sqrt());
            cross2(ab, bc).abs() <= DIR_TOL * len.max(ext * LEN_TOL) && dot2(ab, bc) >= 0.0
        });
        match k {
            Some(i) => {
                pts.remove(i);
            }
            None => return pts,
        }
    }
}

fn bbox2(p: &[V2]) -> (V2, V2) {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for q in p {
        for k in 0..2 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    (lo, hi)
}

/// The rectangle `p` (4 corners after dropping collinear points, right angles): a corner and the
/// two side vectors from it.
fn rectangle(p: &[V2]) -> Option<(V2, V2, V2)> {
    let q = drop_collinear(p);
    if q.len() != 4 {
        return None;
    }
    let (a, b) = (sub2(q[1], q[0]), sub2(q[3], q[0]));
    let (la, lb) = (dot2(a, a).sqrt(), dot2(b, b).sqrt());
    if !(la > LEN_TOL && lb > LEN_TOL) || dot2(a, b).abs() > DIR_TOL * la * lb {
        return None;
    }
    let far = [q[0][0] + a[0] + b[0], q[0][1] + a[1] + b[1]];
    let ext = q.iter().map(|v| v[0].abs().max(v[1].abs())).fold(1.0, f64::max);
    if (far[0] - q[2][0]).abs() > LEN_TOL * ext || (far[1] - q[2][1]).abs() > LEN_TOL * ext {
        return None;
    }
    Some((q[0], a, b))
}

/// Whether a counter-clockwise polygon (after dropping collinear vertices) is convex.
fn is_convex_ccw(poly: &[V2]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let ext = poly.iter().map(|q| q[0].abs().max(q[1].abs())).fold(1.0, f64::max);
    for i in 0..n {
        let (a, b, c) = (poly[i], poly[(i + 1) % n], poly[(i + 2) % n]);
        let (ab, bc) = (sub2(b, a), sub2(c, b));
        let len = dot2(ab, ab).sqrt() * dot2(bc, bc).sqrt();
        if cross2(ab, bc) < -DIR_TOL * len.max(ext * LEN_TOL) {
            return false;
        }
    }
    true
}

/// Fitted plan geometry of a parametric wall strip.
struct WallGeomFit {
    p1: V2,
    p2: V2,
    u: V2,
    len: f64,
    t: f64,
    has_axis: bool,
    /// For non-axis quads, the vertex pairs forming end 0 and end 1 (for T-join face snapping).
    end_edges: Option<[[V2; 2]; 2]>,
}

/// Fits a convex CCW wall plan polygon to an explicit centreline `p1 -> p2` from an `Axis` curve.
fn wall_strip_from_axis(plan: &[V2], p1: V2, p2: V2) -> Option<WallGeomFit> {
    if !is_convex_ccw(plan) {
        return None;
    }
    let d = sub2(p2, p1);
    let len = dot2(d, d).sqrt();
    if !(len > LEN_TOL) {
        return None;
    }
    let u = [d[0] / len, d[1] / len];
    let v = perp(u);
    let w: Vec<f64> = plan.iter().map(|q| dot2(sub2(*q, p1), v)).collect();
    let w0 = w.iter().copied().fold(f64::INFINITY, f64::min);
    let w1 = w.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let t = w1 - w0;
    if !(t > LEN_TOL) || (w0 + w1).abs() > LEVEL_TOL {
        return None;
    }
    let has_edge = |target: f64| -> bool {
        (0..plan.len()).any(|i| {
            let j = (i + 1) % plan.len();
            if (w[i] - target).abs() > LEVEL_TOL || (w[j] - target).abs() > LEVEL_TOL {
                return false;
            }
            let e = sub2(plan[j], plan[i]);
            dot2(e, e).sqrt() > LEN_TOL
        })
    };
    if !has_edge(w0) || !has_edge(w1) {
        return None;
    }
    if plan.len() == 4 {
        let s: Vec<f64> = plan.iter().map(|q| dot2(sub2(*q, p1), u)).collect();
        let s0 = s.iter().copied().fold(f64::INFINITY, f64::min);
        let s1 = s.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let area = signed_area(plan).abs();
        if s0.abs() > LEVEL_TOL || (s1 - len).abs() > LEVEL_TOL || (area - len * t).abs() > LEVEL_TOL * (len + t) {
            return None;
        }
    }
    Some(WallGeomFit { p1, p2, u, len, t, has_axis: true, end_edges: None })
}

/// Fits a 4-vertex wall footprint (rectangle, mitred trapezoid, or parallelogram) without an `Axis`
/// curve. For a mitred end, the midpoint of the end edge lies on the exact centreline intersection.
fn wall_strip_quad(q: &[V2], world: &Xf, mat_t: Option<f64>) -> Option<WallGeomFit> {
    if q.len() != 4 {
        return None;
    }
    if let Some((_, a, b)) = rectangle(q) {
        let u = Importer::wall_axis(a, b, world);
        let v = perp(u);
        let s: Vec<f64> = q.iter().map(|pt| dot2(*pt, u)).collect();
        let w: Vec<f64> = q.iter().map(|pt| dot2(*pt, v)).collect();
        let (s0, s1) = (s.iter().copied().fold(f64::INFINITY, f64::min), s.iter().copied().fold(f64::NEG_INFINITY, f64::max));
        let (w0, w1) = (w.iter().copied().fold(f64::INFINITY, f64::min), w.iter().copied().fold(f64::NEG_INFINITY, f64::max));
        let (len, t) = (s1 - s0, w1 - w0);
        if !(len > LEN_TOL && t > LEN_TOL) {
            return None;
        }
        let wc = (w0 + w1) / 2.0;
        let p1 = [s0 * u[0] + wc * v[0], s0 * u[1] + wc * v[1]];
        let p2 = [s1 * u[0] + wc * v[0], s1 * u[1] + wc * v[1]];
        let e0 = [[s0 * u[0] + w0 * v[0], s0 * u[1] + w0 * v[1]], [s0 * u[0] + w1 * v[0], s0 * u[1] + w1 * v[1]]];
        let e1 = [[s1 * u[0] + w0 * v[0], s1 * u[1] + w0 * v[1]], [s1 * u[0] + w1 * v[0], s1 * u[1] + w1 * v[1]]];
        return Some(WallGeomFit { p1, p2, u, len, t, has_axis: false, end_edges: Some([e0, e1]) });
    }
    let edges: [V2; 4] = std::array::from_fn(|i| sub2(q[(i + 1) % 4], q[i]));
    let lens: [f64; 4] = edges.map(|e| dot2(e, e).sqrt());
    if lens.iter().any(|&l| !(l > LEN_TOL)) {
        return None;
    }
    let x = world.dir([1.0, 0.0, 0.0]);
    let xp = [x[0], x[1]];
    let lx = dot2(xp, xp).sqrt();
    let mut best: Option<(bool, f64, WallGeomFit)> = None;
    for k in 0..2 {
        let (ea, eb) = (edges[k], edges[k + 2]);
        let (la, lb) = (lens[k], lens[k + 2]);
        if cross2(ea, eb).abs() > DIR_TOL * la * lb || dot2(ea, eb) >= 0.0 {
            continue;
        }
        let mut a0 = q[k];
        let mut a1 = q[(k + 1) % 4];
        let mut b0 = q[(k + 3) % 4];
        let mut b1 = q[(k + 2) % 4];
        let mut u = [ea[0] / la, ea[1] / la];
        if lx > 0.0 && dot2(u, xp) < 0.0 {
            u = [-u[0], -u[1]];
            std::mem::swap(&mut a0, &mut a1);
            std::mem::swap(&mut b0, &mut b1);
        }
        let v = perp(u);
        let t = dot2(sub2(b0, a0), v).abs();
        let p1 = [(a0[0] + b0[0]) / 2.0, (a0[1] + b0[1]) / 2.0];
        let p2 = [(a1[0] + b1[0]) / 2.0, (a1[1] + b1[1]) / 2.0];
        let len = dot2(sub2(p2, p1), u);
        if !(len > LEN_TOL && t > LEN_TOL) {
            continue;
        }
        let aligned = lx > 1.0 - DIR_TOL && cross2(u, [xp[0] / lx, xp[1] / lx]).abs() <= DIR_TOL;
        let ok = match mat_t {
            Some(mt) => (t - mt).abs() <= LEVEL_TOL,
            None => aligned || len >= t,
        };
        if !ok {
            continue;
        }
        let fit = WallGeomFit { p1, p2, u, len, t, has_axis: false, end_edges: Some([[a0, b0], [a1, b1]]) };
        let better = match &best {
            None => true,
            Some((ba, bl, _)) => (aligned && !*ba) || (aligned == *ba && len > *bl),
        };
        if better {
            best = Some((aligned, len, fit));
        }
    }
    best.map(|(_, _, fit)| fit)
}

/// Whether `p` lies strictly inside the polygon (even-odd rule).
fn inside(poly: &[V2], p: V2) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if p[0] < x {
                c = !c;
            }
        }
    }
    c
}

/// A point inside a simple polygon: its centroid when that is inside, else the middle of the
/// first interval a horizontal line between two vertex heights cuts out of it.
fn interior_point(poly: &[V2]) -> Option<V2> {
    if poly.len() < 3 {
        return None;
    }
    let a = signed_area(poly);
    if a.abs() > 0.0 {
        let n = poly.len();
        let (mut cx, mut cy) = (0.0, 0.0);
        for i in 0..n {
            let (p, q) = (poly[i], poly[(i + 1) % n]);
            let w = cross2(p, q);
            cx += (p[0] + q[0]) * w;
            cy += (p[1] + q[1]) * w;
        }
        let c = [cx / (6.0 * a), cy / (6.0 * a)];
        if inside(poly, c) {
            return Some(c);
        }
    }
    let mut ys: Vec<f64> = poly.iter().map(|p| p[1]).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup();
    for w in ys.windows(2) {
        let y = (w[0] + w[1]) / 2.0;
        let n = poly.len();
        let mut xs: Vec<f64> = (0..n)
            .filter_map(|i| {
                let (a, b) = (poly[i], poly[(i + 1) % n]);
                ((a[1] > y) != (b[1] > y)).then(|| a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
            })
            .collect();
        xs.sort_by(f64::total_cmp);
        if xs.len() >= 2 && xs[1] > xs[0] {
            return Some([(xs[0] + xs[1]) / 2.0, y]);
        }
    }
    None
}

fn flat(p: &[V2]) -> Vec<Value> {
    p.iter().flat_map(|q| [Value::Num(clean(q[0])), Value::Num(clean(q[1]))]).collect()
}

/// `-0.0` → `0.0`.
fn clean(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

// ------------------------------------------------------------------ geometry carriers

/// A 2D profile in its own coordinates (metres): outer loop counter-clockwise, holes clockwise.
#[derive(Debug, Clone)]
struct Profile {
    outer: Vec<V2>,
    holes: Vec<Vec<V2>>,
    /// False when curves were tessellated.
    exact: bool,
}

impl Profile {
    fn normalized(mut outer: Vec<V2>, holes: Vec<Vec<V2>>, exact: bool) -> Result<Profile, String> {
        let ext = outer.iter().map(|q| q[0].abs().max(q[1].abs())).fold(1.0, f64::max);
        dedup2(&mut outer, LEN_TOL * ext);
        if outer.len() < 3 || signed_area(&outer).abs() <= LEN_TOL * ext {
            return Err("degenerate profile".into());
        }
        if signed_area(&outer) < 0.0 {
            outer.reverse();
        }
        let mut hs = Vec::new();
        for mut h in holes {
            dedup2(&mut h, LEN_TOL * ext);
            if h.len() < 3 || signed_area(&h).abs() <= LEN_TOL * ext {
                continue;
            }
            if signed_area(&h) > 0.0 {
                h.reverse();
            }
            hs.push(h);
        }
        Ok(Profile { outer, holes: hs, exact })
    }
}

/// An extruded solid in some frame: the profile's loops on its base plane and the extrusion vector.
#[derive(Debug, Clone)]
struct Prism {
    outer: Vec<V3>,
    holes: Vec<Vec<V3>>,
    ext: V3,
    exact: bool,
}

impl Prism {
    fn vertices(&self) -> Vec<V3> {
        let base: Vec<V3> = self.outer.iter().chain(self.holes.iter().flatten()).copied().collect();
        base.iter().copied().chain(base.iter().map(|&p| add(p, self.ext))).collect()
    }

    /// The exact volume: net profile area times the extrusion's component along the profile normal.
    fn volume(&self) -> f64 {
        let n = newell(&self.outer);
        let Some(nu) = unit(n) else { return 0.0 };
        let holes: f64 = self.holes.iter().map(|h| norm(newell(h)) / 2.0).sum();
        (norm(n) / 2.0 - holes) * dot(self.ext, nu).abs()
    }

    /// The faces: base, top and sides, oriented outwards when the extrusion runs to the side the
    /// outer loop's normal points to (else all inwards; the caller orients closed shells).
    fn faces(&self) -> Vec<Vec<Vec<V3>>> {
        let up = |l: &Vec<V3>| -> Vec<V3> { l.iter().map(|&p| add(p, self.ext)).collect() };
        let rev = |l: &Vec<V3>| -> Vec<V3> { l.iter().rev().copied().collect() };
        let mut out = Vec::new();
        let mut bottom = vec![rev(&self.outer)];
        bottom.extend(self.holes.iter().map(rev));
        out.push(bottom);
        let mut top = vec![up(&self.outer)];
        top.extend(self.holes.iter().map(up));
        out.push(top);
        for l in std::iter::once(&self.outer).chain(self.holes.iter()) {
            for i in 0..l.len() {
                let (a, b) = (l[i], l[(i + 1) % l.len()]);
                out.push(vec![vec![a, b, add(b, self.ext), add(a, self.ext)]]);
            }
        }
        out
    }

    /// A vertical prism: its plan outline (counter-clockwise), plan holes and z range; `None` when
    /// the extrusion is not vertical or the base is not horizontal.
    fn vertical(&self) -> Option<(Vec<V2>, Vec<Vec<V2>>, f64, f64)> {
        let e = self.ext;
        let len = norm(e);
        if !(len > LEN_TOL) || (e[0] * e[0] + e[1] * e[1]).sqrt() > DIR_TOL * len {
            return None;
        }
        let z = self.outer[0][2];
        let ext = self.vertices().iter().map(|p| p[0].abs().max(p[1].abs()).max(p[2].abs())).fold(1.0, f64::max);
        if self.outer.iter().chain(self.holes.iter().flatten()).any(|p| (p[2] - z).abs() > LEN_TOL * ext) {
            return None;
        }
        let plan = |l: &Vec<V3>| -> Vec<V2> { l.iter().map(|p| [p[0], p[1]]).collect() };
        let mut outer = plan(&self.outer);
        if signed_area(&outer) < 0.0 {
            outer.reverse();
        }
        let holes = self.holes.iter().map(plan).collect();
        Some((outer, holes, z.min(z + e[2]), z.max(z + e[2])))
    }
}

/// Faces gathered for a Shape: vertices shared by exact coordinates.
#[derive(Default)]
struct FaceSet {
    vertices: Vec<V3>,
    index: HashMap<[u64; 3], usize>,
    faces: Vec<Vec<Vec<usize>>>,
    fanned: usize,
    holes_dropped: usize,
}

impl FaceSet {
    fn vertex(&mut self, p: V3) -> usize {
        let p = [clean(p[0]), clean(p[1]), clean(p[2])];
        let key = [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()];
        let n = self.vertices.len();
        *self.index.entry(key).or_insert_with(|| {
            self.vertices.push(p);
            n
        })
    }

    /// Adds a face (outer loop first, then holes). A degenerate face is dropped; a face that is
    /// not planar is split into triangles fanned from its first vertex (holes dropped).
    fn add(&mut self, loops: Vec<Vec<V3>>) {
        let mut idx: Vec<Vec<usize>> = Vec::new();
        for (k, l) in loops.into_iter().enumerate() {
            let mut lp: Vec<usize> = l.into_iter().map(|p| self.vertex(p)).collect();
            clean_loop(&mut lp);
            if lp.len() < 3 {
                if k == 0 {
                    return;
                }
                continue;
            }
            idx.push(lp);
        }
        if idx.is_empty() {
            return;
        }
        let pts = |lp: &Vec<usize>, vs: &Vec<V3>| -> Vec<V3> { lp.iter().map(|&i| vs[i]).collect() };
        let outer = pts(&idx[0], &self.vertices);
        let Some(plane) = Plane::from_loop(&outer) else {
            if idx.len() == 1 && idx[0].len() == 3 {
                self.faces.push(idx);
            }
            return;
        };
        let planar = idx.iter().flatten().all(|&i| plane.dist(self.vertices[i]).abs() <= PLANAR_TOL);
        if planar {
            self.faces.push(idx);
            return;
        }
        if idx.len() > 1 {
            self.holes_dropped += idx.len() - 1;
        }
        self.fanned += 1;
        let o = &idx[0];
        for k in 1..o.len() - 1 {
            let tri = vec![o[0], o[k], o[k + 1]];
            let p = pts(&tri, &self.vertices);
            if norm(newell(&p)) > 0.0 {
                self.faces.push(vec![tri]);
            }
        }
    }
}

// ------------------------------------------------------------------ solids

/// The closed solid of a face set: oriented outwards; an error when the faces do not close a
/// volume.
fn solid_of_set(set: FaceSet) -> Result<Solid, String> {
    let mut shape = Shape {
        vertices: set.vertices,
        faces: set.faces.into_iter().enumerate().map(|(k, loops)| Face { id: k as u64 + 1, loops }).collect(),
        edges: Vec::new(),
        products: None,
    };
    shape.orient_closed();
    if !shape.is_closed() || !(shape.volume() > 0.0) {
        return Err("not a closed solid".into());
    }
    let points = shape.vertices.iter().map(|p| Point3::new(p[0], p[1], p[2])).collect();
    Ok(Solid::from_faces(points, shape.faces.into_iter().map(|f| f.loops).collect()))
}

/// The closed solid bounded by faces given as point loops (outer loop first).
fn solid_of_faces(faces: Vec<Vec<Vec<V3>>>) -> Result<Solid, String> {
    let mut set = FaceSet::default();
    for f in faces {
        set.add(f);
    }
    solid_of_set(set)
}

/// Adds the faces of a solid (outer loop first, then holes).
fn add_solid(set: &mut FaceSet, s: &Solid) {
    for f in &s.faces {
        let loops = f
            .loops
            .iter()
            .map(|&h| {
                s.loop_vertices(h)
                    .into_iter()
                    .map(|v| {
                        let p = s.vertices[v].point;
                        [p.x, p.y, p.z]
                    })
                    .collect()
            })
            .collect();
        set.add(loops);
    }
}

/// The prism of plan polygon `poly` between heights `z0 < z1`, in the frame `m`.
fn prism_solid(m: &Xf, poly: &[V2], z0: f64, z1: f64) -> Result<Solid, String> {
    let p = Prism { outer: poly.iter().map(|q| m.apply([q[0], q[1], z0])).collect(), holes: Vec::new(), ext: m.dir([0.0, 0.0, z1 - z0]), exact: true };
    solid_of_faces(p.faces())
}

/// The bounds of points mapped by `m`; `None` for no points.
fn bounds_in(m: &Xf, pts: impl Iterator<Item = V3>) -> Option<(V3, V3)> {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    let mut any = false;
    for p in pts {
        let q = m.apply(p);
        for k in 0..3 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
        any = true;
    }
    any.then_some((lo, hi))
}

fn solid_points(s: &Solid) -> impl Iterator<Item = V3> + '_ {
    s.vertices.iter().map(|v| [v.point.x, v.point.y, v.point.z])
}

// ------------------------------------------------------------------ importer

struct LevelInfo {
    id: EntityId,
    elevation: f64,
}

/// A Wall the import made parametric, for its openings.
#[derive(Clone, Copy)]
struct WallFrame {
    id: EntityId,
    p1: V2,
    u: V2,
    z0: f64,
    len: f64,
    height: f64,
    thickness: f64,
}

/// Bookkeeping for a parametric wall emitted into `Importer::out`, used to snap T-joined ends
/// flush with a through wall's face onto that wall's centreline when no `Axis` was supplied.
struct WallRecord {
    ifc_id: u64,
    out_idx: usize,
    level: EntityId,
    has_axis: bool,
    end_edges: Option<[[V2; 2]; 2]>,
}

/// A Slab the import made parametric, for its openings.
struct SlabFrame {
    id: EntityId,
    z0: f64,
    z1: f64,
}

struct Importer<'a> {
    f: &'a StepFile,
    length: f64,
    area: f64,
    volume: f64,
    angle: f64,
    placements: HashMap<u64, Xf>,
    container: HashMap<u64, u64>,
    parent: HashMap<u64, u64>,
    children: HashMap<u64, Vec<u64>>,
    groups: HashMap<u64, Vec<u64>>,
    member_of: HashMap<u64, Vec<u64>>,
    port_connections: HashMap<u64, (u64, u64)>,
    mat_props: HashMap<u64, Vec<u64>>,
    voids: HashMap<u64, u64>,
    /// The openings voiding each element, in file order.
    hosted: HashMap<u64, Vec<u64>>,
    fills: HashMap<u64, u64>,
    filled_by: HashMap<u64, u64>,
    psets: HashMap<u64, Vec<u64>>,
    types: HashMap<u64, u64>,
    materials: HashMap<u64, u64>,
    material_ids: HashMap<u64, EntityId>,
    material_by_name: HashMap<String, EntityId>,
    levels: BTreeMap<u64, LevelInfo>,
    walls: HashMap<u64, WallFrame>,
    wall_records: Vec<WallRecord>,
    slabs: HashMap<u64, SlabFrame>,
    roofs: HashMap<u64, EntityId>,
    roof_planes: HashMap<u64, (EntityId, f64, f64)>,
    mep_systems: HashMap<u64, EntityId>,
    mep_ports: HashMap<u64, EntityId>,
    panelboards: HashMap<u64, EntityId>,
    tasks: HashMap<u64, EntityId>,
    assigned_process: HashMap<u64, u64>,
    sequences: HashMap<u64, Vec<u64>>,
    /// IFC elements already handled parametrically (skip generic Shape fallback).
    handled: HashSet<u64>,
    /// Fillings an imported Opening stands for.
    represented: HashSet<u64>,
    /// Elements imported as Shapes with their openings subtracted.
    cut: HashSet<u64>,
    emitted: HashSet<EntityId>,
    out: Vec<ImportedEntity>,
    warnings: Vec<String>,
}

/// Attribute positions every `IfcProduct` shares in both schemas.
const P_GLOBAL_ID: usize = 0;
const P_NAME: usize = 2;
const P_PLACEMENT: usize = 5;
const P_REPRESENTATION: usize = 6;

fn param_ref(p: Option<&Param>) -> Option<u64> {
    p.and_then(Param::as_ref_id)
}

fn exact_class(e: &Entity, name: &str) -> bool {
    e.entity().eq_ignore_ascii_case(name)
}

fn length_measure(t: &str) -> bool {
    matches!(t, "IFCLENGTHMEASURE" | "IFCPOSITIVELENGTHMEASURE" | "IFCNONNEGATIVELENGTHMEASURE")
}

fn is_internal_openbim_pset(name: &str) -> bool {
    matches!(
        name,
        "openbim_Material"
            | "openbim_Site"
            | "openbim_GradingPad"
            | "openbim_Grid"
            | "openbim_Wall"
            | "openbim_Slab"
            | "openbim_Opening"
            | "openbim_Roof"
            | "openbim_RoofPlane"
            | "openbim_RoofOpening"
            | "openbim_Chimney"
            | "openbim_SectionMarker"
            | "openbim_DetailMarker"
            | "openbim_Stair"
            | "openbim_StairFlight"
            | "openbim_StairLanding"
            | "openbim_Railing"
            | "openbim_Foundation"
            | "openbim_MepSystem"
            | "openbim_Port"
            | "openbim_Segment"
            | "openbim_Panelboard"
            | "openbim_Circuit"
            | "openbim_AssemblyDefinition"
            | "openbim_AssemblyInstance"
            | "openbim_ScheduleTask"
    )
}

fn si_prefix(p: Option<&str>) -> f64 {
    match p {
        Some("EXA") => 1e18,
        Some("PETA") => 1e15,
        Some("TERA") => 1e12,
        Some("GIGA") => 1e9,
        Some("MEGA") => 1e6,
        Some("KILO") => 1e3,
        Some("HECTO") => 1e2,
        Some("DECA") => 1e1,
        Some("DECI") => 1e-1,
        Some("CENTI") => 1e-2,
        Some("MILLI") => 1e-3,
        Some("MICRO") => 1e-6,
        Some("NANO") => 1e-9,
        Some("PICO") => 1e-12,
        Some("FEMTO") => 1e-15,
        Some("ATTO") => 1e-18,
        _ => 1.0,
    }
}

impl<'a> Importer<'a> {
    fn new(f: &'a StepFile) -> Importer<'a> {
        let mut im = Importer {
            f,
            length: 1.0,
            area: 1.0,
            volume: 1.0,
            angle: 1.0,
            placements: HashMap::new(),
            container: HashMap::new(),
            parent: HashMap::new(),
            children: HashMap::new(),
            groups: HashMap::new(),
            member_of: HashMap::new(),
            port_connections: HashMap::new(),
            mat_props: HashMap::new(),
            voids: HashMap::new(),
            hosted: HashMap::new(),
            fills: HashMap::new(),
            filled_by: HashMap::new(),
            psets: HashMap::new(),
            types: HashMap::new(),
            materials: HashMap::new(),
            material_ids: HashMap::new(),
            material_by_name: HashMap::new(),
            levels: BTreeMap::new(),
            walls: HashMap::new(),
            wall_records: Vec::new(),
            slabs: HashMap::new(),
            roofs: HashMap::new(),
            roof_planes: HashMap::new(),
            mep_systems: HashMap::new(),
            mep_ports: HashMap::new(),
            panelboards: HashMap::new(),
            tasks: HashMap::new(),
            assigned_process: HashMap::new(),
            sequences: HashMap::new(),
            handled: HashSet::new(),
            represented: HashSet::new(),
            cut: HashSet::new(),
            emitted: HashSet::new(),
            out: Vec::new(),
            warnings: Vec::new(),
        };
        im.units();
        im.relationships();
        im
    }

    fn warn(&mut self, msg: String) {
        self.warnings.push(msg);
    }

    fn describe(e: &Entity) -> String {
        let name = e.param(P_NAME).and_then(Param::as_str).unwrap_or("");
        format!("#{} {} '{}'", e.id(), e.type_name(), name)
    }

    // ---------------------------------------------------------- units

    /// The SI factor of a unit (`IfcSIUnit` or `IfcConversionBasedUnit`), and its unit type.
    fn unit_factor(&self, e: Entity, depth: usize) -> Option<(String, f64)> {
        if depth > 8 {
            return None;
        }
        let ty = e.get_enum("UnitType")?.to_string();
        if e.is_a("IfcSIUnit") {
            let p = si_prefix(e.get_enum("Prefix"));
            let f = match e.get_enum("Name") {
                Some("SQUARE_METRE") => p * p,
                Some("CUBIC_METRE") => p * p * p,
                _ => p,
            };
            return Some((ty, f));
        }
        if e.is_a("IfcConversionBasedUnit") {
            let m = e.get_entity("ConversionFactor")?;
            let v = m.get("ValueComponent")?.as_f64()?;
            let (_, f) = self.unit_factor(m.get_entity("UnitComponent")?, depth + 1)?;
            let x = v * f;
            return (x.is_finite() && x > 0.0).then_some((ty, x));
        }
        None
    }

    fn units(&mut self) {
        let f = self.f;
        let assignment = f
            .entities_of("IfcProject")
            .find_map(|p| p.get_entity("UnitsInContext"))
            .or_else(|| f.entities_of("IfcUnitAssignment").next());
        let Some(ua) = assignment else { return };
        for u in ua.get_entities("Units") {
            match self.unit_factor(u, 0) {
                Some((t, x)) if t == "LENGTHUNIT" => self.length = x,
                Some((t, x)) if t == "AREAUNIT" => self.area = x,
                Some((t, x)) if t == "VOLUMEUNIT" => self.volume = x,
                Some((t, x)) if t == "PLANEANGLEUNIT" => self.angle = x,
                _ => {}
            }
        }
    }

    // ---------------------------------------------------------- relationships

    fn relationships(&mut self) {
        let f = self.f;
        for r in f.entities_of("IfcRelContainedInSpatialStructure") {
            let Some(s) = r.get_ref("RelatingStructure") else { continue };
            for e in r.get_refs("RelatedElements") {
                self.container.entry(e).or_insert(s);
            }
        }
        for r in f.entities_of("IfcRelAggregates") {
            let Some(p) = r.get_ref("RelatingObject") else { continue };
            for c in r.get_refs("RelatedObjects") {
                self.parent.entry(c).or_insert(p);
                self.children.entry(p).or_default().push(c);
            }
        }
        for r in f.entities_of("IfcRelAssignsToGroup") {
            let Some(g) = r.get_ref("RelatingGroup") else { continue };
            for o in r.get_refs("RelatedObjects") {
                self.groups.entry(g).or_default().push(o);
                self.member_of.entry(o).or_default().push(g);
            }
        }
        for r in f.entities_of("IfcRelConnectsPorts") {
            if let (Some(a), Some(b), Some(el)) = (r.get_ref("RelatingPort"), r.get_ref("RelatedPort"), r.get_ref("RealizingElement")) {
                self.port_connections.entry(el).or_insert((a, b));
            }
        }
        for mp in f.entities_of("IfcMaterialProperties") {
            if let Some(m) = mp.get_ref("Material") {
                self.mat_props.entry(m).or_default().push(mp.id());
            }
        }
        for r in f.entities_of("IfcRelVoidsElement") {
            if let (Some(h), Some(o)) = (r.get_ref("RelatingBuildingElement"), r.get_ref("RelatedOpeningElement")) {
                if !self.voids.contains_key(&o) {
                    self.voids.insert(o, h);
                    self.hosted.entry(h).or_default().push(o);
                }
            }
        }
        for r in f.entities_of("IfcRelFillsElement") {
            if let (Some(o), Some(e)) = (r.get_ref("RelatingOpeningElement"), r.get_ref("RelatedBuildingElement")) {
                self.fills.entry(o).or_insert(e);
                self.filled_by.entry(e).or_insert(o);
            }
        }
        for r in f.entities_of("IfcRelDefinesByProperties") {
            let defs: Vec<u64> = match r.get("RelatingPropertyDefinition") {
                Some(p) => p.as_ref_id().map(|x| vec![x]).unwrap_or_else(|| p.ref_ids()),
                None => continue,
            };
            for o in r.get_refs("RelatedObjects") {
                self.psets.entry(o).or_default().extend(defs.iter().copied());
            }
        }
        for r in f.entities_of("IfcRelDefinesByType") {
            let Some(t) = r.get_ref("RelatingType") else { continue };
            for o in r.get_refs("RelatedObjects") {
                self.types.entry(o).or_insert(t);
            }
        }
        for r in f.entities_of("IfcRelAssociatesMaterial") {
            let Some(m) = r.get_ref("RelatingMaterial") else { continue };
            for o in r.get_refs("RelatedObjects") {
                self.materials.entry(o).or_insert(m);
            }
        }
        for r in f.entities_of("IfcRelAssignsToProcess") {
            let Some(proc_id) = r.get_ref("RelatingProcess") else { continue };
            for o in r.get_refs("RelatedObjects") {
                self.assigned_process.entry(o).or_insert(proc_id);
            }
        }
        for r in f.entities_of("IfcRelSequence") {
            if let (Some(pred), Some(succ)) = (r.get_ref("RelatingProcess"), r.get_ref("RelatedProcess")) {
                self.sequences.entry(succ).or_default().push(pred);
            }
        }
    }

    /// The storey an object belongs to: through containment, decomposition, the host it voids or
    /// the opening it fills.
    fn level_of(&self, id: u64) -> Option<&LevelInfo> {
        let mut cur = id;
        for _ in 0..MAX_DEPTH {
            if let Some(l) = self.levels.get(&cur) {
                return Some(l);
            }
            cur = *self
                .container
                .get(&cur)
                .or_else(|| self.parent.get(&cur))
                .or_else(|| self.voids.get(&cur))
                .or_else(|| self.filled_by.get(&cur))?;
        }
        None
    }

    /// The Level at height `z`: `preferred` when it is there, else the first in file order.
    fn level_at(&self, z: f64, preferred: Option<EntityId>) -> Option<EntityId> {
        let at = |l: &&LevelInfo| (l.elevation - z).abs() <= LEVEL_TOL;
        if let Some(p) = preferred {
            if self.levels.values().filter(at).any(|l| l.id == p) {
                return Some(p);
            }
        }
        self.levels.values().find(at).map(|l| l.id)
    }

    // ---------------------------------------------------------- placements

    fn point(&self, e: &Entity) -> V3 {
        let c = e.get_f64s("Coordinates");
        let g = |k: usize| c.get(k).copied().unwrap_or(0.0) * self.length;
        [g(0), g(1), g(2)]
    }

    fn direction(e: Option<Entity>) -> Option<V3> {
        let r = e?.get_f64s("DirectionRatios");
        unit([r.first().copied().unwrap_or(0.0), r.get(1).copied().unwrap_or(0.0), r.get(2).copied().unwrap_or(0.0)])
    }

    /// An `IfcAxis2Placement3D` / `2D` as a map (identity for anything else).
    fn axis_placement(&self, e: Option<Entity>) -> Xf {
        let Some(e) = e else { return Xf::ID };
        let loc = e.get_entity("Location").map(|p| self.point(&p)).unwrap_or([0.0; 3]);
        if e.is_a("IfcAxis2Placement3D") {
            let z = Importer::direction(e.get_entity("Axis")).unwrap_or([0.0, 0.0, 1.0]);
            let r = Importer::direction(e.get_entity("RefDirection")).unwrap_or([1.0, 0.0, 0.0]);
            return frame(z, r, loc);
        }
        if e.is_a("IfcAxis2Placement2D") {
            let r = Importer::direction(e.get_entity("RefDirection")).unwrap_or([1.0, 0.0, 0.0]);
            return frame([0.0, 0.0, 1.0], [r[0], r[1], 0.0], [loc[0], loc[1], 0.0]);
        }
        Xf::ID
    }

    /// The world map of an `IfcObjectPlacement`.
    fn placement(&mut self, id: u64, depth: usize) -> Xf {
        if let Some(x) = self.placements.get(&id) {
            return *x;
        }
        let Some(e) = self.f.entity(id) else { return Xf::ID };
        let x = if depth < MAX_DEPTH && e.is_a("IfcLocalPlacement") {
            let rel = e.get_ref("PlacementRelTo").map(|r| self.placement(r, depth + 1)).unwrap_or(Xf::ID);
            rel.then(&self.axis_placement(e.get_entity("RelativePlacement")))
        } else {
            let msg = format!("placement #{id} ({}) is not supported; taken as the identity", e.type_name());
            self.warn(msg);
            Xf::ID
        };
        self.placements.insert(id, x);
        x
    }

    fn object_xf(&mut self, e: &Entity) -> Xf {
        match param_ref(e.param(P_PLACEMENT)) {
            Some(p) => self.placement(p, 0),
            None => Xf::ID,
        }
    }

    /// An `IfcCartesianTransformationOperator3D` (or its non-uniform subtype).
    fn operator(&self, e: Option<Entity>) -> Xf {
        let Some(e) = e else { return Xf::ID };
        let z = Importer::direction(e.get_entity("Axis3")).unwrap_or([0.0, 0.0, 1.0]);
        let x_in = Importer::direction(e.get_entity("Axis1")).unwrap_or([1.0, 0.0, 0.0]);
        let o = e.get_entity("LocalOrigin").map(|p| self.point(&p)).unwrap_or([0.0; 3]);
        let base = frame(z, x_in, o);
        let s = e.get_f64("Scale").unwrap_or(1.0);
        let s2 = e.get_f64("Scale2").unwrap_or(s);
        let s3 = e.get_f64("Scale3").unwrap_or(s);
        let col = |k: usize, f: f64| [base.m[0][k] * f, base.m[1][k] * f, base.m[2][k] * f];
        Xf::from_axes(col(0, s), col(1, s2), col(2, s3), o)
    }

    // ---------------------------------------------------------- representations

    /// The body items of a product, each with its map into the product's placement frame;
    /// `Ok(None)` when it has no body representation.
    fn body_items(&self, e: &Entity) -> Result<Option<Vec<(Xf, Entity<'a>)>>, String> {
        let Some(pds) = param_ref(e.param(P_REPRESENTATION)).and_then(|r| self.f.entity(r)) else { return Ok(None) };
        let reps = pds.get_entities("Representations");
        let solid = |r: &Entity| {
            matches!(
                r.get_str("RepresentationType").unwrap_or(""),
                "SweptSolid" | "AdvancedSweptSolid" | "Brep" | "AdvancedBrep" | "SolidModel" | "CSG" | "Clipping" | "Tessellation" | "SurfaceModel" | "MappedRepresentation"
            )
        };
        let rep = reps
            .iter()
            .find(|r| r.get_str("RepresentationIdentifier").is_some_and(|s| s.eq_ignore_ascii_case("Body")))
            .or_else(|| reps.iter().find(|r| r.get_str("RepresentationIdentifier").is_none() && solid(r)))
            .or_else(|| reps.iter().find(|r| solid(r)));
        let Some(rep) = rep else { return Ok(None) };
        let mut out = Vec::new();
        self.items(rep, Xf::ID, 0, &mut out)?;
        Ok(Some(out))
    }

    fn items(&self, rep: &Entity<'a>, xf: Xf, depth: usize, out: &mut Vec<(Xf, Entity<'a>)>) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("mapped representations nest too deep".into());
        }
        for it in rep.get_entities("Items") {
            if it.is_a("IfcMappedItem") {
                let src = it.get_entity("MappingSource").ok_or("IfcMappedItem without a MappingSource")?;
                let origin = self.axis_placement(src.get_entity("MappingOrigin"));
                let target = self.operator(it.get_entity("MappingTarget"));
                let inner = src.get_entity("MappedRepresentation").ok_or("IfcRepresentationMap without a representation")?;
                self.items(&inner, xf.then(&target).then(&origin), depth + 1, out)?;
            } else {
                out.push((xf, it));
            }
        }
        Ok(())
    }

    // ---------------------------------------------------------- profiles and curves

    fn curve(&self, e: &Entity) -> Result<(Vec<V2>, bool), String> {
        let l = self.length;
        if e.is_a("IfcPolyline") {
            return Ok((e.get_entities("Points").iter().map(|p| self.point(p)).map(|p| [p[0], p[1]]).collect(), true));
        }
        if e.is_a("IfcIndexedPolyCurve") {
            let list = e.get_entity("Points").ok_or("IfcIndexedPolyCurve without points")?;
            let pts: Vec<V2> = list
                .get_list("CoordList")
                .unwrap_or(&[])
                .iter()
                .map(|c| {
                    let v = c.f64s();
                    [v.first().copied().unwrap_or(0.0) * l, v.get(1).copied().unwrap_or(0.0) * l]
                })
                .collect();
            let at = |i: &Param| -> Result<V2, String> {
                let k = i.as_i64().ok_or("bad index")?;
                pts.get((k - 1).max(0) as usize).copied().filter(|_| k >= 1).ok_or_else(|| format!("index {k} out of range"))
            };
            let Some(segs) = e.get_list("Segments") else { return Ok((pts.clone(), true)) };
            let mut out = Vec::new();
            let mut exact = true;
            for s in segs {
                let (ty, inner) = s.as_typed().ok_or("untyped IfcIndexedPolyCurve segment")?;
                let ix = inner.as_list().ok_or("segment without indices")?;
                match ty {
                    "IFCLINEINDEX" => {
                        for i in ix {
                            out.push(at(i)?);
                        }
                    }
                    "IFCARCINDEX" if ix.len() == 3 => {
                        exact = false;
                        out.extend(arc(at(&ix[0])?, at(&ix[1])?, at(&ix[2])?, 16));
                    }
                    other => return Err(format!("unsupported segment {other}")),
                }
            }
            return Ok((out, exact));
        }
        if e.is_a("IfcCompositeCurve") {
            let mut out: Vec<V2> = Vec::new();
            let mut exact = true;
            for seg in e.get_entities("Segments") {
                let pc = seg.get_entity("ParentCurve").ok_or("IfcCompositeCurveSegment without a parent curve")?;
                let (mut pts, seg_exact) = self.curve(&pc)?;
                exact &= seg_exact;
                if seg.get_bool("SameSense") == Some(false) {
                    pts.reverse();
                }
                if let (Some(&last), Some(&first)) = (out.last(), pts.first()) {
                    let d = sub2(first, last);
                    if dot2(d, d).sqrt() <= LEN_TOL {
                        pts.remove(0);
                    }
                }
                out.extend(pts);
            }
            return Ok((out, exact));
        }
        if e.is_a("IfcTrimmedCurve") {
            let basis = e.get_entity("BasisCurve").ok_or("IfcTrimmedCurve without a basis curve")?;
            if basis.is_a("IfcCircle") {
                let r = basis.get_f64("Radius").ok_or("IfcCircle without a radius")? * l;
                if !(r > 0.0 && r.is_finite()) {
                    return Err("invalid IfcCircle radius".into());
                }
                let pos = self.axis_placement(basis.get_entity("Position"));
                let inv = pos.inverse().ok_or("degenerate IfcCircle placement")?;
                let prefer_cart = e.get_enum("MasterRepresentation") == Some("CARTESIAN");
                let trim_angle = |name: &str| -> Result<f64, String> {
                    let list = e.get_list(name).ok_or_else(|| format!("IfcTrimmedCurve without {name}"))?;
                    let mut param = None;
                    let mut cart = None;
                    for item in list {
                        if let Some((ty, inner)) = item.as_typed() {
                            if ty.eq_ignore_ascii_case("IFCPARAMETERVALUE") {
                                param = inner.as_f64().map(|a| a * self.angle);
                            }
                        } else if let Some(ref_id) = item.as_ref_id() {
                            if let Some(pt) = self.f.entity(ref_id) {
                                let q = inv.apply(self.point(&pt));
                                cart = Some(q[1].atan2(q[0]));
                            }
                        }
                    }
                    let ang = if prefer_cart { cart.or(param) } else { param.or(cart) };
                    ang.ok_or_else(|| format!("unsupported {name} on IfcTrimmedCurve"))
                };
                let t1 = trim_angle("Trim1")?;
                let t2 = trim_angle("Trim2")?;
                let tau = std::f64::consts::TAU;
                let norm_pos = |a: f64| {
                    let x = a.rem_euclid(tau);
                    if x <= 1e-12 { tau } else { x }
                };
                let ccw = e.get_bool("SenseAgreement") != Some(false);
                let sweep = if ccw { norm_pos(t2 - t1) } else { -norm_pos(t1 - t2) };
                let segs = ((sweep.abs() / (tau / 128.0)).ceil() as usize).clamp(4, 128);
                let pts = (0..=segs)
                    .map(|k| {
                        let t = t1 + sweep * k as f64 / segs as f64;
                        let p = pos.apply([r * t.cos(), r * t.sin(), 0.0]);
                        [p[0], p[1]]
                    })
                    .collect();
                return Ok((pts, false));
            }
            return Err(format!("unsupported trimmed basis curve {}", basis.type_name()));
        }
        Err(format!("unsupported profile curve {}", e.type_name()))
    }

    fn profile(&self, e: &Entity) -> Result<Profile, String> {
        let l = self.length;
        if e.get_enum("ProfileType") == Some("CURVE") {
            return Err("a CURVE profile has no area".into());
        }
        let pos = |e: &Entity| -> Xf { self.axis_placement(e.get_entity("Position")) };
        let place = |x: &Xf, p: Vec<V2>| -> Vec<V2> { p.into_iter().map(|q| x.apply([q[0], q[1], 0.0])).map(|q| [q[0], q[1]]).collect() };
        if exact_class(e, "IfcRectangleProfileDef") {
            let (x, y) = (e.get_f64("XDim").ok_or("no XDim")? * l / 2.0, e.get_f64("YDim").ok_or("no YDim")? * l / 2.0);
            let pts = place(&pos(e), vec![[-x, -y], [x, -y], [x, y], [-x, y]]);
            return Profile::normalized(pts, Vec::new(), true);
        }
        if exact_class(e, "IfcCircleProfileDef") {
            let r = e.get_f64("Radius").ok_or("no Radius")? * l;
            let pts = (0..CIRCLE_SEGMENTS)
                .map(|k| {
                    let a = std::f64::consts::TAU * k as f64 / CIRCLE_SEGMENTS as f64;
                    [r * a.cos(), r * a.sin()]
                })
                .collect();
            return Profile::normalized(place(&pos(e), pts), Vec::new(), false);
        }
        if exact_class(e, "IfcIShapeProfileDef") {
            let g = |k: &str| e.get_f64(k).map(|v| v * l).ok_or_else(|| format!("no {k}"));
            let (w, d, tw, tf) = (g("OverallWidth")? / 2.0, g("OverallDepth")? / 2.0, g("WebThickness")? / 2.0, g("FlangeThickness")?);
            let fillet = e.get_f64("FilletRadius").unwrap_or(0.0) != 0.0;
            let pts = vec![
                [-w, -d],
                [w, -d],
                [w, -d + tf],
                [tw, -d + tf],
                [tw, d - tf],
                [w, d - tf],
                [w, d],
                [-w, d],
                [-w, d - tf],
                [-tw, d - tf],
                [-tw, -d + tf],
                [-w, -d + tf],
            ];
            return Profile::normalized(place(&pos(e), pts), Vec::new(), !fillet);
        }
        if e.is_a("IfcArbitraryClosedProfileDef") {
            let (outer, mut exact) = self.curve(&e.get_entity("OuterCurve").ok_or("no OuterCurve")?)?;
            let mut holes = Vec::new();
            for c in e.get_entities("InnerCurves") {
                let (h, ex) = self.curve(&c)?;
                exact &= ex;
                holes.push(h);
            }
            return Profile::normalized(outer, holes, exact);
        }
        Err(format!("unsupported profile {}", e.type_name()))
    }

    /// An `IfcExtrudedAreaSolid` mapped by `xf`.
    fn prism(&self, solid: &Entity, xf: &Xf) -> Result<Prism, String> {
        let prof = self.profile(&solid.get_entity("SweptArea").ok_or("no SweptArea")?)?;
        let s = xf.then(&self.axis_placement(solid.get_entity("Position")));
        let d = Importer::direction(solid.get_entity("ExtrudedDirection")).ok_or("no ExtrudedDirection")?;
        let depth = solid.get_f64("Depth").ok_or("no Depth")? * self.length;
        if !(depth > 0.0) {
            return Err("non-positive extrusion depth".into());
        }
        let lift = |l: &Vec<V2>| -> Vec<V3> { l.iter().map(|p| s.apply([p[0], p[1], 0.0])).collect() };
        Ok(Prism { outer: lift(&prof.outer), holes: prof.holes.iter().map(lift).collect(), ext: s.dir(scale(d, depth)), exact: prof.exact })
    }

    // ---------------------------------------------------------- faces

    fn loop_points(&self, lp: &Entity, xf: &Xf) -> Result<Vec<V3>, String> {
        if lp.is_a("IfcPolyLoop") {
            return Ok(lp.get_entities("Polygon").iter().map(|p| xf.apply(self.point(p))).collect());
        }
        Err(format!("unsupported loop {}", lp.type_name()))
    }

    fn face(&self, face: &Entity, xf: &Xf, set: &mut FaceSet) -> Result<(), String> {
        let mut outer: Option<Vec<V3>> = None;
        let mut others: Vec<Vec<V3>> = Vec::new();
        for b in face.get_entities("Bounds") {
            let mut pts = self.loop_points(&b.get_entity("Bound").ok_or("face bound without a loop")?, xf)?;
            if b.get_bool("Orientation") == Some(false) {
                pts.reverse();
            }
            if b.is_a("IfcFaceOuterBound") && outer.is_none() {
                outer = Some(pts);
            } else {
                others.push(pts);
            }
        }
        let outer = match outer {
            Some(o) => o,
            None => {
                let Some(k) = (0..others.len()).max_by(|&a, &b| norm(newell(&others[a])).total_cmp(&norm(newell(&others[b])))) else {
                    return Ok(());
                };
                others.remove(k)
            }
        };
        let mut loops = vec![outer];
        loops.extend(others);
        set.add(loops);
        Ok(())
    }

    fn faces_of_set(&self, fs: &Entity, xf: &Xf, set: &mut FaceSet) -> Result<(), String> {
        for face in fs.get_entities("CfsFaces") {
            self.face(&face, xf, set)?;
        }
        Ok(())
    }

    /// Points of an `IfcCartesianPointList3D`, mapped.
    fn point_list(&self, e: &Entity, xf: &Xf) -> Result<Vec<V3>, String> {
        let list = e.get_entity("Coordinates").ok_or("face set without coordinates")?;
        let l = self.length;
        Ok(list
            .get_list("CoordList")
            .unwrap_or(&[])
            .iter()
            .map(|c| {
                let v = c.f64s();
                let g = |k: usize| v.get(k).copied().unwrap_or(0.0) * l;
                xf.apply([g(0), g(1), g(2)])
            })
            .collect())
    }

    /// Adds the faces of one representation item.
    fn item_faces(&self, item: &Entity, xf: &Xf, set: &mut FaceSet, approx: &mut bool) -> Result<(), String> {
        if item.is_a("IfcBooleanResult") || item.is_a("IfcCsgSolid") {
            let s = self.closed_solid(item, xf, approx, 0)?;
            add_solid(set, &s);
            return Ok(());
        }
        if item.is_a("IfcBlock") {
            let g = |k: &str| item.get_f64(k).map(|v| v * self.length).filter(|v| *v > 0.0).ok_or_else(|| format!("IfcBlock without a positive {k}"));
            let (x, y, z) = (g("XLength")?, g("YLength")?, g("ZLength")?);
            let m = xf.then(&self.axis_placement(item.get_entity("Position")));
            let p = Prism { outer: [[0.0, 0.0], [x, 0.0], [x, y], [0.0, y]].iter().map(|q| m.apply([q[0], q[1], 0.0])).collect(), holes: Vec::new(), ext: m.dir([0.0, 0.0, z]), exact: true };
            for f in p.faces() {
                set.add(f);
            }
            return Ok(());
        }
        if item.is_a("IfcExtrudedAreaSolid") {
            let p = self.prism(item, xf)?;
            *approx |= !p.exact;
            for f in p.faces() {
                set.add(f);
            }
            return Ok(());
        }
        if item.is_a("IfcFacetedBrep") {
            let outer = item.get_entity("Outer").ok_or("brep without a shell")?;
            if !item.get_refs("Voids").is_empty() {
                return Err("IfcFacetedBrepWithVoids voids are not supported".into());
            }
            return self.faces_of_set(&outer, xf, set);
        }
        if item.is_a("IfcShellBasedSurfaceModel") {
            for s in item.get_entities("SbsmBoundary") {
                self.faces_of_set(&s, xf, set)?;
            }
            return Ok(());
        }
        if item.is_a("IfcFaceBasedSurfaceModel") {
            for s in item.get_entities("FbsmFaces") {
                self.faces_of_set(&s, xf, set)?;
            }
            return Ok(());
        }
        if item.is_a("IfcTriangulatedFaceSet") || item.is_a("IfcPolygonalFaceSet") {
            let pts = self.point_list(item, xf)?;
            let pn: Vec<i64> = item.get_list("PnIndex").map(|l| l.iter().filter_map(Param::as_i64).collect()).unwrap_or_default();
            let at = |k: i64| -> Result<V3, String> {
                let k = if pn.is_empty() { k } else { *pn.get((k - 1).max(0) as usize).filter(|_| k >= 1).ok_or("PnIndex out of range")? };
                pts.get((k - 1).max(0) as usize).copied().filter(|_| k >= 1).ok_or_else(|| format!("coordinate index {k} out of range"))
            };
            let lp = |p: &Param| -> Result<Vec<V3>, String> { p.as_list().unwrap_or(&[]).iter().map(|i| at(i.as_i64().unwrap_or(0))).collect() };
            if item.is_a("IfcTriangulatedFaceSet") {
                for t in item.get_list("CoordIndex").unwrap_or(&[]) {
                    set.add(vec![lp(t)?]);
                }
            } else {
                for face in item.get_entities("Faces") {
                    let mut loops = vec![lp(face.get("CoordIndex").ok_or("face without indices")?)?];
                    if let Some(inner) = face.get_list("InnerCoordIndices") {
                        for h in inner {
                            loops.push(lp(h)?);
                        }
                    }
                    set.add(loops);
                }
            }
            return Ok(());
        }
        Err(format!("unsupported body item {}", item.type_name()))
    }

    /// One representation item (or boolean operand) as a closed solid, mapped by `xf`.
    fn closed_solid(&self, item: &Entity, xf: &Xf, approx: &mut bool, depth: usize) -> Result<Solid, String> {
        if depth > MAX_DEPTH {
            return Err("boolean operands nest too deep".into());
        }
        if item.is_a("IfcBooleanResult") {
            return self.boolean_result(item, xf, approx, depth);
        }
        if item.is_a("IfcCsgSolid") {
            let root = item.get_entity("TreeRootExpression").ok_or("IfcCsgSolid without a tree root")?;
            return self.closed_solid(&root, xf, approx, depth + 1);
        }
        if item.is_a("IfcHalfSpaceSolid") {
            return Err(format!("an unbounded {} is not a solid", item.type_name()));
        }
        let mut set = FaceSet::default();
        self.item_faces(item, xf, &mut set, approx)?;
        solid_of_set(set).map_err(|m| format!("{} #{}: {m}", item.type_name(), item.id()))
    }

    /// An `IfcBooleanResult` (or `IfcBooleanClippingResult`) evaluated with `bim_geom::boolean`.
    fn boolean_result(&self, item: &Entity, xf: &Xf, approx: &mut bool, depth: usize) -> Result<Solid, String> {
        let op = match item.get_enum("Operator") {
            Some("DIFFERENCE") => BoolOp::Difference,
            Some("UNION") => BoolOp::Union,
            Some("INTERSECTION") => BoolOp::Intersection,
            other => return Err(format!("{} #{} with operator {other:?}", item.type_name(), item.id())),
        };
        let first = item.get_entity("FirstOperand").ok_or("boolean result without a first operand")?;
        let second = item.get_entity("SecondOperand").ok_or("boolean result without a second operand")?;
        let a = self.closed_solid(&first, xf, approx, depth + 1)?;
        let b = if second.is_a("IfcHalfSpaceSolid") {
            if op == BoolOp::Union {
                return Err(format!("{} #{}: the union with a half space is unbounded", item.type_name(), item.id()));
            }
            self.half_space(&second, xf, &a, approx)?
        } else {
            self.closed_solid(&second, xf, approx, depth + 1)?
        };
        boolean(&a, &b, op).map_err(|e| format!("{} #{} could not be evaluated: {e}", item.type_name(), item.id()))
    }

    /// The part of a half space (`IfcHalfSpaceSolid` on an `IfcPlane`, or an
    /// `IfcPolygonalBoundedHalfSpace`) that matters to `other`: a box in the plane's frame on the
    /// material side, reaching well past `other` in every direction (and, for a polygonal bounded
    /// one, intersected with the prism of its boundary).
    fn half_space(&self, h: &Entity, xf: &Xf, other: &Solid, approx: &mut bool) -> Result<Solid, String> {
        let what = format!("{} #{}", h.type_name(), h.id());
        let plane = h.get_entity("BaseSurface").filter(|p| p.is_a("IfcPlane")).ok_or_else(|| format!("{what}: its base surface is not an IfcPlane"))?;
        let m = xf.then(&self.axis_placement(plane.get_entity("Position")));
        let inv = m.inverse().ok_or_else(|| format!("{what}: degenerate plane placement"))?;
        let Some((lo, hi)) = bounds_in(&inv, solid_points(other)) else { return Ok(Solid::new()) };
        let margin = |lo: V3, hi: V3| (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f64::max) / 2.0 + 1.0;
        let mg = margin(lo, hi);
        // AgreementFlag true: the plane normal points away from the material (z ≤ 0).
        let (z0, z1) = if h.get_bool("AgreementFlag") != Some(false) { (lo[2].min(0.0) - mg, 0.0) } else { (0.0, hi[2].max(0.0) + mg) };
        let rect = [[lo[0] - mg, lo[1] - mg], [hi[0] + mg, lo[1] - mg], [hi[0] + mg, hi[1] + mg], [lo[0] - mg, hi[1] + mg]];
        let half = prism_solid(&m, &rect, z0, z1).map_err(|e| format!("{what}: {e}"))?;
        if !h.is_a("IfcPolygonalBoundedHalfSpace") {
            return Ok(half);
        }
        let q = xf.then(&self.axis_placement(h.get_entity("Position")));
        let qi = q.inverse().ok_or_else(|| format!("{what}: degenerate placement"))?;
        let boundary = h.get_entity("PolygonalBoundary").ok_or_else(|| format!("{what}: no boundary"))?;
        let (mut poly, exact) = self.curve(&boundary).map_err(|e| format!("{what}: {e}"))?;
        *approx |= !exact;
        let ext = poly.iter().map(|p| p[0].abs().max(p[1].abs())).fold(1.0, f64::max);
        dedup2(&mut poly, LEN_TOL * ext);
        if poly.len() < 3 || signed_area(&poly).abs() <= LEN_TOL * ext {
            return Err(format!("{what}: degenerate boundary"));
        }
        if signed_area(&poly) < 0.0 {
            poly.reverse();
        }
        let (lo, hi) = bounds_in(&qi, solid_points(&half).chain(solid_points(other))).unwrap_or(([0.0; 3], [0.0; 3]));
        let mg = margin(lo, hi);
        let prism = prism_solid(&q, &poly, lo[2] - mg, hi[2] + mg).map_err(|e| format!("{what}: {e}"))?;
        boolean(&half, &prism, BoolOp::Intersection).map_err(|e| format!("{what} could not be evaluated: {e}"))
    }

    // ---------------------------------------------------------- property sets

    fn prop_value(&self, p: &Param) -> Option<Value> {
        let num = |x: f64| x.is_finite().then_some(Value::Num(x));
        match p {
            Param::Typed(t, inner) => match t.as_str() {
                "IFCBOOLEAN" | "IFCLOGICAL" => inner.as_bool().map(Value::Bool),
                t if length_measure(t) => num(inner.as_f64()? * self.length),
                "IFCAREAMEASURE" => num(inner.as_f64()? * self.area),
                "IFCVOLUMEMEASURE" => num(inner.as_f64()? * self.volume),
                _ => match &**inner {
                    Param::String(s) => Some(Value::Text(s.clone())),
                    Param::Real(x) => num(*x),
                    Param::Integer(i) => num(*i as f64),
                    Param::Enum(e) => Some(Value::Text(e.clone())),
                    other => self.prop_value(other),
                },
            },
            Param::String(s) => Some(Value::Text(s.clone())),
            Param::Real(x) => num(*x),
            Param::Integer(i) => num(*i as f64),
            Param::Enum(e) => match e.as_str() {
                "T" => Some(Value::Bool(true)),
                "F" => Some(Value::Bool(false)),
                "U" => None,
                _ => Some(Value::Text(e.clone())),
            },
            Param::List(items) => Some(Value::List(items.iter().filter_map(|i| self.prop_value(i)).collect())),
            _ => None,
        }
    }

    fn property_set(&self, def: &Entity, out: &mut BTreeMap<String, Value>) {
        let Some(set) = def.get_str("Name").filter(|s| !s.is_empty()) else { return };
        if is_internal_openbim_pset(set) {
            return;
        }
        if def.is_a("IfcPropertySet") {
            for p in def.get_entities("HasProperties") {
                let Some(name) = p.get_str("Name").filter(|s| !s.is_empty()) else { continue };
                let v = if p.is_a("IfcPropertySingleValue") {
                    p.get("NominalValue").and_then(|v| self.prop_value(v))
                } else if p.is_a("IfcPropertyEnumeratedValue") {
                    p.get("EnumerationValues").and_then(|v| self.prop_value(v)).map(|v| match v {
                        Value::List(mut l) if l.len() == 1 => l.remove(0),
                        v => v,
                    })
                } else if p.is_a("IfcPropertyListValue") {
                    p.get("ListValues").and_then(|v| self.prop_value(v))
                } else {
                    None
                };
                if let Some(v) = v {
                    out.insert(format!("{set}.{name}"), v);
                }
            }
        } else if def.is_a("IfcElementQuantity") {
            for q in def.get_entities("Quantities") {
                let Some(name) = q.get_str("Name").filter(|s| !s.is_empty()) else { continue };
                let v = if q.is_a("IfcQuantityLength") {
                    q.get_f64("LengthValue").map(|x| x * self.length)
                } else if q.is_a("IfcQuantityArea") {
                    q.get_f64("AreaValue").map(|x| x * self.area)
                } else if q.is_a("IfcQuantityVolume") {
                    q.get_f64("VolumeValue").map(|x| x * self.volume)
                } else if q.is_a("IfcQuantityCount") {
                    q.get_f64("CountValue")
                } else if q.is_a("IfcQuantityWeight") {
                    q.get_f64("WeightValue")
                } else {
                    None
                };
                if let Some(v) = v.filter(|x| x.is_finite()) {
                    out.insert(format!("{set}.{name}"), Value::Num(v));
                }
            }
        }
    }

    /// Reads the raw properties of a named `IfcPropertySet` on `obj` (keyed by bare property name).
    fn read_pset_raw(&self, obj: u64, target_name: &str) -> Option<BTreeMap<String, Value>> {
        let mut out = BTreeMap::new();
        let mut found = false;
        for d in self.psets.get(&obj).into_iter().flatten().filter_map(|d| self.f.entity(*d)) {
            if !d.is_a("IfcPropertySet") || d.get_str("Name") != Some(target_name) {
                continue;
            }
            found = true;
            for p in d.get_entities("HasProperties") {
                let Some(name) = p.get_str("Name").filter(|s| !s.is_empty()) else { continue };
                let v = if p.is_a("IfcPropertySingleValue") {
                    p.get("NominalValue").and_then(|v| self.prop_value(v))
                } else if p.is_a("IfcPropertyListValue") {
                    p.get("ListValues").and_then(|v| self.prop_value(v))
                } else if p.is_a("IfcPropertyEnumeratedValue") {
                    p.get("EnumerationValues").and_then(|v| self.prop_value(v)).map(|v| match v {
                        Value::List(mut l) if l.len() == 1 => l.remove(0),
                        v => v,
                    })
                } else {
                    None
                };
                if let Some(v) = v {
                    out.insert(name.to_string(), v);
                }
            }
        }
        found.then_some(out)
    }

    fn guid_ref(ps: &BTreeMap<String, Value>, key: &str) -> Option<EntityId> {
        match ps.get(key) {
            Some(Value::Text(s)) => guid::expand(s).map(EntityId),
            _ => None,
        }
    }

    /// Property sets and quantities of an object: its type's first, then its own.
    fn props_of(&self, obj: u64, out: &mut BTreeMap<String, Value>) {
        if let Some(t) = self.types.get(&obj).and_then(|t| self.f.entity(*t)) {
            for d in t.get_entities("HasPropertySets") {
                self.property_set(&d, out);
            }
            for d in self.psets.get(&t.id()).into_iter().flatten().filter_map(|d| self.f.entity(*d)) {
                self.property_set(&d, out);
            }
        }
        for d in self.psets.get(&obj).into_iter().flatten().filter_map(|d| self.f.entity(*d)) {
            self.property_set(&d, out);
        }
    }

    // ---------------------------------------------------------- output

    /// The id of a product, from its GlobalId; `None` (with a warning) when it has none or it is
    /// a duplicate.
    fn product_id(&mut self, e: &Entity) -> Option<EntityId> {
        let g = e.param(P_GLOBAL_ID).and_then(Param::as_str).unwrap_or("");
        let Some(v) = guid::expand(g) else {
            let msg = format!("{}: invalid GlobalId {g:?}; skipped", Importer::describe(e));
            self.warn(msg);
            return None;
        };
        let id = EntityId(v);
        if self.emitted.contains(&id) {
            let msg = format!("{}: duplicate GlobalId {g}; skipped", Importer::describe(e));
            self.warn(msg);
            return None;
        }
        Some(id)
    }

    fn emit(&mut self, seed: String, id: EntityId, kind: &str, props: Vec<(String, Value)>) {
        if !self.emitted.insert(id) {
            return;
        }
        self.out.push(ImportedEntity { seed, id, kind: kind.to_string(), props });
    }

    /// Emits an entity made from IFC object `e` with `props`, then its name and property sets.
    fn emit_object(&mut self, e: &Entity, id: EntityId, kind: &str, mut props: Vec<(String, Value)>, extra_psets: &[u64]) {
        if let Some(n) = e.param(P_NAME).and_then(Param::as_str).filter(|s| !s.is_empty()) {
            let allows_name = bim_schema::core_spec(kind)
                .and_then(|spec| bim_schema::prop_spec(spec, "name"))
                .is_some();
            if allows_name && !props.iter().any(|(k, _)| k == "name") {
                props.insert(0, ("name".into(), Value::Text(n.to_string())));
            }
        }
        if let Some(&proc_ifc) = self.assigned_process.get(&e.id()) {
            if let Some(&task_id) = self.tasks.get(&proc_ifc) {
                if !props.iter().any(|(k, _)| k == "wbs_task")
                    && bim_schema::core_spec(kind).and_then(|spec| bim_schema::prop_spec(spec, "wbs_task")).is_some()
                {
                    props.push(("wbs_task".into(), Value::Ref(task_id)));
                }
            }
        }
        let mut ps = BTreeMap::new();
        for x in extra_psets {
            self.props_of(*x, &mut ps);
        }
        self.props_of(e.id(), &mut ps);
        props.extend(ps);
        self.emit(id.to_ulid_string(), id, kind, props);
    }

    // ---------------------------------------------------------- the passes

    fn run(&mut self) {
        let f = self.f;
        // 1. Materials carrying openbim_Material properties (ensures original GlobalIds & physical/PBR props).
        self.import_materials();

        // 2. Site.
        self.import_site();

        // 3. Levels.
        for st in f.entities_of("IfcBuildingStorey") {
            let Some(id) = self.product_id(&st) else { continue };
            let elevation = match param_ref(st.param(P_PLACEMENT)) {
                Some(p) => self.placement(p, 0).t[2],
                None => st.get_f64("Elevation").unwrap_or(0.0) * self.length,
            };
            self.levels.insert(st.id(), LevelInfo { id, elevation });
            let mut lprops = vec![("elevation".into(), Value::Num(clean(elevation)))];
            if let Some(name) = st.get_str("Name").filter(|s| !s.is_empty()) {
                lprops.push(("name".into(), Value::Text(name.to_string())));
            }
            self.emit_object(&st, id, "Level", lprops, &[]);
        }

        // 4. Grids, GradingPads, SectionMarkers, DetailMarkers, ScheduleTasks.
        self.import_grids();
        self.import_grading_pads();
        self.import_section_markers();
        self.import_detail_markers();
        self.import_schedule_tasks();

        // 5. Parametric multi-part Roof/RoofPlane, Chimney, Stair/StairFlight/StairLanding, Railing.
        self.import_roofs();
        self.import_chimneys();
        self.import_stairs();
        self.import_railings();

        // 6. MEP: MepSystem, Port, Segment (routed waypoints + slope/inverts/fittings), Panelboard, Circuit.
        self.import_mep();

        // 6b. Assemblies: mark IfcElementAssembly and its expanded AssemblyMember proxies handled before generic scan.
        self.mark_assemblies_handled();

        // Mark parametric Foundations before generic candidate scan so Wall/Column are emitted first.
        let param_footings: Vec<Entity> = f
            .entities_of("IfcFooting")
            .filter(|ft| self.read_pset_raw(ft.id(), "openbim_Foundation").is_some())
            .collect();
        for ft in &param_footings {
            self.handled.insert(ft.id());
        }

        // 7. Elements other than openings, opening fillings, and already-handled parametric kinds.
        let candidates: Vec<Entity> = f
            .instances()
            .filter_map(|i| f.entity(i.id))
            .filter(|e| {
                if self.handled.contains(&e.id()) {
                    return false;
                }
                if e.def.is_some() {
                    e.is_a("IfcElement") && !e.is_a("IfcFeatureElement")
                } else {
                    // Classes outside the tables: products by their relationships.
                    !e.entity().eq_ignore_ascii_case("IfcGrid")
                        && (self.container.contains_key(&e.id()) || self.parent.contains_key(&e.id()))
                        && e.param(P_GLOBAL_ID).and_then(Param::as_str).is_some()
                }
            })
            .collect();
        for e in &candidates {
            if !self.filled_by.contains_key(&e.id()) {
                self.element(e);
            }
        }
        self.snap_t_joins();

        // 8. Parametric Foundations (after Wall/Column hosts exist).
        self.import_foundations(&param_footings);

        // 9. Openings.
        for o in f.entities_of("IfcOpeningElement") {
            self.opening(&o);
        }
        // 10. Fillings no Opening stands for.
        for e in &candidates {
            if self.filled_by.contains_key(&e.id()) && !self.represented.contains(&e.id()) {
                self.element(e);
            }
        }
        for e in f.entities_of("IfcFeatureElement").filter(|e| !e.is_a("IfcOpeningElement")) {
            let msg = format!("{}: feature elements other than openings are not imported", Importer::describe(&e));
            self.warn(msg);
        }
        // 11. Spaces.
        for sp in f.entities_of("IfcSpace") {
            self.space(&sp);
        }
        // 12. AssemblyDefinition & AssemblyInstance (after member elements are emitted).
        self.import_assemblies();
    }

    // ---------------------------------------------------------- v2 parametric importers

    /// Emits `Material` entities for any `openbim_Material` `IfcPropertySet` (attached to
    /// `IfcBuilding`) and any `IfcMaterial` carrying `IfcMaterialProperties` ("openbim_Material").
    fn import_materials(&mut self) {
        let psets: Vec<Entity> = self
            .f
            .entities_of("IfcPropertySet")
            .filter(|ps| ps.get_str("Name") == Some("openbim_Material"))
            .collect();
        for ps in psets {
            let mut extra: BTreeMap<String, Value> = BTreeMap::new();
            for p in ps.get_entities("HasProperties") {
                let Some(pname) = p.get_str("Name").filter(|s| !s.is_empty()) else { continue };
                let v = if p.is_a("IfcPropertySingleValue") {
                    p.get("NominalValue").and_then(|v| self.prop_value(v))
                } else if p.is_a("IfcPropertyListValue") {
                    p.get("ListValues").and_then(|v| self.prop_value(v))
                } else {
                    None
                };
                if let Some(v) = v {
                    extra.insert(pname.to_string(), v);
                }
            }
            let name = match extra.get("name") {
                Some(Value::Text(s)) => s.clone(),
                _ => continue,
            };
            let (seed, id) = if let Some(gid) = Self::guid_ref(&extra, "guid") {
                (gid.to_ulid_string(), gid)
            } else {
                let s = format!("ifc-material/{name}");
                let i = EntityId::derive(&s);
                (s, i)
            };
            let mut props = vec![("name".into(), Value::Text(name.clone()))];
            for (k, v) in extra {
                if k != "guid" && k != "name" {
                    props.push((k, v));
                }
            }
            self.emit(seed, id, "Material", props);
            self.material_by_name.entry(name).or_insert(id);
        }
        let mats: Vec<Entity> = self.f.entities_of("IfcMaterial").collect();
        for m in mats {
            if self.mat_props.contains_key(&m.id()) {
                let _ = self.material_entity(&m);
            }
        }
    }

    /// Emits (or returns cached) `Material` entity for an `IfcMaterial`, restoring physical, PBR
    /// optical, and drafting properties (and original GlobalId) from `openbim_Material` if present.
    fn material_entity(&mut self, m: &Entity) -> EntityId {
        if let Some(&id) = self.material_ids.get(&m.id()) {
            return id;
        }
        let name = m.get_str("Name").unwrap_or("").to_string();
        if let Some(&id) = self.material_by_name.get(&name) {
            self.material_ids.insert(m.id(), id);
            return id;
        }
        let mut extra: BTreeMap<String, Value> = BTreeMap::new();
        for mp_id in self.mat_props.get(&m.id()).cloned().unwrap_or_default() {
            let Some(mp) = self.f.entity(mp_id) else { continue };
            if mp.get_str("Name") != Some("openbim_Material") {
                continue;
            }
            for p in mp.get_entities("Properties") {
                let Some(pname) = p.get_str("Name").filter(|s| !s.is_empty()) else { continue };
                let v = if p.is_a("IfcPropertySingleValue") {
                    p.get("NominalValue").and_then(|v| self.prop_value(v))
                } else if p.is_a("IfcPropertyListValue") {
                    p.get("ListValues").and_then(|v| self.prop_value(v))
                } else {
                    None
                };
                if let Some(v) = v {
                    extra.insert(pname.to_string(), v);
                }
            }
        }
        let (seed, id) = if let Some(gid) = Self::guid_ref(&extra, "guid") {
            (gid.to_ulid_string(), gid)
        } else {
            let s = format!("ifc-material/{name}");
            let i = EntityId::derive(&s);
            (s, i)
        };
        let mut props = vec![("name".into(), Value::Text(name.clone()))];
        for (k, v) in extra {
            if k != "guid" && k != "name" {
                props.push((k, v));
            }
        }
        self.emit(seed, id, "Material", props);
        self.material_ids.insert(m.id(), id);
        self.material_by_name.entry(name).or_insert(id);
        id
    }

    /// Resolves the `Material` entity directly associated with `obj` via `IfcRelAssociatesMaterial`.
    fn material_of(&mut self, obj: u64) -> Option<EntityId> {
        let mid = self
            .materials
            .get(&obj)
            .copied()
            .or_else(|| self.types.get(&obj).and_then(|ty| self.materials.get(ty).copied()))?;
        let m = self.f.entity(mid)?;
        if m.is_a("IfcMaterial") {
            return Some(self.material_entity(&m));
        }
        None
    }

    fn import_site(&mut self) {
        let f = self.f;
        let Some(site) = f.entities_of("IfcSite").next() else { return };
        let ps = self.read_pset_raw(site.id(), "openbim_Site");
        let ref_elev = site.get_f64("RefElevation").map(|x| x * self.length);
        let map_conv = f.entities_of("IfcMapConversion").next();
        let proj_crs = map_conv
            .as_ref()
            .and_then(|mc| mc.get_entity("TargetCRS"))
            .filter(|c| c.is_a("IfcProjectedCRS"))
            .or_else(|| f.entities_of("IfcProjectedCRS").next());
        let ctx_true_north = f
            .entities_of("IfcGeometricRepresentationContext")
            .find_map(|ctx| ctx.get_entity("TrueNorth"))
            .and_then(|dir| {
                let r = dir.get_f64s("DirectionRatios");
                if r.len() >= 2 {
                    Some((-r[0]).atan2(r[1]))
                } else {
                    None
                }
            })
            .or_else(|| {
                let mc = map_conv.as_ref()?;
                let xa = mc.get_f64("XAxisAbscissa")?;
                let xo = mc.get_f64("XAxisOrdinate")?;
                Some((-xo).atan2(xa))
            });
        let compound_deg = |attr: &str| -> Option<f64> {
            let Param::List(items) = site.get(attr)? else { return None };
            let vals: Vec<f64> = items.iter().filter_map(Param::as_f64).collect();
            if vals.len() < 3 {
                return None;
            }
            let sign = if vals.iter().any(|&v| v < 0.0) { -1.0 } else { 1.0 };
            let d = vals[0].abs();
            let m = vals[1].abs();
            let s = vals[2].abs();
            let us = vals.get(3).copied().unwrap_or(0.0).abs();
            Some(sign * (d + m / 60.0 + (s + us / 1_000_000.0) / 3600.0))
        };
        let ref_lat = compound_deg("RefLatitude");
        let ref_lon = compound_deg("RefLongitude");
        let body_items = self.body_items(&site).ok().flatten().filter(|v| !v.is_empty());
        let site_mat = self.material_of(site.id());
        // Skip bare boilerplate IfcSite wrappers carrying no site metadata, georeferencing, terrain, elevation, or TrueNorth.
        if ps.is_none()
            && ref_elev.is_none()
            && ctx_true_north.is_none()
            && body_items.is_none()
            && site_mat.is_none()
            && map_conv.is_none()
            && proj_crs.is_none()
            && ref_lat.is_none()
            && ref_lon.is_none()
        {
            return;
        }
        let Some(id) = self.product_id(&site) else { return };
        let mut props: Vec<(String, Value)> = Vec::new();
        if let Some(Value::Text(nm)) = ps.as_ref().and_then(|m| m.get("name")) {
            props.push(("name".into(), Value::Text(nm.clone())));
        }
        let ground_elev = ps
            .as_ref()
            .and_then(|m| match m.get("ground_elevation") {
                Some(Value::Num(x)) => Some(*x),
                _ => None,
            })
            .or(ref_elev)
            .unwrap_or(0.0);
        props.push(("ground_elevation".into(), Value::Num(clean(ground_elev))));

        let true_north = ps
            .as_ref()
            .and_then(|m| match m.get("true_north_angle") {
                Some(Value::Num(x)) => Some(*x),
                _ => None,
            })
            .or(ctx_true_north)
            .unwrap_or(0.0);
        props.push(("true_north_angle".into(), Value::Num(clean(true_north))));

        if let Some(Value::Num(ed)) = ps.as_ref().and_then(|m| m.get("earth_depth")) {
            props.push(("earth_depth".into(), Value::Num(clean(*ed))));
        }
        if let Some(Value::Text(du)) = ps.as_ref().and_then(|m| m.get("display_units")) {
            props.push(("display_units".into(), Value::Text(du.clone())));
        }
        let crs = ps
            .as_ref()
            .and_then(|m| match m.get("crs") {
                Some(Value::Text(s)) => Some(s.clone()),
                _ => None,
            })
            .or_else(|| proj_crs.as_ref().and_then(|c| c.get_str("Name").map(str::to_string)));
        if let Some(c) = crs.filter(|s| !s.is_empty()) {
            props.push(("crs".into(), Value::Text(c)));
        }
        let survey_point = ps
            .as_ref()
            .and_then(|m| m.get("survey_point").cloned())
            .or_else(|| {
                let mc = map_conv.as_ref()?;
                let e = mc.get_f64("Eastings")?;
                let n = mc.get_f64("Northings")?;
                let h = mc.get_f64("OrthogonalHeight")?;
                Some(Value::List(vec![Value::Num(clean(e)), Value::Num(clean(n)), Value::Num(clean(h))]))
            });
        if let Some(sp) = survey_point {
            props.push(("survey_point".into(), sp));
        }
        if let Some(pbp) = ps.as_ref().and_then(|m| m.get("project_base_point")) {
            props.push(("project_base_point".into(), pbp.clone()));
        }
        let latitude = ps
            .as_ref()
            .and_then(|m| match m.get("latitude") {
                Some(Value::Num(x)) => Some(*x),
                _ => None,
            })
            .or(ref_lat);
        if let Some(lat) = latitude.filter(|x| x.is_finite() && (-90.0..=90.0).contains(x)) {
            props.push(("latitude".into(), Value::Num(clean(lat))));
        }
        let longitude = ps
            .as_ref()
            .and_then(|m| match m.get("longitude") {
                Some(Value::Num(x)) => Some(*x),
                _ => None,
            })
            .or(ref_lon);
        if let Some(lon) = longitude.filter(|x| x.is_finite() && (-180.0..=180.0).contains(x)) {
            props.push(("longitude".into(), Value::Num(clean(lon))));
        }
        if let Some(mid) = site_mat {
            props.push(("material".into(), Value::Ref(mid)));
        }
        // Optional terrain mesh from IfcSite.Representation.
        if let Some(items) = body_items {
            let world = self.object_xf(&site);
            let mut set = FaceSet::default();
            let mut approx = false;
            let mut ok = true;
            for (xf, item) in &items {
                if self.item_faces(item, &world.then(xf), &mut set, &mut approx).is_err() {
                    ok = false;
                    break;
                }
            }
            if ok && !set.vertices.is_empty() && !set.faces.is_empty() {
                let verts: Vec<Value> = set
                    .vertices
                    .iter()
                    .flat_map(|v| [Value::Num(clean(v[0])), Value::Num(clean(v[1])), Value::Num(clean(v[2]))])
                    .collect();
                let mut tris: Vec<Value> = Vec::new();
                for face in &set.faces {
                    let lp = &face[0];
                    for k in 1..lp.len().saturating_sub(1) {
                        tris.push(Value::Num(lp[0] as f64));
                        tris.push(Value::Num(lp[k] as f64));
                        tris.push(Value::Num(lp[k + 1] as f64));
                    }
                }
                if !tris.is_empty() {
                    props.push(("terrain_vertices".into(), Value::List(verts)));
                    props.push(("terrain_triangles".into(), Value::List(tris)));
                }
            }
        }
        self.emit_object(&site, id, "Site", props, &[]);
    }

    fn import_grids(&mut self) {
        let grids: Vec<Entity> = self.f.entities_of("IfcGrid").collect();
        for grid in grids {
            self.handled.insert(grid.id());
            let world = self.object_xf(&grid);
            let ps = self.read_pset_raw(grid.id(), "openbim_Grid");
            let mut tag_to_guid: HashMap<String, EntityId> = HashMap::new();
            if let Some(m) = ps.as_ref() {
                if let (Some(Value::List(tags)), Some(Value::List(guids))) = (m.get("axis_tags"), m.get("axis_guids")) {
                    for (t, g) in tags.iter().zip(guids.iter()) {
                        if let (Value::Text(ts), Value::Text(gs)) = (t, g) {
                            if let Some(v) = guid::expand(gs) {
                                tag_to_guid.insert(ts.clone(), EntityId(v));
                            }
                        }
                    }
                }
            }
            let grid_gid = grid.param(P_GLOBAL_ID).and_then(Param::as_str).unwrap_or("grid");
            let mut seen_axes: HashSet<u64> = HashSet::new();
            let mut axis_idx = 0usize;
            for attr in ["UAxes", "VAxes", "WAxes"] {
                for ax in grid.get_entities(attr) {
                    if !seen_axes.insert(ax.id()) {
                        continue;
                    }
                    let Some(curve) = ax.get_entity("AxisCurve") else { continue };
                    let Ok((pts, _)) = self.curve(&curve) else { continue };
                    if pts.len() < 2 {
                        continue;
                    }
                    let p1 = world.apply([pts[0][0], pts[0][1], 0.0]);
                    let p2 = world.apply([pts[pts.len() - 1][0], pts[pts.len() - 1][1], 0.0]);
                    axis_idx += 1;
                    let label = ax.get_str("AxisTag").filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| format!("G{axis_idx}"));
                    let (seed, id) = match tag_to_guid.remove(&label) {
                        Some(eid) => (eid.to_ulid_string(), eid),
                        None => {
                            let s = format!("ifc-grid/{grid_gid}/{label}/{axis_idx}");
                            let eid = EntityId::derive(&s);
                            (s, eid)
                        }
                    };
                    let props = vec![
                        ("label".into(), Value::Text(label)),
                        ("x1".into(), Value::Num(clean(p1[0]))),
                        ("y1".into(), Value::Num(clean(p1[1]))),
                        ("x2".into(), Value::Num(clean(p2[0]))),
                        ("y2".into(), Value::Num(clean(p2[1]))),
                    ];
                    self.emit(seed, id, "Grid", props);
                }
            }
        }
    }

    fn import_roofs(&mut self) {
        let roofs: Vec<Entity> = self.f.entities_of("IfcRoof").collect();
        for roof in roofs {
            let child_ids = self.children.get(&roof.id()).cloned().unwrap_or_default();
            let mut planes: Vec<(Entity, BTreeMap<String, Value>)> = Vec::new();
            for cid in &child_ids {
                let Some(ce) = self.f.entity(*cid) else { continue };
                if let Some(rp_ps) = self.read_pset_raw(ce.id(), "openbim_RoofPlane") {
                    planes.push((ce, rp_ps));
                } else if matches!(
                    ce.get_str("ObjectType"),
                    Some("RidgeCap" | "Downpipe" | "RoofFraming" | "RoofDetailing")
                ) {
                    self.handled.insert(ce.id());
                }
            }
            if planes.is_empty() {
                continue;
            }
            let Some(level) = self.level_of(roof.id()).map(|l| l.id) else { continue };
            let Some(roof_id) = self.product_id(&roof) else { continue };
            let mut rprops = vec![("level".into(), Value::Ref(level))];
            if let Some(mid) = self.material_of(roof.id()) {
                rprops.push(("material".into(), Value::Ref(mid)));
            }
            if let Some(ps) = self.read_pset_raw(roof.id(), "openbim_Roof") {
                for key in [
                    "fascia_depth",
                    "soffit_width",
                    "bargeboard_depth",
                    "gutter",
                    "ridge_cap",
                    "downpipe",
                    "framing",
                    "rafter_spacing",
                    "rafter_depth",
                ] {
                    if let Some(v) = ps.get(key) {
                        rprops.push((key.into(), v.clone()));
                    }
                }
            }
            self.handled.insert(roof.id());
            self.roofs.insert(roof.id(), roof_id);
            self.emit_object(&roof, roof_id, "Roof", rprops, &[]);
            let roof_elev = self.level_of(roof.id()).map(|l| l.elevation).unwrap_or(0.0);
            for (pe, rp_ps) in planes {
                self.handled.insert(pe.id());
                let Some(pid) = self.product_id(&pe) else { continue };
                let mut pprops = vec![("roof".into(), Value::Ref(roof_id))];
                for key in ["boundary", "slope", "angle", "thickness", "eave_elevation", "ridge_elevation", "anchor_edge", "vault_radius"] {
                    if let Some(v) = rp_ps.get(key) {
                        pprops.push((key.into(), v.clone()));
                    }
                }
                let eave_z = rp_ps.get("eave_elevation").and_then(|v| match v { Value::Num(x) => Some(*x), _ => None }).unwrap_or(0.0);
                let thick = rp_ps.get("thickness").and_then(|v| match v { Value::Num(x) => Some(*x), _ => None }).unwrap_or(0.2);
                let z0 = roof_elev + eave_z;
                self.roof_planes.insert(pe.id(), (pid, z0, z0 + thick + 2.0));
                self.emit_object(&pe, pid, "RoofPlane", pprops, &[]);
            }
        }
    }

    fn import_grading_pads(&mut self) {
        let pads: Vec<Entity> = self
            .f
            .entities_of("IfcEarthworksFill")
            .chain(self.f.entities_of("IfcGeographicElement"))
            .collect();
        for gp in pads {
            let Some(ps) = self.read_pset_raw(gp.id(), "openbim_GradingPad") else { continue };
            let Some(site_id) = Self::guid_ref(&ps, "site_guid") else { continue };
            let (Some(elev), Some(boundary)) = (ps.get("elevation"), ps.get("boundary")) else { continue };
            self.handled.insert(gp.id());
            let Some(id) = self.product_id(&gp) else { continue };
            let mut props = vec![
                ("site".into(), Value::Ref(site_id)),
                ("elevation".into(), elev.clone()),
                ("boundary".into(), boundary.clone()),
            ];
            if let Some(bs) = ps.get("batter_slope") {
                props.push(("batter_slope".into(), bs.clone()));
            }
            self.emit_object(&gp, id, "GradingPad", props, &[]);
        }
    }

    fn import_section_markers(&mut self) {
        let anns: Vec<Entity> = self.f.entities_of("IfcAnnotation").collect();
        for ann in anns {
            let Some(ps) = self.read_pset_raw(ann.id(), "openbim_SectionMarker") else { continue };
            self.handled.insert(ann.id());
            let Some(id) = self.product_id(&ann) else { continue };
            let mut props = Vec::new();
            for key in ["label", "direction", "sheet_ref", "view", "x1", "y1", "x2", "y2"] {
                if let Some(v) = ps.get(key) {
                    props.push((key.into(), v.clone()));
                }
            }
            if !props.iter().any(|(k, _)| k == "label") {
                if let Some(name) = ann.get_str("Name").filter(|s| !s.is_empty()) {
                    props.push(("label".into(), Value::Text(name.to_string())));
                }
            }
            self.emit_object(&ann, id, "SectionMarker", props, &[]);
        }
    }

    fn import_detail_markers(&mut self) {
        let anns: Vec<Entity> = self.f.entities_of("IfcAnnotation").collect();
        for ann in anns {
            let Some(ps) = self.read_pset_raw(ann.id(), "openbim_DetailMarker") else { continue };
            self.handled.insert(ann.id());
            let Some(id) = self.product_id(&ann) else { continue };
            let mut props = Vec::new();
            for key in ["label", "view", "x", "y", "w", "h", "scale", "sheet_ref"] {
                if let Some(v) = ps.get(key) {
                    props.push((key.into(), v.clone()));
                }
            }
            if !props.iter().any(|(k, _)| k == "label") {
                if let Some(name) = ann.get_str("Name").filter(|s| !s.is_empty()) {
                    props.push(("label".into(), Value::Text(name.to_string())));
                }
            }
            self.emit_object(&ann, id, "DetailMarker", props, &[]);
        }
    }

    fn import_schedule_tasks(&mut self) {
        let parse_iso_days = |s: &str| -> Option<f64> {
            let body = s.trim().strip_prefix('P')?.strip_suffix('D')?;
            body.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0)
        };
        let tasks: Vec<Entity> = self.f.entities_of("IfcTask").collect();
        for t in &tasks {
            let Some(id) = self.product_id(t) else { continue };
            let ps = self.read_pset_raw(t.id(), "openbim_ScheduleTask");
            let wbs = ps
                .as_ref()
                .and_then(|m| match m.get("wbs") {
                    Some(Value::Text(s)) => Some(s.clone()),
                    _ => None,
                })
                .or_else(|| t.get_str("Identification").map(str::to_string))
                .unwrap_or_else(|| "1".into());
            let name = ps
                .as_ref()
                .and_then(|m| match m.get("name") {
                    Some(Value::Text(s)) => Some(s.clone()),
                    _ => None,
                })
                .or_else(|| t.get_str("Name").map(str::to_string))
                .unwrap_or_else(|| wbs.clone());
            let start_day = ps
                .as_ref()
                .and_then(|m| match m.get("start_day") {
                    Some(Value::Num(x)) => Some(*x),
                    _ => None,
                })
                .unwrap_or(0.0);
            let dur = ps
                .as_ref()
                .and_then(|m| match m.get("duration_days") {
                    Some(Value::Num(x)) => Some(*x),
                    _ => None,
                })
                .or_else(|| t.get_entity("TaskTime").and_then(|tt| tt.get_str("ScheduleDuration").and_then(parse_iso_days)))
                .unwrap_or(0.0);
            self.tasks.insert(t.id(), id);
            let mut props = vec![
                ("wbs".into(), Value::Text(wbs)),
                ("name".into(), Value::Text(name)),
                ("start_day".into(), Value::Num(start_day)),
                ("duration_days".into(), Value::Num(dur)),
            ];
            let preds: Vec<Value> = if let Some(Value::List(pguids)) = ps.as_ref().and_then(|m| m.get("predecessor_guids")) {
                pguids
                    .iter()
                    .filter_map(|v| match v {
                        Value::Text(s) => guid::expand(s).map(|u| Value::Ref(EntityId(u))),
                        _ => None,
                    })
                    .collect()
            } else {
                self.sequences
                    .get(&t.id())
                    .into_iter()
                    .flatten()
                    .filter_map(|pid| self.f.entity(*pid).and_then(|pe| pe.param(P_GLOBAL_ID).and_then(Param::as_str)).and_then(guid::expand).map(|u| Value::Ref(EntityId(u))))
                    .collect()
            };
            if !preds.is_empty() {
                props.push(("predecessors".into(), Value::List(preds)));
            }
            self.emit_object(t, id, "ScheduleTask", props, &[]);
        }
    }

    fn mark_assemblies_handled(&mut self) {
        let asms: Vec<Entity> = self.f.entities_of("IfcElementAssembly").collect();
        for asm in asms {
            if self.read_pset_raw(asm.id(), "openbim_AssemblyInstance").is_some() {
                self.handled.insert(asm.id());
                for cid in self.children.get(&asm.id()).cloned().unwrap_or_default() {
                    if let Some(ce) = self.f.entity(cid) {
                        if ce.get_str("ObjectType") == Some("AssemblyMember") {
                            self.handled.insert(cid);
                        }
                    }
                }
            }
        }
    }

    fn import_assemblies(&mut self) {
        fn json_to_value(v: &serde_json::Value) -> Option<Value> {
            match v {
                serde_json::Value::Number(n) => n.as_f64().filter(|x| x.is_finite()).map(Value::Num),
                serde_json::Value::String(s) => Some(Value::Text(s.clone())),
                serde_json::Value::Bool(b) => Some(Value::Bool(*b)),
                serde_json::Value::Array(items) => {
                    let out: Vec<Value> = items.iter().filter_map(json_to_value).collect();
                    Some(Value::List(out))
                }
                serde_json::Value::Object(m) if m.len() == 1 => {
                    let gs = m.get("ref")?.as_str()?;
                    guid::expand(gs).map(|u| Value::Ref(EntityId(u)))
                }
                _ => None,
            }
        }
        let defs: Vec<(Entity, BTreeMap<String, Value>)> = self
            .f
            .entities_of("IfcElementAssemblyType")
            .filter_map(|def| {
                for d in def.get_entities("HasPropertySets") {
                    if !d.is_a("IfcPropertySet") || d.get_str("Name") != Some("openbim_AssemblyDefinition") {
                        continue;
                    }
                    let mut out = BTreeMap::new();
                    for p in d.get_entities("HasProperties") {
                        let Some(pname) = p.get_str("Name").filter(|s| !s.is_empty()) else { continue };
                        let val = if p.is_a("IfcPropertySingleValue") {
                            p.get("NominalValue").and_then(|v| self.prop_value(v))
                        } else if p.is_a("IfcPropertyListValue") {
                            p.get("ListValues").and_then(|v| self.prop_value(v))
                        } else {
                            None
                        };
                        if let Some(val) = val {
                            out.insert(pname.to_string(), val);
                        }
                    }
                    return Some((def, out));
                }
                None
            })
            .collect();
        for (def, ps) in defs {
            let Some(def_id) = self.product_id(&def) else { continue };
            // First emit any template member entities carried in member_<i> JSON blobs.
            let mut idx = 0usize;
            while let Some(Value::Text(raw)) = ps.get(&format!("member_{idx}")) {
                if let Ok(serde_json::Value::Object(obj)) = serde_json::from_str::<serde_json::Value>(raw) {
                    if let (Some(gs), Some(kind), Some(serde_json::Value::Object(pm))) = (
                        obj.get("guid").and_then(serde_json::Value::as_str),
                        obj.get("kind").and_then(serde_json::Value::as_str),
                        obj.get("props"),
                    ) {
                        if let Some(u) = guid::expand(gs) {
                            let mid = EntityId(u);
                            if !self.emitted.contains(&mid) {
                                let mprops: Vec<(String, Value)> = pm
                                    .iter()
                                    .filter_map(|(k, v)| json_to_value(v).map(|val| (k.clone(), val)))
                                    .collect();
                                self.emit(mid.to_ulid_string(), mid, kind, mprops);
                            }
                        }
                    }
                }
                idx += 1;
            }
            let dname = match ps.get("name") {
                Some(Value::Text(s)) => s.clone(),
                _ => def.get_str("Name").unwrap_or("Assembly").to_string(),
            };
            let members: Vec<Value> = match ps.get("member_guids") {
                Some(Value::List(l)) => l
                    .iter()
                    .filter_map(|v| match v {
                        Value::Text(s) => guid::expand(s).map(|u| Value::Ref(EntityId(u))),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            self.emit_object(
                &def,
                def_id,
                "AssemblyDefinition",
                vec![("name".into(), Value::Text(dname)), ("members".into(), Value::List(members))],
                &[],
            );
        }
        let asms: Vec<Entity> = self.f.entities_of("IfcElementAssembly").collect();
        for asm in asms {
            let Some(ps) = self.read_pset_raw(asm.id(), "openbim_AssemblyInstance") else { continue };
            let Some(def_id) = Self::guid_ref(&ps, "definition_guid") else { continue };
            let Some(Value::List(tr)) = ps.get("transform") else { continue };
            let Some(id) = self.product_id(&asm) else { continue };
            let mut props = vec![
                ("definition".into(), Value::Ref(def_id)),
                ("transform".into(), Value::List(tr.clone())),
            ];
            if let Some(lid) = Self::guid_ref(&ps, "level_guid") {
                props.push(("level".into(), Value::Ref(lid)));
            }
            if let Some(ov) = ps.get("overrides") {
                props.push(("overrides".into(), ov.clone()));
            }
            self.emit_object(&asm, id, "AssemblyInstance", props, &[]);
        }
    }

    fn import_chimneys(&mut self) {
        let chimneys: Vec<Entity> = self.f.entities_of("IfcChimney").collect();
        for ch in chimneys {
            let ps = self.read_pset_raw(ch.id(), "openbim_Chimney");
            let level = self.level_of(ch.id()).map(|l| (l.id, l.elevation));
            let (Some(level_id), Some(level_elev)) = (level.map(|l| l.0), level.map(|l| l.1)) else {
                continue;
            };
            let Some(id) = self.product_id(&ch) else { continue };
            let mut props = vec![("level".into(), Value::Ref(level_id))];
            if let Some(ps) = ps.as_ref() {
                if let Some(top_id) = Self::guid_ref(ps, "top_guid") {
                    props.push(("top".into(), Value::Ref(top_id)));
                }
                for key in ["height", "x", "y", "width", "depth", "coping_overhang", "flue_count", "flashing"] {
                    if let Some(v) = ps.get(key) {
                        props.push((key.into(), v.clone()));
                    }
                }
                if let Some(cm_id) = Self::guid_ref(ps, "coping_material_guid") {
                    props.push(("coping_material".into(), Value::Ref(cm_id)));
                }
            } else {
                // External IfcChimney without openbim_Chimney pset: infer shaft bounds from body.
                let world = self.object_xf(&ch);
                let Ok(Some(items)) = self.body_items(&ch) else { continue };
                let mut set = FaceSet::default();
                let mut approx = false;
                for (xf, item) in &items {
                    let _ = self.item_faces(item, &world.then(xf), &mut set, &mut approx);
                }
                if set.vertices.is_empty() {
                    continue;
                }
                let mut lo = [f64::INFINITY; 3];
                let mut hi = [f64::NEG_INFINITY; 3];
                for v in &set.vertices {
                    for k in 0..3 {
                        lo[k] = lo[k].min(v[k]);
                        hi[k] = hi[k].max(v[k]);
                    }
                }
                let (w, d, h) = (hi[0] - lo[0], hi[1] - lo[1], hi[2] - level_elev);
                if !(w > LEN_TOL && d > LEN_TOL && h > LEN_TOL) {
                    continue;
                }
                props.push(("x".into(), Value::Num(clean(0.5 * (lo[0] + hi[0])))));
                props.push(("y".into(), Value::Num(clean(0.5 * (lo[1] + hi[1])))));
                props.push(("width".into(), Value::Num(clean(w))));
                props.push(("depth".into(), Value::Num(clean(d))));
                props.push(("height".into(), Value::Num(clean(h))));
            }
            if let Some(mid) = self.material_of(ch.id()) {
                props.push(("material".into(), Value::Ref(mid)));
            }
            self.handled.insert(ch.id());
            self.emit_object(&ch, id, "Chimney", props, &[]);
        }
    }

    fn import_stairs(&mut self) {
        let stairs: Vec<Entity> = self.f.entities_of("IfcStair").collect();
        for stair in stairs {
            let st_ps = self.read_pset_raw(stair.id(), "openbim_Stair");
            let child_ids = self.children.get(&stair.id()).cloned().unwrap_or_default();
            let mut flights: Vec<(Entity, BTreeMap<String, Value>)> = Vec::new();
            let mut landings: Vec<(Entity, BTreeMap<String, Value>)> = Vec::new();
            for cid in &child_ids {
                let Some(ce) = self.f.entity(*cid) else { continue };
                if let Some(fl_ps) = self.read_pset_raw(ce.id(), "openbim_StairFlight") {
                    flights.push((ce, fl_ps));
                } else if let Some(ln_ps) = self.read_pset_raw(ce.id(), "openbim_StairLanding") {
                    landings.push((ce, ln_ps));
                }
            }
            if st_ps.is_none() && flights.is_empty() && landings.is_empty() {
                continue;
            }
            let Some(base_level) = self.level_of(stair.id()).map(|l| (l.id, l.elevation)) else { continue };
            let Some(stair_id) = self.product_id(&stair) else { continue };
            let top_level = st_ps
                .as_ref()
                .and_then(|m| Self::guid_ref(m, "top_guid"))
                .or_else(|| {
                    self.levels
                        .values()
                        .filter(|l| l.elevation > base_level.1 + LEVEL_TOL)
                        .min_by(|a, b| a.elevation.total_cmp(&b.elevation))
                        .map(|l| l.id)
                })
                .unwrap_or(base_level.0);
            let mut sprops = vec![("base".into(), Value::Ref(base_level.0)), ("top".into(), Value::Ref(top_level))];
            if let Some(ps) = st_ps.as_ref() {
                for key in ["structure", "waist_thickness"] {
                    if let Some(v) = ps.get(key) {
                        sprops.push((key.into(), v.clone()));
                    }
                }
            }
            if let Some(mid) = self.material_of(stair.id()) {
                sprops.push(("material".into(), Value::Ref(mid)));
            }
            self.handled.insert(stair.id());
            self.emit_object(&stair, stair_id, "Stair", sprops, &[]);
            for (fe, fl_ps) in flights {
                self.handled.insert(fe.id());
                let Some(fid) = self.product_id(&fe) else { continue };
                let mut fprops = vec![("stair".into(), Value::Ref(stair_id))];
                for key in ["x", "y", "z", "angle", "width", "riser_count", "riser_height", "tread"] {
                    if let Some(v) = fl_ps.get(key) {
                        fprops.push((key.into(), v.clone()));
                    }
                }
                self.emit_object(&fe, fid, "StairFlight", fprops, &[]);
            }
            for (le, ln_ps) in landings {
                self.handled.insert(le.id());
                let Some(lid) = self.product_id(&le) else { continue };
                let mut lprops = vec![("stair".into(), Value::Ref(stair_id))];
                for key in ["boundary", "elevation", "thickness", "support"] {
                    if let Some(v) = ln_ps.get(key) {
                        lprops.push((key.into(), v.clone()));
                    }
                }
                self.emit_object(&le, lid, "StairLanding", lprops, &[]);
            }
        }
    }

    fn import_railings(&mut self) {
        let railings: Vec<Entity> = self.f.entities_of("IfcRailing").collect();
        for rail in railings {
            let Some(ps) = self.read_pset_raw(rail.id(), "openbim_Railing") else { continue };
            self.handled.insert(rail.id());
            let Some(id) = self.product_id(&rail) else { continue };
            let mut props = Vec::new();
            if let Some(lvl) = self.level_of(rail.id()).map(|l| l.id) {
                props.push(("level".into(), Value::Ref(lvl)));
            }
            if let Some(sid) = Self::guid_ref(&ps, "stair_guid") {
                props.push(("stair".into(), Value::Ref(sid)));
            }
            for key in ["side", "path", "height", "post_spacing", "rail_radius"] {
                if let Some(v) = ps.get(key) {
                    props.push((key.into(), v.clone()));
                }
            }
            if let Some(mid) = self.material_of(rail.id()) {
                props.push(("material".into(), Value::Ref(mid)));
            }
            self.emit_object(&rail, id, "Railing", props, &[]);
        }
    }

    fn import_foundations(&mut self, footings: &[Entity<'a>]) {
        for ft in footings {
            let Some(ps) = self.read_pset_raw(ft.id(), "openbim_Foundation") else { continue };
            let Some(id) = self.product_id(ft) else { continue };
            let mut props = Vec::new();
            let kind = match ps.get("kind") {
                Some(Value::Text(s)) => s.clone(),
                _ => match ft.get_enum("PredefinedType") {
                    Some("STRIP_FOOTING") => "strip".to_string(),
                    Some("PAD_FOOTING") => "pad".to_string(),
                    _ => "pad".to_string(),
                },
            };
            props.push(("kind".into(), Value::Text(kind)));
            if let Some(hid) = Self::guid_ref(&ps, "host_guid") {
                props.push(("host".into(), Value::Ref(hid)));
            }
            for key in ["width", "depth", "thickness"] {
                if let Some(v) = ps.get(key) {
                    props.push((key.into(), v.clone()));
                }
            }
            if let Some(mid) = self.material_of(ft.id()) {
                props.push(("material".into(), Value::Ref(mid)));
            }
            self.emit_object(ft, id, "Foundation", props, &[]);
        }
    }

    /// Reads an element's 3D `Axis` `IfcPolyline` in world coordinates (for routed MEP segments).
    fn axis_polyline3d(&self, e: &Entity, world: &Xf) -> Option<Vec<V3>> {
        let pds = param_ref(e.param(P_REPRESENTATION)).and_then(|r| self.f.entity(r))?;
        let rep = pds
            .get_entities("Representations")
            .into_iter()
            .find(|r| r.get_str("RepresentationIdentifier").is_some_and(|s| s.eq_ignore_ascii_case("Axis")))?;
        let mut items = Vec::new();
        self.items(&rep, Xf::ID, 0, &mut items).ok()?;
        let [(xf, item)] = items.as_slice() else { return None };
        if !item.is_a("IfcPolyline") {
            return None;
        }
        let m = world.then(xf);
        let pts: Vec<V3> = item.get_entities("Points").iter().map(|p| m.apply(self.point(p))).collect();
        (pts.len() >= 2).then_some(pts)
    }

    fn import_mep(&mut self) {
        // 1. MepSystem (IfcDistributionSystem, excluding electrical circuits).
        let systems: Vec<Entity> = self
            .f
            .entities_of("IfcDistributionSystem")
            .filter(|s| !s.is_a("IfcDistributionCircuit") && !s.is_a("IfcElectricalCircuit"))
            .collect();
        for sys in systems {
            let Some(id) = self.product_id(&sys) else { continue };
            let ps = self.read_pset_raw(sys.id(), "openbim_MepSystem");
            let svc = ps
                .as_ref()
                .and_then(|m| match m.get("service") {
                    Some(Value::Text(s)) => Some(s.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| match sys.get_enum("PredefinedType") {
                    Some("DOMESTICCOLDWATER" | "WATERSUPPLY") => "cold_water".into(),
                    Some("DOMESTICHOTWATER") => "hot_water".into(),
                    Some("DRAINAGE" | "SEWAGE" | "WASTEWATER" | "STORMWATER") => "drainage".into(),
                    Some("VENTILATION" | "AIRCONDITIONING") => "supply_air".into(),
                    Some("EXHAUST") => "return_air".into(),
                    Some("HEATING") => "heating".into(),
                    Some("ELECTRICAL") => "electrical".into(),
                    _ => "cold_water".into(),
                });
            let med = ps
                .as_ref()
                .and_then(|m| match m.get("medium") {
                    Some(Value::Text(s)) => Some(s.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| {
                    if svc == "electrical" {
                        "electricity".into()
                    } else if matches!(svc.as_str(), "supply_air" | "return_air") {
                        "air".into()
                    } else {
                        "water".into()
                    }
                });
            let mut props = vec![
                ("service".into(), Value::Text(svc)),
                ("medium".into(), Value::Text(med.clone())),
            ];
            if med != "electricity" {
                let density = ps
                    .as_ref()
                    .and_then(|m| match m.get("density") {
                        Some(Value::Num(x)) => Some(*x),
                        _ => None,
                    })
                    .unwrap_or(if med == "air" { 1.2 } else { 998.0 });
                let viscosity = ps
                    .as_ref()
                    .and_then(|m| match m.get("viscosity") {
                        Some(Value::Num(x)) => Some(*x),
                        _ => None,
                    })
                    .unwrap_or(if med == "air" { 1.81e-5 } else { 1.002e-3 });
                props.push(("density".into(), Value::Num(density)));
                props.push(("viscosity".into(), Value::Num(viscosity)));
            }
            self.mep_systems.insert(sys.id(), id);
            self.emit_object(&sys, id, "MepSystem", props, &[]);
        }

        // 2. Port (IfcDistributionPort, excluding nested auxiliary JunctionPorts).
        let ports: Vec<Entity> = self.f.entities_of("IfcDistributionPort").collect();
        for port in ports {
            if port.get_str("ObjectType") == Some("JunctionPort") {
                self.handled.insert(port.id());
                continue;
            }
            let Some(id) = self.product_id(&port) else { continue };
            let ps = self.read_pset_raw(port.id(), "openbim_Port");
            let world = self.object_xf(&port);
            let sys_id = ps
                .as_ref()
                .and_then(|m| Self::guid_ref(m, "system_guid"))
                .or_else(|| {
                    self.member_of
                        .get(&port.id())
                        .into_iter()
                        .flatten()
                        .find_map(|g| self.mep_systems.get(g).copied())
                });
            let pkind = ps
                .as_ref()
                .and_then(|m| match m.get("kind") {
                    Some(Value::Text(s)) => Some(s.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| match port.get_enum("FlowDirection") {
                    Some("SOURCE") => "source".into(),
                    Some("SINK") => "sink".into(),
                    Some("SOURCEANDSINK") => "junction".into(),
                    _ => "junction".into(),
                });
            let mut props = Vec::new();
            if let Some(sid) = sys_id {
                props.push(("system".into(), Value::Ref(sid)));
            }
            props.push(("x".into(), Value::Num(clean(world.t[0]))));
            props.push(("y".into(), Value::Num(clean(world.t[1]))));
            props.push(("z".into(), Value::Num(clean(world.t[2]))));
            props.push(("kind".into(), Value::Text(pkind)));
            if let Some(m) = ps.as_ref() {
                for key in ["flow", "pressure"] {
                    if let Some(v) = m.get(key) {
                        props.push((key.into(), v.clone()));
                    }
                }
            }
            self.mep_ports.insert(port.id(), id);
            self.emit_object(&port, id, "Port", props, &[]);
        }

        // 3. Segment (IfcPipeSegment / IfcDuctSegment).
        let segs: Vec<Entity> = self
            .f
            .entities_of("IfcFlowSegment")
            .filter(|e| e.is_a("IfcPipeSegment") || e.is_a("IfcDuctSegment"))
            .collect();
        for seg in segs {
            let ps = self.read_pset_raw(seg.id(), "openbim_Segment");
            let from_id = ps
                .as_ref()
                .and_then(|m| Self::guid_ref(m, "from_guid"))
                .or_else(|| self.port_connections.get(&seg.id()).and_then(|(a, _)| self.mep_ports.get(a).copied()));
            let to_id = ps
                .as_ref()
                .and_then(|m| Self::guid_ref(m, "to_guid"))
                .or_else(|| self.port_connections.get(&seg.id()).and_then(|(_, b)| self.mep_ports.get(b).copied()));
            let (Some(from_id), Some(to_id)) = (from_id, to_id) else {
                // External pipe/duct without connected ports: leave for generic Shape fallback.
                continue;
            };
            let Some(id) = self.product_id(&seg) else { continue };
            let is_duct = seg.is_a("IfcDuctSegment");
            let shape_kind = ps
                .as_ref()
                .and_then(|m| match m.get("shape") {
                    Some(Value::Text(s)) => Some(s.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| if is_duct { "rect".into() } else { "round".into() });
            let mut props = vec![
                ("from".into(), Value::Ref(from_id)),
                ("to".into(), Value::Ref(to_id)),
                ("shape".into(), Value::Text(shape_kind.clone())),
            ];
            if let Some(m) = ps.as_ref() {
                for key in ["diameter", "width", "height", "slope", "invert_start", "invert_end", "fittings", "roughness", "minor_k", "service"] {
                    if let Some(v) = m.get(key) {
                        props.push((key.into(), v.clone()));
                    }
                }
            }
            if !props.iter().any(|(k, _)| k == "roughness") {
                props.push(("roughness".into(), Value::Num(if is_duct { 0.00015 } else { 0.000015 })));
            }
            // Restore waypoints from openbim_Segment, else from 3D Axis polyline interior vertices.
            if let Some(Value::List(wps)) = ps.as_ref().and_then(|m| m.get("waypoints")) {
                if !wps.is_empty() {
                    props.push(("waypoints".into(), Value::List(wps.clone())));
                }
            } else {
                let world = self.object_xf(&seg);
                if let Some(pts) = self.axis_polyline3d(&seg, &world) {
                    if pts.len() > 2 {
                        let wps: Vec<Value> = pts[1..pts.len() - 1]
                            .iter()
                            .flat_map(|p| [Value::Num(clean(p[0])), Value::Num(clean(p[1])), Value::Num(clean(p[2]))])
                            .collect();
                        props.push(("waypoints".into(), Value::List(wps)));
                    }
                }
            }
            if let Some(mid) = self.material_of(seg.id()) {
                props.push(("material".into(), Value::Ref(mid)));
            }
            self.handled.insert(seg.id());
            self.emit_object(&seg, id, "Segment", props, &[]);
        }

        // 3b. Panelboard (IfcElectricDistributionBoard).
        let boards: Vec<Entity> = self.f.entities_of("IfcElectricDistributionBoard").collect();
        for pb in boards {
            let Some(ps) = self.read_pset_raw(pb.id(), "openbim_Panelboard") else { continue };
            let sys_id = Self::guid_ref(&ps, "system_guid").or_else(|| {
                self.member_of
                    .get(&pb.id())
                    .into_iter()
                    .flatten()
                    .find_map(|g| self.mep_systems.get(g).copied())
            });
            let lvl_id = Self::guid_ref(&ps, "level_guid").or_else(|| self.level_of(pb.id()).map(|l| l.id));
            let (Some(sys_id), Some(lvl_id)) = (sys_id, lvl_id) else { continue };
            self.handled.insert(pb.id());
            let Some(id) = self.product_id(&pb) else { continue };
            let mut props = vec![
                ("system".into(), Value::Ref(sys_id)),
                ("level".into(), Value::Ref(lvl_id)),
            ];
            for key in ["x", "y", "z", "voltage", "max_amps", "demand_factor", "phases", "circuit_breaker_amps"] {
                if let Some(v) = ps.get(key) {
                    props.push((key.into(), v.clone()));
                }
            }
            self.panelboards.insert(pb.id(), id);
            self.emit_object(&pb, id, "Panelboard", props, &[]);
        }

        // 4. Circuit (IfcDistributionCircuit / IfcElectricalCircuit), referencing Panelboard.
        let circuits: Vec<Entity> = self
            .f
            .entities_of("IfcDistributionSystem")
            .filter(|s| s.is_a("IfcDistributionCircuit") || s.is_a("IfcElectricalCircuit"))
            .collect();
        for cir in circuits {
            let Some(ps) = self.read_pset_raw(cir.id(), "openbim_Circuit") else { continue };
            let panel_id = Self::guid_ref(&ps, "panel_guid").or_else(|| {
                self.groups
                    .get(&cir.id())
                    .into_iter()
                    .flatten()
                    .find_map(|m| self.panelboards.get(m).copied())
            });
            let Some(panel_id) = panel_id else { continue };
            let Some(id) = self.product_id(&cir) else { continue };
            let mut props = vec![("panel".into(), Value::Ref(panel_id))];
            if let Some(Value::List(lguids)) = ps.get("load_guids") {
                let loads: Vec<Value> = lguids
                    .iter()
                    .filter_map(|v| match v {
                        Value::Text(s) => guid::expand(s).map(|u| Value::Ref(EntityId(u))),
                        _ => None,
                    })
                    .collect();
                props.push(("loads".into(), Value::List(loads)));
            }
            for key in ["load_watts", "voltage", "conductor_area", "resistivity", "length"] {
                if let Some(v) = ps.get(key) {
                    props.push((key.into(), v.clone()));
                }
            }
            self.emit_object(&cir, id, "Circuit", props, &[]);
        }
    }

    /// A single exact extrusion in world coordinates, if that is the whole body.
    fn single_prism(&self, items: &[(Xf, Entity)], world: &Xf) -> Option<Prism> {
        let [(xf, item)] = items else { return None };
        if !exact_class(item, "IfcExtrudedAreaSolid") {
            return None;
        }
        let p = self.prism(item, &world.then(xf)).ok()?;
        p.exact.then_some(p)
    }

    fn element(&mut self, e: &Entity<'a>) {
        let Some(id) = self.product_id(e) else { return };
        let items = match self.body_items(e) {
            Ok(Some(items)) if !items.is_empty() => items,
            Ok(_) => {
                let msg = format!("{}: no body geometry; skipped", Importer::describe(e));
                self.warn(msg);
                return;
            }
            Err(m) => {
                let msg = format!("{}: {m}; skipped", Importer::describe(e));
                self.warn(msg);
                return;
            }
        };
        let world = self.object_xf(e);
        let level = self.level_of(e.id()).map(|l| (l.id, l.elevation));
        // Columns and Beams have no openings: one with voids is a Shape with the voids cut.
        let voided = self.hosted.get(&e.id()).is_some_and(|v| !v.is_empty());
        if let Some(level) = level {
            if e.is_a("IfcWall") && self.wall_from_openbim_pset(e, id, &world, level) {
                return;
            }
            if e.is_a("IfcSlab") && self.slab_from_openbim_pset(e, id, level) {
                return;
            }
        }
        if let (Some(p), Some(level)) = (self.single_prism(&items, &world), level) {
            let done = if e.is_a("IfcWall") {
                self.wall(e, id, &p, &world, level)
            } else if e.is_a("IfcSlab") {
                self.slab(e, id, &p, level)
            } else if e.is_a("IfcColumn") && !voided {
                self.column(e, id, &p, level)
            } else if e.is_a("IfcBeam") && !voided {
                self.beam(e, id, &p, level)
            } else {
                false
            };
            if done {
                return;
            }
        }
        self.shape(e, id, &items, &world, level.map(|l| l.0));
    }

    /// The bodies of the openings voiding `e`, as closed solids in `e`'s placement frame
    /// (`world`); what cannot be made a solid is reported and left out.
    fn void_solids(&mut self, e: &Entity, world: &Xf, approx: &mut bool) -> Vec<Solid> {
        let openings = self.hosted.get(&e.id()).cloned().unwrap_or_default();
        let mut out = Vec::new();
        if openings.is_empty() {
            return out;
        }
        let Some(inv) = world.inverse() else {
            let msg = format!("{}: singular placement; its openings are not cut", Importer::describe(e));
            self.warn(msg);
            return out;
        };
        for o in openings {
            let Some(oe) = self.f.entity(o) else { continue };
            let rel = inv.then(&self.object_xf(&oe));
            let items = match self.body_items(&oe) {
                Ok(Some(items)) if !items.is_empty() => items,
                Ok(_) => {
                    let msg = format!("{}: no body geometry; not cut into its host", Importer::describe(&oe));
                    self.warn(msg);
                    continue;
                }
                Err(m) => {
                    let msg = format!("{}: {m}; not cut into its host", Importer::describe(&oe));
                    self.warn(msg);
                    continue;
                }
            };
            for (ixf, it) in items {
                match self.closed_solid(&it, &rel.then(&ixf), approx, 0) {
                    Ok(s) => out.push(s),
                    Err(m) => {
                        let msg = format!("{}: {m}; not cut into its host", Importer::describe(&oe));
                        self.warn(msg);
                    }
                }
            }
        }
        out
    }

    fn shape(&mut self, e: &Entity, id: EntityId, items: &[(Xf, Entity)], world: &Xf, level: Option<EntityId>) {
        let mut set = FaceSet::default();
        let mut approx = false;
        let voids = self.void_solids(e, world, &mut approx);
        for (xf, item) in items {
            // Faces of a solid the kernel made are oriented already (an inner shell, a cavity,
            // faces inwards); those of any other item are oriented here, per item.
            let mut part = FaceSet::default();
            let mut solid = item.is_a("IfcBooleanResult") || item.is_a("IfcCsgSolid");
            if !voids.is_empty() {
                // (A ∪ B) − V = (A − V) ∪ (B − V): the voids are cut from each item.
                match self.closed_solid(item, xf, &mut approx, 0) {
                    Ok(mut s) => {
                        for v in &voids {
                            match boolean(&s, v, BoolOp::Difference) {
                                Ok(r) => s = r,
                                Err(err) => {
                                    let msg = format!("{}: an opening could not be cut ({err})", Importer::describe(e));
                                    self.warn(msg);
                                }
                            }
                        }
                        add_solid(&mut part, &s);
                        solid = true;
                    }
                    Err(m) => {
                        let msg = format!("{}: {m}; its openings are not cut into it", Importer::describe(e));
                        self.warn(msg);
                    }
                }
            }
            if part.faces.is_empty() {
                if let Err(m) = self.item_faces(item, xf, &mut part, &mut approx) {
                    let msg = format!("{}: {m}; skipped", Importer::describe(e));
                    self.warn(msg);
                    return;
                }
            }
            set.holes_dropped += part.holes_dropped;
            let mut piece = Shape {
                vertices: part.vertices,
                faces: part.faces.into_iter().enumerate().map(|(k, loops)| Face { id: k as u64 + 1, loops }).collect(),
                edges: Vec::new(),
                products: None,
            };
            if !solid {
                piece.orient_closed();
            }
            for f in &piece.faces {
                set.add(f.loops.iter().map(|lp| piece.loop_points(lp)).collect());
            }
        }
        if set.faces.is_empty() {
            let msg = format!("{}: body has no faces; skipped", Importer::describe(e));
            self.warn(msg);
            return;
        }
        if approx {
            let msg = format!("{}: curved profile tessellated", Importer::describe(e));
            self.warn(msg);
        }
        if set.holes_dropped > 0 {
            let msg = format!("{}: {} hole(s) of non-planar faces dropped", Importer::describe(e), set.holes_dropped);
            self.warn(msg);
        }
        let shape = Shape {
            vertices: set.vertices,
            faces: set.faces.into_iter().enumerate().map(|(k, loops)| Face { id: k as u64 + 1, loops }).collect(),
            edges: Vec::new(),
            products: None,
        };
        let mut props: Vec<(String, Value)> = shape.props();
        props.push(("transform".into(), Value::List(world.column_major().iter().map(|&x| Value::Num(clean(x))).collect())));
        if let Some(l) = level {
            props.push(("level".into(), Value::Ref(l)));
        }
        props.push(("classification".into(), Value::Text(e.type_name().to_string())));
        if !voids.is_empty() {
            self.cut.insert(e.id());
        }
        self.emit_object(e, id, "Shape", props, &[]);
    }

    /// `u` for a wall rectangle: the side parallel to the placement's x axis, else the longer one.
    fn wall_axis(a: V2, b: V2, world: &Xf) -> V2 {
        let x = world.dir([1.0, 0.0, 0.0]);
        let xp = [x[0], x[1]];
        let lx = dot2(xp, xp).sqrt();
        let units = [a, b].map(|s| {
            let l = dot2(s, s).sqrt();
            [s[0] / l, s[1] / l]
        });
        if lx > 1.0 - DIR_TOL {
            let xp = [xp[0] / lx, xp[1] / lx];
            for u in units {
                if cross2(u, xp).abs() <= DIR_TOL {
                    return if dot2(u, xp) < 0.0 { [-u[0], -u[1]] } else { u };
                }
            }
        }
        let u = if dot2(a, a) >= dot2(b, b) { units[0] } else { units[1] };
        if lx > 0.0 && dot2(u, xp) < 0.0 {
            [-u[0], -u[1]]
        } else {
            u
        }
    }

    /// A wall's straight `Axis` representation (`Curve2D` two-point or collinear polyline) mapped
    /// into world plan coordinates.
    fn axis_line(&self, e: &Entity, world: &Xf) -> Option<(V2, V2)> {
        let pds = param_ref(e.param(P_REPRESENTATION)).and_then(|r| self.f.entity(r))?;
        let rep = pds
            .get_entities("Representations")
            .into_iter()
            .find(|r| r.get_str("RepresentationIdentifier").is_some_and(|s| s.eq_ignore_ascii_case("Axis")))?;
        let mut items = Vec::new();
        self.items(&rep, Xf::ID, 0, &mut items).ok()?;
        let [(xf, item)] = items.as_slice() else { return None };
        let (pts, exact) = self.curve(item).ok()?;
        if !exact || pts.len() < 2 {
            return None;
        }
        let m = world.then(xf);
        let mapped: Vec<V2> = pts
            .iter()
            .map(|q| {
                let p = m.apply([q[0], q[1], 0.0]);
                [p[0], p[1]]
            })
            .collect();
        let (p1, p2) = (mapped[0], mapped[mapped.len() - 1]);
        let d = sub2(p2, p1);
        let len = dot2(d, d).sqrt();
        if !(len > LEN_TOL) {
            return None;
        }
        let u = [d[0] / len, d[1] / len];
        let ext = mapped.iter().map(|q| q[0].abs().max(q[1].abs())).fold(1.0, f64::max);
        for &q in &mapped[1..mapped.len() - 1] {
            let v = sub2(q, p1);
            let s = dot2(v, u);
            if cross2(v, u).abs() > DIR_TOL * ext || s < -LEN_TOL * ext || s > len + LEN_TOL * ext {
                return None;
            }
        }
        Some((p1, p2))
    }

    /// Total thickness (metres) of a wall's associated `IfcMaterialLayerSet`, if valid and positive.
    fn material_thickness(&self, e: &Entity) -> Option<f64> {
        let f = self.f;
        let mat = self.materials.get(&e.id()).or_else(|| self.types.get(&e.id()).and_then(|ty| self.materials.get(ty))).and_then(|m| f.entity(*m));
        let set = match mat {
            Some(m) if m.is_a("IfcMaterialLayerSetUsage") => m.get_entity("ForLayerSet"),
            Some(m) if m.is_a("IfcMaterialLayerSet") => Some(m),
            _ => None,
        }?;
        let layers = set.get_entities("MaterialLayers");
        if layers.is_empty() {
            return None;
        }
        let mut sum = 0.0;
        for l in &layers {
            let t = l.get_f64("LayerThickness")? * self.length;
            if !(t >= 0.0) || !t.is_finite() {
                return None;
            }
            sum += t;
        }
        (sum > LEN_TOL).then_some(sum)
    }

    /// Extends free ends of non-`Axis` walls that terminate flush against a through wall's side
    /// face onto that wall's centreline so `bim-model` reconstructs the T-join and closed rooms.
    fn snap_t_joins(&mut self) {
        if self.wall_records.len() < 2 {
            return;
        }
        let snap: Vec<Option<(WallFrame, EntityId)>> = self
            .wall_records
            .iter()
            .map(|r| self.walls.get(&r.ifc_id).copied().map(|wf| (wf, r.level)))
            .collect();
        let join_tol = bim_model::JOIN_TOL;
        let already_joined = |p: V2, self_idx: usize, level: EntityId| -> bool {
            snap.iter().enumerate().any(|(j, entry)| {
                let Some((other, olevel)) = entry else { return false };
                if j == self_idx || *olevel != level {
                    return false;
                }
                let op2 = [other.p1[0] + other.u[0] * other.len, other.p1[1] + other.u[1] * other.len];
                let d1 = sub2(p, other.p1);
                let d2 = sub2(p, op2);
                if dot2(d1, d1).sqrt() <= join_tol || dot2(d2, d2).sqrt() <= join_tol {
                    return true;
                }
                let s = dot2(d1, other.u);
                let lat = dot2(d1, perp(other.u)).abs();
                lat <= join_tol && s >= -join_tol && s <= other.len + join_tol
            })
        };
        let mut updates: Vec<(usize, V2, V2, f64)> = Vec::new();
        for (i, rec) in self.wall_records.iter().enumerate() {
            if rec.has_axis {
                continue;
            }
            let Some([e0, e1]) = rec.end_edges else { continue };
            let Some((w, level)) = snap[i] else { continue };
            let mut p1 = w.p1;
            let mut p2 = [w.p1[0] + w.u[0] * w.len, w.p1[1] + w.u[1] * w.len];
            let mut changed = false;
            for (k, [ea, eb]) in [(0, e0), (1, e1)] {
                let p = if k == 0 { p1 } else { p2 };
                if already_joined(p, i, level) {
                    continue;
                }
                let outward = if k == 0 { [-w.u[0], -w.u[1]] } else { w.u };
                let mut best: Option<(f64, V2)> = None;
                for (j, entry) in snap.iter().enumerate() {
                    let Some((tw, tlevel)) = entry else { continue };
                    if j == i || *tlevel != level {
                        continue;
                    }
                    let z_overlap = w.z0 < tw.z0 + tw.height - LEVEL_TOL && tw.z0 < w.z0 + w.height - LEVEL_TOL;
                    if !z_overlap {
                        continue;
                    }
                    let tv = perp(tw.u);
                    let da = dot2(sub2(ea, tw.p1), tv);
                    let db = dot2(sub2(eb, tw.p1), tv);
                    if da * db <= 0.0 || (da.abs() - tw.thickness / 2.0).abs() > LEVEL_TOL || (db.abs() - tw.thickness / 2.0).abs() > LEVEL_TOL {
                        continue;
                    }
                    let denom = dot2(outward, tv);
                    if denom.abs() <= DIR_TOL || denom * da >= 0.0 {
                        continue;
                    }
                    let dist = -dot2(sub2(p, tw.p1), tv) / denom;
                    if !(dist > 0.0) {
                        continue;
                    }
                    let hit = [p[0] + dist * outward[0], p[1] + dist * outward[1]];
                    let s_hit = dot2(sub2(hit, tw.p1), tw.u);
                    if s_hit <= join_tol || s_hit >= tw.len - join_tol {
                        continue;
                    }
                    if best.is_none_or(|(bd, _)| dist < bd) {
                        best = Some((dist, hit));
                    }
                }
                if let Some((_, hit)) = best {
                    if k == 0 {
                        p1 = hit;
                    } else {
                        p2 = hit;
                    }
                    changed = true;
                }
            }
            if changed {
                let new_len = dot2(sub2(p2, p1), w.u);
                if new_len > LEN_TOL {
                    updates.push((i, p1, p2, new_len));
                }
            }
        }
        for (i, p1, p2, new_len) in updates {
            let rec = &self.wall_records[i];
            let Some(wf) = self.walls.get_mut(&rec.ifc_id) else { continue };
            let wid = wf.id;
            wf.p1 = p1;
            wf.len = new_len;
            if let Some(ent) = self.out.get_mut(rec.out_idx) {
                if ent.id == wid {
                    for (k, v) in &mut ent.props {
                        match k.as_str() {
                            "x1" => *v = Value::Num(clean(p1[0])),
                            "y1" => *v = Value::Num(clean(p1[1])),
                            "x2" => *v = Value::Num(clean(p2[0])),
                            "y2" => *v = Value::Num(clean(p2[1])),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    fn wall_from_openbim_pset(&mut self, e: &Entity, id: EntityId, world: &Xf, level: (EntityId, f64)) -> bool {
        let Some(ps) = self.read_pset_raw(e.id(), "openbim_Wall") else { return false };
        let num_of = |k: &str| match ps.get(k) {
            Some(Value::Num(x)) if x.is_finite() => Some(*x),
            _ => None,
        };
        let (Some(x1), Some(y1), Some(x2), Some(y2), Some(h)) =
            (num_of("x1"), num_of("y1"), num_of("x2"), num_of("y2"), num_of("height"))
        else {
            return false;
        };
        let base_offset = num_of("base_offset").unwrap_or(0.0);
        let len = ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
        if !(len > LEN_TOL && h > LEN_TOL) {
            return false;
        }
        let u = [(x2 - x1) / len, (y2 - y1) / len];
        let p1 = [x1, y1];
        let p2 = [x2, y2];
        let z0 = level.1 + base_offset;
        let t = self.material_thickness(e).unwrap_or(0.0);
        if !(t > LEN_TOL) {
            return false;
        }
        let frame = WallFrame { id, p1, u, z0, len, height: h, thickness: t };
        for o in self.hosted.get(&e.id()).cloned().unwrap_or_default() {
            let Some(oe) = self.f.entity(o) else { continue };
            if self.wall_void(&frame, &oe).is_err() {
                return false;
            }
        }
        let (layers, set_name) = self.wall_layers(e, world, perp(u), t);
        let roles = match ps.get("layer_role") {
            Some(Value::List(items)) if items.len() == layers.len() => Some(items.as_slice()),
            _ => None,
        };
        let wt = self.wall_type(&layers, set_name, roles);
        let mut props = vec![
            ("level".into(), Value::Ref(level.0)),
            ("x1".into(), Value::Num(clean(p1[0]))),
            ("y1".into(), Value::Num(clean(p1[1]))),
            ("x2".into(), Value::Num(clean(p2[0]))),
            ("y2".into(), Value::Num(clean(p2[1]))),
            ("height".into(), Value::Num(h)),
            ("type".into(), Value::Ref(wt)),
            ("base_offset".into(), Value::Num(clean(base_offset))),
        ];
        for key in ["arc_bulge", "slant_angle", "top_profile", "fire_rating"] {
            if let Some(v) = ps.get(key) {
                props.push((key.into(), v.clone()));
            }
        }
        if let Some(Value::List(tag_guids)) = ps.get("top_attach_guids") {
            let refs: Vec<Value> = tag_guids
                .iter()
                .filter_map(|v| match v {
                    Value::Text(s) => guid::expand(s).map(|u| Value::Ref(EntityId(u))),
                    _ => None,
                })
                .collect();
            if !refs.is_empty() {
                props.push(("top_attach".into(), Value::List(refs)));
            }
        }
        for (guid_key, prop_key) in [("grid_a_guid", "grid_a"), ("grid_b_guid", "grid_b")] {
            if let Some(gid) = Self::guid_ref(&ps, guid_key) {
                props.push((prop_key.into(), Value::Ref(gid)));
            }
        }
        self.walls.insert(e.id(), frame);
        let out_idx = self.out.len();
        self.emit_object(e, id, "Wall", props, &[]);
        self.wall_records.push(WallRecord {
            ifc_id: e.id(),
            out_idx,
            level: level.0,
            has_axis: true,
            end_edges: None,
        });
        true
    }

    fn slab_from_openbim_pset(&mut self, e: &Entity, id: EntityId, level: (EntityId, f64)) -> bool {
        let Some(ps) = self.read_pset_raw(e.id(), "openbim_Slab") else { return false };
        let Some(Value::List(boundary)) = ps.get("boundary") else { return false };
        let Some(Value::Num(th)) = ps.get("thickness") else { return false };
        if boundary.len() < 6 || boundary.len() % 2 != 0 || !(th.is_finite() && *th > LEN_TOL) {
            return false;
        }
        let z1 = level.1;
        let z0 = z1 - *th;
        let mut props = vec![
            ("level".into(), Value::Ref(level.0)),
            ("boundary".into(), Value::List(boundary.clone())),
            ("thickness".into(), Value::Num(*th)),
        ];
        for key in ["slope", "slope_angle", "vertex_z_offsets", "fire_rating"] {
            if let Some(v) = ps.get(key) {
                props.push((key.into(), v.clone()));
            }
        }
        if let Some(mid) = self.material_of(e.id()) {
            props.push(("material".into(), Value::Ref(mid)));
        }
        self.slabs.insert(e.id(), SlabFrame { id, z0, z1 });
        self.emit_object(e, id, "Slab", props, &[]);
        let ulid = id.to_ulid_string();
        let mut idx = 0usize;
        while let Some(Value::List(ob)) = ps.get(&format!("opening_{idx}")) {
            if ob.len() >= 6 && ob.len() % 2 == 0 {
                let (seed, hid) = match ps.get(&format!("opening_{idx}_guid")) {
                    Some(Value::Text(gs)) => match guid::expand(gs) {
                        Some(u) => (EntityId(u).to_ulid_string(), EntityId(u)),
                        None => {
                            let s = format!("{ulid}/void-{}", idx + 1);
                            let h = EntityId::derive(&s);
                            (s, h)
                        }
                    },
                    _ => {
                        let s = format!("{ulid}/void-{}", idx + 1);
                        let h = EntityId::derive(&s);
                        (s, h)
                    }
                };
                self.emit(seed, hid, "SlabOpening", vec![("host".into(), Value::Ref(id)), ("boundary".into(), Value::List(ob.clone()))]);
            }
            idx += 1;
        }
        true
    }

    fn wall(&mut self, e: &Entity, id: EntityId, p: &Prism, world: &Xf, level: (EntityId, f64)) -> bool {
        let Some((plan, holes, z0, z1)) = p.vertical() else { return false };
        if !holes.is_empty() {
            return false;
        }
        let h = z1 - z0;
        if !(h > LEN_TOL) {
            return false;
        }
        let cleaned = drop_collinear(&plan);
        let fit = self
            .axis_line(e, world)
            .and_then(|(p1, p2)| wall_strip_from_axis(&cleaned, p1, p2))
            .or_else(|| {
                let mat_t = self.material_thickness(e);
                wall_strip_quad(&cleaned, world, mat_t)
            });
        let Some(fit) = fit else { return false };
        let (p1, p2, u, len, t) = (fit.p1, fit.p2, fit.u, fit.len, fit.t);
        let v = perp(u);
        let frame = WallFrame { id, p1, u, z0, len, height: h, thickness: t };
        // Every opening must be an Opening of the parametric wall, else the wall is a Shape with
        // its voids cut (so its volume is kept).
        for o in self.hosted.get(&e.id()).cloned().unwrap_or_default() {
            let Some(oe) = self.f.entity(o) else { continue };
            if let Err(m) = self.wall_void(&frame, &oe) {
                let msg = format!("{}: {m}; its host {} is imported as a Shape with its voids cut", Importer::describe(&oe), Importer::describe(e));
                self.warn(msg);
                return false;
            }
        }
        let (layers, set_name) = self.wall_layers(e, world, v, t);
        let wt = self.wall_type(&layers, set_name, None);
        let props = vec![
            ("level".into(), Value::Ref(level.0)),
            ("x1".into(), Value::Num(clean(p1[0]))),
            ("y1".into(), Value::Num(clean(p1[1]))),
            ("x2".into(), Value::Num(clean(p2[0]))),
            ("y2".into(), Value::Num(clean(p2[1]))),
            ("height".into(), Value::Num(h)),
            ("type".into(), Value::Ref(wt)),
            ("base_offset".into(), Value::Num(clean(z0 - level.1))),
        ];
        self.walls.insert(e.id(), frame);
        let out_idx = self.out.len();
        self.emit_object(e, id, "Wall", props, &[]);
        self.wall_records.push(WallRecord {
            ifc_id: e.id(),
            out_idx,
            level: level.0,
            has_axis: fit.has_axis,
            end_edges: fit.end_edges,
        });
        true
    }

    /// The material layers of a wall (left first) and the layer set's name; a single layer of the
    /// geometric thickness when the wall has none or they do not add up to it.
    fn wall_layers(&mut self, e: &Entity, world: &Xf, left: V2, t: f64) -> (Vec<(f64, String, Option<u64>)>, String) {
        let f = self.f;
        let mat = self.materials.get(&e.id()).or_else(|| self.types.get(&e.id()).and_then(|ty| self.materials.get(ty))).and_then(|m| f.entity(*m));
        let (set, usage) = match mat {
            Some(m) if m.is_a("IfcMaterialLayerSetUsage") => (m.get_entity("ForLayerSet"), Some(m)),
            Some(m) if m.is_a("IfcMaterialLayerSet") => (Some(m), None),
            _ => (None, None),
        };
        let mut layers: Vec<(f64, String, Option<u64>)> = set
            .map(|s| {
                s.get_entities("MaterialLayers")
                    .iter()
                    .map(|l| {
                        let mat_ent = l.get_entity("Material");
                        let name = mat_ent.and_then(|m| m.get_str("Name").map(str::to_string)).unwrap_or_default();
                        let mid = mat_ent.map(|m| m.id());
                        (l.get_f64("LayerThickness").unwrap_or(0.0) * self.length, name, mid)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let set_name = set.and_then(|s| s.get_str("LayerSetName").map(str::to_string)).unwrap_or_default();
        let sum: f64 = layers.iter().map(|l| l.0).sum();
        if layers.is_empty() || layers.iter().any(|l| !(l.0 >= 0.0)) || (sum - t).abs() > LEVEL_TOL {
            if !layers.is_empty() {
                let msg = format!("{}: material layers add up to {sum} m, the body is {t} m thick; one layer of the body's thickness used", Importer::describe(e));
                self.warn(msg);
            }
            let first = layers.first().cloned().unwrap_or((t, String::new(), None));
            return (vec![(t, first.1, first.2)], set_name);
        }
        // Layers stack along the placement's y axis (AXIS2) in DirectionSense; left first.
        if let Some(u) = usage {
            let y = world.dir([0.0, 1.0, 0.0]);
            let along = dot2([y[0], y[1]], left);
            let positive = u.get_enum("DirectionSense") != Some("NEGATIVE");
            let axis2 = u.get_enum("LayerSetDirection").is_none_or(|d| d == "AXIS2");
            if axis2 && ((positive && along > 0.5) || (!positive && along < -0.5)) {
                layers.reverse();
            }
        }
        (layers, set_name)
    }

    /// The WallType with these layers (one per distinct layer list), emitted on first use.
    fn wall_type(&mut self, layers: &[(f64, String, Option<u64>)], name: String, layer_roles: Option<&[Value]>) -> EntityId {
        let mut key: Vec<String> = layers.iter().map(|(t, m, _)| format!("{}:{}", format_real(*t).unwrap_or_default(), m)).collect();
        if let Some(rs) = layer_roles {
            for r in rs {
                if let Value::Text(s) = r {
                    key.push(format!("role={s}"));
                }
            }
        }
        let seed = format!("ifc-walltype/{}", key.join("|"));
        let id = EntityId::derive(&seed);
        if !self.emitted.contains(&id) {
            let mats: Vec<Value> = layers
                .iter()
                .map(|(_, mname, m_ifc)| {
                    let mid = m_ifc
                        .and_then(|ifcid| self.f.entity(ifcid))
                        .map(|me| self.material_entity(&me))
                        .unwrap_or_else(|| self.material(mname));
                    Value::Ref(mid)
                })
                .collect();
            let roles = match layer_roles {
                Some(rs) if rs.len() == layers.len() => rs.to_vec(),
                _ => vec![Value::Text("core".to_string()); layers.len()],
            };
            let props = vec![
                ("layer_thickness".into(), Value::List(layers.iter().map(|l| Value::Num(l.0)).collect())),
                ("layer_material".into(), Value::List(mats)),
                ("layer_role".into(), Value::List(roles)),
            ];
            let _ = name;
            self.emit(seed, id, "WallType", props);
        }
        id
    }

    /// The `Material` entity for an IFC material name (one per distinct name), emitted on first use.
    fn material(&mut self, name: &str) -> EntityId {
        if let Some(&id) = self.material_by_name.get(name) {
            return id;
        }
        let seed = format!("ifc-material/{name}");
        let id = EntityId::derive(&seed);
        self.emit(seed, id, "Material", vec![("name".into(), Value::Text(name.to_string()))]);
        self.material_by_name.insert(name.to_string(), id);
        id
    }

    fn slab(&mut self, e: &Entity, id: EntityId, p: &Prism, level: (EntityId, f64)) -> bool {
        let Some((plan, holes, z0, z1)) = p.vertical() else { return false };
        let Some(lv) = self.level_at(z1, Some(level.0)) else { return false };
        for o in self.hosted.get(&e.id()).cloned().unwrap_or_default() {
            let Some(oe) = self.f.entity(o) else { continue };
            if let Err(m) = self.slab_void(z0, z1, &oe) {
                let msg = format!("{}: {m}; its host {} is imported as a Shape with its voids cut", Importer::describe(&oe), Importer::describe(e));
                self.warn(msg);
                return false;
            }
        }
        let ulid = id.to_ulid_string();
        let mut props = vec![
            ("level".into(), Value::Ref(lv)),
            ("boundary".into(), Value::List(flat(&plan))),
            ("thickness".into(), Value::Num(z1 - z0)),
        ];
        if let Some(mid) = self.material_of(e.id()) {
            props.push(("material".into(), Value::Ref(mid)));
        }
        self.slabs.insert(e.id(), SlabFrame { id, z0, z1 });
        self.emit_object(e, id, "Slab", props, &[]);
        for (k, mut h) in holes.into_iter().enumerate() {
            if signed_area(&h) < 0.0 {
                h.reverse();
            }
            let seed = format!("{ulid}/void-{}", k + 1);
            let hid = EntityId::derive(&seed);
            self.emit(seed, hid, "SlabOpening", vec![("host".into(), Value::Ref(id)), ("boundary".into(), Value::List(flat(&h)))]);
        }
        true
    }

    fn column(&mut self, e: &Entity, id: EntityId, p: &Prism, level: (EntityId, f64)) -> bool {
        let Some((plan, holes, z0, z1)) = p.vertical() else { return false };
        if !holes.is_empty() || drop_collinear(&plan).len() != 4 {
            return false;
        }
        // An axis-aligned rectangle fills its bounding box.
        let (lo, hi) = bbox2(&plan);
        let (bx, hy) = (hi[0] - lo[0], hi[1] - lo[1]);
        if (signed_area(&plan) - bx * hy).abs() > LEN_TOL * (bx * hy).max(1.0) || !(bx > LEN_TOL && hy > LEN_TOL) {
            return false;
        }
        let (Some(base), Some(top)) = (self.level_at(z0, Some(level.0)), self.level_at(z1, None)) else { return false };
        let mut props = vec![
            ("x".into(), Value::Num(clean((lo[0] + hi[0]) / 2.0))),
            ("y".into(), Value::Num(clean((lo[1] + hi[1]) / 2.0))),
            ("base".into(), Value::Ref(base)),
            ("top".into(), Value::Ref(top)),
            ("section_b".into(), Value::Num(bx)),
            ("section_h".into(), Value::Num(hy)),
        ];
        if let Some(mid) = self.material_of(e.id()) {
            props.push(("material".into(), Value::Ref(mid)));
        }
        self.emit_object(e, id, "Column", props, &[]);
        true
    }

    fn beam(&mut self, e: &Entity, id: EntityId, p: &Prism, level: (EntityId, f64)) -> bool {
        let (a, b, width, depth, top) = if let Some((plan, holes, z0, z1)) = p.vertical() {
            // A beam drawn as a plan rectangle extruded up: its axis is the long side.
            if !holes.is_empty() {
                return false;
            }
            let Some((c, sa, sb)) = rectangle(&plan) else { return false };
            let (long, short) = if dot2(sa, sa) >= dot2(sb, sb) { (sa, sb) } else { (sb, sa) };
            let m = [c[0] + short[0] / 2.0, c[1] + short[1] / 2.0];
            (m, [m[0] + long[0], m[1] + long[1]], dot2(short, short).sqrt(), z1 - z0, z1)
        } else {
            let ext = p.ext;
            let len = norm(ext);
            if !p.holes.is_empty() || !(len > LEN_TOL) || ext[2].abs() > DIR_TOL * len {
                return false;
            }
            let eu = scale(ext, 1.0 / len);
            let o = p.outer[0];
            let span = p.outer.iter().map(|q| norm(sub(*q, o))).fold(1.0, f64::max);
            // The profile must be perpendicular to the axis (not an oblique extrusion).
            if p.outer.iter().any(|q| dot(sub(*q, o), eu).abs() > LEN_TOL * span) {
                return false;
            }
            let hdir = [-eu[1], eu[0], 0.0];
            let hdir = scale(hdir, 1.0 / norm(hdir));
            let sec: Vec<V2> = p.outer.iter().map(|q| [dot(sub(*q, o), hdir), q[2]]).collect();
            if drop_collinear(&sec).len() != 4 {
                return false;
            }
            let (lo, hi) = bbox2(&sec);
            let (w, d) = (hi[0] - lo[0], hi[1] - lo[1]);
            if (signed_area(&sec).abs() - w * d).abs() > LEN_TOL * (w * d).max(1.0) || !(w > LEN_TOL && d > LEN_TOL) {
                return false;
            }
            let c = (lo[0] + hi[0]) / 2.0;
            let start = [o[0] + c * hdir[0], o[1] + c * hdir[1]];
            (start, [start[0] + ext[0], start[1] + ext[1]], w, d, hi[1])
        };
        if !(width > LEN_TOL && depth > LEN_TOL) || dot2(sub2(b, a), sub2(b, a)).sqrt() <= LEN_TOL {
            return false;
        }
        let mut props = vec![
            ("level".into(), Value::Ref(level.0)),
            ("x1".into(), Value::Num(clean(a[0]))),
            ("y1".into(), Value::Num(clean(a[1]))),
            ("x2".into(), Value::Num(clean(b[0]))),
            ("y2".into(), Value::Num(clean(b[1]))),
            ("section_b".into(), Value::Num(width)),
            ("section_h".into(), Value::Num(depth)),
            ("z_offset".into(), Value::Num(clean(level.1 - top))),
        ];
        if let Some(mid) = self.material_of(e.id()) {
            props.push(("material".into(), Value::Ref(mid)));
        }
        self.emit_object(e, id, "Beam", props, &[]);
        true
    }

    /// The single exact extrusion of an opening's body, in world coordinates.
    fn opening_prism(&mut self, o: &Entity) -> Result<Prism, String> {
        let world = self.object_xf(o);
        match self.body_items(o) {
            Ok(Some(items)) => self.single_prism(&items, &world).ok_or_else(|| "body is not a single extrusion".to_string()),
            Ok(None) => Err("no body geometry".into()),
            Err(m) => Err(m),
        }
    }

    /// An opening of a parametric wall: `[offset, sill, width, height]` of its box (clipped to the
    /// wall), when its body is a box through the wall's full thickness.
    fn wall_void(&mut self, w: &WallFrame, o: &Entity) -> Result<[f64; 4], String> {
        let p = self.opening_prism(o)?;
        let v = perp(w.u);
        let local: Vec<V3> = p
            .vertices()
            .iter()
            .map(|q| {
                let d = [q[0] - w.p1[0], q[1] - w.p1[1]];
                [dot2(d, w.u), dot2(d, v), q[2] - w.z0]
            })
            .collect();
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for q in &local {
            for k in 0..3 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
        let bbox = (hi[0] - lo[0]) * (hi[1] - lo[1]) * (hi[2] - lo[2]);
        let is_box = (p.volume() - bbox).abs() <= 1e-9 * bbox.max(1e-9);
        let half = w.thickness / 2.0;
        let through = lo[1] <= -half + LEN_TOL && hi[1] >= half - LEN_TOL;
        let (s0, s1, z0, z1) = (lo[0].max(0.0), hi[0].min(w.len), lo[2].max(0.0), hi[2].min(w.height));
        if !is_box || !through || !(s1 - s0 > LEN_TOL) || !(z1 - z0 > LEN_TOL) {
            return Err("not a box through its host wall's thickness".into());
        }
        Ok([s0, z0, s1 - s0, z1 - z0])
    }

    /// An opening of a parametric slab spanning `z0..z1`: its plan outline, when its body is a
    /// vertical prism through the slab.
    fn slab_void(&mut self, z0: f64, z1: f64, o: &Entity) -> Result<Vec<V2>, String> {
        match self.opening_prism(o)?.vertical() {
            Some((plan, holes, a, b)) if holes.is_empty() && a <= z0 + LEN_TOL && b >= z1 - LEN_TOL => Ok(plan),
            _ => Err("not a vertical prism through its host slab".into()),
        }
    }

    fn opening(&mut self, o: &Entity<'a>) {
        let Some(host) = self.voids.get(&o.id()).copied() else {
            let msg = format!("{}: voids no element; skipped", Importer::describe(o));
            self.warn(msg);
            return;
        };
        // Check RoofOpening first (voiding IfcSlab.ROOF or IfcRoof, or carrying openbim_RoofOpening pset).
        if let Some(ro_ps) = self.read_pset_raw(o.id(), "openbim_RoofOpening") {
            let Some(id) = self.product_id(o) else { return };
            let target_host = Self::guid_ref(&ro_ps, "host_guid")
                .or_else(|| self.roof_planes.get(&host).map(|r| r.0))
                .or_else(|| self.roofs.get(&host).copied());
            let Some(target_host) = target_host else { return };
            let mut props = vec![("host".into(), Value::Ref(target_host))];
            if let Some(b) = ro_ps.get("boundary") {
                props.push(("boundary".into(), b.clone()));
            } else if let Ok(p) = self.opening_prism(o) {
                if let Some((plan, _, _, _)) = p.vertical() {
                    props.push(("boundary".into(), Value::List(flat(&plan))));
                }
            }
            self.handled.insert(o.id());
            self.emit_object(o, id, "RoofOpening", props, &[]);
            return;
        }
        if self.roof_planes.contains_key(&host) || self.roofs.contains_key(&host) {
            let Some(id) = self.product_id(o) else { return };
            let target_host = self
                .roof_planes
                .get(&host)
                .map(|r| r.0)
                .or_else(|| self.roofs.get(&host).copied())
                .unwrap();
            match self.opening_prism(o).ok().and_then(|p| p.vertical()) {
                Some((plan, _, _, _)) => {
                    let props = vec![("host".into(), Value::Ref(target_host)), ("boundary".into(), Value::List(flat(&plan)))];
                    self.emit_object(o, id, "RoofOpening", props, &[]);
                }
                None => {
                    let msg = format!("{}: roof opening body is not a vertical extrusion; skipped", Importer::describe(o));
                    self.warn(msg);
                }
            }
            return;
        }
        if self.cut.contains(&host) {
            let msg = format!("{}: cut into its host's Shape (host #{host}); not imported on its own", Importer::describe(o));
            self.warn(msg);
            return;
        }
        if !self.walls.contains_key(&host) && !self.slabs.contains_key(&host) {
            let msg = format!("{}: its host #{host} was not imported as a Wall or Slab; the void is not cut", Importer::describe(o));
            self.warn(msg);
            return;
        }
        let Some(id) = self.product_id(o) else { return };
        let filling = self.fills.get(&o.id()).and_then(|f| self.f.entity(*f));
        if let Some(&w) = self.walls.get(&host) {
            let [offset, sill, width, height] = match self.wall_void(&w, o) {
                Ok(b) => b,
                Err(m) => {
                    let msg = format!("{}: {m}; the void is not cut", Importer::describe(o));
                    self.warn(msg);
                    return;
                }
            };
            let filled = filling.as_ref().and_then(|fl| {
                if fl.is_a("IfcDoor") {
                    Some("door")
                } else if fl.is_a("IfcWindow") {
                    Some("window")
                } else {
                    None
                }
            });
            let mut extra = Vec::new();
            let kind = match (filled, filling.as_ref()) {
                (Some(k), Some(fl)) => {
                    self.represented.insert(fl.id());
                    extra.push(fl.id());
                    k
                }
                _ => {
                    // spec/schema.md: an Opening is a door or a window; an opening without one
                    // is a door when it starts at the wall's base and a window otherwise.
                    let k = if sill <= LEN_TOL { "door" } else { "window" };
                    let msg = format!("{}: no IfcDoor / IfcWindow filling; imported as a {k} (sill {})", Importer::describe(o), format_real(sill).unwrap_or_default());
                    self.warn(msg);
                    k
                }
            };
            let mut props = vec![
                ("host".into(), Value::Ref(w.id)),
                ("kind".into(), Value::Text(kind.into())),
                ("offset".into(), Value::Num(clean(offset))),
                ("sill".into(), Value::Num(clean(sill))),
                ("width".into(), Value::Num(width)),
                ("height".into(), Value::Num(height)),
            ];
            let mut has_tag = false;
            if let Some(fl) = filling.as_ref() {
                let op_ps = self.read_pset_raw(fl.id(), "openbim_Opening");
                let swing = op_ps
                    .as_ref()
                    .and_then(|m| match m.get("swing") {
                        Some(Value::Text(s)) => Some(s.clone()),
                        _ => None,
                    })
                    .or_else(|| {
                        if fl.is_a("IfcDoor") {
                            match fl.get_enum("OperationType") {
                                Some("SINGLE_SWING_LEFT") => Some("left_in".into()),
                                Some("SINGLE_SWING_RIGHT") => Some("right_in".into()),
                                Some(s) if s.starts_with("DOUBLE_DOOR") => Some("double".into()),
                                Some(s) if s.starts_with("SLIDING") => Some("sliding".into()),
                                _ => None,
                            }
                        } else {
                            None
                        }
                    });
                if let Some(sw) = swing {
                    props.push(("swing".into(), Value::Text(sw)));
                }
                if let Some(m) = op_ps.as_ref() {
                    for key in ["tag", "panel_style", "fire_rating"] {
                        if let Some(v) = m.get(key) {
                            if key == "tag" {
                                has_tag = true;
                            }
                            props.push((key.into(), v.clone()));
                        }
                    }
                    for key in ["open_angle", "glazing_ratio", "mullions_x", "mullions_y", "frame_width", "frame_depth", "sill_projection", "lintel_height", "casement_sash", "lintel"] {
                        if let Some(v) = m.get(key) {
                            props.push((key.into(), v.clone()));
                        }
                    }
                    for key in ["frame_material", "leaf_material", "glass_material", "sill_material", "lintel_material"] {
                        if let Some(mid) = Self::guid_ref(m, key) {
                            props.push((key.into(), Value::Ref(mid)));
                        }
                    }
                }
                if !has_tag {
                    if let Some(t) = fl.get_str("Tag").filter(|s| !s.is_empty()) {
                        props.push(("tag".into(), Value::Text(t.to_string())));
                        has_tag = true;
                    }
                }
            }
            if !has_tag {
                if let Some(t) = o.get_str("Tag").filter(|s| !s.is_empty()) {
                    props.push(("tag".into(), Value::Text(t.to_string())));
                }
            }
            self.emit_object(o, id, "Opening", props, &extra);
            return;
        }
        let s = &self.slabs[&host];
        let (sid, sz0, sz1) = (s.id, s.z0, s.z1);
        match self.slab_void(sz0, sz1, o) {
            Ok(plan) => {
                let props = vec![("host".into(), Value::Ref(sid)), ("boundary".into(), Value::List(flat(&plan)))];
                self.emit_object(o, id, "SlabOpening", props, &[]);
            }
            Err(m) => {
                let msg = format!("{}: {m}; the void is not cut", Importer::describe(o));
                self.warn(msg);
            }
        }
    }

    fn space(&mut self, sp: &Entity<'a>) {
        let Some(level) = self.level_of(sp.id()).map(|l| l.id) else {
            let msg = format!("{}: in no storey; skipped", Importer::describe(sp));
            self.warn(msg);
            return;
        };
        let Some(id) = self.product_id(sp) else { return };
        let world = self.object_xf(sp);
        let footprint = match self.body_items(sp) {
            Ok(Some(items)) => match items.as_slice() {
                [(xf, item)] if item.is_a("IfcExtrudedAreaSolid") => self.prism(item, &world.then(xf)).ok().and_then(|p| p.vertical()),
                _ => None,
            },
            _ => None,
        };
        let placed = [world.t[0], world.t[1]];
        let at = footprint
            .and_then(|(plan, _, _, _)| if inside(&plan, placed) { Some(placed) } else { interior_point(&plan) })
            .unwrap_or(placed);
        let mut props = vec![
            ("level".into(), Value::Ref(level)),
            ("x".into(), Value::Num(clean(at[0]))),
            ("y".into(), Value::Num(clean(at[1]))),
        ];
        if let Some(usage) = sp.get_str("ObjectType").filter(|s| !s.is_empty()) {
            props.push(("use".into(), Value::Text(usage.to_string())));
        }
        let long = sp.get_str("LongName").filter(|s| !s.is_empty());
        let short = sp.param(P_NAME).and_then(Param::as_str).filter(|s| !s.is_empty());
        if let Some(n) = long.or(short) {
            props.insert(0, ("name".into(), Value::Text(n.to_string())));
        }
        self.emit_object(sp, id, "Space", props, &[]);
    }
}

/// The orthonormal frame with z axis `z` and x axis `x` projected perpendicular to it, at `o`.
fn frame(z: V3, x: V3, o: V3) -> Xf {
    let z = unit(z).unwrap_or([0.0, 0.0, 1.0]);
    let x = unit(sub(x, scale(z, dot(x, z))))
        .or_else(|| {
            let alt = if z[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            unit(sub(alt, scale(z, dot(alt, z))))
        })
        .unwrap_or([1.0, 0.0, 0.0]);
    let y = cross(z, x);
    Xf::from_axes(x, y, z, o)
}

/// Points along the circular arc from `a` through `m` to `c` (`a` included, `c` included).
fn arc(a: V2, m: V2, c: V2, segments: usize) -> Vec<V2> {
    let d = 2.0 * (a[0] * (m[1] - c[1]) + m[0] * (c[1] - a[1]) + c[0] * (a[1] - m[1]));
    if d.abs() < 1e-300 {
        return vec![a, m, c];
    }
    let sq = |p: V2| p[0] * p[0] + p[1] * p[1];
    let ux = (sq(a) * (m[1] - c[1]) + sq(m) * (c[1] - a[1]) + sq(c) * (a[1] - m[1])) / d;
    let uy = (sq(a) * (c[0] - m[0]) + sq(m) * (a[0] - c[0]) + sq(c) * (m[0] - a[0])) / d;
    let r = ((a[0] - ux).powi(2) + (a[1] - uy).powi(2)).sqrt();
    let ang = |p: V2| (p[1] - uy).atan2(p[0] - ux);
    let (t0, tm, t1) = (ang(a), ang(m), ang(c));
    let tau = std::f64::consts::TAU;
    let ccw = cross2(sub2(m, a), sub2(c, m)) > 0.0;
    let norm_ang = |t: f64| ((t % tau) + tau) % tau;
    let sweep = if ccw { norm_ang(t1 - t0) } else { -norm_ang(t0 - t1) };
    let _ = tm;
    (0..=segments)
        .map(|k| {
            if k == 0 {
                return a;
            }
            if k == segments {
                return c;
            }
            let t = t0 + sweep * k as f64 / segments as f64;
            [ux + r * t.cos(), uy + r * t.sin()]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::{Document, Entity as DocEntity, Op};
    use std::collections::BTreeMap as Map;

    /// A STEP file of `schema` around `data`, with `'G<n>'` replaced by a valid GlobalId.
    fn file(schema: &str, data: &str) -> StepFile {
        let mut data = data.to_string();
        for n in (1..=40).rev() {
            data = data.replace(&format!("'G{n}'"), &format!("'{}'", gid(n)));
        }
        let text = format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('t','',(''),(''),'','','');\nFILE_SCHEMA(('{schema}'));\nENDSEC;\nDATA;\n{data}\nENDSEC;\nEND-ISO-10303-21;\n"
        );
        StepFile::parse_str(&text).unwrap()
    }

    fn gid(n: u32) -> String {
        guid::compress(0x0123_4567_89ab_cdef_0000_0000_0000_0000 + n as u128)
    }

    fn id(n: u32) -> EntityId {
        EntityId(guid::expand(&gid(n)).unwrap())
    }

    fn get(im: &Imported, n: u32) -> &ImportedEntity {
        im.entities.iter().find(|e| e.id == id(n)).unwrap_or_else(|| panic!("no entity for G{n}: {:?}", im.warnings))
    }

    fn prop<'a>(e: &'a ImportedEntity, k: &str) -> &'a Value {
        e.props.iter().find(|(key, _)| key == k).map(|(_, v)| v).unwrap_or_else(|| panic!("{} has no {k}: {:?}", e.seed, e.props))
    }

    fn num(e: &ImportedEntity, k: &str) -> f64 {
        match prop(e, k) {
            Value::Num(x) => *x,
            v => panic!("{k} = {v:?}"),
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn doc_entity(e: &ImportedEntity) -> DocEntity {
        DocEntity { id: e.id, kind: e.kind.clone(), props: e.props.iter().cloned().collect::<Map<_, _>>() }
    }

    fn document(im: &Imported) -> Document {
        let mut doc = Document::new();
        for e in &im.entities {
            doc.apply(Op::Create { id: e.id, kind: e.kind.clone() }).unwrap();
            doc.apply(Op::Set { id: e.id, key: "_name".into(), value: Value::Text(e.seed.clone()) }).unwrap();
            for (k, v) in &e.props {
                doc.apply(Op::Set { id: e.id, key: k.clone(), value: v.clone() }).unwrap();
            }
        }
        doc
    }

    /// Millimetres, a site offset, a storey at 3 m, a wall running +y with two layers, a window
    /// opening placed relative to the wall, and a property set of every value type.
    const WALL: &str = "
#1=IFCPROJECT('G1',$,'p',$,$,$,$,$,#3);
#2=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);
#3=IFCUNITASSIGNMENT((#2));
#10=IFCCARTESIANPOINT((1000.,2000.,0.));
#11=IFCAXIS2PLACEMENT3D(#10,$,$);
#12=IFCLOCALPLACEMENT($,#11);
#13=IFCSITE('G2',$,'site',$,$,#12,$,$,$,$,$,$,$,$);
#20=IFCCARTESIANPOINT((0.,0.,3000.));
#21=IFCAXIS2PLACEMENT3D(#20,$,$);
#22=IFCLOCALPLACEMENT(#12,#21);
#23=IFCBUILDINGSTOREY('G3',$,'L1',$,$,#22,$,$,$,3000.);
#24=IFCRELAGGREGATES('G4',$,$,$,#13,(#23));
#30=IFCCARTESIANPOINT((500.,0.,0.));
#31=IFCDIRECTION((0.,0.,1.));
#32=IFCDIRECTION((0.,1.,0.));
#33=IFCAXIS2PLACEMENT3D(#30,#31,#32);
#34=IFCLOCALPLACEMENT(#22,#33);
#35=IFCCARTESIANPOINT((2000.,0.));
#36=IFCAXIS2PLACEMENT2D(#35,$);
#37=IFCRECTANGLEPROFILEDEF(.AREA.,$,#36,4000.,300.);
#38=IFCEXTRUDEDAREASOLID(#37,$,#31,2500.);
#39=IFCSHAPEREPRESENTATION($,'Body','SweptSolid',(#38));
#40=IFCPRODUCTDEFINITIONSHAPE($,$,(#39));
#42=IFCWALL('G5',$,'W',$,$,#34,#40,$,$);
#43=IFCRELCONTAINEDINSPATIALSTRUCTURE('G6',$,$,$,(#42,#60),#23);
#44=IFCMATERIAL('Brick',$,$);
#45=IFCMATERIAL('Block',$,$);
#46=IFCMATERIALLAYER(#44,100.,$,$,$,$,$);
#47=IFCMATERIALLAYER(#45,200.,$,$,$,$,$);
#48=IFCMATERIALLAYERSET((#46,#47),'BB',$);
#49=IFCMATERIALLAYERSETUSAGE(#48,.AXIS2.,.NEGATIVE.,150.,$);
#50=IFCRELASSOCIATESMATERIAL('G7',$,$,$,(#42),#49);
#51=IFCCARTESIANPOINT((1000.,0.,900.));
#52=IFCAXIS2PLACEMENT3D(#51,$,$);
#53=IFCLOCALPLACEMENT(#34,#52);
#54=IFCCARTESIANPOINT((400.,0.));
#55=IFCAXIS2PLACEMENT2D(#54,$);
#56=IFCRECTANGLEPROFILEDEF(.AREA.,$,#55,800.,1000.);
#58=IFCEXTRUDEDAREASOLID(#56,$,#31,1200.);
#59=IFCSHAPEREPRESENTATION($,'Body','SweptSolid',(#58));
#61=IFCPRODUCTDEFINITIONSHAPE($,$,(#59));
#62=IFCOPENINGELEMENT('G8',$,'O',$,$,#53,#61,$,$);
#63=IFCRELVOIDSELEMENT('G9',$,$,$,#42,#62);
#60=IFCWINDOW('G10',$,'Win',$,$,$,$,$,$,$,$,$,$);
#64=IFCRELFILLSELEMENT('G11',$,$,$,#62,#60);
#70=IFCPROPERTYSINGLEVALUE('Width',$,IFCPOSITIVELENGTHMEASURE(250.),$);
#71=IFCPROPERTYSINGLEVALUE('Load',$,IFCBOOLEAN(.F.),$);
#72=IFCPROPERTYSINGLEVALUE('Code',$,IFCIDENTIFIER('X1'),$);
#73=IFCPROPERTYSINGLEVALUE('N',$,IFCINTEGER(3),$);
#74=IFCPROPERTYSET('G12',$,'PS',$,(#70,#71,#72,#73));
#75=IFCRELDEFINESBYPROPERTIES('G13',$,$,$,(#42),#74);
#76=IFCPROPERTYSINGLEVALUE('FireRating',$,IFCLABEL('EI30'),$);
#77=IFCPROPERTYSET('G14',$,'Pset_WindowCommon',$,(#76));
#78=IFCRELDEFINESBYPROPERTIES('G15',$,$,$,(#60),#77);
";

    #[test]
    fn units_placements_wall_layers_opening_and_psets() {
        let im = import_ifc(&file("IFC4", WALL)).unwrap();
        assert!(im.warnings.is_empty(), "{:?}", im.warnings);
        let level = get(&im, 3);
        assert_eq!((level.kind.as_str(), level.seed.clone()), ("Level", id(3).to_ulid_string()));
        assert!(close(num(level, "elevation"), 3.0));
        let w = get(&im, 5);
        assert_eq!(w.kind, "Wall");
        assert_eq!(prop(w, "level"), &Value::Ref(id(3)));
        for (k, v) in [("x1", 1.5), ("y1", 2.0), ("x2", 1.5), ("y2", 6.0), ("height", 2.5), ("base_offset", 0.0)] {
            assert!(close(num(w, k), v), "{k} = {}", num(w, k));
        }
        let Value::Ref(t) = prop(w, "type") else { panic!() };
        let wt = im.entities.iter().find(|e| e.id == *t).unwrap();
        assert_eq!(wt.kind, "WallType");
        assert_eq!(prop(wt, "layer_thickness"), &Value::List(vec![Value::Num(0.1), Value::Num(0.2)]));
        // Each layer references one imported `Material` entity named after its IFC material.
        let Value::List(mats) = prop(wt, "layer_material") else { panic!() };
        let names: Vec<&Value> = mats
            .iter()
            .map(|m| {
                let Value::Ref(mid) = m else { panic!("{m:?}") };
                let me = im.entities.iter().find(|e| e.id == *mid).unwrap();
                assert_eq!(me.kind, "Material");
                prop(me, "name")
            })
            .collect();
        assert_eq!(names, vec![&Value::Text("Brick".into()), &Value::Text("Block".into())]);
        // Property values by type; lengths in metres.
        assert!(close(num(w, "PS.Width"), 0.25));
        assert_eq!(prop(w, "PS.Load"), &Value::Bool(false));
        assert_eq!(prop(w, "PS.Code"), &Value::Text("X1".into()));
        assert_eq!(prop(w, "PS.N"), &Value::Num(3.0));
        assert!(!w.props.iter().any(|(k, _)| k == "name"), "Wall does not declare `name` in schema v4");
        // The opening, in the wall's frame; its window is not imported on its own.
        let o = get(&im, 8);
        assert_eq!(o.kind, "Opening");
        assert_eq!(prop(o, "host"), &Value::Ref(id(5)));
        assert_eq!(prop(o, "kind"), &Value::Text("window".into()));
        for (k, v) in [("offset", 1.0), ("sill", 0.9), ("width", 0.8), ("height", 1.2)] {
            assert!(close(num(o, k), v), "{k} = {}", num(o, k));
        }
        assert_eq!(prop(o, "Pset_WindowCommon.FireRating"), &Value::Text("EI30".into()));
        assert!(!im.entities.iter().any(|e| e.id == id(10)));
        // The model builds the wall with the opening cut.
        let model = bim_model::Model::compile(&document(&im));
        let v = model.walls.iter().find(|g| g.id == id(5)).unwrap().volume;
        assert!(close(v, (4.0 * 2.5 - 0.8 * 1.2) * 0.3), "{v}");
    }

    #[test]
    fn positive_layer_sense_puts_the_last_layer_left() {
        let im = import_ifc(&file("IFC4", &WALL.replace(".NEGATIVE.,150.", ".POSITIVE.,-150."))).unwrap();
        let Value::Ref(t) = prop(get(&im, 5), "type") else { panic!() };
        let wt = im.entities.iter().find(|e| e.id == *t).unwrap();
        assert_eq!(prop(wt, "layer_thickness"), &Value::List(vec![Value::Num(0.2), Value::Num(0.1)]));
    }

    #[test]
    fn a_non_rectangular_wall_becomes_a_shape_with_its_opening_cut() {
        // A tapered profile whose long faces are not parallel is not a parametric wall.
        let data = WALL
            .replace("#37=IFCRECTANGLEPROFILEDEF(.AREA.,$,#36,4000.,300.);", "#37=IFCARBITRARYCLOSEDPROFILEDEF(.AREA.,$,#80);")
            .replace("#38=", "#80=IFCPOLYLINE((#81,#82,#83,#84,#81));\n#81=IFCCARTESIANPOINT((0.,-150.));\n#82=IFCCARTESIANPOINT((4000.,-150.));\n#83=IFCCARTESIANPOINT((4000.,250.));\n#84=IFCCARTESIANPOINT((0.,150.));\n#38=");
        let im = import_ifc(&file("IFC4", &data)).unwrap();
        let w = get(&im, 5);
        assert_eq!(w.kind, "Shape");
        assert_eq!(prop(w, "classification"), &Value::Text("IfcWall".into()));
        assert_eq!(prop(w, "level"), &Value::Ref(id(3)));
        let shape = Shape::from_entity(&doc_entity(w)).unwrap();
        assert!(shape.is_closed());
        // The tapered prism minus the window opening's box (0.8 × 1.2; wall thickness 0.325..0.345 across x=1.0..1.8).
        let want = 4.0 * (0.3 + 0.4) / 2.0 * 2.5 - 0.8 * 1.2 * 0.335;
        assert!(close(shape.volume(), want), "{} vs {want}", shape.volume());
        // Six faces, the front and back with the hole, and the four faces of the tunnel.
        assert_eq!(shape.faces.len(), 10);
        assert_eq!(shape.faces.iter().filter(|f| f.loops.len() == 2).count(), 2);
        // The opening is cut, not imported; the window has no body, so it is reported.
        assert!(!im.entities.iter().any(|e| e.id == id(8) || e.id == id(10)));
        assert!(im.warnings.iter().any(|w| w.contains("IfcOpeningElement") && w.contains("cut into its host")), "{:?}", im.warnings);
        assert!(im.warnings.iter().any(|w| w.contains("IfcWindow") && w.contains("no body")), "{:?}", im.warnings);
        // The Shape exports as an IfcWall with a faceted brep of its faces and re-imports as the
        // same Shape.
        let text = crate::export::export_ifc4_string(&document(&im), "t.ifc");
        let f = StepFile::parse_str(&text).unwrap();
        let wall = f.entities_of("IfcWall").find(|e| e.get_str("GlobalId") == Some(gid(5).as_str())).unwrap();
        let rep = wall.get_entity("Representation").unwrap().get_entities("Representations")[0];
        let brep = rep.get_entities("Items")[0];
        assert!(brep.is_a("IfcFacetedBrep"));
        assert_eq!(brep.get_entity("Outer").unwrap().get_refs("CfsFaces").len(), 10);
        assert!(f.entities_of("IfcOpeningElement").next().is_none());
        let again = import_ifc(&f).unwrap();
        let w2 = get(&again, 5);
        assert_eq!(w2.kind, "Shape");
        let s2 = Shape::from_entity(&doc_entity(w2)).unwrap();
        assert!(s2.is_closed() && close(s2.volume(), shape.volume()));
    }

    #[test]
    fn a_mitred_trapezoid_wall_without_axis_becomes_a_parametric_wall() {
        let data = WALL
            .replace("#37=IFCRECTANGLEPROFILEDEF(.AREA.,$,#36,4000.,300.);", "#37=IFCARBITRARYCLOSEDPROFILEDEF(.AREA.,$,#80);")
            .replace("#38=", "#80=IFCPOLYLINE((#81,#82,#83,#84,#81));\n#81=IFCCARTESIANPOINT((0.,-150.));\n#82=IFCCARTESIANPOINT((4000.,-150.));\n#83=IFCCARTESIANPOINT((3500.,150.));\n#84=IFCCARTESIANPOINT((500.,150.));\n#38=");
        let im = import_ifc(&file("IFC4", &data)).unwrap();
        assert!(im.warnings.is_empty(), "{:?}", im.warnings);
        let w = get(&im, 5);
        assert_eq!(w.kind, "Wall");
        assert_eq!(prop(w, "level"), &Value::Ref(id(3)));
        for (k, v) in [("x1", 1.5), ("y1", 2.25), ("x2", 1.5), ("y2", 5.75), ("height", 2.5), ("base_offset", 0.0)] {
            assert!(close(num(w, k), v), "{k} = {}, want {v}", num(w, k));
        }
        let o = get(&im, 8);
        assert_eq!(o.kind, "Opening");
        assert_eq!(prop(o, "host"), &Value::Ref(id(5)));
        assert_eq!(prop(o, "kind"), &Value::Text("window".into()));
        for (k, v) in [("offset", 0.75), ("sill", 0.9), ("width", 0.8), ("height", 1.2)] {
            assert!(close(num(o, k), v), "{k} = {}, want {v}", num(o, k));
        }
        let model = bim_model::Model::compile(&document(&im));
        let v = model.walls.iter().find(|g| g.id == id(5)).unwrap().volume;
        assert!(close(v, ((4.0 + 3.0) / 2.0 * 2.5 - 0.8 * 1.2) * 0.3), "{v}");
    }

    #[test]
    fn mitred_flat_round_trip_with_and_without_axis() {
        let mut doc = Document::new();
        let n = Value::Num;
        let t = |s: &str| Value::Text(s.into());
        let r = |s: &str| Value::Ref(EntityId::derive(s));
        let nl = |xs: &[f64]| Value::List(xs.iter().map(|&x| Value::Num(x)).collect());
        let rl = |xs: &[&str]| Value::List(xs.iter().map(|&s| Value::Ref(EntityId::derive(s))).collect());
        let ents = vec![
            ("L0", "Level", vec![("elevation", n(0.0))]),
            ("M_BRICK", "Material", vec![("name", t("Brick"))]),
            ("M_BLOCK", "Material", vec![("name", t("Block"))]),
            ("M_STUD", "Material", vec![("name", t("Stud"))]),
            ("WT_EXT", "WallType", vec![("layer_thickness", nl(&[0.1, 0.2])), ("layer_material", rl(&["M_BRICK", "M_BLOCK"]))]),
            ("WT_INT", "WallType", vec![("layer_thickness", nl(&[0.15])), ("layer_material", rl(&["M_STUD"]))]),
            ("WS", "Wall", vec![("level", r("L0")), ("type", r("WT_EXT")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(0.0)), ("height", n(3.0))]),
            ("WE", "Wall", vec![("level", r("L0")), ("type", r("WT_EXT")), ("x1", n(8.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(6.0)), ("height", n(3.0))]),
            ("WN", "Wall", vec![("level", r("L0")), ("type", r("WT_EXT")), ("x1", n(8.0)), ("y1", n(6.0)), ("x2", n(0.0)), ("y2", n(6.0)), ("height", n(3.0))]),
            ("WW", "Wall", vec![("level", r("L0")), ("type", r("WT_EXT")), ("x1", n(0.0)), ("y1", n(6.0)), ("x2", n(0.0)), ("y2", n(0.0)), ("height", n(3.0))]),
            ("WP", "Wall", vec![("level", r("L0")), ("type", r("WT_INT")), ("x1", n(4.0)), ("y1", n(0.0)), ("x2", n(4.0)), ("y2", n(6.0)), ("height", n(3.0))]),
            ("D1", "Opening", vec![("host", r("WP")), ("kind", t("door")), ("offset", n(1.0)), ("sill", n(0.0)), ("width", n(0.9)), ("height", n(2.1))]),
            ("N1", "Opening", vec![("host", r("WS")), ("kind", t("window")), ("offset", n(1.5)), ("sill", n(0.9)), ("width", n(1.2)), ("height", n(1.2))]),
            ("N2", "Opening", vec![("host", r("WE")), ("kind", t("window")), ("offset", n(2.0)), ("sill", n(0.9)), ("width", n(1.5)), ("height", n(1.2))]),
        ];
        for (name, kind, props) in ents {
            let id = EntityId::derive(name);
            doc.apply(Op::Create { id, kind: kind.into() }).unwrap();
            doc.apply(Op::Set { id, key: "_name".into(), value: t(name) }).unwrap();
            for (k, v) in props {
                doc.apply(Op::Set { id, key: k.into(), value: v }).unwrap();
            }
        }
        let orig = bim_model::Model::compile(&doc);
        let text = crate::export::export_ifc4_string(&doc, "flat.ifc");
        // Strip Axis representations for the second check to simulate an external IFC producer.
        let mut no_axis = StepFile::parse_str(&text).unwrap();
        let pds_ids: Vec<u64> = no_axis
            .instances()
            .filter(|i| i.entity == "IFCPRODUCTDEFINITIONSHAPE")
            .map(|i| i.id)
            .collect();
        let axis_ids: HashSet<u64> = no_axis
            .instances()
            .filter(|i| i.entity == "IFCSHAPEREPRESENTATION" && i.params.get(1).and_then(Param::as_str) == Some("Axis"))
            .map(|i| i.id)
            .collect();
        assert_eq!(axis_ids.len(), 5);
        for pid in pds_ids {
            if let Some(inst) = no_axis.get(pid) {
                if let Some(Param::List(reps)) = inst.params.get(2) {
                    let kept: Vec<Param> = reps.iter().filter(|r| !r.as_ref_id().is_some_and(|id| axis_ids.contains(&id))).cloned().collect();
                    if kept.len() != reps.len() {
                        no_axis.set_attr(pid, "Representations", Param::List(kept)).unwrap();
                    }
                }
            }
        }

        for (label, step) in [("with_axis", StepFile::parse_str(&text).unwrap()), ("without_axis", no_axis)] {
            let im = import_ifc(&step).unwrap();
            assert!(im.warnings.is_empty(), "{label}: {:?}", im.warnings);
            assert_eq!(im.entities.iter().filter(|e| e.kind == "Wall").count(), 5, "{label}");
            assert_eq!(im.entities.iter().filter(|e| e.kind == "Opening").count(), 3, "{label}");
            assert!(!im.entities.iter().any(|e| e.kind == "Shape"), "{label}");
            let got = bim_model::Model::compile(&document(&im));
            assert_eq!(got.walls.len(), 5, "{label}");
            for name in ["WS", "WE", "WN", "WW", "WP"] {
                let wid = EntityId::derive(name);
                let ow = orig.walls.iter().find(|w| w.id == wid).unwrap();
                let gw = got.walls.iter().find(|w| w.id == wid).unwrap();
                assert!(close(gw.volume, ow.volume), "{label} {name}: {} vs {}", gw.volume, ow.volume);
            }
            let wp = got.walls.iter().find(|w| w.id == EntityId::derive("WP")).unwrap();
            assert_eq!(
                wp.joins,
                [Some(bim_model::Join::T(EntityId::derive("WS"))), Some(bim_model::Join::T(EntityId::derive("WN")))],
                "{label}: WP joins"
            );
            for (op_name, kind, off, sill, width, height) in [
                ("D1", "door", 1.0, 0.0, 0.9, 2.1),
                ("N1", "window", 1.5, 0.9, 1.2, 1.2),
                ("N2", "window", 2.0, 0.9, 1.5, 1.2),
            ] {
                let o = im.entities.iter().find(|e| e.id == EntityId::derive(op_name)).unwrap();
                assert_eq!(prop(o, "kind"), &Value::Text(kind.into()), "{label} {op_name}");
                for (k, v) in [("offset", off), ("sill", sill), ("width", width), ("height", height)] {
                    assert!(close(num(o, k), v), "{label} {op_name}.{k}: {} vs {v}", num(o, k));
                }
            }
        }
    }

    #[test]
    fn unequal_l_join_and_three_way_t_mitre_round_trip() {
        let mut doc = Document::new();
        let n = Value::Num;
        let t = |s: &str| Value::Text(s.into());
        let r = |s: &str| Value::Ref(EntityId::derive(s));
        let nl = |xs: &[f64]| Value::List(xs.iter().map(|&x| Value::Num(x)).collect());
        let ents = vec![
            ("L0", "Level", vec![("elevation", n(0.0))]),
            ("WT3", "WallType", vec![("layer_thickness", nl(&[0.3]))]),
            ("WT2", "WallType", vec![("layer_thickness", nl(&[0.2]))]),
            ("XT", "Wall", vec![("level", r("L0")), ("type", r("WT3")), ("x1", n(-4.0)), ("y1", n(0.0)), ("x2", n(4.0)), ("y2", n(0.0)), ("height", n(3.0))]),
            ("P", "Wall", vec![("level", r("L0")), ("type", r("WT2")), ("x1", n(0.0)), ("y1", n(-3.0)), ("x2", n(0.0)), ("y2", n(0.0)), ("height", n(3.0))]),
            ("Q", "Wall", vec![("level", r("L0")), ("type", r("WT2")), ("x1", n(-3.0)), ("y1", n(-3.0)), ("x2", n(0.0)), ("y2", n(0.0)), ("height", n(3.0))]),
            ("U", "Wall", vec![("level", r("L0")), ("type", r("WT2")), ("x1", n(4.0)), ("y1", n(0.0)), ("x2", n(4.0)), ("y2", n(3.0)), ("height", n(3.0))]),
        ];
        for (name, kind, props) in ents {
            let id = EntityId::derive(name);
            doc.apply(Op::Create { id, kind: kind.into() }).unwrap();
            doc.apply(Op::Set { id, key: "_name".into(), value: t(name) }).unwrap();
            for (k, v) in props {
                doc.apply(Op::Set { id, key: k.into(), value: v }).unwrap();
            }
        }
        let orig = bim_model::Model::compile(&doc);
        let text = crate::export::export_ifc4_string(&doc, "threeway.ifc");
        let im = import_ifc(&StepFile::parse_str(&text).unwrap()).unwrap();
        assert!(im.warnings.is_empty(), "{:?}", im.warnings);
        assert_eq!(im.entities.iter().filter(|e| e.kind == "Wall").count(), 4);
        assert!(!im.entities.iter().any(|e| e.kind == "Shape"));
        let got = bim_model::Model::compile(&document(&im));
        for name in ["XT", "P", "Q", "U"] {
            let wid = EntityId::derive(name);
            let ow = orig.walls.iter().find(|w| w.id == wid).unwrap();
            let gw = got.walls.iter().find(|w| w.id == wid).unwrap();
            assert!(close(gw.volume, ow.volume), "{name}: {} vs {}", gw.volume, ow.volume);
        }
    }

    #[test]
    fn a_faceted_brep_is_oriented_outwards_ifc2x3() {
        // A unit cube whose faces all point inwards, one of them through Orientation .F.; no
        // units (metres).
        let pts = [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0], [0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]];
        let outward = [[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [1, 2, 6, 5], [2, 3, 7, 6], [3, 0, 4, 7]];
        let mut data = String::from(
            "#1=IFCPROJECT('G1',$,'p',$,$,$,$,$,$);\n#2=IFCBUILDINGSTOREY('G2',$,'L0',$,$,$,$,$,.ELEMENT.,0.);\n#3=IFCRELCONTAINEDINSPATIALSTRUCTURE('G3',$,$,$,(#4),#2);\n#4=IFCBUILDINGELEMENTPROXY('G4',$,'Box',$,$,#5,#9,$,$);\n#5=IFCLOCALPLACEMENT($,#6);\n#6=IFCAXIS2PLACEMENT3D(#7,$,$);\n#7=IFCCARTESIANPOINT((10.,0.,0.));\n#9=IFCPRODUCTDEFINITIONSHAPE($,$,(#10));\n#10=IFCSHAPEREPRESENTATION($,'Body','Brep',(#11));\n#11=IFCFACETEDBREP(#12);\n",
        );
        let faces: Vec<String> = (0..6).map(|k| format!("#{}", 30 + 3 * k + 2)).collect();
        data += &format!("#12=IFCCLOSEDSHELL(({}));\n", faces.join(","));
        for (k, p) in pts.iter().enumerate() {
            data += &format!("#{}=IFCCARTESIANPOINT(({}.,{}.,{}.));\n", 20 + k, p[0], p[1], p[2]);
        }
        for (k, f) in outward.iter().enumerate() {
            let (mut lp, sense) = (f.to_vec(), if k == 2 { ".F." } else { ".T." });
            if k != 2 {
                lp.reverse();
            }
            let refs: Vec<String> = lp.iter().map(|i| format!("#{}", 20 + i)).collect();
            data += &format!("#{}=IFCPOLYLOOP(({}));\n", 30 + 3 * k, refs.join(","));
            data += &format!("#{}=IFCFACEOUTERBOUND(#{},{sense});\n", 31 + 3 * k, 30 + 3 * k);
            data += &format!("#{}=IFCFACE((#{}));\n", 32 + 3 * k, 31 + 3 * k);
        }
        let im = import_ifc(&file("IFC2X3", &data)).unwrap();
        let s = get(&im, 4);
        assert_eq!((s.kind.as_str(), prop(s, "classification")), ("Shape", &Value::Text("IfcBuildingElementProxy".into())));
        let shape = Shape::from_entity(&doc_entity(s)).unwrap();
        assert!(shape.is_closed());
        assert!(close(shape.volume(), 1.0), "{}", shape.volume());
        assert_eq!(shape.vertices.len(), 8);
        let t = prop(s, "transform");
        assert_eq!(t, &Value::List([1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 10.0, 0.0, 0.0, 1.0].map(Value::Num).to_vec()));
        let model = bim_model::Model::compile(&document(&im));
        let el = model.element(id(4)).unwrap();
        assert!(el.mesh.is_closed() && close(el.mesh.volume(), 1.0));
    }

    #[test]
    fn face_sets_are_one_based_and_non_planar_faces_are_fanned() {
        let data = "
#1=IFCPROJECT('G1',$,'p',$,$,$,$,$,#3);
#2=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);
#3=IFCUNITASSIGNMENT((#2));
#4=IFCBUILDINGELEMENTPROXY('G4',$,'Sheet',$,$,$,#9,$,$);
#9=IFCPRODUCTDEFINITIONSHAPE($,$,(#10));
#10=IFCSHAPEREPRESENTATION($,'Body','Tessellation',(#11,#14));
#11=IFCPOLYGONALFACESET(#12,$,(#13),$);
#12=IFCCARTESIANPOINTLIST3D(((0.,0.,0.),(1000.,0.,0.),(1000.,1000.,500.),(0.,1000.,0.)));
#13=IFCINDEXEDPOLYGONALFACE((1,2,3,4));
#14=IFCTRIANGULATEDFACESET(#15,$,.T.,((1,3,2),(1,2,4),(2,3,4),(3,1,4)),$);
#15=IFCCARTESIANPOINTLIST3D(((5000.,0.,0.),(6000.,0.,0.),(5000.,1000.,0.),(5000.,0.,1000.)));
";
        let im = import_ifc(&file("IFC4", data)).unwrap();
        let s = get(&im, 4);
        let shape = Shape::from_entity(&doc_entity(s)).unwrap();
        // The bent quad: two triangles fanned from its first vertex; the tetrahedron: four faces.
        assert_eq!(shape.faces.len(), 6);
        assert_eq!(shape.faces[0].loops, vec![vec![0, 1, 2]]);
        assert_eq!(shape.faces[1].loops, vec![vec![0, 2, 3]]);
        assert_eq!(shape.vertices[2], [1.0, 1.0, 0.5]);
        assert!(!shape.is_closed(), "the open sheet makes the whole shape an open surface");
        assert!(!im.entities.iter().any(|e| e.props.iter().any(|(k, _)| k == "level")));
    }

    #[test]
    fn columns_need_levels_at_both_ends() {
        let column = |n: u32, x: f64, depth: f64, angle: f64| -> String {
            let b = 100 + 10 * n;
            format!(
                "#{b}=IFCCOLUMN('G{n}',$,'C{n}',$,$,#{p},#{s},$,$);\n#{p}=IFCLOCALPLACEMENT($,#{a});\n#{a}=IFCAXIS2PLACEMENT3D(#{c},$,#{d});\n#{c}=IFCCARTESIANPOINT(({x},0.,0.));\n#{d}=IFCDIRECTION(({},{},0.));\n#{s}=IFCPRODUCTDEFINITIONSHAPE($,$,(#{r}));\n#{r}=IFCSHAPEREPRESENTATION($,'Body','SweptSolid',(#{e}));\n#{e}=IFCEXTRUDEDAREASOLID(#{f},$,#9,{depth});\n#{f}=IFCRECTANGLEPROFILEDEF(.AREA.,$,$,0.3,0.4);\n",
                angle.cos(),
                angle.sin(),
                p = b + 1,
                a = b + 2,
                c = b + 3,
                d = b + 4,
                s = b + 5,
                r = b + 6,
                e = b + 7,
                f = b + 8
            )
        };
        let mut data = String::from(
            "#1=IFCPROJECT('G1',$,'p',$,$,$,$,$,$);\n#2=IFCBUILDINGSTOREY('G2',$,'L0',$,$,$,$,$,$,0.);\n#3=IFCBUILDINGSTOREY('G3',$,'L1',$,$,$,$,$,$,3.);\n#4=IFCRELCONTAINEDINSPATIALSTRUCTURE('G4',$,$,$,(#210,#220,#230),#2);\n#9=IFCDIRECTION((0.,0.,1.));\n",
        );
        data += &column(11, 1.0, 3.0, 0.0);
        data += &column(12, 2.0, 2.5, 0.0);
        data += &column(13, 3.0, 3.0, 0.5);
        let im = import_ifc(&file("IFC4", &data)).unwrap();
        let c1 = get(&im, 11);
        assert_eq!(c1.kind, "Column");
        assert_eq!((prop(c1, "base"), prop(c1, "top")), (&Value::Ref(id(2)), &Value::Ref(id(3))));
        assert!(close(num(c1, "x"), 1.0) && close(num(c1, "y"), 0.0));
        assert!(close(num(c1, "section_b"), 0.3) && close(num(c1, "section_h"), 0.4));
        for n in [12, 13] {
            let c = get(&im, n);
            assert_eq!((c.kind.as_str(), prop(c, "classification")), ("Shape", &Value::Text("IfcColumn".into())), "C{n}");
            assert_eq!(prop(c, "level"), &Value::Ref(id(2)));
        }
    }

    #[test]
    fn only_ifc4x3_ifc4_and_ifc2x3_are_read() {
        let e = import_ifc(&file("CONFIG_CONTROL_DESIGN", "#1=IFCPROJECT('G1',$,'p',$,$,$,$,$,$);")).unwrap_err();
        assert!(e.0.contains("FILE_SCHEMA"), "{e}");
        assert!(import_ifc(&file("IFC2X3", "#1=IFCPROJECT('G1',$,'p',$,$,$,$,$,$);")).unwrap().entities.is_empty());
        for ok in ["IFC4X3_ADD2", "IFC4X3", "IFC4", "IFC4_ADD2_TC1", "ifc2x3_tc1"] {
            assert!(import_ifc(&file(ok, WALL)).is_ok(), "{ok}");
        }
        // Unsupported schemas are refused, not read as IFC4 / IFC2X3.
        for bad in ["IFC2X2_FINAL", "IFC4X1", "IFC5"] {
            let e = import_ifc(&file(bad, WALL)).unwrap_err();
            assert!(e.0.contains("unsupported FILE_SCHEMA"), "{bad}: {e}");
        }
    }

    #[test]
    fn a_dangling_reference_under_a_product_is_an_error() {
        // In a placement chain, in a representation item, and in a product's own placement.
        for (from, to) in [("#34=IFCLOCALPLACEMENT(#22,#33);", "#34=IFCLOCALPLACEMENT(#922,#33);"), ("#36=IFCAXIS2PLACEMENT2D(#35,$);", "#36=IFCAXIS2PLACEMENT2D(#935,$);"), ("#62=IFCOPENINGELEMENT('G8',$,'O',$,$,#53,", "#62=IFCOPENINGELEMENT('G8',$,'O',$,$,#953,")] {
            let data = WALL.replace(from, to);
            assert_ne!(data, WALL);
            let e = import_ifc(&file("IFC4", &data)).unwrap_err();
            assert!(e.0.contains("which the file does not define"), "{e}");
        }
        // A dangling reference outside products' geometry (a relationship) is not checked here.
        let data = WALL.replace("(#42,#60),#23);", "(#42,#60,#999),#23);");
        assert!(import_ifc(&file("IFC4", &data)).is_ok());
    }

    #[test]
    fn standard_case_subtypes_import_like_their_class() {
        let data = WALL.replace("IFCWALL('G5'", "IFCWALLSTANDARDCASE('G5'").replace("#60=IFCWINDOW('G10',$,'Win',$,$,$,$,$,$,$,$,$,$);", "#60=IFCDOORSTANDARDCASE('G10',$,'Door',$,$,$,$,$,$,$,$,$,$);");
        let im = import_ifc(&file("IFC4", &data)).unwrap();
        assert_eq!(get(&im, 5).kind, "Wall");
        let o = get(&im, 8);
        assert_eq!((o.kind.as_str(), prop(o, "kind")), ("Opening", &Value::Text("door".into())));
        assert!(!im.entities.iter().any(|e| e.id == id(10)), "the door is the Opening's filling");
        let col = "#1=IFCPROJECT('G1',$,'p',$,$,$,$,$,$);\n#2=IFCBUILDINGSTOREY('G2',$,'L0',$,$,$,$,$,$,0.);\n#3=IFCBUILDINGSTOREY('G3',$,'L1',$,$,$,$,$,$,3.);\n#4=IFCRELCONTAINEDINSPATIALSTRUCTURE('G4',$,$,$,(#5,#15),#2);\n#5=IFCCOLUMNSTANDARDCASE('G5',$,'C',$,$,$,#6,$,$);\n#6=IFCPRODUCTDEFINITIONSHAPE($,$,(#7));\n#7=IFCSHAPEREPRESENTATION($,'Body','SweptSolid',(#8));\n#8=IFCEXTRUDEDAREASOLID(#9,$,#10,3.);\n#9=IFCRECTANGLEPROFILEDEF(.AREA.,$,$,0.3,0.4);\n#10=IFCDIRECTION((0.,0.,1.));\n#15=IFCMEMBERSTANDARDCASE('G15',$,'M',$,$,$,#6,$,$);\n";
        let im = import_ifc(&file("IFC4", col)).unwrap();
        assert_eq!(get(&im, 5).kind, "Column");
        let m = get(&im, 15);
        assert_eq!((m.kind.as_str(), prop(m, "classification")), ("Shape", &Value::Text("IfcMemberStandardCase".into())));
    }

    #[test]
    fn an_unfilled_opening_is_a_door_at_the_wall_base_else_a_window() {
        let unfilled = WALL.replace("#64=IFCRELFILLSELEMENT('G11',$,$,$,#62,#60);", "");
        let im = import_ifc(&file("IFC4", &unfilled)).unwrap();
        assert_eq!(prop(get(&im, 8), "kind"), &Value::Text("window".into()));
        assert!(im.warnings.iter().any(|w| w.contains("no IfcDoor / IfcWindow filling")), "{:?}", im.warnings);
        let at_base = unfilled.replace("#51=IFCCARTESIANPOINT((1000.,0.,900.));", "#51=IFCCARTESIANPOINT((1000.,0.,0.));");
        let im = import_ifc(&file("IFC4", &at_base)).unwrap();
        let o = get(&im, 8);
        assert_eq!((prop(o, "kind"), num(o, "sill")), (&Value::Text("door".into()), 0.0));
        // Export fills it with a door, which re-imports as the same kind.
        let text = crate::export::export_ifc4_string(&document(&im), "t.ifc");
        let again = import_ifc(&StepFile::parse_str(&text).unwrap()).unwrap();
        assert_eq!(prop(get(&again, 8), "kind"), &Value::Text("door".into()));
    }

    #[test]
    fn an_opening_not_through_its_wall_makes_the_wall_a_shape_with_the_void_cut() {
        // The window's box reaches 0.1 into a 0.3 wall from its face (a niche), or is a 0.1 deep
        // pocket inside it (a cavity, an inner shell facing inwards): not an Opening either way.
        for (centre, depth) in [("400.,150.", "200."), ("400.,0.", "100.")] {
            let data = WALL
                .replace("#54=IFCCARTESIANPOINT((400.,0.));", &format!("#54=IFCCARTESIANPOINT(({centre}));"))
                .replace("#56=IFCRECTANGLEPROFILEDEF(.AREA.,$,#55,800.,1000.);", &format!("#56=IFCRECTANGLEPROFILEDEF(.AREA.,$,#55,800.,{depth});"));
            let im = import_ifc(&file("IFC4", &data)).unwrap();
            let w = get(&im, 5);
            assert_eq!((w.kind.as_str(), prop(w, "classification")), ("Shape", &Value::Text("IfcWall".into())));
            let shape = Shape::from_entity(&doc_entity(w)).unwrap();
            assert!(shape.is_closed());
            assert!(close(shape.volume(), 4.0 * 2.5 * 0.3 - 0.8 * 1.2 * 0.1), "{centre}: {}", shape.volume());
            assert!(!im.entities.iter().any(|e| e.kind == "Opening" || e.kind == "WallType"));
            let model = bim_model::Model::compile(&document(&im));
            let el = model.element(id(5)).unwrap();
            assert!(el.mesh.is_closed() && close(el.mesh.volume(), shape.volume()), "{}", el.mesh.volume());
        }
    }

    /// The WALL file with the wall's extrusion `#38` replaced by `item` (extra instances in `more`).
    fn wall_body(item: &str, more: &str) -> String {
        WALL.replace("#39=IFCSHAPEREPRESENTATION($,'Body','SweptSolid',(#38));", &format!("#39=IFCSHAPEREPRESENTATION($,'Body','Clipping',({item}));\n{more}"))
    }

    #[test]
    fn clipped_bodies_are_shapes_with_the_half_space_removed() {
        // The 4 × 0.3 × 2.5 wall clipped at z = 2 (wall frame); the opening box (z 0.9..2.1) is
        // cut from what remains.
        let plane = "#91=IFCPLANE(#92);\n#92=IFCAXIS2PLACEMENT3D(#93,#31,$);\n#93=IFCCARTESIANPOINT((0.,0.,2000.));\n";
        let volume = |data: &str| -> f64 {
            let im = import_ifc(&file("IFC4", data)).unwrap();
            let w = get(&im, 5);
            assert_eq!((w.kind.as_str(), prop(w, "classification")), ("Shape", &Value::Text("IfcWall".into())), "{:?}", im.warnings);
            assert!(!im.entities.iter().any(|e| e.id == id(8)));
            let s = Shape::from_entity(&doc_entity(w)).unwrap();
            assert!(s.is_closed());
            s.volume()
        };
        // AgreementFlag false: the normal (+z) points into the half space's material, so the top
        // is removed.
        let below = wall_body("#90", &format!("#90=IFCBOOLEANCLIPPINGRESULT(.DIFFERENCE.,#38,#94);\n#94=IFCHALFSPACESOLID(#91,.F.);\n{plane}"));
        let v = volume(&below);
        assert!(close(v, 4.0 * 0.3 * 2.0 - 0.8 * 1.1 * 0.3), "{v}");
        // AgreementFlag true: the material is below the plane, so the top remains.
        let above = below.replace("IFCHALFSPACESOLID(#91,.F.)", "IFCHALFSPACESOLID(#91,.T.)");
        let v = volume(&above);
        assert!(close(v, 4.0 * 0.3 * 0.5 - 0.8 * 0.1 * 0.3), "{v}");
        // A polygonal bounded half space removes only the part over its boundary (x 0..1).
        let bounded = wall_body(
            "#90",
            &format!("#90=IFCBOOLEANCLIPPINGRESULT(.DIFFERENCE.,#38,#94);\n#94=IFCPOLYGONALBOUNDEDHALFSPACE(#91,.F.,#95,#96);\n#95=IFCAXIS2PLACEMENT3D(#97,$,$);\n#97=IFCCARTESIANPOINT((0.,0.,0.));\n#96=IFCPOLYLINE((#98,#99,#100,#101,#98));\n#98=IFCCARTESIANPOINT((0.,-500.));\n#99=IFCCARTESIANPOINT((1000.,-500.));\n#100=IFCCARTESIANPOINT((1000.,500.));\n#101=IFCCARTESIANPOINT((0.,500.));\n{plane}"),
        );
        let v = volume(&bounded);
        assert!(close(v, 4.0 * 0.3 * 2.5 - 1.0 * 0.3 * 0.5 - 0.8 * 1.2 * 0.3), "{v}");
        // Nested: clipped twice (the second plane cuts x > 3.5 away).
        let twice = wall_body(
            "#102",
            &format!("#90=IFCBOOLEANCLIPPINGRESULT(.DIFFERENCE.,#38,#94);\n#94=IFCHALFSPACESOLID(#91,.F.);\n{plane}#102=IFCBOOLEANCLIPPINGRESULT(.DIFFERENCE.,#90,#103);\n#103=IFCHALFSPACESOLID(#104,.F.);\n#104=IFCPLANE(#105);\n#105=IFCAXIS2PLACEMENT3D(#106,#107,$);\n#106=IFCCARTESIANPOINT((3500.,0.,0.));\n#107=IFCDIRECTION((1.,0.,0.));\n"),
        );
        let v = volume(&twice);
        assert!(close(v, 3.5 * 0.3 * 2.0 - 0.8 * 1.1 * 0.3), "{v}");
        // A half space as the first operand, or a union with one, is reported and skipped.
        let bad = wall_body("#90", &format!("#90=IFCBOOLEANRESULT(.UNION.,#38,#94);\n#94=IFCHALFSPACESOLID(#91,.F.);\n{plane}"));
        let im = import_ifc(&file("IFC4", &bad)).unwrap();
        assert!(!im.entities.iter().any(|e| e.id == id(5)));
        assert!(im.warnings.iter().any(|w| w.contains("unbounded")), "{:?}", im.warnings);
    }

    #[test]
    fn csg_solids_and_blocks_ifc2x3() {
        // A unit block minus a unit block moved by (0.5, 0.5, 0.5); metres.
        let data = "
#1=IFCPROJECT('G1',$,'p',$,$,$,$,$,$);
#2=IFCBUILDINGSTOREY('G2',$,'L0',$,$,$,$,$,.ELEMENT.,0.);
#3=IFCRELCONTAINEDINSPATIALSTRUCTURE('G3',$,$,$,(#4),#2);
#4=IFCBUILDINGELEMENTPROXY('G4',$,'Csg',$,$,$,#9,$,$);
#9=IFCPRODUCTDEFINITIONSHAPE($,$,(#10));
#10=IFCSHAPEREPRESENTATION($,'Body','CSG',(#11));
#11=IFCCSGSOLID(#12);
#12=IFCBOOLEANRESULT(.DIFFERENCE.,#13,#14);
#13=IFCBLOCK(#15,1.,1.,1.);
#14=IFCBLOCK(#16,1.,1.,1.);
#15=IFCAXIS2PLACEMENT3D(#17,$,$);
#16=IFCAXIS2PLACEMENT3D(#18,$,$);
#17=IFCCARTESIANPOINT((0.,0.,0.));
#18=IFCCARTESIANPOINT((0.5,0.5,0.5));
";
        let im = import_ifc(&file("IFC2X3", data)).unwrap();
        let s = Shape::from_entity(&doc_entity(get(&im, 4))).unwrap();
        assert!(s.is_closed());
        assert!(close(s.volume(), 0.875), "{}", s.volume());
        let union = import_ifc(&file("IFC2X3", &data.replace(".DIFFERENCE.", ".UNION."))).unwrap();
        assert!(close(Shape::from_entity(&doc_entity(get(&union, 4))).unwrap().volume(), 1.875));
        let inter = import_ifc(&file("IFC2X3", &data.replace(".DIFFERENCE.", ".INTERSECTION."))).unwrap();
        assert!(close(Shape::from_entity(&doc_entity(get(&inter, 4))).unwrap().volume(), 0.125));
    }

    #[test]
    fn transforms_invert() {
        let x = frame([0.3, -0.2, 1.0], [1.0, 2.0, 0.0], [4.0, -5.0, 6.0]);
        let s = Xf::from_axes([2.0, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 3.0], [1.0, 1.0, 1.0]).then(&x);
        for m in [x, s] {
            let i = m.inverse().unwrap();
            let p = [0.7, -1.3, 2.9];
            let q = i.apply(m.apply(p));
            assert!((0..3).all(|k| (q[k] - p[k]).abs() < 1e-12), "{q:?}");
        }
        assert!(Xf { m: [[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] }.inverse().is_none());
    }

    #[test]
    fn interior_points_of_non_convex_polygons() {
        let c = [[0.0, 0.0], [4.0, 0.0], [4.0, 1.0], [1.0, 1.0], [1.0, 3.0], [4.0, 3.0], [4.0, 4.0], [0.0, 4.0]];
        let p = interior_point(&c).unwrap();
        assert!(inside(&c, p), "{p:?}");
        let arc_pts = arc([1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], 4);
        assert_eq!(arc_pts.len(), 5);
        assert!(arc_pts.iter().all(|q| close(q[0].hypot(q[1]), 1.0) && q[1] >= -1e-12));
    }

    #[test]
    fn composite_curve_trimmed_circle_degrees_and_radians() {
        // 2×1 rectangle capped on the +x edge by a semicircle of radius 0.5 (area = 2 + π/8),
        // extruded by 3.0. Tested with DEGREE (SameSense .F. / reversed trim) and RADIAN units.
        let r = 0.5_f64;
        let expected_vol = (2.0 + 0.5 * std::f64::consts::PI * r * r) * 3.0;
        let cases = [
            (
                "degree",
                "#20=IFCSIUNIT(*,.PLANEANGLEUNIT.,$,.RADIAN.);\n#21=IFCDIMENSIONALEXPONENTS(0,0,0,0,0,0,0);\n#22=IFCMEASUREWITHUNIT(IFCRATIOMEASURE(0.017453292519943295),#20);\n#23=IFCCONVERSIONBASEDUNIT(#21,.PLANEANGLEUNIT.,'DEGREE',#22);",
                "#23",
                "90.",
                "270.",
                ".F.",
                ".F.",
            ),
            (
                "radian",
                "#20=IFCSIUNIT(*,.PLANEANGLEUNIT.,$,.RADIAN.);",
                "#20",
                "4.71238898038469",
                "1.5707963267948966",
                ".T.",
                ".T.",
            ),
        ];
        for (label, angle_defs, angle_ref, t1, t2, sense, same) in cases {
            let data = format!(
                "#1=IFCPROJECT('G1',$,'p',$,$,$,$,$,#10);\n\
                 #10=IFCUNITASSIGNMENT((#11,{angle_ref}));\n\
                 #11=IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.);\n\
                 {angle_defs}\n\
                 #2=IFCBUILDINGSTOREY('G2',$,'L0',$,$,$,$,$,.ELEMENT.,0.);\n\
                 #3=IFCRELCONTAINEDINSPATIALSTRUCTURE('G3',$,$,$,(#4),#2);\n\
                 #4=IFCBEAM('G4',$,'B',$,$,$,#30,$,$);\n\
                 #30=IFCPRODUCTDEFINITIONSHAPE($,$,(#31));\n\
                 #31=IFCSHAPEREPRESENTATION($,'Body','SweptSolid',(#32));\n\
                 #32=IFCEXTRUDEDAREASOLID(#33,$,#34,3.);\n\
                 #33=IFCARBITRARYCLOSEDPROFILEDEF(.AREA.,$,#35);\n\
                 #34=IFCDIRECTION((0.,0.,1.));\n\
                 #35=IFCCOMPOSITECURVE((#41,#42,#43,#44),.F.);\n\
                 #41=IFCCOMPOSITECURVESEGMENT(.CONTINUOUS.,.T.,#51);\n\
                 #42=IFCCOMPOSITECURVESEGMENT(.CONTINUOUS.,{same},#52);\n\
                 #43=IFCCOMPOSITECURVESEGMENT(.CONTINUOUS.,.T.,#53);\n\
                 #44=IFCCOMPOSITECURVESEGMENT(.CONTINUOUS.,.T.,#54);\n\
                 #51=IFCPOLYLINE((#60,#61));\n\
                 #52=IFCTRIMMEDCURVE(#55,(IFCPARAMETERVALUE({t1})),(IFCPARAMETERVALUE({t2})),{sense},.PARAMETER.);\n\
                 #53=IFCPOLYLINE((#62,#63));\n\
                 #54=IFCPOLYLINE((#63,#60));\n\
                 #55=IFCCIRCLE(#56,0.5);\n\
                 #56=IFCAXIS2PLACEMENT2D(#64,$);\n\
                 #60=IFCCARTESIANPOINT((0.,0.));\n\
                 #61=IFCCARTESIANPOINT((2.,0.));\n\
                 #62=IFCCARTESIANPOINT((2.,1.));\n\
                 #63=IFCCARTESIANPOINT((0.,1.));\n\
                 #64=IFCCARTESIANPOINT((2.,0.5));\n"
            );
            let im = import_ifc(&file("IFC4", &data)).unwrap();
            let b = get(&im, 4);
            assert_eq!(b.kind, "Shape", "{label}: {:?}", im.warnings);
            let vol = Shape::from_entity(&doc_entity(b)).unwrap().volume();
            let rel = (vol - expected_vol).abs() / expected_vol;
            assert!(rel < 1e-4, "{label}: vol {vol} vs {expected_vol} (rel {rel:.3e})");
        }
    }

    #[test]
    fn collinear_stitching_triangle_stays_closed() {
        // Unit cube whose top face (z=1) contains a collinear midpoint (0.5, 0, 1) stitched
        // with a zero-area triangle ((0,0,1), (1,0,1), (0.5,0,1)) so the triangle mesh is closed.
        let mut set = FaceSet::default();
        let p = [
            [0.0, 0.0, 0.0], // 0
            [1.0, 0.0, 0.0], // 1
            [1.0, 1.0, 0.0], // 2
            [0.0, 1.0, 0.0], // 3
            [0.0, 0.0, 1.0], // 4
            [1.0, 0.0, 1.0], // 5
            [1.0, 1.0, 1.0], // 6
            [0.0, 1.0, 1.0], // 7
            [0.5, 0.0, 1.0], // 8 (collinear on edge 4-5)
        ];
        let tris = [
            [0, 2, 1], [0, 3, 2], // bottom
            [4, 8, 6], [8, 5, 6], [4, 6, 7], // top (split at 8)
            [4, 5, 8], // zero-area stitching triangle closing edge (4,5) against (4,8)+(8,5)
            [0, 1, 5], [0, 5, 4], // front
            [1, 2, 6], [1, 6, 5], // right
            [2, 3, 7], [2, 7, 6], // back
            [3, 0, 4], [3, 4, 7], // left
        ];
        for [a, b, c] in tris {
            set.add(vec![vec![p[a], p[b], p[c]]]);
        }
        assert_eq!(set.faces.len(), tris.len(), "collinear stitching triangle must be kept");
        let solid = solid_of_set(set).expect("mesh with collinear stitching triangle must remain closed");
        assert!(close(solid.volume(), 1.0), "{}", solid.volume());
    }

    #[test]
    fn full_v2_mep_and_parametric_round_trip() {
        let mut doc = Document::new();
        let n = Value::Num;
        let t = |s: &str| Value::Text(s.into());
        let r = |s: &str| Value::Ref(EntityId::derive(s));
        let nl = |xs: &[f64]| Value::List(xs.iter().map(|&x| Value::Num(x)).collect());
        let rl = |xs: &[&str]| Value::List(xs.iter().map(|&s| Value::Ref(EntityId::derive(s))).collect());
        let ents: Vec<(&str, &str, Vec<(&str, Value)>)> = vec![
            ("site", "Site", vec![("name", t("Test Site")), ("ground_elevation", n(0.0)), ("true_north_angle", n(0.25)), ("display_units", t("mm"))]),
            ("lvl0", "Level", vec![("elevation", n(0.0))]),
            ("lvl1", "Level", vec![("elevation", n(3.0))]),
            ("grid-a", "Grid", vec![("label", t("A")), ("x1", n(0.0)), ("y1", n(-1.0)), ("x2", n(0.0)), ("y2", n(7.0))]),
            ("mat-brick", "Material", vec![("name", t("Brick")), ("density", n(1800.0)), ("conductivity", n(0.77)), ("base_color", t("#b45a3c"))]),
            ("mat-conc", "Material", vec![("name", t("Concrete")), ("density", n(2400.0)), ("E", n(30e9))]),
            ("mat-steel", "Material", vec![("name", t("Steel")), ("density", n(7850.0)), ("E", n(210e9))]),
            ("wt", "WallType", vec![("layer_thickness", nl(&[0.2])), ("layer_material", rl(&["mat-brick"]))]),
            ("w-s", "Wall", vec![("level", r("lvl0")), ("type", r("wt")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(0.0)), ("height", n(3.0))]),
            ("w-e", "Wall", vec![("level", r("lvl0")), ("type", r("wt")), ("x1", n(8.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(6.0)), ("height", n(3.0))]),
            ("w-n", "Wall", vec![("level", r("lvl0")), ("type", r("wt")), ("x1", n(8.0)), ("y1", n(6.0)), ("x2", n(0.0)), ("y2", n(6.0)), ("height", n(3.0))]),
            ("w-w", "Wall", vec![("level", r("lvl0")), ("type", r("wt")), ("x1", n(0.0)), ("y1", n(6.0)), ("x2", n(0.0)), ("y2", n(0.0)), ("height", n(3.0))]),
            ("door-1", "Opening", vec![("host", r("w-s")), ("kind", t("door")), ("offset", n(1.0)), ("sill", n(0.0)), ("width", n(0.9)), ("height", n(2.1)), ("swing", t("left_in"))]),
            ("win-1", "Opening", vec![("host", r("w-s")), ("kind", t("window")), ("offset", n(4.0)), ("sill", n(0.9)), ("width", n(1.5)), ("height", n(1.2))]),
            ("slab-0", "Slab", vec![("level", r("lvl0")), ("boundary", nl(&[0.0, 0.0, 8.0, 0.0, 8.0, 6.0, 0.0, 6.0])), ("thickness", n(0.2)), ("material", r("mat-conc"))]),
            ("slab-open", "SlabOpening", vec![("host", r("slab-0")), ("boundary", nl(&[1.0, 1.0, 2.5, 1.0, 2.5, 2.0, 1.0, 2.0]))]),
            ("roof-1", "Roof", vec![("level", r("lvl1")), ("material", r("mat-brick"))]),
            ("rp-1", "RoofPlane", vec![("roof", r("roof-1")), ("boundary", nl(&[0.0, 0.0, 8.0, 0.0, 8.0, 6.0, 0.0, 6.0])), ("slope", n(0.25)), ("angle", n(1.5)), ("thickness", n(0.2)), ("eave_elevation", n(0.0))]),
            ("stair-1", "Stair", vec![("base", r("lvl0")), ("top", r("lvl1")), ("structure", t("waist_slab")), ("waist_thickness", n(0.18)), ("material", r("mat-conc"))]),
            ("flight-1", "StairFlight", vec![("stair", r("stair-1")), ("x", n(1.5)), ("y", n(1.5)), ("z", n(0.0)), ("angle", n(0.0)), ("width", n(1.0)), ("riser_count", n(8.0)), ("tread", n(0.28))]),
            ("landing-1", "StairLanding", vec![("stair", r("stair-1")), ("boundary", nl(&[3.74, 1.0, 4.74, 1.0, 4.74, 2.0, 3.74, 2.0])), ("elevation", n(1.5)), ("thickness", n(0.18))]),
            ("rail-1", "Railing", vec![("level", r("lvl0")), ("stair", r("stair-1")), ("side", t("right")), ("height", n(1.0)), ("material", r("mat-steel"))]),
            ("col-1", "Column", vec![("x", n(4.0)), ("y", n(3.0)), ("base", r("lvl0")), ("top", r("lvl1")), ("section_b", n(0.25)), ("section_h", n(0.25)), ("material", r("mat-conc"))]),
            ("beam-1", "Beam", vec![("level", r("lvl1")), ("x1", n(0.0)), ("y1", n(3.0)), ("x2", n(8.0)), ("y2", n(3.0)), ("section_b", n(0.2)), ("section_h", n(0.35)), ("material", r("mat-steel"))]),
            ("fdn-pad", "Foundation", vec![("kind", t("pad")), ("host", r("col-1")), ("width", n(1.0)), ("depth", n(0.5)), ("thickness", n(0.3)), ("material", r("mat-conc"))]),
            ("space-1", "Space", vec![("level", r("lvl0")), ("x", n(4.0)), ("y", n(3.0)), ("name", t("Main Hall")), ("use", t("living"))]),
            // Branched MEP water network (tests junction IfcRelNests + IfcRelConnectsPorts) + duct + circuit.
            ("sys-cw", "MepSystem", vec![("name", t("Cold Water")), ("service", t("cold_water")), ("medium", t("water")), ("density", n(998.0)), ("viscosity", n(0.001002))]),
            ("p-src", "Port", vec![("system", r("sys-cw")), ("x", n(0.5)), ("y", n(0.5)), ("z", n(0.5)), ("kind", t("source")), ("pressure", n(300000.0))]),
            ("p-junc", "Port", vec![("system", r("sys-cw")), ("x", n(3.0)), ("y", n(0.5)), ("z", n(0.5)), ("kind", t("junction"))]),
            ("p-snk1", "Port", vec![("system", r("sys-cw")), ("x", n(6.5)), ("y", n(4.5)), ("z", n(0.5)), ("kind", t("sink")), ("flow", n(0.0002))]),
            ("p-snk2", "Port", vec![("system", r("sys-cw")), ("x", n(6.5)), ("y", n(1.5)), ("z", n(0.5)), ("kind", t("sink")), ("flow", n(0.0002))]),
            ("seg-m", "Segment", vec![("from", r("p-src")), ("to", r("p-junc")), ("shape", t("round")), ("diameter", n(0.032)), ("roughness", n(0.000015)), ("service", t("cold_water"))]),
            ("seg-b1", "Segment", vec![("from", r("p-junc")), ("to", r("p-snk1")), ("shape", t("round")), ("diameter", n(0.025)), ("waypoints", nl(&[3.0, 4.5, 0.5])), ("roughness", n(0.000015)), ("minor_k", n(0.5)), ("service", t("cold_water"))]),
            ("seg-b2", "Segment", vec![("from", r("p-junc")), ("to", r("p-snk2")), ("shape", t("round")), ("diameter", n(0.025)), ("waypoints", nl(&[3.0, 1.5, 0.5])), ("roughness", n(0.000015)), ("service", t("cold_water"))]),
            ("sys-air", "MepSystem", vec![("name", t("Supply Air")), ("service", t("supply_air")), ("medium", t("air")), ("density", n(1.2)), ("viscosity", n(0.0000181))]),
            ("p-as", "Port", vec![("system", r("sys-air")), ("x", n(0.5)), ("y", n(2.0)), ("z", n(2.6)), ("kind", t("source")), ("pressure", n(250.0))]),
            ("p-ak", "Port", vec![("system", r("sys-air")), ("x", n(7.0)), ("y", n(2.0)), ("z", n(2.6)), ("kind", t("sink")), ("flow", n(0.15))]),
            ("seg-air", "Segment", vec![("from", r("p-as")), ("to", r("p-ak")), ("shape", t("rect")), ("width", n(0.3)), ("height", n(0.2)), ("roughness", n(0.00015)), ("service", t("supply_air"))]),
            ("pb-1", "Panelboard", vec![("system", r("sys-cw")), ("level", r("lvl0")), ("x", n(0.5)), ("y", n(0.5)), ("z", n(1.5)), ("voltage", n(230.0)), ("max_amps", n(100.0))]),
            ("cir-1", "Circuit", vec![("panel", r("pb-1")), ("voltage", n(230.0)), ("loads", rl(&["p-snk1"])), ("load_watts", nl(&[1500.0])), ("conductor_area", n(2.5e-6)), ("resistivity", n(1.72e-8)), ("length", n(12.0))]),
        ];
        for (name, kind, props) in ents {
            let id = EntityId::derive(name);
            doc.apply(Op::Create { id, kind: kind.into() }).unwrap();
            doc.apply(Op::Set { id, key: "_name".into(), value: t(name) }).unwrap();
            for (k, v) in props {
                doc.apply(Op::Set { id, key: k.into(), value: v }).unwrap();
            }
        }
        let step_str = crate::export::export_ifc4_string(&doc, "t122.ifc");
        let step = StepFile::parse_str(&step_str).unwrap();
        assert_eq!(step.entities_of("IfcDistributionSystem").count(), 3); // 2 MepSystems + 1 IfcDistributionCircuit subtype
        assert_eq!(step.entities_of("IfcDistributionCircuit").count(), 1);
        assert_eq!(step.entities_of("IfcPipeSegment").count(), 3);
        assert_eq!(step.entities_of("IfcDuctSegment").count(), 1);
        assert_eq!(step.entities_of("IfcRelConnectsPorts").count(), 4);
        assert_eq!(step.entities_of("IfcRelNests").count(), 1); // branch seg-b2 nests auxiliary port at p-junc

        let im = import_ifc(&step).unwrap();
        assert!(im.warnings.is_empty(), "{:?}", im.warnings);
        assert!(!im.entities.iter().any(|e| e.kind == "Shape"), "must not degrade parametric entities to Shape");
        for kind in [
            "Site", "Level", "Grid", "Material", "WallType", "Wall", "Opening", "Slab", "SlabOpening",
            "Roof", "RoofPlane", "Stair", "StairFlight", "StairLanding", "Railing",
            "Column", "Beam", "Foundation", "Space", "MepSystem", "Port", "Segment", "Circuit",
        ] {
            assert!(im.entities.iter().any(|e| e.kind == kind), "missing {kind}");
        }
        let door = im.entities.iter().find(|e| e.id == EntityId::derive("door-1")).unwrap();
        assert_eq!(prop(door, "swing"), &Value::Text("left_in".into()));
        let seg_b1 = im.entities.iter().find(|e| e.id == EntityId::derive("seg-b1")).unwrap();
        assert_eq!(prop(seg_b1, "waypoints"), &nl(&[3.0, 4.5, 0.5]));
        assert_eq!(prop(seg_b1, "from"), &Value::Ref(EntityId::derive("p-junc")));
        let seg_b2 = im.entities.iter().find(|e| e.id == EntityId::derive("seg-b2")).unwrap();
        assert_eq!(prop(seg_b2, "from"), &Value::Ref(EntityId::derive("p-junc")));
        let sp = im.entities.iter().find(|e| e.id == EntityId::derive("space-1")).unwrap();
        assert_eq!(prop(sp, "use"), &Value::Text("living".into()));
        let mat_brick = im.entities.iter().find(|e| e.id == EntityId::derive("mat-brick")).unwrap();
        assert!(close(num(mat_brick, "conductivity"), 0.77));

        // Recompiled volumes match original within 1e-6.
        let m0 = bim_model::Model::compile(&doc);
        let m1 = bim_model::Model::compile(&document(&im));
        for w0 in &m0.walls {
            let w1 = m1.walls.iter().find(|w| w.id == w0.id).unwrap();
            assert!((w0.volume - w1.volume).abs() < 1e-6, "wall {:?}: {} vs {}", w0.id, w0.volume, w1.volume);
        }
        let s0 = m0.element(EntityId::derive("slab-0")).unwrap().mesh.volume();
        let s1 = m1.element(EntityId::derive("slab-0")).unwrap().mesh.volume();
        assert!((s0 - s1).abs() < 1e-6, "slab vol: {s0} vs {s1}");
    }
}
