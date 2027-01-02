//! `Site` terrain grading (`GradingPad`) and exact cut/fill earthworks (spec/schema.md).
//!
//! Each [`GradingPad`] references a `Site` entity independently so concurrent edits to distinct
//! pads avoid LWW contention. Pads are applied deterministically in `(name, id)` order via the
//! exact continuous embankment envelope `z = z_orig.clamp(E - d / m, E + d / m)` where `d` is the
//! Euclidean distance from `(x, y)` to the pad polygon (`0` inside) and `m = batter_slope`
//! (default `1.5`, horizontal:vertical).

use std::collections::HashMap;

use bim_doc::{Entity, EntityId, Value};
use bim_geom::{Point2, Point3, Polygon};

use crate::build::{num, num_or, ring, Cx};
use crate::material::{self, MaterialDef, PartRole};
use crate::mesh::Mesh;
use crate::poly2d;
use crate::query::{GradingPadsOfInput, KindList};
use crate::entity_name;

/// Default cut/fill embankment batter slope (horizontal:vertical ratio, spec/schema.md).
pub const DEFAULT_BATTER_SLOPE: f64 = 1.5;

/// Aggregate cut and fill earthworks volumes across all `Site` entities in a compiled [`crate::Model`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SiteEarthworks {
    /// Total excavation (cut) volume in cubic metres (non-negative).
    pub cut_volume_m3: f64,
    /// Total embankment (fill) volume in cubic metres (non-negative).
    pub fill_volume_m3: f64,
}

/// Parsed validated inputs of a `GradingPad` entity.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GradingPadSpec {
    pub id: EntityId,
    pub name: String,
    pub site: EntityId,
    pub elevation: f64,
    pub boundary: Vec<[f64; 2]>,
    pub batter_slope: f64,
    pub bbox: [f64; 4],
}

/// Output of the Stratum 1 [`crate::query::GradedSite`] query: graded terrain surface, earth skirt
/// bounds, triangle acceleration boxes, and exact integrated cut/fill volumes.
#[derive(Debug, Clone, PartialEq)]
pub struct GradedSiteData {
    pub id: EntityId,
    pub top_positions: Vec<Point3>,
    pub top_triangles: Vec<[u32; 3]>,
    pub tri_bboxes: Vec<[f64; 4]>,
    pub bbox: [f64; 4],
    pub z_min: f64,
    pub z_max: f64,
    pub earth_depth: f64,
    pub z_bot: f64,
    pub cut_volume_m3: f64,
    pub fill_volume_m3: f64,
}

impl GradedSiteData {
    /// Samples the graded terrain top surface elevation at `(x, y)` via exact barycentric
    /// interpolation over the top TIN triangles. Returns `None` if `(x, y)` is outside the site.
    pub fn sample_z(&self, x: f64, y: f64) -> Option<f64> {
        if !(x.is_finite() && y.is_finite()) {
            return None;
        }
        if x < self.bbox[0] - 1e-6 || x > self.bbox[2] + 1e-6 || y < self.bbox[1] - 1e-6 || y > self.bbox[3] + 1e-6 {
            return None;
        }
        let mut best: Option<f64> = None;
        for (ti, tr) in self.top_triangles.iter().enumerate() {
            let bb = self.tri_bboxes[ti];
            if x < bb[0] - 1e-9 || x > bb[2] + 1e-9 || y < bb[1] - 1e-9 || y > bb[3] + 1e-9 {
                continue;
            }
            let a = self.top_positions[tr[0] as usize];
            let b = self.top_positions[tr[1] as usize];
            let c = self.top_positions[tr[2] as usize];
            if let Some(z) = barycentric_z(a, b, c, x, y, 1e-7) {
                best = Some(best.map_or(z, |prev| prev.max(z)));
            }
        }
        best
    }

