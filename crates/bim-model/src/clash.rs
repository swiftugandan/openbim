//! Clash detection between the elements of a compiled [`Model`] (`bim clash`, spec/cli.md).
//!
//! Every element with a solid takes part (walls, slabs, columns, beams, curtain walls, stairs,
//! ramps, MEP segments, direct-modelling shapes, …), each pair once. Two kinds of clash:
//!
//! * **hard**: the solids share volume. The volume of `A ∩ B` is computed exactly
//!   ([`intersection_volume`]: no tessellation, no tolerance beyond rounding) and is a clash when it
//!   exceeds [`HARD_MIN_VOLUME`] (1 mm³). Solids that merely touch, or an element that lies
//!   wholly inside another (which is then a clash of its whole volume), are told apart exactly.
//!   Only closed meshes have a volume: an open-surface Shape is never in a hard clash.
//! * **soft**: a pair that is not hard and whose surfaces are closer than the `clearance`
//!   ([`mesh_distance`], exact Euclidean distance, strictly less than the clearance). Touching
//!   solids are at distance 0 and so are soft for any clearance above 0. With no clearance (the
//!   default, [`DEFAULT_CLEARANCE`] = 0) there are no soft clashes.
//!
//! Declarative exclusions live in Stratum 2 [`crate::HostInterfaceGraph`] (`model.host_interface_graph`):
//! `Opening`–host `Wall`, penetrating `Chimney`/`Stair`/`Ramp`/vertical MEP riser pairs, flush
//! `Chimney`–`Wall` contacts, joined `Wall`s (L/T/cross), priority-trimmed `Wall`–`Slab` interfaces,
//! embedded `Foundation`/below-grade `Wall`–`Site` earth contacts, and shared-`Port` MEP `Segment`
//! pairs. Zero hardcoded kind-pair exclusion lists exist here; genuine foreign collisions (e.g. a
//! pipe hitting window glass, door frame, or unjoined structural beam/slab) are reported normally.
//!
//! **Using the BVH.** The element boxes go in an R*-tree; a pair is looked at when the boxes are
//! within the clearance of each other. Each element has a [`bim_spatial::Bvh`] over its triangles'
//! boxes (grown by half the clearance), and two of them overlap in the triangle pairs that can be
//! closer than the clearance: those are the only pairs whose distance is computed, and when none
//! exists (and neither element could lie inside the other) the pair has no volume in common.
//!
//! The result lists each pair once, named by the elements' `_name`s with `a` before `b`, both
//! lists sorted by `(a, b)`, and counts the hard clashes by unordered pair of element kinds.

mod distance;
mod volume;

use std::cell::OnceCell;
use std::collections::BTreeMap;

use bim_doc::Document;
use bim_spatial::{Aabb as Box3, Bvh, RStarTree};

use crate::{Mesh, Model};

pub use distance::mesh_distance;
pub use volume::{intersection_volume, is_convex};

/// The clearance used when none is given: none, so no soft clashes (spec/cli.md gives no default).
pub const DEFAULT_CLEARANCE: f64 = 0.0;

/// Solids sharing at most this volume (m³, 1 mm³) are not in a hard clash.
pub const HARD_MIN_VOLUME: f64 = 1e-9;

/// Two solids that share volume.
#[derive(Debug, Clone, PartialEq)]
pub struct HardClash {
    /// The element whose name sorts first.
    pub a: String,
    /// The other element.
    pub b: String,
    /// The volume they have in common (m³).
    pub volume: f64,
    /// Dominant overlapping part role name on `a` (e.g. `wall_layer_0`, `glazing`, `solid`).
    pub part_a: Option<String>,
    /// Dominant overlapping part role name on `b`.
    pub part_b: Option<String>,
    /// Representative centroid `[x, y, z]` (m) of the overlapping region.
    pub centroid: Option<[f64; 3]>,
    /// Axis-aligned bounding box `(min, max)` (m) enclosing the overlapping region.
    pub overlap_bbox: Option<([f64; 3], [f64; 3])>,
}