    /// Extrudes the graded top terrain surface into a watertight solid mesh when `earth_depth > 0`,
    /// or returns the single-sided open terrain surface when `earth_depth == 0`.
    pub(crate) fn build_mesh(&self, top_mat: MaterialDef) -> Option<(Mesh, Vec<MaterialDef>)> {
        let positions = self.top_positions.clone();
        let top_tris = self.top_triangles.clone();
        if positions.len() < 3 || top_tris.is_empty() {
            return None;
        }
        if self.earth_depth <= 1e-6 {
            let mut m = Mesh::new(positions, top_tris);
            m.set_single_part(PartRole::Terrain, 0);
            return Some((m, vec![top_mat]));
        }

        // Preserve already-closed input meshes (e.g. round-tripped from IFC without GradingPads).
        {
            let probe = Mesh::new(positions.clone(), top_tris.clone());
            if probe.is_closed() {
                let mut m = probe;
                if m.volume() < 0.0 {
                    for tr in &mut m.triangles {
                        tr.swap(1, 2);
                    }
                }
                let earth_mat = material::site_earth_builtin();
                let n_tris = m.triangles.len();
                let mut is_top = vec![false; n_tris];
                for (ti, tr) in m.triangles.iter().enumerate() {
                    let [a, b, c] = tr.map(|i| m.positions[i as usize]);
                    let nx = (b.y - a.y) * (c.z - a.z) - (b.z - a.z) * (c.y - a.y);
                    let ny = (b.z - a.z) * (c.x - a.x) - (b.x - a.x) * (c.z - a.z);
                    let nz = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
                    let nlen = (nx * nx + ny * ny + nz * nz).sqrt();
                    is_top[ti] = nlen > 1e-4 && (nz / nlen) > 0.25;
                }
                m.assign_parts(|ti| {
                    if is_top[ti] {
                        (PartRole::Terrain, 0)
                    } else {
                        (PartRole::Terrain, 1)
                    }
                });
                return Some((m, vec![top_mat, earth_mat]));
            }
        }

        let mut edge_counts: HashMap<(u32, u32), u32> = HashMap::new();
        for tr in &top_tris {
            for k in 0..3 {
                *edge_counts.entry((tr[k], tr[(k + 1) % 3])).or_insert(0) += 1;
            }
        }
        let mut boundary_edges: Vec<(u32, u32)> = Vec::new();
        for (&(u, v), &cnt) in &edge_counts {
            let rev = edge_counts.get(&(v, u)).copied().unwrap_or(0);
            if cnt == 1 && rev == 0 {
                boundary_edges.push((u, v));
            }
        }
        boundary_edges.sort_unstable();

        if !self.z_bot.is_finite() || boundary_edges.is_empty() {
            let mut m = Mesh::new(positions, top_tris);
            m.set_single_part(PartRole::Terrain, 0);
            return Some((m, vec![top_mat]));
        }

        let nv = positions.len() as u32;
        let mut all_positions = Vec::with_capacity(positions.len() * 2);
        all_positions.extend_from_slice(&positions);
        all_positions.extend(positions.iter().map(|p| Point3::new(p.x, p.y, self.z_bot)));

        let top_tri_count = top_tris.len();
        let mut all_tris = Vec::with_capacity(top_tri_count * 2 + boundary_edges.len() * 2);
        all_tris.extend_from_slice(&top_tris);
        for &(u, v) in &boundary_edges {
            all_tris.push([v, u, u + nv]);
            all_tris.push([v, u + nv, v + nv]);
        }
        for tr in &top_tris {
            all_tris.push([tr[0] + nv, tr[2] + nv, tr[1] + nv]);
        }

        let mut mesh = Mesh::new(all_positions, all_tris);
        if mesh.volume() < 0.0 {
            for tr in &mut mesh.triangles {
                tr.swap(1, 2);
            }
        }
        let earth_mat = material::site_earth_builtin();
        let n_total = mesh.triangles.len() as u32;
        let n_top = top_tri_count as u32;
        mesh.material_ids = Vec::with_capacity(n_total as usize);
        mesh.material_ids.resize(n_top as usize, 0);
        mesh.material_ids.resize(n_total as usize, 1);
        mesh.parts = vec![
            crate::material::PartRange { role: PartRole::Terrain, material_id: 0, tri_start: 0, tri_end: n_top },
            crate::material::PartRange { role: PartRole::Terrain, material_id: 1, tri_start: n_top, tri_end: n_total },
        ];
        Some((mesh, vec![top_mat, earth_mat]))
    }
}

/// Parses and validates a `GradingPad` entity.
pub(crate) fn parse_grading_pad(cx: &Cx, e: &Entity) -> Option<GradingPadSpec> {
    if e.kind != "GradingPad" {
        return None;
    }
    let site = match e.props.get("site") {
        Some(Value::Ref(id)) => *id,
        _ => return None,
    };
    let site_ent = cx.get(site).filter(|s| s.kind == "Site")?;
    let _ = site_ent;
    let elevation = num(cx, e, "elevation")?;
    let boundary = ring(e.props.get("boundary"))?;
    let batter_slope = num_or(cx, e, "batter_slope", DEFAULT_BATTER_SLOPE)?;
    if !(elevation.is_finite() && batter_slope.is_finite() && batter_slope > 0.0) {
        return None;
    }
    let bbox = poly2d::poly_bbox(&boundary);
    Some(GradingPadSpec {
        id: e.id,
        name: entity_name(e),
        site,
        elevation,
        boundary,
        batter_slope,
        bbox,
    })
}

/// Computes the exact elevation on triangle `(a, b, c)` at `(x, y)` using barycentric coordinates.
fn barycentric_z(a: Point3, b: Point3, c: Point3, x: f64, y: f64, tol: f64) -> Option<f64> {
    let v0x = b.x - a.x;
    let v0y = b.y - a.y;
    let v1x = c.x - a.x;
    let v1y = c.y - a.y;
    let denom = v0x * v1y - v1x * v0y;
    if denom.abs() <= 1e-18 {
        return None;
    }
    let vx = x - a.x;
    let vy = y - a.y;
    let u = (vx * v1y - v1x * vy) / denom;
    let v = (v0x * vy - vx * v0y) / denom;
    let w = 1.0 - u - v;
    if u >= -tol && v >= -tol && w >= -tol {
        Some(w * a.z + u * b.z + v * c.z)
    } else {
        None
    }
}

/// Euclidean distance from `(x, y)` to a closed CCW polygon ring (`0.0` inside or on boundary).
fn distance_to_polygon(poly: &[[f64; 2]], x: f64, y: f64) -> f64 {
    let pt = Point2::new(x, y);
    if Polygon::new(poly.iter().map(|&[px, py]| Point2::new(px, py)).collect()).contains(pt) {
        return 0.0;
    }
    let n = poly.len();
    let mut best_d2 = f64::INFINITY;
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 1e-24 {
            (((x - a[0]) * dx + (y - a[1]) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ex = x - (a[0] + t * dx);
        let ey = y - (a[1] + t * dy);
        best_d2 = best_d2.min(ex * ex + ey * ey);
    }
    best_d2.sqrt()
}

/// Evaluates original terrain elevation at `(x, y)` against the ungraded TIN.
struct TinSampler<'a> {
    positions: &'a [Point3],
    triangles: &'a [[u32; 3]],
    tri_bboxes: Vec<[f64; 4]>,
    bbox: [f64; 4],
}

impl<'a> TinSampler<'a> {
    fn new(positions: &'a [Point3], triangles: &'a [[u32; 3]]) -> Self {
        let mut bbox = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for p in positions {
            bbox[0] = bbox[0].min(p.x);
            bbox[1] = bbox[1].min(p.y);
            bbox[2] = bbox[2].max(p.x);
            bbox[3] = bbox[3].max(p.y);
        }
        let tri_bboxes = triangles
            .iter()
            .map(|tr| {
                let [a, b, c] = tr.map(|i| positions[i as usize]);
                [
                    a.x.min(b.x).min(c.x),
                    a.y.min(b.y).min(c.y),
                    a.x.max(b.x).max(c.x),
                    a.y.max(b.y).max(c.y),
                ]
            })
            .collect();
        Self { positions, triangles, tri_bboxes, bbox }
    }

    fn sample(&self, x: f64, y: f64) -> Option<f64> {
        let mut best: Option<f64> = None;
        for (ti, tr) in self.triangles.iter().enumerate() {
            let bb = self.tri_bboxes[ti];
            if x < bb[0] - 1e-9 || x > bb[2] + 1e-9 || y < bb[1] - 1e-9 || y > bb[3] + 1e-9 {
                continue;
            }
            let [a, b, c] = tr.map(|i| self.positions[i as usize]);
            if let Some(z) = barycentric_z(a, b, c, x, y, 1e-7) {
                best = Some(best.map_or(z, |prev| prev.max(z)));
            }
        }
        best
    }
}

/// Checks whether the boundary edges of `(positions, triangles)` form the exact axis-aligned
/// rectangle `bbox` (allowing conformal `(xs, ys)` grid grading).
fn is_axis_aligned_rect_tin(positions: &[Point3], triangles: &[[u32; 3]], bbox: [f64; 4]) -> bool {
    let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
    for tr in triangles {
        for k in 0..3 {
            *edges.entry((tr[k], tr[(k + 1) % 3])).or_insert(0) += 1;
        }
    }
    let mut b_count = 0usize;
    let mut area_xy = 0.0;
    for (&(u, v), &cnt) in &edges {
        if cnt == 1 && edges.get(&(v, u)).copied().unwrap_or(0) == 0 {
            b_count += 1;
            let a = positions[u as usize];
            let b = positions[v as usize];
            let on_horiz = (a.y - b.y).abs() <= 1e-8
                && ((a.y - bbox[1]).abs() <= 1e-6 || (a.y - bbox[3]).abs() <= 1e-6);
            let on_vert = (a.x - b.x).abs() <= 1e-8
                && ((a.x - bbox[0]).abs() <= 1e-6 || (a.x - bbox[2]).abs() <= 1e-6);
            if !on_horiz && !on_vert {
                return false;
            }
        }
    }
    for tr in triangles {
        let [a, b, c] = tr.map(|i| positions[i as usize]);
        area_xy += 0.5 * ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x));
    }
    let rect_area = (bbox[2] - bbox[0]) * (bbox[3] - bbox[1]);
    b_count >= 4 && rect_area > 1e-12 && (area_xy.abs() - rect_area).abs() <= 1e-5 * rect_area.max(1.0)
}