/// Two solids that do not overlap but are closer than the clearance.
#[derive(Debug, Clone, PartialEq)]
pub struct SoftClash {
    /// The element whose name sorts first.
    pub a: String,
    /// The other element.
    pub b: String,
    /// The distance between their surfaces (m).
    pub distance: f64,
}

/// The clashes of a model.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClashReport {
    /// Hard clashes, sorted by `(a, b)`.
    pub hard: Vec<HardClash>,
    /// Soft clashes, sorted by `(a, b)`.
    pub soft: Vec<SoftClash>,
    /// Hard clashes counted by unordered pair of element kinds: `matrix[k1][k2]` with `k1 ≤ k2`;
    /// only non-zero counts are present.
    pub matrix: BTreeMap<String, BTreeMap<String, u64>>,
}

/// An element's mesh with what the pair tests need.
struct Prepared<'a> {
    mesh: &'a Mesh,
    bounds: Box3,
    closed: bool,
    tris: Vec<distance::Tri>,
    bvh: Bvh,
}

impl<'a> Prepared<'a> {
    fn new(mesh: &'a Mesh, bounds: Box3, margin: f64) -> Prepared<'a> {
        let tris = distance::triangles(mesh);
        let bvh = distance::grown_bvh(&tris, margin);
        Prepared { mesh, bounds, closed: mesh.is_closed(), tris, bvh }
    }

    /// Whether some vertex lies in `b` (closed).
    fn has_vertex_in(&self, b: &Box3) -> bool {
        self.mesh.positions.iter().any(|p| b.intersects(&Box3::from_point([p.x, p.y, p.z])))
    }
}

/// The box of a mesh with triangles and finite coordinates.
fn mesh_box(mesh: &Mesh) -> Option<Box3> {
    if mesh.triangles.is_empty() {
        return None;
    }
    let (lo, hi) = mesh.bounds()?;
    let b = Box3::new([lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z]);
    (b.min.iter().chain(&b.max).all(|x| x.is_finite())).then_some(b)
}

/// The volume shared by the elements `a` and `b`, 0 unless both are closed and could overlap.
/// `pairs` are the candidate triangle pairs of their hierarchies.
fn shared_volume(a: &Prepared, b: &Prepared, pairs: &[(usize, usize)]) -> f64 {
    if !a.closed || !b.closed || a.bounds.overlap_volume(&b.bounds) <= 0.0 {
        return 0.0;
    }
    // Without any pair of surfaces within reach, solids overlap only if one is inside the other,
    // and then some vertex of it is in the other's box (a part of a multi-part solid included).
    if pairs.is_empty() && !a.has_vertex_in(&b.bounds) && !b.has_vertex_in(&a.bounds) {
        return 0.0;
    }
    intersection_volume(a.mesh, b.mesh)
}

/// Maps a triangle index to its [`crate::PartRole::name`] using `mesh.parts`.
fn part_for_triangle(mesh: &Mesh, tri_idx: usize) -> Option<String> {
    let t = tri_idx as u32;
    mesh.parts
        .iter()
        .find(|p| t >= p.tri_start && t < p.tri_end)
        .map(|p| p.role.name())
}

/// Picks the dominant overlapping part role on one element from candidate triangle pairs.
fn dominant_part(mesh: &Mesh, pairs: &[(usize, usize)], is_first: bool) -> Option<String> {
    if mesh.parts.is_empty() {
        return None;
    }
    if mesh.parts.len() == 1 {
        return Some(mesh.parts[0].role.name());
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for &(ti, tj) in pairs {
        let idx = if is_first { ti } else { tj };
        if let Some(name) = part_for_triangle(mesh, idx) {
            *counts.entry(name).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(name, _)| name)
        .or_else(|| Some(mesh.parts[0].role.name()))
}

/// Computes the overlap AABB and centroid between two prepared elements, using overlapping
/// triangle bounds when available and clamped to `pa.bounds ∩ pb.bounds`.
fn localize_overlap(
    pa: &Prepared,
    pb: &Prepared,
    pairs: &[(usize, usize)],
) -> (Option<[f64; 3]>, Option<([f64; 3], [f64; 3])>) {
    let box_lo = [
        pa.bounds.min[0].max(pb.bounds.min[0]),
        pa.bounds.min[1].max(pb.bounds.min[1]),
        pa.bounds.min[2].max(pb.bounds.min[2]),
    ];
    let box_hi = [
        pa.bounds.max[0].min(pb.bounds.max[0]),
        pa.bounds.max[1].min(pb.bounds.max[1]),
        pa.bounds.max[2].min(pb.bounds.max[2]),
    ];
    if (0..3).any(|k| !box_lo[k].is_finite() || !box_hi[k].is_finite() || box_hi[k] < box_lo[k]) {
        return (None, None);
    }

    let mut t_lo = [f64::INFINITY; 3];
    let mut t_hi = [f64::NEG_INFINITY; 3];
    let mut sum = [0.0; 3];
    let mut n = 0usize;
    let expand = |p: [f64; 3], lo: &mut [f64; 3], hi: &mut [f64; 3], sum: &mut [f64; 3], n: &mut usize| {
        if (0..3).all(|k| p[k] >= box_lo[k] - 1e-6 && p[k] <= box_hi[k] + 1e-6) {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
                sum[k] += p[k];
            }
            *n += 1;
        }
    };
    for &(ti, tj) in pairs {
        if let Some(t) = pa.tris.get(ti) {
            for &p in t {
                expand(p, &mut t_lo, &mut t_hi, &mut sum, &mut n);
            }
        }
        if let Some(t) = pb.tris.get(tj) {
            for &p in t {
                expand(p, &mut t_lo, &mut t_hi, &mut sum, &mut n);
            }
        }
    }

    let (lo, hi, centroid) = if n > 0 {
        let clo = [t_lo[0].max(box_lo[0]), t_lo[1].max(box_lo[1]), t_lo[2].max(box_lo[2])];
        let chi = [t_hi[0].min(box_hi[0]), t_hi[1].min(box_hi[1]), t_hi[2].min(box_hi[2])];
        let c = [sum[0] / n as f64, sum[1] / n as f64, sum[2] / n as f64];
        if (0..3).all(|k| chi[k] >= clo[k]) {
            (clo, chi, c)
        } else {
            (
                box_lo,
                box_hi,
                [
                    0.5 * (box_lo[0] + box_hi[0]),
                    0.5 * (box_lo[1] + box_hi[1]),
                    0.5 * (box_lo[2] + box_hi[2]),
                ],
            )
        }
    } else {
        (
            box_lo,
            box_hi,
            [
                0.5 * (box_lo[0] + box_hi[0]),
                0.5 * (box_lo[1] + box_hi[1]),
                0.5 * (box_lo[2] + box_hi[2]),
            ],
        )
    };
    (Some(centroid), Some((lo, hi)))
}

/// The hard and soft clashes of the elements of `model` (compiled from `doc`) at `clearance` metres
/// (see the module docs); a clearance that is not a positive number means none.
/// Exclusions are read solely from `model.host_interface_graph` (Stratum 2).
pub fn clash(_doc: &Document, model: &Model, clearance: f64) -> ClashReport {
    let clearance = if clearance.is_finite() && clearance > 0.0 { clearance } else { 0.0 };
    let elements = &model.elements;
    let graph = &model.host_interface_graph;
    let bounds: Vec<Option<Box3>> = elements.iter().map(|e| mesh_box(&e.mesh)).collect();
    let tree = RStarTree::bulk_load(bounds.iter().enumerate().filter_map(|(i, b)| b.map(|b| (b, i))).collect());
    let prepared: Vec<OnceCell<Prepared>> = elements.iter().map(|_| OnceCell::new()).collect();
    let prepare = |i: usize| {
        prepared[i].get_or_init(|| Prepared::new(&elements[i].mesh, bounds[i].expect("boxed"), clearance / 2.0))
    };

    let mut report = ClashReport::default();
    for (i, bi) in bounds.iter().enumerate() {
        let Some(bi) = bi else { continue };
        let reach = Box3::new(bi.min.map(|x| x - clearance), bi.max.map(|x| x + clearance));
        let mut others: Vec<usize> = tree.query_intersects(&reach).into_iter().copied().filter(|&j| j > i).collect();
        others.sort_unstable();
        for j in others {
            let (ea, eb) = (&elements[i], &elements[j]);
            if graph.excludes(ea.id, eb.id) {
                continue;
            }
            let (pa, pb) = (prepare(i), prepare(j));
            let pairs = pa.bvh.overlaps(&pb.bvh);
            let swapped = ea.name > eb.name;
            let (first, second) = if !swapped { (ea, eb) } else { (eb, ea) };
            let volume = shared_volume(pa, pb, &pairs);
            if volume > HARD_MIN_VOLUME {
                let part_i = dominant_part(pa.mesh, &pairs, true);
                let part_j = dominant_part(pb.mesh, &pairs, false);
                let (part_a, part_b) = if !swapped { (part_i, part_j) } else { (part_j, part_i) };
                let (centroid, overlap_bbox) = localize_overlap(pa, pb, &pairs);
                report.hard.push(HardClash {
                    a: first.name.clone(),
                    b: second.name.clone(),
                    volume,
                    part_a,
                    part_b,
                    centroid,
                    overlap_bbox,
                });
                let (k1, k2) = if first.kind <= second.kind { (&first.kind, &second.kind) } else { (&second.kind, &first.kind) };
                *report.matrix.entry(k1.clone()).or_default().entry(k2.clone()).or_default() += 1;
            } else if clearance > 0.0 {
                let distance = distance::min_distance(&pa.tris, &pb.tris, &pairs);
                if distance < clearance {
                    report.soft.push(SoftClash { a: first.name.clone(), b: second.name.clone(), distance });
                }
            }
        }
    }
    report.hard.sort_by(|x, y| x.a.cmp(&y.a).then_with(|| x.b.cmp(&y.b)));
    report.soft.sort_by(|x, y| x.a.cmp(&y.a).then_with(|| x.b.cmp(&y.b)));
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::{EntityId, Op, Value};

    fn apply_ops(doc: &mut Document, ops: impl IntoIterator<Item = Op>) {
        for op in ops {
            doc.apply(op).unwrap();
        }
    }

    #[test]
    fn hard_clash_reports_part_roles_and_overlap_centroid() {
        let mut doc = Document::new();
        let l0 = EntityId::derive("L0");
        let l1 = EntityId::derive("L1");
        let c1 = EntityId::derive("C1");
        let c2 = EntityId::derive("C2");
        apply_ops(
            &mut doc,
            [
                Op::Create { id: l0, kind: "Level".into() },
                Op::Set { id: l0, key: "elevation".into(), value: Value::Num(0.0) },
                Op::Create { id: l1, kind: "Level".into() },
                Op::Set { id: l1, key: "elevation".into(), value: Value::Num(3.0) },
                Op::Create { id: c1, kind: "Column".into() },
                Op::Set { id: c1, key: "x".into(), value: Value::Num(0.0) },
                Op::Set { id: c1, key: "y".into(), value: Value::Num(0.0) },
                Op::Set { id: c1, key: "section_b".into(), value: Value::Num(0.6) },
                Op::Set { id: c1, key: "section_h".into(), value: Value::Num(0.6) },
                Op::Set { id: c1, key: "base".into(), value: Value::Ref(l0) },
                Op::Set { id: c1, key: "top".into(), value: Value::Ref(l1) },
                Op::Create { id: c2, kind: "Column".into() },
                Op::Set { id: c2, key: "x".into(), value: Value::Num(0.2) },
                Op::Set { id: c2, key: "y".into(), value: Value::Num(0.0) },
                Op::Set { id: c2, key: "section_b".into(), value: Value::Num(0.6) },
                Op::Set { id: c2, key: "section_h".into(), value: Value::Num(0.6) },
                Op::Set { id: c2, key: "base".into(), value: Value::Ref(l0) },
                Op::Set { id: c2, key: "top".into(), value: Value::Ref(l1) },
            ],
        );
        let model = Model::compile(&doc);
        let report = clash(&doc, &model, DEFAULT_CLEARANCE);
        assert_eq!(report.hard.len(), 1);
        let h = &report.hard[0];
        assert!(h.part_a.is_some() && h.part_b.is_some(), "missing parts: {h:?}");
        let [cx, cy, cz] = h.centroid.expect("missing centroid");
        assert!((cx - 0.1).abs() < 0.05 && cy.abs() < 0.05 && (cz - 1.5).abs() < 0.05, "bad centroid: {h:?}");
        let (lo, hi) = h.overlap_bbox.expect("missing overlap_bbox");
        assert!((0..3).all(|k| hi[k] > lo[k]), "degenerate bbox: {h:?}");
    }

    #[test]
    fn joined_strip_foundations_are_excluded_but_unjoined_crossing_foundations_clash() {
        let mut doc = Document::new();
        let l0 = EntityId::derive("L0");
        let m = EntityId::derive("M1");
        let wt = EntityId::derive("WT1");
        let w1 = EntityId::derive("W1");
        let w2 = EntityId::derive("W2");
        let w3 = EntityId::derive("W3");
        let f1 = EntityId::derive("F1");
        let f2 = EntityId::derive("F2");
        let f3 = EntityId::derive("F3");
        apply_ops(
            &mut doc,
            [
                Op::Create { id: l0, kind: "Level".into() },
                Op::Set { id: l0, key: "elevation".into(), value: Value::Num(0.0) },
                Op::Create { id: m, kind: "Material".into() },
                Op::Set { id: m, key: "name".into(), value: Value::Text("conc".into()) },
                Op::Create { id: wt, kind: "WallType".into() },
                Op::Set { id: wt, key: "layer_thickness".into(), value: Value::List(vec![Value::Num(0.2)]) },
                Op::Set { id: wt, key: "layer_material".into(), value: Value::List(vec![Value::Ref(m)]) },
                Op::Set { id: wt, key: "layer_role".into(), value: Value::List(vec![Value::Text("core".into())]) },
                // L-corner joined walls W1 & W2 + T-junction W3 hitting W1 interior.
                Op::Create { id: w1, kind: "Wall".into() },
                Op::Set { id: w1, key: "_name".into(), value: Value::Text("W1".into()) },
                Op::Set { id: w1, key: "x1".into(), value: Value::Num(0.0) },
                Op::Set { id: w1, key: "y1".into(), value: Value::Num(0.0) },
                Op::Set { id: w1, key: "x2".into(), value: Value::Num(6.0) },
                Op::Set { id: w1, key: "y2".into(), value: Value::Num(0.0) },
                Op::Set { id: w1, key: "height".into(), value: Value::Num(3.0) },
                Op::Set { id: w1, key: "level".into(), value: Value::Ref(l0) },
                Op::Set { id: w1, key: "type".into(), value: Value::Ref(wt) },
                Op::Create { id: w2, kind: "Wall".into() },
                Op::Set { id: w2, key: "_name".into(), value: Value::Text("W2".into()) },
                Op::Set { id: w2, key: "x1".into(), value: Value::Num(6.0) },
                Op::Set { id: w2, key: "y1".into(), value: Value::Num(0.0) },
                Op::Set { id: w2, key: "x2".into(), value: Value::Num(6.0) },
                Op::Set { id: w2, key: "y2".into(), value: Value::Num(4.0) },
                Op::Set { id: w2, key: "height".into(), value: Value::Num(3.0) },
                Op::Set { id: w2, key: "level".into(), value: Value::Ref(l0) },
                Op::Set { id: w2, key: "type".into(), value: Value::Ref(wt) },
                Op::Create { id: w3, kind: "Wall".into() },
                Op::Set { id: w3, key: "_name".into(), value: Value::Text("W3".into()) },
                Op::Set { id: w3, key: "x1".into(), value: Value::Num(3.0) },
                Op::Set { id: w3, key: "y1".into(), value: Value::Num(0.0) },
                Op::Set { id: w3, key: "x2".into(), value: Value::Num(3.0) },
                Op::Set { id: w3, key: "y2".into(), value: Value::Num(4.0) },
                Op::Set { id: w3, key: "height".into(), value: Value::Num(3.0) },
                Op::Set { id: w3, key: "level".into(), value: Value::Ref(l0) },
                Op::Set { id: w3, key: "type".into(), value: Value::Ref(wt) },
                Op::Create { id: f1, kind: "Foundation".into() },
                Op::Set { id: f1, key: "_name".into(), value: Value::Text("F1".into()) },
                Op::Set { id: f1, key: "kind".into(), value: Value::Text("strip".into()) },
                Op::Set { id: f1, key: "host".into(), value: Value::Ref(w1) },
                Op::Set { id: f1, key: "width".into(), value: Value::Num(0.8) },
                Op::Set { id: f1, key: "thickness".into(), value: Value::Num(0.3) },
                Op::Set { id: f1, key: "depth".into(), value: Value::Num(0.6) },
                Op::Create { id: f2, kind: "Foundation".into() },
                Op::Set { id: f2, key: "_name".into(), value: Value::Text("F2".into()) },
                Op::Set { id: f2, key: "kind".into(), value: Value::Text("strip".into()) },
                Op::Set { id: f2, key: "host".into(), value: Value::Ref(w2) },
                Op::Set { id: f2, key: "width".into(), value: Value::Num(0.8) },
                Op::Set { id: f2, key: "thickness".into(), value: Value::Num(0.3) },
                Op::Set { id: f2, key: "depth".into(), value: Value::Num(0.6) },
                Op::Create { id: f3, kind: "Foundation".into() },
                Op::Set { id: f3, key: "_name".into(), value: Value::Text("F3".into()) },
                Op::Set { id: f3, key: "kind".into(), value: Value::Text("strip".into()) },
                Op::Set { id: f3, key: "host".into(), value: Value::Ref(w3) },
                Op::Set { id: f3, key: "width".into(), value: Value::Num(0.8) },
                Op::Set { id: f3, key: "thickness".into(), value: Value::Num(0.3) },
                Op::Set { id: f3, key: "depth".into(), value: Value::Num(0.6) },
            ],
        );
        let model = Model::compile(&doc);
        let report = clash(&doc, &model, DEFAULT_CLEARANCE);
        assert!(report.hard.is_empty(), "joined strip foundations should not clash: {:?}", report.hard);

        // Add an unjoined wall W4 running just past W2 without sharing an endpoint/T-join,
        // whose wide strip foundation overlaps F2.
        let w4 = EntityId::derive("W4");
        let f4 = EntityId::derive("F4");
        apply_ops(
            &mut doc,
            [
                Op::Create { id: w4, kind: "Wall".into() },
                Op::Set { id: w4, key: "_name".into(), value: Value::Text("W4".into()) },
                Op::Set { id: w4, key: "x1".into(), value: Value::Num(6.5) },
                Op::Set { id: w4, key: "y1".into(), value: Value::Num(0.5) },
                Op::Set { id: w4, key: "x2".into(), value: Value::Num(6.5) },
                Op::Set { id: w4, key: "y2".into(), value: Value::Num(3.5) },
                Op::Set { id: w4, key: "height".into(), value: Value::Num(3.0) },
                Op::Set { id: w4, key: "level".into(), value: Value::Ref(l0) },
                Op::Set { id: w4, key: "type".into(), value: Value::Ref(wt) },
                Op::Create { id: f4, kind: "Foundation".into() },
                Op::Set { id: f4, key: "_name".into(), value: Value::Text("F4".into()) },
                Op::Set { id: f4, key: "kind".into(), value: Value::Text("strip".into()) },
                Op::Set { id: f4, key: "host".into(), value: Value::Ref(w4) },
                Op::Set { id: f4, key: "width".into(), value: Value::Num(0.8) },
                Op::Set { id: f4, key: "thickness".into(), value: Value::Num(0.3) },
                Op::Set { id: f4, key: "depth".into(), value: Value::Num(0.6) },
            ],
        );
        let model2 = Model::compile(&doc);
        let report2 = clash(&doc, &model2, DEFAULT_CLEARANCE);
        assert!(
            report2.hard.iter().any(|c| c.a == "F2" && c.b == "F4"),
            "unrelated overlapping foundations must still clash: {:?}",
            report2.hard
        );
    }
}