/// Inserts sorted coordinates in `[lo, hi]` with step `target` (never adding points outside `[min, max]`).
fn push_range(out: &mut Vec<f64>, lo: f64, hi: f64, clamp_lo: f64, clamp_hi: f64, target_step: f64) {
    let a = lo.max(clamp_lo);
    let b = hi.min(clamp_hi);
    if b <= a + 1e-7 {
        out.push(a.clamp(clamp_lo, clamp_hi));
        return;
    }
    let n = ((b - a) / target_step).ceil().max(1.0).min(48.0) as usize;
    for k in 0..=n {
        out.push(a + (b - a) * (k as f64 / n as f64));
    }
}

fn dedup_sorted(v: &mut Vec<f64>, tol: f64) {
    v.sort_by(f64::total_cmp);
    let mut out: Vec<f64> = Vec::with_capacity(v.len());
    for x in v.drain(..) {
        if out.last().map_or(true, |&prev| x - prev > tol) {
            out.push(x);
        }
    }
    *v = out;
}

/// Applies all `pads` deterministically to `z0` at `(x, y)`.
fn eval_graded_z(z0: f64, x: f64, y: f64, pads: &[GradingPadSpec]) -> f64 {
    let mut z = z0;
    for pad in pads {
        let d = distance_to_polygon(&pad.boundary, x, y);
        let max_rise = d / pad.batter_slope;
        z = z.clamp(pad.elevation - max_rise, pad.elevation + max_rise);
    }
    z
}

/// Exact cut and fill integration over a single triangle with signed elevation deltas `(d0, d1, d2)`.
/// Splits straddling triangles along the exact zero-crossing line `Δz = 0`.
fn accumulate_cut_fill_tri(p0: Point3, p1: Point3, p2: Point3, d0: f64, d1: f64, d2: f64, cut: &mut f64, fill: &mut f64) {
    let area = 0.5 * ((p1.x - p0.x) * (p2.y - p0.y) - (p1.y - p0.y) * (p2.x - p0.x)).abs();
    if area <= 1e-18 {
        return;
    }
    let pos = (d0 >= 0.0) as u8 + (d1 >= 0.0) as u8 + (d2 >= 0.0) as u8;
    if pos == 3 {
        *fill += area * (d0 + d1 + d2) / 3.0;
        return;
    }
    if pos == 0 {
        *cut += area * (-(d0 + d1 + d2)) / 3.0;
        return;
    }
    // Split along Δz = 0: isolate the single vertex whose sign differs from the other two.
    let verts = [(p0, d0), (p1, d1), (p2, d2)];
    let lone_is_pos = pos == 1;
    let i_lone = verts.iter().position(|&(_, d)| (d >= 0.0) == lone_is_pos).unwrap();
    let (pa, da) = verts[i_lone];
    let (pb, db) = verts[(i_lone + 1) % 3];
    let (pc, dc) = verts[(i_lone + 2) % 3];
    let lerp = |u: Point3, du: f64, v: Point3, dv: f64| -> Point3 {
        let denom = du - dv;
        let t = if denom.abs() > 1e-18 { (du / denom).clamp(0.0, 1.0) } else { 0.5 };
        Point3::new(u.x + t * (v.x - u.x), u.y + t * (v.y - u.y), 0.0)
    };
    let qab = lerp(pa, da, pb, db);
    let qac = lerp(pa, da, pc, dc);
    let tri_area = 0.5 * ((qab.x - pa.x) * (qac.y - pa.y) - (qab.y - pa.y) * (qac.x - pa.x)).abs();
    let quad_area = (area - tri_area).max(0.0);
    let v_lone = tri_area * da.abs() / 3.0;
    // Subdivide remaining quad into two triangles (qab, pb, pc) and (qab, pc, qac) for exact linear integral.
    let a1 = 0.5 * ((pb.x - qab.x) * (pc.y - qab.y) - (pb.y - qab.y) * (pc.x - qab.x)).abs();
    let a2 = (quad_area - a1).max(0.0);
    let v_rest = a1 * (db.abs() + dc.abs()) / 3.0 + a2 * dc.abs() / 3.0;
    if lone_is_pos {
        *fill += v_lone;
        *cut += v_rest;
    } else {
        *cut += v_lone;
        *fill += v_rest;
    }
}

/// Computes the maximum horizontal embankment reach for `pad` over `sampler`.
fn pad_influence_bbox(pad: &GradingPadSpec, sampler: &TinSampler<'_>, z_min: f64, z_max: f64) -> ([f64; 4], f64) {
    let mut max_dz = (pad.elevation - z_min).abs().max((pad.elevation - z_max).abs());
    for &[x, y] in &pad.boundary {
        if let Some(z0) = sampler.sample(x, y) {
            max_dz = max_dz.max((pad.elevation - z0).abs());
        }
    }
    let reach = (max_dz * pad.batter_slope).max(0.1);
    (
        [
            pad.bbox[0] - reach,
            pad.bbox[1] - reach,
            pad.bbox[2] + reach,
            pad.bbox[3] + reach,
        ],
        reach,
    )
}

/// Builds a conformal rectilinear grid over a rectangular TIN refined cleanly around each pad
/// boundary and embankment batter collar.
fn grade_rectangular_tin(
    sampler: &TinSampler<'_>,
    pads: &[GradingPadSpec],
    z_min_orig: f64,
    z_max_orig: f64,
) -> (Vec<Point3>, Vec<[u32; 3]>, f64, f64) {
    let bb = sampler.bbox;
    let mut xs = vec![bb[0], bb[2]];
    let mut ys = vec![bb[1], bb[3]];
    for p in sampler.positions {
        xs.push(p.x);
        ys.push(p.y);
    }

    for pad in pads {
        let (inf, reach) = pad_influence_bbox(pad, sampler, z_min_orig, z_max_orig);
        let collar_step = (reach / 16.0).max(0.05);
        // Exact pad boundary vertices so flat pad edges stay razor-sharp.
        for &[px, py] in &pad.boundary {
            xs.push(px.clamp(bb[0], bb[2]));
            ys.push(py.clamp(bb[1], bb[3]));
        }
        // Refine batter collars outside each edge of the pad bbox.
        push_range(&mut xs, inf[0], pad.bbox[0], bb[0], bb[2], collar_step);
        push_range(&mut xs, pad.bbox[2], inf[2], bb[0], bb[2], collar_step);
        push_range(&mut ys, inf[1], pad.bbox[1], bb[1], bb[3], collar_step);
        push_range(&mut ys, pad.bbox[3], inf[3], bb[1], bb[3], collar_step);
        // Mild refinement across the pad interior to capture angled/sloped daylight lines & rounded corners.
        let inner_step = (reach / 8.0).max(0.25);
        push_range(&mut xs, pad.bbox[0], pad.bbox[2], bb[0], bb[2], inner_step);
        push_range(&mut ys, pad.bbox[1], pad.bbox[3], bb[1], bb[3], inner_step);
    }
    dedup_sorted(&mut xs, 1e-6);
    dedup_sorted(&mut ys, 1e-6);
    // Guard against runaway vertex counts if many overlapping pads span huge sites.
    while xs.len() > 129 {
        let mut next = Vec::with_capacity(xs.len() / 2 + 1);
        for (i, &x) in xs.iter().enumerate() {
            if i == 0 || i + 1 == xs.len() || i % 2 == 0 {
                next.push(x);
            }
        }
        xs = next;
    }
    while ys.len() > 129 {
        let mut next = Vec::with_capacity(ys.len() / 2 + 1);
        for (i, &y) in ys.iter().enumerate() {
            if i == 0 || i + 1 == ys.len() || i % 2 == 0 {
                next.push(y);
            }
        }
        ys = next;
    }

    let nx = xs.len();
    let ny = ys.len();
    let mut positions = Vec::with_capacity(nx * ny);
    let mut deltas = Vec::with_capacity(nx * ny);
    for &y in &ys {
        for &x in &xs {
            let z0 = sampler.sample(x, y).unwrap_or(z_min_orig);
            let zg = eval_graded_z(z0, x, y, pads);
            positions.push(Point3::new(x, y, zg));
            deltas.push(zg - z0);
        }
    }
    let mut triangles = Vec::with_capacity((nx - 1) * (ny - 1) * 2);
    let mut cut = 0.0;
    let mut fill = 0.0;
    for j in 0..(ny - 1) {
        for i in 0..(nx - 1) {
            let i00 = (j * nx + i) as u32;
            let i10 = (j * nx + i + 1) as u32;
            let i11 = ((j + 1) * nx + i + 1) as u32;
            let i01 = ((j + 1) * nx + i) as u32;
            let tris = [[i00, i10, i11], [i00, i11, i01]];
            for tr in tris {
                accumulate_cut_fill_tri(
                    positions[tr[0] as usize],
                    positions[tr[1] as usize],
                    positions[tr[2] as usize],
                    deltas[tr[0] as usize],
                    deltas[tr[1] as usize],
                    deltas[tr[2] as usize],
                    &mut cut,
                    &mut fill,
                );
                triangles.push(tr);
            }
        }
    }
    (positions, triangles, cut, fill)
}

/// Conformal red-green 1-to-4 / bisection subdivision for arbitrary non-rectangular TINs,
/// keeping the outer TIN boundary intact with zero T-junctions.
fn grade_general_tin(
    orig_pos: &[Point3],
    orig_tris: &[[u32; 3]],
    sampler: &TinSampler<'_>,
    pads: &[GradingPadSpec],
    z_min_orig: f64,
    z_max_orig: f64,
) -> (Vec<Point3>, Vec<[u32; 3]>, f64, f64) {
    let mut pts: Vec<[f64; 2]> = orig_pos.iter().map(|p| [p.x, p.y]).collect();
    let mut tris: Vec<[u32; 3]> = orig_tris.to_vec();
    let influences: Vec<([f64; 4], f64)> = pads
        .iter()
        .map(|p| pad_influence_bbox(p, sampler, z_min_orig, z_max_orig))
        .collect();
    let target_len = influences
        .iter()
        .map(|&(_, r)| (r / 8.0).max(0.25))
        .fold(f64::INFINITY, f64::min)
        .max(0.25);

    // Up to 5 conformal refinement passes (splitting any triangle overlapping a pad influence bbox
    // whose longest edge exceeds `target_len`, and bisecting neighbors with split edges).
    for _ in 0..5 {
        if tris.len() > 24_000 {
            break;
        }
        let mut edge_mid: HashMap<(u32, u32), u32> = HashMap::new();
        let edge_key = |a: u32, b: u32| if a < b { (a, b) } else { (b, a) };
        let mut mark_edge = |a: u32, b: u32, pts: &mut Vec<[f64; 2]>| {
            let k = edge_key(a, b);
            edge_mid.entry(k).or_insert_with(|| {
                let id = pts.len() as u32;
                pts.push([0.5 * (pts[a as usize][0] + pts[b as usize][0]), 0.5 * (pts[a as usize][1] + pts[b as usize][1])]);
                id
            });
        };
        let mut any = false;
        for tr in &tris {
            let [a, b, c] = tr.map(|i| pts[i as usize]);
            let tbb = [
                a[0].min(b[0]).min(c[0]),
                a[1].min(b[1]).min(c[1]),
                a[0].max(b[0]).max(c[0]),
                a[1].max(b[1]).max(c[1]),
            ];
            let hits = influences.iter().any(|&(inf, _)| poly2d::bbox_overlaps(tbb, inf, 1e-6));
            if !hits {
                continue;
            }
            let l0 = (b[0] - a[0]).hypot(b[1] - a[1]);
            let l1 = (c[0] - b[0]).hypot(c[1] - b[1]);
            let l2 = (a[0] - c[0]).hypot(a[1] - c[1]);
            if l0.max(l1).max(l2) > target_len {
                mark_edge(tr[0], tr[1], &mut pts);
                mark_edge(tr[1], tr[2], &mut pts);
                mark_edge(tr[2], tr[0], &mut pts);
                any = true;
            }
        }
        if !any {
            break;
        }
        let mut next: Vec<[u32; 3]> = Vec::with_capacity(tris.len() * 2);
        for &tr in &tris {
            let m0 = edge_mid.get(&edge_key(tr[0], tr[1])).copied();
            let m1 = edge_mid.get(&edge_key(tr[1], tr[2])).copied();
            let m2 = edge_mid.get(&edge_key(tr[2], tr[0])).copied();
            match (m0, m1, m2) {
                (None, None, None) => next.push(tr),
                (Some(a), Some(b), Some(c)) => {
                    next.push([tr[0], a, c]);
                    next.push([a, tr[1], b]);
                    next.push([c, b, tr[2]]);
                    next.push([a, b, c]);
                }
                (Some(a), Some(b), None) => {
                    next.push([tr[0], a, tr[2]]);
                    next.push([a, tr[1], b]);
                    next.push([a, b, tr[2]]);
                }
                (None, Some(b), Some(c)) => {
                    next.push([tr[0], tr[1], b]);
                    next.push([tr[0], b, c]);
                    next.push([c, b, tr[2]]);
                }
                (Some(a), None, Some(c)) => {
                    next.push([tr[0], a, c]);
                    next.push([a, tr[1], tr[2]]);
                    next.push([a, tr[2], c]);
                }
                (Some(a), None, None) => {
                    next.push([tr[0], a, tr[2]]);
                    next.push([a, tr[1], tr[2]]);
                }
                (None, Some(b), None) => {
                    next.push([tr[0], tr[1], b]);
                    next.push([tr[0], b, tr[2]]);
                }
                (None, None, Some(c)) => {
                    next.push([tr[0], tr[1], c]);
                    next.push([c, tr[1], tr[2]]);
                }
            }
        }
        tris = next;
    }

    let mut positions = Vec::with_capacity(pts.len());
    let mut deltas = Vec::with_capacity(pts.len());
    for &[x, y] in &pts {
        let z0 = sampler.sample(x, y).unwrap_or(z_min_orig);
        let zg = eval_graded_z(z0, x, y, pads);
        positions.push(Point3::new(x, y, zg));
        deltas.push(zg - z0);
    }
    let mut cut = 0.0;
    let mut fill = 0.0;
    for tr in &tris {
        accumulate_cut_fill_tri(
            positions[tr[0] as usize],
            positions[tr[1] as usize],
            positions[tr[2] as usize],
            deltas[tr[0] as usize],
            deltas[tr[1] as usize],
            deltas[tr[2] as usize],
            &mut cut,
            &mut fill,
        );
    }
    (positions, tris, cut, fill)
}

/// Body of the Stratum 1 [`crate::query::GradedSite`] query.
pub(crate) fn graded_site(cx: &Cx, id: EntityId) -> Option<GradedSiteData> {
    let e = cx.get(id).filter(|e| e.kind == "Site")?;
    let v = crate::build::num_list(e.props.get("terrain_vertices"))?;
    let t = crate::build::num_list(e.props.get("terrain_triangles"))?;
    if v.len() < 9 || v.len() % 3 != 0 || t.is_empty() || t.len() % 3 != 0 {
        return None;
    }
    let n = v.len() / 3;
    let raw_positions: Vec<Point3> = v.chunks(3).map(|c| Point3::new(c[0], c[1], c[2])).collect();
    let mut raw_triangles = Vec::with_capacity(t.len() / 3);
    for c in t.chunks(3) {
        let mut tri = [0u32; 3];
        for k in 0..3 {
            let i = c[k];
            if i.fract() != 0.0 || i < 0.0 || i >= n as f64 {
                return None;
            }
            tri[k] = i as u32;
        }
        if tri[0] != tri[1] && tri[1] != tri[2] && tri[0] != tri[2] {
            raw_triangles.push(tri);
        }
    }
    if raw_triangles.is_empty() {
        return None;
    }

    // Deduplicate bit-identical vertices so boundary edges match cleanly.
    let mut key_to_idx: HashMap<[u64; 3], u32> = HashMap::new();
    let mut orig_pos: Vec<Point3> = Vec::with_capacity(raw_positions.len());
    let mut map_vert = |idx: u32| -> u32 {
        let p = raw_positions[idx as usize];
        let key = [
            if p.x == 0.0 { 0.0f64.to_bits() } else { p.x.to_bits() },
            if p.y == 0.0 { 0.0f64.to_bits() } else { p.y.to_bits() },
            if p.z == 0.0 { 0.0f64.to_bits() } else { p.z.to_bits() },
        ];
        *key_to_idx.entry(key).or_insert_with(|| {
            let vid = orig_pos.len() as u32;
            orig_pos.push(p);
            vid
        })
    };
    let mut orig_tris: Vec<[u32; 3]> = Vec::with_capacity(raw_triangles.len());
    for tr in raw_triangles {
        let tri = [map_vert(tr[0]), map_vert(tr[1]), map_vert(tr[2])];
        if tri[0] != tri[1] && tri[1] != tri[2] && tri[0] != tri[2] {
            orig_tris.push(tri);
        }
    }
    if orig_tris.is_empty() {
        return None;
    }

    let earth_depth = num_or(cx, &e, "earth_depth", 1.5).unwrap_or(1.5).max(0.0);

    // Ensure upward (+z) winding across the top terrain surface (unless input is already a closed solid).
    let already_closed = earth_depth > 1e-6 && Mesh::new(orig_pos.clone(), orig_tris.clone()).is_closed();
    if !already_closed {
        let signed_xy_area: f64 = orig_tris
            .iter()
            .map(|tr| {
                let [a, b, c] = tr.map(|i| orig_pos[i as usize]);
                (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
            })
            .sum();
        if signed_xy_area < 0.0 {
            for tr in &mut orig_tris {
                tr.swap(1, 2);
            }
        }
    }

    // Collect valid GradingPads referencing this Site in deterministic (name, id) order.
    let mut pads: Vec<GradingPadSpec> = cx
        .db
        .input::<GradingPadsOfInput>(&id)
        .map(|ids| {
            ids.iter()
                .filter_map(|pid| cx.get(*pid))
                .filter_map(|pe| parse_grading_pad(cx, &pe))
                .collect()
        })
        .unwrap_or_default();
    pads.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));

    let (top_positions, top_triangles, cut_volume_m3, fill_volume_m3) = if pads.is_empty() || already_closed {
        (orig_pos, orig_tris, 0.0, 0.0)
    } else {
        let sampler = TinSampler::new(&orig_pos, &orig_tris);
        let z_min_orig = orig_pos.iter().map(|p| p.z).fold(f64::INFINITY, f64::min);
        let z_max_orig = orig_pos.iter().map(|p| p.z).fold(f64::NEG_INFINITY, f64::max);
        if is_axis_aligned_rect_tin(&orig_pos, &orig_tris, sampler.bbox) {
            grade_rectangular_tin(&sampler, &pads, z_min_orig, z_max_orig)
        } else {
            grade_general_tin(&orig_pos, &orig_tris, &sampler, &pads, z_min_orig, z_max_orig)
        }
    };

    let mut bbox = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut z_min = f64::INFINITY;
    let mut z_max = f64::NEG_INFINITY;
    for p in &top_positions {
        bbox[0] = bbox[0].min(p.x);
        bbox[1] = bbox[1].min(p.y);
        bbox[2] = bbox[2].max(p.x);
        bbox[3] = bbox[3].max(p.y);
        z_min = z_min.min(p.z);
        z_max = z_max.max(p.z);
    }
    let tri_bboxes: Vec<[f64; 4]> = top_triangles
        .iter()
        .map(|tr| {
            let [a, b, c] = tr.map(|i| top_positions[i as usize]);
            [
                a.x.min(b.x).min(c.x),
                a.y.min(b.y).min(c.y),
                a.x.max(b.x).max(c.x),
                a.y.max(b.y).max(c.y),
            ]
        })
        .collect();
    let z_bot = if earth_depth > 1e-6 { z_min - earth_depth } else { z_min };
    Some(GradedSiteData {
        id,
        top_positions,
        top_triangles,
        tri_bboxes,
        bbox,
        z_min,
        z_max,
        earth_depth,
        z_bot,
        cut_volume_m3,
        fill_volume_m3,
    })
}

/// Compiles the `Site` terrain element mesh + material palette from [`crate::query::GradedSite`].
pub(crate) fn site_mesh(cx: &Cx, e: &Entity) -> Option<(Mesh, Vec<MaterialDef>)> {
    let gs = cx.db.get::<crate::query::GradedSite>(&e.id);
    let data = gs.as_ref().as_ref()?;
    let top_mat = material::resolve(cx, e, "material", &[], PartRole::Terrain);
    data.build_mesh(top_mat)
}

/// Samples the highest graded terrain surface elevation at `(x, y)` across all `Site` entities
/// (Stratum 1 read — safe from Stratum 3 builders such as `Foundation.stepped` and `Roof` downpipes).
pub(crate) fn sample_any_site_z(cx: &Cx, x: f64, y: f64) -> Option<f64> {
    let mut best: Option<f64> = None;
    for (_, sid) in cx.db.get::<KindList>(&"Site".to_string()).iter() {
        let gs = cx.db.get::<crate::query::GradedSite>(sid);
        if let Some(data) = gs.as_ref() {
            if let Some(z) = data.sample_z(x, y) {
                best = Some(best.map_or(z, |prev| prev.max(z)));
            }
        }
    }
    best
}
