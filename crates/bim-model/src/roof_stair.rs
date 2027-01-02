//! Roofs, mitred `RoofPlane` assemblies, `RoofOpening` voids, `Chimney` stacks, multi-flight
//! `Stair`s (`StairFlight` + `StairLanding`), and parametric `Railing`s
//! (spec/schema.md, "Stairs & Railings", "Roofs, RoofPlanes & RoofOpenings", "Chimneys").

use std::rc::Rc;

use bim_doc::{Entity, EntityId, Value};
use bim_geom::{Point2, Point3, Polygon};

use crate::arch::Frame;
use crate::build::{elevation, num, num_list, num_or, prop, ring, target, Built, Cx, Quantities, WallIn};
use crate::material::{self, MaterialDef, PartRole};
use crate::mesh::{self, box_union, Aabb, Mesh, RoofClip, RoofPlaneClip};
use crate::poly2d::{self, Region2D};
use crate::query::{KindList, RoofOpeningsOfInput, RoofPlanesOfInput, StairFlightsOfInput, StairLandingsOfInput};
use crate::segment::{segment_mesh, Section};
use crate::{entity_name, RoofGeom, StairGeom};

const MAX_RISERS: u64 = 1000;

/// Builds a roof, chimney, stair, or railing kind (the roof/stair rows of the kind-dispatch table).
pub(crate) fn build(cx: &Cx, e: &Entity) -> Option<Built> {
    match e.kind.as_str() {
        "Roof" => build_roof(cx, e),
        "RoofPlane" => build_roof_plane(cx, e),
        "Chimney" => build_chimney(cx, e),
        "Stair" => build_stair(cx, e),
        "StairFlight" => build_stair_flight(cx, e),
        "StairLanding" => build_stair_landing(cx, e),
        "Railing" => build_railing(cx, e),
        _ => None,
    }
}

// ============================================================================
// Roof & RoofPlane (mitred ridge / hip / valley + fascia / soffit / gutter)
// ============================================================================

#[derive(Clone)]
pub(crate) struct RoofPlaneSpec {
    pub id: EntityId,
    pub x0: f64,
    pub y0: f64,
    pub outer: Vec<[f64; 2]>,
    pub slope: f64,
    pub angle: f64,
    pub gx: f64,
    pub gy: f64,
    pub thickness: f64,
    pub z_base: f64,
}

impl RoofPlaneSpec {
    #[inline]
    pub fn eval(&self, x: f64, y: f64) -> f64 {
        self.z_base + self.gx * (x - self.x0) + self.gy * (y - self.y0)
    }
}

fn parse_plane_spec(cx: &Cx, e: &Entity, z_level: f64) -> Option<RoofPlaneSpec> {
    let boundary = prop(cx, e, "boundary")?;
    let flat = num_list(Some(&boundary))?;
    if flat.len() < 6 || flat.len() % 2 != 0 {
        return None;
    }
    let (x0, y0) = (flat[0], flat[1]);
    let outer = ring(Some(&boundary))?;
    let slope = num(cx, e, "slope")?;
    let angle = num(cx, e, "angle")?;
    let thickness = num(cx, e, "thickness")?;
    let base = num_or(cx, e, "base", 0.0)?;
    if !(slope >= 0.0 && thickness > 0.0) || !z_level.is_finite() || !base.is_finite() {
        return None;
    }
    let (ca, sa) = (angle.cos(), angle.sin());
    let (gx, gy) = (slope * ca, slope * sa);
    let z_base = z_level + base;
    if !(gx.is_finite() && gy.is_finite() && z_base.is_finite()) {
        return None;
    }
    Some(RoofPlaneSpec {
        id: e.id,
        x0,
        y0,
        outer,
        slope,
        angle,
        gx,
        gy,
        thickness,
        z_base,
    })
}

/// Collects all valid `RoofPlaneSpec`s of `Roof` `roof_ent` (or a single standalone plane when
/// `roof_ent` has no `RoofPlane` children and carries legacy `boundary` props directly).
fn roof_plane_specs(cx: &Cx, roof_ent: &Rc<Entity>) -> Option<(f64, Vec<RoofPlaneSpec>, bool)> {
    let z_level = elevation(cx, roof_ent, "level")?;
    let child_ids = cx.db.input::<RoofPlanesOfInput>(&roof_ent.id).unwrap_or_default();
    if !child_ids.is_empty() {
        let specs: Vec<RoofPlaneSpec> = child_ids
            .iter()
            .filter_map(|id| cx.get(*id))
            .filter(|pe| pe.kind == "RoofPlane")
            .filter_map(|pe| parse_plane_spec(cx, &pe, z_level))
            .collect();
        return Some((z_level, specs, true));
    }
    if let Some(spec) = parse_plane_spec(cx, roof_ent, z_level) {
        return Some((z_level, vec![spec], false));
    }
    Some((z_level, Vec::new(), true))
}

fn point_in_or_near_ring(poly: &[[f64; 2]], pt: [f64; 2], tol: f64) -> bool {
    let p = Point2::new(pt[0], pt[1]);
    if Polygon::new(poly.iter().map(|&q| Point2::new(q[0], q[1])).collect()).contains(p) {
        return true;
    }
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 1e-24 { (((pt[0] - a[0]) * dx + (pt[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let dist = (pt[0] - (a[0] + t * dx)).hypot(pt[1] - (a[1] + t * dy));
        if dist <= tol {
            return true;
        }
    }
    false
}

fn reference_contour_anchor(p: &RoofPlaneSpec) -> [f64; 2] {
    let (ca, sa) = (p.angle.cos(), p.angle.sin());
    let run = |pt: [f64; 2]| (pt[0] - p.x0) * ca + (pt[1] - p.y0) * sa;
    let mut samples: Vec<[f64; 2]> = Vec::new();
    let n = p.outer.len();
    for i in 0..n {
        let (u, v) = (p.outer[i], p.outer[(i + 1) % n]);
        let (ru, rv) = (run(u), run(v));
        if ru.abs() <= 1e-6 {
            samples.push(u);
        }
        if (ru > 1e-6 && rv < -1e-6) || (ru < -1e-6 && rv > 1e-6) {
            let t = ru / (ru - rv);
            samples.push([u[0] + t * (v[0] - u[0]), u[1] + t * (v[1] - u[1])]);
        }
    }
    if samples.is_empty() {
        return [p.x0, p.y0];
    }
    let m = samples.len() as f64;
    [samples.iter().map(|q| q[0]).sum::<f64>() / m, samples.iter().map(|q| q[1]).sum::<f64>() / m]
}

/// Returns `+1.0` when `(a, b)` mitre by min-envelope (ridge / hip: `a` keeps `z_a <= z_b`)
/// and `-1.0` when `(a, b)` mitre by max-envelope (valley: `a` keeps `z_a >= z_b`).
fn mitre_sign(a: &RoofPlaneSpec, b: &RoofPlaneSpec) -> f64 {
    let diff = |pt: [f64; 2]| b.eval(pt[0], pt[1]) - a.eval(pt[0], pt[1]);

    // 1. Non-overlapping footprint vertices (adjacent gable planes, cross-gable wings).
    let out_a: Vec<f64> = a
        .outer
        .iter()
        .copied()
        .filter(|&pt| !point_in_or_near_ring(&b.outer, pt, 1e-5))
        .map(diff)
        .collect();
    let out_b: Vec<f64> = b
        .outer
        .iter()
        .copied()
        .filter(|&pt| !point_in_or_near_ring(&a.outer, pt, 1e-5))
        .map(|pt| -diff(pt))
        .collect();
    let avg_a = if out_a.is_empty() { 0.0 } else { out_a.iter().sum::<f64>() / out_a.len() as f64 };
    let avg_b = if out_b.is_empty() { 0.0 } else { out_b.iter().sum::<f64>() / out_b.len() as f64 };
    if (avg_a + avg_b).abs() > 1e-6 {
        return if avg_a + avg_b >= 0.0 { 1.0 } else { -1.0 };
    }

    // 2. Shared/full-rectangle footprints: test at each plane's reference contour anchor.
    let aa = reference_contour_anchor(a);
    let ab = reference_contour_anchor(b);
    let da = diff(aa);
    let db = -diff(ab);
    if (da + db).abs() > 1e-6 {
        return if da + db >= 0.0 { 1.0 } else { -1.0 };
    }

    // 3. Fallback: inward rise vs fall across footprint centroid.
    let (_, ca) = mesh::polygon_area_centroid(&a.outer);
    let (_, cb) = mesh::polygon_area_centroid(&b.outer);
    let run_a = (ca[0] - a.x0) * a.angle.cos() + (ca[1] - a.y0) * a.angle.sin();
    let run_b = (cb[0] - b.x0) * b.angle.cos() + (cb[1] - b.y0) * b.angle.sin();
    if run_a + run_b >= 0.0 { 1.0 } else { -1.0 }
}

/// World-space kept half-plane `[c, nx, ny]` (`c + nx*x + ny*y >= 0`) of `a` against sibling `b`,
/// or `None` when the two planes have identical slope vectors.
fn mitre_half_plane_world(a: &RoofPlaneSpec, b: &RoofPlaneSpec) -> Option<[f64; 3]> {
    let dgx = b.gx - a.gx;
    let dgy = b.gy - a.gy;
    if dgx.hypot(dgy) <= 1e-11 {
        return None;
    }
    let rx = 0.5 * (a.x0 + b.x0);
    let ry = 0.5 * (a.y0 + b.y0);
    let d_at_r = b.eval(rx, ry) - a.eval(rx, ry);
    let s = mitre_sign(a, b);
    let c = s * (d_at_r - dgx * rx - dgy * ry);
    Some([c, s * dgx, s * dgy])
}

fn is_convex_ccw(poly: &[[f64; 2]]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    for i in 0..n {
        let (a, b, c) = (poly[i], poly[(i + 1) % n], poly[(i + 2) % n]);
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross < -1e-11 {
            return false;
        }
    }
    true
}

/// Clips `pa.outer` by all sibling mitre half-planes in `specs`, returning convex or simple CCW rings.
fn clipped_plane_rings(idx: usize, specs: &[RoofPlaneSpec]) -> Vec<Vec<[f64; 2]>> {
    let pa = &specs[idx];
    let mut cuts: Vec<[f64; 3]> = Vec::new();
    for (j, pb) in specs.iter().enumerate() {
        if j == idx {
            continue;
        }
        if let Some(hp) = mitre_half_plane_world(pa, pb) {
            cuts.push(hp);
        }
    }
    if cuts.is_empty() {
        return vec![pa.outer.clone()];
    }
    let any_cuts = cuts.iter().any(|&[c, nx, ny]| {
        pa.outer.iter().any(|p| c + nx * p[0] + ny * p[1] < -1e-7)
    });
    if !any_cuts {
        return vec![pa.outer.clone()];
    }
    if is_convex_ccw(&pa.outer) {
        let mut poly = pa.outer.clone();
        for &[c, nx, ny] in &cuts {
            poly = mesh::clip_half_plane(&poly, c, nx, ny);
            if poly.len() < 3 {
                return Vec::new();
            }
        }
        if mesh::ring_area(&poly) > 1e-10 {
            vec![poly]
        } else {
            Vec::new()
        }
    } else {
        let base_poly = Polygon::new(pa.outer.iter().map(|&[x, y]| Point2::new(x, y)).collect());
        let mut out = Vec::new();
        for tri in base_poly.triangulate() {
            let mut piece = vec![pa.outer[tri[0]], pa.outer[tri[1]], pa.outer[tri[2]]];
            for &[c, nx, ny] in &cuts {
                piece = mesh::clip_half_plane(&piece, c, nx, ny);
                if piece.len() < 3 {
                    break;
                }
            }
            if piece.len() >= 3 && mesh::ring_area(&piece) > 1e-10 {
                out.push(piece);
            }
        }
        out
    }
}

/// Extrudes a CCW 2D ring `ring` vertically between `zb(x, y) = spec.eval(x, y)` and `zb + spec.thickness`.
fn extrude_sloped_ring(spec: &RoofPlaneSpec, ring: &[[f64; 2]]) -> Option<Mesh> {
    let n = ring.len();
    if n < 3 {
        return None;
    }
    let mut positions = Vec::with_capacity(n * 2);
    let mut top = Vec::with_capacity(n);
    for &[x, y] in ring {
        let zb = spec.eval(x, y);
        let zt = zb + spec.thickness;
        if !(zb.is_finite() && zt.is_finite() && zt > zb) {
            return None;
        }
        positions.push(Point3::new(x, y, zb));
        top.push(Point3::new(x, y, zt));
    }
    positions.extend(top);

    let tris2 = if is_convex_ccw(ring) {
        (1..n - 1).map(|k| [0, k, k + 1]).collect::<Vec<_>>()
    } else {
        Polygon::new(ring.iter().map(|&[x, y]| Point2::new(x, y)).collect()).triangulate()
    };
    if tris2.is_empty() {
        return None;
    }
    let nu = n as u32;
    let mut triangles = Vec::with_capacity(tris2.len() * 2 + n * 2);
    for t in tris2 {
        let [a, b, c] = t.map(|i| i as u32);
        triangles.push([a + nu, b + nu, c + nu]);
        triangles.push([a, c, b]);
    }
    for i in 0..nu {
        let j = (i + 1) % nu;
        triangles.push([i, j, j + nu]);
        triangles.push([i, j + nu, i + nu]);
    }
    let mut m = Mesh::new(positions, triangles);
    if m.volume() < 0.0 {
        for t in &mut m.triangles {
            t.swap(1, 2);
        }
    }
    Some(m)
}

/// Extrudes a simple 2D profile `(u_out, dz)` along an eave edge from `(p0, z0)` to `(p1, z1)`,
/// shifting inward (`u < 0`) vertices along the edge tangent by `u_coeff * (-u)` at `p0` and `p1`
/// so hip/corner soffits meet cleanly without overlapping.
fn extrude_eave_profile(
    p0: [f64; 2],
    p1: [f64; 2],
    out_n: [f64; 2],
    z0: f64,
    z1: f64,
    profile: &[[f64; 2]],
) -> Option<Mesh> {
    extrude_eave_profile_mitred(p0, p1, out_n, z0, z1, profile, 0.0, 0.0)
}

#[allow(clippy::too_many_arguments)]
fn extrude_eave_profile_mitred(
    p0: [f64; 2],
    p1: [f64; 2],
    out_n: [f64; 2],
    z0: f64,
    z1: f64,
    profile: &[[f64; 2]],
    mitre0: f64,
    mitre1: f64,
) -> Option<Mesh> {
    let m = profile.len();
    let len = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
    if m < 3 || len <= 1e-6 {
        return None;
    }
    let tx = (p1[0] - p0[0]) / len;
    let ty = (p1[1] - p0[1]) / len;
    let poly2 = Polygon::new(profile.iter().map(|&[u, z]| Point2::new(u, z)).collect());
    let cap_tris = poly2.triangulate();
    if cap_tris.is_empty() {
        return None;
    }
    let mut positions = Vec::with_capacity(m * 2);
    for (end_i, &(pt, zb)) in [(p0, z0), (p1, z1)].iter().enumerate() {
        for &[u, dz] in profile {
            let inward = (-u).max(0.0);
            let s = if end_i == 0 {
                (mitre0 * inward).min(0.49 * len)
            } else {
                -(mitre1 * inward).min(0.49 * len)
            };
            positions.push(Point3::new(pt[0] + u * out_n[0] + s * tx, pt[1] + u * out_n[1] + s * ty, zb + dz));
        }
    }
    let mu = m as u32;
    let mut triangles = Vec::with_capacity(cap_tris.len() * 2 + m * 2);
    for t in cap_tris {
        let [a, b, c] = t.map(|i| i as u32);
        triangles.push([a, c, b]);
        triangles.push([a + mu, b + mu, c + mu]);
    }
    for i in 0..mu {
        let j = (i + 1) % mu;
        triangles.push([i, j, j + mu]);
        triangles.push([i, j + mu, i + mu]);
    }
    let mut out = Mesh::new(positions, triangles);
    if out.volume() < 0.0 {
        for t in &mut out.triangles {
            t.swap(1, 2);
        }
    }
    (out.volume() > 1e-12).then_some(out)
}

fn edge_is_shared_with_sibling(
    mid: [f64; 2],
    idx: usize,
    all_rings: &[Vec<Vec<[f64; 2]>>],
) -> bool {
    for (j, rings) in all_rings.iter().enumerate() {
        if j == idx {
            continue;
        }
        for r in rings {
            for e in 0..r.len() {
                let (a, b) = (r[e], r[(e + 1) % r.len()]);
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let len2 = dx * dx + dy * dy;
                if len2 <= 1e-18 {
                    continue;
                }
                let t = (((mid[0] - a[0]) * dx + (mid[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
                let dist = (mid[0] - (a[0] + t * dx)).hypot(mid[1] - (a[1] + t * dy));
                if dist <= 1e-4 {
                    return true;
                }
            }
        }
    }
    false
}

fn push_part(
    combined: &mut Mesh,
    palette: &mut Vec<MaterialDef>,
    role: PartRole,
    mat: &MaterialDef,
    mut sub: Mesh,
) {
    if sub.triangles.is_empty() {
        return;
    }
    let mid = palette.iter().position(|d| d == mat).unwrap_or_else(|| {
        palette.push(mat.clone());
        palette.len() - 1
    }) as u32;
    sub.set_single_part(role, mid);
    combined.append(&sub);
}

/// Collects all `RoofOpening` 2D hole polygons hosted on `host_id` (`Roof` or `RoofPlane`).
fn roof_opening_holes(cx: &Cx, host_id: EntityId) -> Vec<Vec<[f64; 2]>> {
    cx.db
        .input::<RoofOpeningsOfInput>(&host_id)
        .map(|ids| {
            ids.iter()
                .filter_map(|id| cx.get(*id))
                .filter(|oe| oe.kind == "RoofOpening")
                .filter_map(|oe| ring(prop(cx, &oe, "boundary").as_ref()))
                .collect()
        })
        .unwrap_or_default()
}

/// Subtracts `holes` from each clipped ring in `rings` in 2D prior to vertical extrusion.
fn subtract_roof_openings(rings: &[Vec<[f64; 2]>], holes: &[Vec<[f64; 2]>]) -> Vec<Region2D> {
    if holes.is_empty() {
        return rings
            .iter()
            .filter_map(|r| poly2d::normalize_ccw(r.clone()).map(|outer| Region2D { outer, holes: Vec::new() }))
            .collect();
    }
    let mut out = Vec::new();
    for r in rings {
        out.extend(poly2d::subtract_polygons(r, holes));
    }
    out
}

/// Extrudes a 2D [`Region2D`] (CCW outer ring + CW holes) vertically between
/// `zb(x, y) = spec.eval(x, y)` and `zb + spec.thickness` as a closed 2-manifold mesh.
fn extrude_sloped_region(spec: &RoofPlaneSpec, region: &Region2D) -> Option<Mesh> {
    if region.holes.is_empty() {
        return extrude_sloped_ring(spec, &region.outer);
    }
    let outer = &region.outer;
    let norm_holes: Vec<Vec<[f64; 2]>> = region
        .holes
        .iter()
        .filter_map(|h| poly2d::normalize_ccw(h.clone()))
        .collect();
    if norm_holes.is_empty() {
        return extrude_sloped_ring(spec, outer);
    }
    let poly = Polygon::with_holes(
        outer.iter().map(|&[x, y]| Point2::new(x, y)).collect(),
        norm_holes.iter().map(|h| h.iter().map(|&[x, y]| Point2::new(x, y)).collect()).collect(),
    );
    let tris2 = poly.triangulate();
    if tris2.is_empty() {
        return None;
    }
    let flat = poly.vertices();
    let n = flat.len();
    let mut positions = Vec::with_capacity(n * 2);
    let mut top = Vec::with_capacity(n);
    for p in &flat {
        let zb = spec.eval(p.x, p.y);
        let zt = zb + spec.thickness;
        if !(zb.is_finite() && zt.is_finite() && zt > zb) {
            return None;
        }
        positions.push(Point3::new(p.x, p.y, zb));
        top.push(Point3::new(p.x, p.y, zt));
    }
    positions.extend(top);
    let nu = n as u32;
    let mut triangles = Vec::with_capacity(tris2.len() * 2 + n * 2);
    for t in tris2 {
        let [a, b, c] = t.map(|i| i as u32);
        triangles.push([a + nu, b + nu, c + nu]);
        triangles.push([a, c, b]);
    }
    let mut start = 0u32;
    let mut loops: Vec<(u32, usize, bool)> = vec![(0, outer.len(), false)];
    start += outer.len() as u32;
    for h in &norm_holes {
        loops.push((start, h.len(), true));
        start += h.len() as u32;
    }
    for (s, len, reverse) in loops {
        let mut idx: Vec<u32> = (s..s + len as u32).collect();
        if reverse {
            idx.reverse();
        }
        for i in 0..len {
            let (a, b) = (idx[i], idx[(i + 1) % len]);
            triangles.push([a, b, b + nu]);
            triangles.push([a, b + nu, a + nu]);
        }
    }
    let mut m = Mesh::new(positions, triangles);
    if m.volume() < 0.0 {
        for t in &mut m.triangles {
            t.swap(1, 2);
        }
    }
    (m.volume() > 1e-12).then_some(m)
}

/// True iff segment midpoint `mid` lies on any edge of any ring in `rings`.
fn point_on_ring_boundary(mid: [f64; 2], rings: &[Vec<[f64; 2]>], tol: f64) -> bool {
    for r in rings {
        for e in 0..r.len() {
            let (a, b) = (r[e], r[(e + 1) % r.len()]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len2 = dx * dx + dy * dy;
            if len2 <= 1e-18 {
                continue;
            }
            let t = (((mid[0] - a[0]) * dx + (mid[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
            if (mid[0] - (a[0] + t * dx)).hypot(mid[1] - (a[1] + t * dy)) <= tol {
                return true;
            }
        }
    }
    false
}

fn build_roof(cx: &Cx, e: &Entity) -> Option<Built> {
    let roof_rc = cx.get(e.id)?;
    let (_, specs, has_children) = roof_plane_specs(cx, &roof_rc)?;
    let roof_holes = roof_opening_holes(cx, e.id);
    if !has_children {
        // Standalone v1-style Roof carrying boundary/slope/angle/thickness directly on Roof.
        let spec = specs.first()?;
        let regions = subtract_roof_openings(&[spec.outer.clone()], &roof_holes);
        let mut mesh = Mesh::default();
        let mut plan_area = 0.0;
        for reg in &regions {
            if let Some(m) = extrude_sloped_region(spec, reg) {
                mesh.append(&m);
                plan_area += poly2d::region_area(reg).max(0.0);
            }
        }
        if !(plan_area > 0.0 && plan_area.is_finite()) || mesh.triangles.is_empty() {
            return None;
        }
        let geom = RoofGeom {
            id: e.id,
            name: entity_name(e),
            area: plan_area * (1.0 + spec.slope * spec.slope).sqrt(),
            volume: plan_area * spec.thickness,
        };
        return Some(Built::new(e, Quantities::Roof(geom), mesh));
    }
    if specs.is_empty() {
        return None;
    }
    let mut total_area = 0.0;
    let mut total_volume = 0.0;
    for i in 0..specs.len() {
        let rings = clipped_plane_rings(i, &specs);
        let mut holes = roof_holes.clone();
        holes.extend(roof_opening_holes(cx, specs[i].id));
        let regions = subtract_roof_openings(&rings, &holes);
        let plan_area: f64 = regions.iter().map(|r| poly2d::region_area(r).max(0.0)).sum();
        total_area += plan_area * (1.0 + specs[i].slope * specs[i].slope).sqrt();
        total_volume += plan_area * specs[i].thickness;
    }
    if !(total_volume > 0.0 && total_area.is_finite()) {
        return None;
    }
    let geom = RoofGeom {
        id: e.id,
        name: entity_name(e),
        area: total_area,
        volume: total_volume,
    };
    // Child RoofPlanes emit the individual 3D elements; parent Roof aggregates quantities only.
    Some(Built::new(e, Quantities::Roof(geom), Mesh::default()))
}

fn build_roof_plane(cx: &Cx, e: &Entity) -> Option<Built> {
    let roof_ent = target(cx, e, "roof", "Roof")?;
    let (_, specs, _) = roof_plane_specs(cx, &roof_ent)?;
    let idx = specs.iter().position(|s| s.id == e.id)?;
    let all_rings: Vec<Vec<Vec<[f64; 2]>>> = (0..specs.len()).map(|i| clipped_plane_rings(i, &specs)).collect();
    let my_rings = &all_rings[idx];
    if my_rings.is_empty() {
        return None;
    }
    let spec = &specs[idx];

    // Subtract both parent Roof openings and individual RoofPlane openings in 2D prior to extrusion.
    let mut holes = roof_opening_holes(cx, roof_ent.id);
    holes.extend(roof_opening_holes(cx, e.id));
    let my_regions = subtract_roof_openings(my_rings, &holes);
    if my_regions.is_empty() {
        return None;
    }

    let fascia_depth = num_or(cx, &roof_ent, "fascia_depth", 0.20)?.max(0.0);
    let soffit_width = num_or(cx, &roof_ent, "soffit_width", 0.0)?.max(0.0);
    let has_gutter = matches!(prop(cx, &roof_ent, "gutter"), Some(Value::Bool(true)));

    let cover_mat = if e.props.contains_key("material") {
        material::resolve(cx, e, "material", &[], PartRole::RoofCover)
    } else {
        material::resolve(cx, &roof_ent, "material", &["covering"], PartRole::RoofCover)
    };
    let fascia_mat = material::builtin("RoofPlane", PartRole::Fascia, None);
    let soffit_mat = material::builtin("RoofPlane", PartRole::Soffit, None);
    let gutter_mat = material::builtin("RoofPlane", PartRole::Gutter, None);

    let mut combined = Mesh::default();
    let mut palette: Vec<MaterialDef> = Vec::new();

    let mut cover_mesh = Mesh::default();
    for reg in &my_regions {
        if let Some(m) = extrude_sloped_region(spec, reg) {
            cover_mesh.append(&m);
        }
    }
    if cover_mesh.triangles.is_empty() {
        return None;
    }
    push_part(&mut combined, &mut palette, PartRole::RoofCover, &cover_mat, cover_mesh);

    if fascia_depth > 1e-6 || soffit_width > 1e-6 || has_gutter {
        let down = [-spec.angle.cos(), -spec.angle.sin()];
        let mut fascia_mesh = Mesh::default();
        let mut soffit_mesh = Mesh::default();
        let mut gutter_mesh = Mesh::default();

        for reg in &my_regions {
            let r = &reg.outer;
            for k in 0..r.len() {
                let (p0, p1) = (r[k], r[(k + 1) % r.len()]);
                let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
                let len = dx.hypot(dy);
                if len <= 1e-5 {
                    continue;
                }
                let out_n = [dy / len, -dx / len];
                let mid = [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])];
                // Skip edges introduced by RoofOpening cutouts and ridge/hip/valley shared edges.
                if !holes.is_empty() && !point_on_ring_boundary(mid, my_rings, 1e-4) {
                    continue;
                }
                if edge_is_shared_with_sibling(mid, idx, &all_rings) {
                    continue;
                }
                let is_eave = if spec.slope > 1e-9 {
                    out_n[0] * down[0] + out_n[1] * down[1] > 0.5
                } else {
                    true
                };
                if !is_eave {
                    continue;
                }
                let (z0, z1) = (spec.eval(p0[0], p0[1]), spec.eval(p1[0], p1[1]));
                let tf = 0.025;

                if fascia_depth > 1e-6 {
                    let prof = [[0.0, -fascia_depth], [tf, -fascia_depth], [tf, spec.thickness], [0.0, spec.thickness]];
                    if let Some(m) = extrude_eave_profile(p0, p1, out_n, z0, z1, &prof) {
                        fascia_mesh.append(&m);
                    }
                }

                if soffit_width > 1e-6 {
                    let ts = 0.02_f64.min(if fascia_depth > 1e-6 { fascia_depth } else { 0.02 });
                    let z_bot = if fascia_depth >= ts { -fascia_depth } else { -ts };
                    let prof = [[-soffit_width, z_bot], [0.0, z_bot], [0.0, z_bot + ts], [-soffit_width, z_bot + ts]];
                    let (tx, ty) = (dx / len, dy / len);
                    let in_n = [-out_n[0], -out_n[1]];
                    let prev_p = r[(k + r.len() - 1) % r.len()];
                    let next_p = r[(k + 2) % r.len()];
                    let d0 = [prev_p[0] - p0[0], prev_p[1] - p0[1]];
                    let d1 = [next_p[0] - p1[0], next_p[1] - p1[1]];
                    let mitre0 = {
                        let dn = d0[0] * in_n[0] + d0[1] * in_n[1];
                        if dn > 1e-6 { ((d0[0] * tx + d0[1] * ty) / dn).max(0.0) } else { 0.0 }
                    };
                    let mitre1 = {
                        let dn = d1[0] * in_n[0] + d1[1] * in_n[1];
                        if dn > 1e-6 { (-(d1[0] * tx + d1[1] * ty) / dn).max(0.0) } else { 0.0 }
                    };
                    if let Some(m) = extrude_eave_profile_mitred(p0, p1, out_n, z0, z1, &prof, mitre0, mitre1) {
                        soffit_mesh.append(&m);
                    }
                }

                if has_gutter {
                    let u0 = if fascia_depth > 1e-6 { tf } else { 0.0 };
                    let (wg, hg, tg) = (0.10, 0.08, 0.01);
                    let z_top = (spec.thickness * 0.25).min(0.03);
                    let z_bot = z_top - hg;
                    let prof = [
                        [u0, z_bot],
                        [u0 + wg, z_bot],
                        [u0 + wg, z_top],
                        [u0 + wg - tg, z_top],
                        [u0 + wg - tg, z_bot + tg],
                        [u0 + tg, z_bot + tg],
                        [u0 + tg, z_top],
                        [u0, z_top],
                    ];
                    if let Some(m) = extrude_eave_profile(p0, p1, out_n, z0, z1, &prof) {
                        gutter_mesh.append(&m);
                    }
                }
            }
        }
        push_part(&mut combined, &mut palette, PartRole::Fascia, &fascia_mat, fascia_mesh);
        push_part(&mut combined, &mut palette, PartRole::Soffit, &soffit_mat, soffit_mesh);
        push_part(&mut combined, &mut palette, PartRole::Gutter, &gutter_mat, gutter_mesh);
    }

    Some(Built::with_materials(e, Quantities::None, combined, palette))
}

// ============================================================================
// Chimney (masonry shaft, stone coping, clay flue pots, lead step-flashing)
// ============================================================================

/// Builds a closed outward-oriented 16-gon tapered frustum (vertical clay flue pot).
fn tapered_pot_mesh(cx: f64, cy: f64, z0: f64, z1: f64, r_bot: f64, r_top: f64) -> Option<Mesh> {
    if !(z1 > z0 && r_bot > 1e-5 && r_top > 1e-5) {
        return None;
    }
    const SEG: usize = 16;
    let mut positions = Vec::with_capacity(SEG * 2 + 2);
    for k in 0..SEG {
        let a = (k as f64 / SEG as f64) * std::f64::consts::TAU;
        positions.push(Point3::new(cx + r_bot * a.cos(), cy + r_bot * a.sin(), z0));
    }
    for k in 0..SEG {
        let a = (k as f64 / SEG as f64) * std::f64::consts::TAU;
        positions.push(Point3::new(cx + r_top * a.cos(), cy + r_top * a.sin(), z1));
    }
    let c_bot = positions.len() as u32;
    positions.push(Point3::new(cx, cy, z0));
    let c_top = positions.len() as u32;
    positions.push(Point3::new(cx, cy, z1));

    let su = SEG as u32;
    let mut triangles = Vec::with_capacity(SEG * 4);
    for k in 0..su {
        let kn = (k + 1) % su;
        triangles.push([c_bot, kn, k]);
        triangles.push([c_top, su + k, su + kn]);
        triangles.push([k, kn, su + kn]);
        triangles.push([k, su + kn, su + k]);
    }
    Some(Mesh::new(positions, triangles))
}

/// Builds a single closed genus-1 2-manifold sloped annular flashing collar around `[x0,y0]..[x1,y1]`
/// expanded horizontally by `fl_w`, with bottom height `z_bot(x, y)` and vertical thickness `h`.
/// Emitting one continuous ring avoids 4-way shared vertical edges between separate corner strips.
fn sloped_collar_ring_mesh(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    fl_w: f64,
    h: f64,
    z_bot: impl Fn(f64, f64) -> f64,
) -> Option<Mesh> {
    if !(fl_w > 1e-5 && h > 1e-5 && x1 > x0 && y1 > y0) {
        return None;
    }
    let inner = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    let outer = [
        [x0 - fl_w, y0 - fl_w],
        [x1 + fl_w, y0 - fl_w],
        [x1 + fl_w, y1 + fl_w],
        [x0 - fl_w, y1 + fl_w],
    ];
    let mut positions = Vec::with_capacity(16);
    for &[x, y] in inner.iter().chain(outer.iter()) {
        let z = z_bot(x, y);
        if !z.is_finite() {
            return None;
        }
        positions.push(Point3::new(x, y, z));
    }
    for &[x, y] in inner.iter().chain(outer.iter()) {
        positions.push(Point3::new(x, y, z_bot(x, y) + h));
    }
    // Indices: 0..4 I_bot, 4..8 O_bot, 8..12 I_top, 12..16 O_top.
    let mut triangles = Vec::with_capacity(32);
    for i in 0..4u32 {
        let j = (i + 1) % 4;
        let (ib, jb) = (i, j);
        let (ob, ojb) = (4 + i, 4 + j);
        let (it, jt) = (8 + i, 8 + j);
        let (ot, ojt) = (12 + i, 12 + j);
        // Bottom (-z outward)
        triangles.push([ib, jb, ojb]);
        triangles.push([ib, ojb, ob]);
        // Top (+z outward)
        triangles.push([ot, ojt, jt]);
        triangles.push([ot, jt, it]);
        // Outer skirt (outward)
        triangles.push([ob, ojb, ojt]);
        triangles.push([ob, ojt, ot]);
        // Inner skirt (into shaft)
        triangles.push([jb, ib, it]);
        triangles.push([jb, it, jt]);
    }
    let m = Mesh::new(positions, triangles);
    (m.volume() > 1e-12).then_some(m)
}

fn build_chimney(cx: &Cx, e: &Entity) -> Option<Built> {
    let z0 = elevation(cx, e, "level")?;
    let z1 = match e.props.get("top") {
        Some(Value::Ref(_)) => elevation(cx, e, "top").or_else(|| num(cx, e, "height").map(|h| z0 + h))?,
        _ => z0 + num(cx, e, "height")?,
    };
    let x = num(cx, e, "x")?;
    let y = num(cx, e, "y")?;
    let width = num(cx, e, "width")?;
    let depth = num(cx, e, "depth")?;
    if !(z1 > z0 && width > 0.0 && depth > 0.0 && x.is_finite() && y.is_finite()) {
        return None;
    }
    let overhang = num_or(cx, e, "coping_overhang", 0.05)?.max(0.0);
    let flue_count = match prop(cx, e, "flue_count") {
        None => 2usize,
        Some(Value::Num(n)) if n.is_finite() && n >= 0.0 => (n.round() as usize).min(16),
        _ => return None,
    };
    let has_flashing = !matches!(prop(cx, e, "flashing"), Some(Value::Bool(false)));

    let shaft_mat = material::resolve(cx, e, "material", &[], PartRole::Solid);
    let coping_mat = if e.props.contains_key("coping_material") {
        let fb = material::chimney_coping_builtin();
        material::material_entity(cx, e.props.get("coping_material"))
            .map(|m| MaterialDef::from_entity(&m, &fb))
            .unwrap_or(fb)
    } else {
        material::chimney_coping_builtin()
    };
    let flue_mat = material::chimney_flue_builtin();
    let flashing_mat = material::chimney_flashing_builtin();

    let (x0, x1) = (x - width / 2.0, x + width / 2.0);
    let (y0, y1) = (y - depth / 2.0, y + depth / 2.0);

    let mut combined = Mesh::default();
    let mut palette: Vec<MaterialDef> = Vec::new();

    // 1. Vertical masonry shaft [z0, z1].
    let (_, shaft_mesh) = box_union(&[Aabb { lo: [x0, y0, z0], hi: [x1, y1, z1] }]);
    push_part(&mut combined, &mut palette, PartRole::Solid, &shaft_mat, shaft_mesh);

    // 2. Overhanging stone coping crowning shaft [z1, z1 + coping_h].
    let coping_h = 0.10_f64.min((z1 - z0) * 0.25).max(0.04);
    let z_cope_top = z1 + coping_h;
    let (_, coping_mesh) = box_union(&[Aabb {
        lo: [x0 - overhang, y0 - overhang, z1],
        hi: [x1 + overhang, y1 + overhang, z_cope_top],
    }]);
    push_part(&mut combined, &mut palette, PartRole::Solid, &coping_mat, coping_mesh);

    // 3. Clay flue pots arranged evenly along the longer horizontal dimension.
    if flue_count > 0 {
        let pot_h = 0.30;
        let along_x = width >= depth;
        let (long_dim, short_dim) = if along_x { (width, depth) } else { (depth, width) };
        let slot_span = long_dim / (flue_count as f64);
        let r_bot = (0.35 * short_dim).min(0.38 * slot_span).clamp(0.04, 0.13);
        let r_top = 0.85 * r_bot;
        let mut flue_mesh = Mesh::default();
        for k in 0..flue_count {
            let t = (k as f64 + 0.5) / (flue_count as f64) - 0.5;
            let (px, py) = if along_x {
                (x + t * long_dim, y)
            } else {
                (x, y + t * long_dim)
            };
            if let Some(m) = tapered_pot_mesh(px, py, z_cope_top, z_cope_top + pot_h, r_bot, r_top) {
                flue_mesh.append(&m);
            }
        }
        push_part(&mut combined, &mut palette, PartRole::Solid, &flue_mat, flue_mesh);
    }

    // 4. Lead step-flashing collar where the shaft passes through any RoofPlane.
    if has_flashing {
        let shaft_bb = [x0, y0, x1, y1];
        let fl_w = 0.06;
        let fl_h = 0.15;
        // Collect all RoofPlanes overlapping the shaft XY footprint.
        let mut hit_planes: Vec<(RoofPlaneSpec, Vec<Vec<[f64; 2]>>)> = Vec::new();
        let mut seen_roofs: std::collections::HashSet<EntityId> = std::collections::HashSet::new();
        for (_, rpid) in cx.db.get::<KindList>(&"RoofPlane".to_string()).iter() {
            let Some(rp_ent) = cx.get(*rpid) else { continue };
            let Some(roof_ent) = target(cx, &rp_ent, "roof", "Roof") else { continue };
            if !seen_roofs.insert(roof_ent.id) {
                continue;
            }
            let Some((_, specs, _)) = roof_plane_specs(cx, &roof_ent) else { continue };
            for (i, spec) in specs.iter().enumerate() {
                let pbb = poly2d::poly_bbox(&spec.outer);
                if !poly2d::bbox_overlaps(shaft_bb, pbb, fl_w + 1e-3) {
                    continue;
                }
                let rings = clipped_plane_rings(i, &specs);
                if !rings.is_empty() {
                    hit_planes.push((spec.clone(), rings));
                }
            }
        }
        // Also check standalone legacy Roofs without RoofPlane children.
        for (_, rid) in cx.db.get::<KindList>(&"Roof".to_string()).iter() {
            if seen_roofs.contains(rid) {
                continue;
            }
            let Some(roof_ent) = cx.get(*rid) else { continue };
            let Some((_, specs, has_children)) = roof_plane_specs(cx, &roof_ent) else { continue };
            if !has_children {
                for spec in specs {
                    let pbb = poly2d::poly_bbox(&spec.outer);
                    if poly2d::bbox_overlaps(shaft_bb, pbb, fl_w + 1e-3) {
                        let rings = vec![spec.outer.clone()];
                        hit_planes.push((spec, rings));
                    }
                }
            }
        }
        let chosen = hit_planes
            .iter()
            .find(|(_, rings)| rings.iter().any(|r| point_in_or_near_ring(r, [x, y], 1e-4)))
            .or_else(|| {
                hit_planes.iter().find(|(spec, _)| {
                    let z_top = spec.eval(x, y) + spec.thickness;
                    let z_bot = spec.eval(x, y);
                    z_top >= z0 - 1e-3 && z_bot <= z1 + 1e-3
                })
            });
        if let Some((spec, _)) = chosen {
            let z_mid_top = spec.eval(x, y) + spec.thickness;
            let z_mid_bot = spec.eval(x, y);
            if z_mid_top >= z0 - 1e-3 && z_mid_bot <= z1 + 1e-3 {
                let z_top_fn = |px: f64, py: f64| {
                    let mut z = spec.eval(px, py) + spec.thickness;
                    for (other, rings) in &hit_planes {
                        if rings.iter().any(|r| point_in_or_near_ring(r, [px, py], 1e-4)) {
                            z = z.max(other.eval(px, py) + other.thickness);
                        }
                    }
                    z.clamp(z0, (z1 - 0.01).max(z0 + 1e-4))
                };
                if let Some(m) = sloped_collar_ring_mesh(x0, y0, x1, y1, fl_w, fl_h, z_top_fn) {
                    push_part(&mut combined, &mut palette, PartRole::Solid, &flashing_mat, m);
                }
            }
        }
    }

    Some(Built::with_materials(e, Quantities::None, combined, palette))
}

/// Converts every `Roof` (or `RoofPlane`) referenced in `wall_ent`'s `top_attach` list into
/// wall-local `(s, l)` [`RoofClip`] envelopes, recording incremental dependencies on each `Roof`,
/// its `Level`, and its `RoofPlane` children.
pub(crate) fn wall_roof_clips(cx: &Cx, wall_ent: &Entity, w: &WallIn) -> Vec<RoofClip> {
    let Some(Value::List(items)) = prop(cx, wall_ent, "top_attach") else {
        return Vec::new();
    };
    let to_local_plane = |p: &RoofPlaneSpec, world_cuts: &[[f64; 3]]| -> RoofPlaneClip {
        let z_c = p.eval(w.a[0], w.a[1]);
        let dz_ds = p.gx * w.u[0] + p.gy * w.u[1];
        let dz_dl = p.gx * w.left[0] + p.gy * w.left[1];
        let domain = world_cuts
            .iter()
            .map(|&[c, nx, ny]| {
                let c_loc = c + nx * w.a[0] + ny * w.a[1];
                let ns = nx * w.u[0] + ny * w.u[1];
                let nl = nx * w.left[0] + ny * w.left[1];
                [c_loc, ns, nl]
            })
            .collect();
        RoofPlaneClip { z_c, dz_ds, dz_dl, domain }
    };

    let mut out = Vec::new();
    for item in items {
        let Value::Ref(target_id) = item else { continue };
        let Some(target_ent) = cx.get(target_id) else { continue };
        if target_ent.kind == "Roof" {
            let Some((_, specs, _)) = roof_plane_specs(cx, &target_ent) else { continue };
            if specs.is_empty() {
                continue;
            }
            let mut planes = Vec::with_capacity(specs.len());
            for (i, pa) in specs.iter().enumerate() {
                let mut cuts = Vec::new();
                for (j, pb) in specs.iter().enumerate() {
                    if i != j {
                        if let Some(hp) = mitre_half_plane_world(pa, pb) {
                            cuts.push(hp);
                        }
                    }
                }
                planes.push(to_local_plane(pa, &cuts));
            }
            out.push(RoofClip { planes });
        } else if target_ent.kind == "RoofPlane" {
            let Some(roof_ent) = target(cx, &target_ent, "roof", "Roof") else { continue };
            let Some(z_level) = elevation(cx, &roof_ent, "level") else { continue };
            let Some(spec) = parse_plane_spec(cx, &target_ent, z_level) else { continue };
            out.push(RoofClip { planes: vec![to_local_plane(&spec, &[])] });
        }
    }
    out
}

// ============================================================================
// Stair, StairFlight & StairLanding
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum StairStructure {
    WaistSlab,
    OpenRiser,
    Solid,
}

struct FlightSpec {
    id: EntityId,
    entity: Rc<Entity>,
    stair: Rc<Entity>,
    x: f64,
    y: f64,
    z0: f64,
    angle: f64,
    width: f64,
    risers: u64,
    rh: f64,
    tread: f64,
    run_end: f64,
    structure: StairStructure,
    waist_thickness: f64,
}

impl FlightSpec {
    #[inline]
    fn x_step(&self, k: u64) -> f64 {
        (k as f64 * self.tread).min(self.run_end)
    }

    #[inline]
    fn z_nosing_line(&self, s: f64) -> f64 {
        let span = self.run_end.max(1e-6);
        self.z0 + self.rh + (self.risers.saturating_sub(1) as f64 * self.rh) * (s / span).clamp(0.0, 1.0)
    }

    fn local_point(&self, s: f64, l: f64, z_world: f64) -> [f64; 3] {
        let (ca, sa) = (self.angle.cos(), self.angle.sin());
        let (lx, ly) = (-sa, ca);
        [self.x + s * ca + l * lx, self.y + s * sa + l * ly, z_world]
    }
}

fn parse_stair_structure(cx: &Cx, stair_ent: &Entity) -> Option<(StairStructure, f64)> {
    let s = match prop(cx, stair_ent, "structure") {
        None => StairStructure::WaistSlab,
        Some(Value::Text(t)) => match t.as_str() {
            "waist_slab" => StairStructure::WaistSlab,
            "open_riser" => StairStructure::OpenRiser,
            "solid" => StairStructure::Solid,
            _ => return None,
        },
        _ => return None,
    };
    let wt = num_or(cx, stair_ent, "waist_thickness", 0.18)?;
    if !(wt > 0.0 && wt.is_finite()) && s != StairStructure::Solid {
        return None;
    }
    Some((s, wt.max(0.02)))
}

fn stair_flights_specs(cx: &Cx, stair_ent: &Rc<Entity>) -> Option<Vec<FlightSpec>> {
    let (zb, zt) = (elevation(cx, stair_ent, "base")?, elevation(cx, stair_ent, "top")?);
    let (structure, waist_thickness) = parse_stair_structure(cx, stair_ent)?;
    let flight_ids = cx.db.input::<StairFlightsOfInput>(&stair_ent.id).unwrap_or_default();
    if flight_ids.is_empty() {
        return Some(Vec::new());
    }
    let raw_flights: Vec<(Rc<Entity>, u64)> = flight_ids
        .iter()
        .filter_map(|id| cx.get(*id))
        .filter(|fe| fe.kind == "StairFlight")
        .filter_map(|fe| {
            let c = num(cx, &fe, "riser_count")?;
            if c.fract() != 0.0 || !(1.0..=MAX_RISERS as f64).contains(&c) {
                return None;
            }
            Some((fe, c as u64))
        })
        .collect();
    let total_risers: u64 = raw_flights.iter().map(|&(_, c)| c).sum();
    if total_risers == 0 {
        return Some(Vec::new());
    }

    let landing_ids = cx.db.input::<StairLandingsOfInput>(&stair_ent.id).unwrap_or_default();
    let landings: Vec<(Vec<[f64; 2]>, f64, f64)> = landing_ids
        .iter()
        .filter_map(|id| cx.get(*id))
        .filter(|le| le.kind == "StairLanding")
        .filter_map(|le| {
            let b = ring(prop(cx, &le, "boundary").as_ref())?;
            let elev = num(cx, &le, "elevation")?;
            let th = num(cx, &le, "thickness")?;
            (th > 0.0 && elev.is_finite()).then_some((b, elev, th))
        })
        .collect();

    let mut out = Vec::with_capacity(raw_flights.len());
    for (fe, risers) in raw_flights {
        let (Some(x), Some(y), Some(angle), Some(width), Some(tread)) = (
            num(cx, &fe, "x"),
            num(cx, &fe, "y"),
            num(cx, &fe, "angle"),
            num(cx, &fe, "width"),
            num(cx, &fe, "tread"),
        ) else {
            continue;
        };
        let Some(z0) = num_or(cx, &fe, "z", zb) else { continue };
        let rh = match prop(cx, &fe, "riser_height") {
            Some(Value::Num(r)) if r.is_finite() => r,
            None if zt > zb => (zt - zb) / (total_risers as f64),
            _ => continue,
        };
        if !(width > 0.0 && tread > 0.0 && rh > 0.0 && z0.is_finite()) {
            continue;
        }
        let nom_end = risers as f64 * tread;
        let mut run_end = nom_end;
        let z_top = z0 + risers as f64 * rh;
        let (ca, sa) = (angle.cos(), angle.sin());
        let (lx, ly) = (-sa, ca);
        for (lpoly, lelev, lth) in &landings {
            if *lelev > z_top - rh - 1e-4 && *lelev - *lth < z_top - 1e-6 {
                let mut local_l: Vec<[f64; 2]> = lpoly
                    .iter()
                    .map(|&p| {
                        let (dx, dy) = (p[0] - x, p[1] - y);
                        [dx * ca + dy * sa, dx * lx + dy * ly]
                    })
                    .collect();
                local_l = mesh::clip_half_plane(&local_l, width / 2.0, 0.0, 1.0);
                local_l = mesh::clip_half_plane(&local_l, width / 2.0, 0.0, -1.0);
                if local_l.len() >= 3 && mesh::ring_area(&local_l) > 1e-9 {
                    let s_min = local_l.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
                    let min_trim = (risers.saturating_sub(1) as f64) * tread + 1e-4;
                    if s_min > min_trim && s_min < run_end {
                        run_end = s_min;
                    }
                }
            }
        }

        out.push(FlightSpec {
            id: fe.id,
            entity: fe,
            stair: Rc::clone(stair_ent),
            x,
            y,
            z0,
            angle,
            width,
            risers,
            rh,
            tread,
            run_end,
            structure,
            waist_thickness,
        });
    }
    Some(out)
}

/// Extrudes a 2D `(s, z)` polygon across `y_local ∈ [ylo, yhi]` in local flight coordinates.
fn extrude_xz_profile(profile_sz: &[[f64; 2]], ylo: f64, yhi: f64) -> Option<Mesh> {
    if !(yhi > ylo + 1e-7) || profile_sz.len() < 3 {
        return None;
    }
    let mut pts = mesh::dedup_ring(profile_sz.to_vec());
    if pts.len() < 3 {
        return None;
    }
    let a = mesh::ring_area(&pts);
    if !(a.abs() > 1e-12) {
        return None;
    }
    if a < 0.0 {
        pts.reverse();
    }
    let poly = Polygon::new(pts.iter().map(|&[s, z]| Point2::new(s, z)).collect());
    let tris = poly.triangulate();
    if tris.is_empty() {
        return None;
    }
    let m = pts.len();
    let mu = m as u32;
    let mut positions = Vec::with_capacity(m * 2);
    for &y in &[ylo, yhi] {
        for &[s, z] in &pts {
            positions.push(Point3::new(s, y, z));
        }
    }
    let mut triangles = Vec::with_capacity(tris.len() * 2 + m * 2);
    for t in tris {
        let [i0, i1, i2] = t.map(|i| i as u32);
        triangles.push([i0, i1, i2]);
        triangles.push([i0 + mu, i2 + mu, i1 + mu]);
    }
    for i in 0..mu {
        let j = (i + 1) % mu;
        triangles.push([i, i + mu, j + mu]);
        triangles.push([i, j + mu, j]);
    }
    let mut out = Mesh::new(positions, triangles);
    if out.volume() < 0.0 {
        for t in &mut out.triangles {
            t.swap(1, 2);
        }
    }
    (out.volume() > 1e-12).then_some(out)
}

fn build_flight_mesh_and_palette(cx: &Cx, f: &FlightSpec) -> Option<(f64, Mesh, Vec<MaterialDef>)> {
    let waist_mat = if f.entity.props.contains_key("material") {
        material::resolve(cx, &f.entity, "material", &[], PartRole::Waist)
    } else {
        material::resolve(cx, &f.stair, "material", &[], PartRole::Waist)
    };
    let tread_mat = if f.entity.props.contains_key("material") {
        material::resolve(cx, &f.entity, "material", &[], PartRole::Tread)
    } else if f.stair.props.contains_key("material") {
        material::resolve(cx, &f.stair, "material", &[], PartRole::Tread)
    } else {
        material::builtin("StairFlight", PartRole::Tread, None)
    };

    let hw = f.width / 2.0;
    let frame = Frame { origin: [f.x, f.y], u: [f.angle.cos(), f.angle.sin()], z0: f.z0 };

    match f.structure {
        StairStructure::Solid => {
            let boxes: Vec<Aabb> = (1..=f.risers)
                .filter_map(|k| {
                    let (x0, x1) = (f.x_step(k - 1), f.x_step(k));
                    (x1 - x0 > 1e-7).then_some(Aabb {
                        lo: [x0, -hw, 0.0],
                        hi: [x1, hw, k as f64 * f.rh],
                    })
                })
                .collect();
            let (vol, local) = box_union(&boxes);
            if local.triangles.is_empty() {
                return None;
            }
            let mut placed = frame.place(local)?;
            placed.set_single_part(PartRole::Waist, 0);
            Some((vol, placed, vec![waist_mat]))
        }
        StairStructure::WaistSlab => {
            let m = f.rh / f.tread;
            let dz_w = f.waist_thickness * (1.0 + m * m).sqrt();
            let s_bot = dz_w / m;
            let mut prof: Vec<[f64; 2]> = Vec::with_capacity(2 * f.risers as usize + 4);
            prof.push([0.0, 0.0]);
            if s_bot < f.run_end - 1e-6 {
                prof.push([s_bot, 0.0]);
                let z_end_soffit = (m * f.run_end - dz_w).max(0.0).min(f.risers as f64 * f.rh - 1e-4);
                prof.push([f.run_end, z_end_soffit]);
            } else {
                prof.push([f.run_end, 0.0]);
            }
            prof.push([f.run_end, f.risers as f64 * f.rh]);
            for k in (1..f.risers).rev() {
                let xk = f.x_step(k);
                if xk > 1e-6 && xk < f.run_end - 1e-6 {
                    prof.push([xk, (k + 1) as f64 * f.rh]);
                    prof.push([xk, k as f64 * f.rh]);
                }
            }
            prof.push([0.0, f.rh]);

            let local = extrude_xz_profile(&prof, -hw, hw)?;
            let vol = local.volume();
            let mut placed = frame.place(local)?;
            placed.set_single_part(PartRole::Waist, 0);
            Some((vol, placed, vec![waist_mat]))
        }
        StairStructure::OpenRiser => {
            let tp = (0.35 * f.rh).clamp(0.02, 0.05).min(0.6 * f.rh);
            let sw = (0.08 * f.width).clamp(0.01, 0.06).min(0.25 * f.width);
            let m_slope = if f.risers > 1 {
                ((f.risers - 1) as f64 * f.rh) / f.run_end.max(1e-6)
            } else {
                0.0
            };
            let sd = (f.waist_thickness * (1.0 + m_slope * m_slope).sqrt()).clamp(0.08, 2.5 * f.rh);

            let z_top_0 = f.rh;
            let z_top_1 = f.risers as f64 * f.rh;
            let mut s_prof = Vec::new();
            let zb0 = (z_top_0 - sd).max(0.0);
            let zb1 = (z_top_1 - sd).max(0.0);
            s_prof.push([0.0, zb0]);
            if z_top_0 - sd < -1e-6 && m_slope > 1e-9 {
                let sc = ((sd - z_top_0) / m_slope).clamp(0.0, f.run_end);
                if sc > 1e-6 && sc < f.run_end - 1e-6 {
                    s_prof.push([sc, 0.0]);
                }
            }
            s_prof.push([f.run_end, zb1]);
            s_prof.push([f.run_end, z_top_1]);
            s_prof.push([0.0, z_top_0]);

            let mut stringers = Mesh::default();
            if let Some(left_s) = extrude_xz_profile(&s_prof, hw - sw, hw) {
                stringers.append(&left_s);
            }
            if let Some(right_s) = extrude_xz_profile(&s_prof, -hw, -hw + sw) {
                stringers.append(&right_s);
            }

            let mut treads = Mesh::default();
            let (ylo_t, yhi_t) = (-hw + sw, hw - sw);
            if yhi_t - ylo_t > 1e-6 {
                for k in 1..=f.risers {
                    let (x0, x1) = (f.x_step(k - 1), f.x_step(k));
                    if x1 - x0 <= 1e-6 {
                        continue;
                    }
                    let zt = k as f64 * f.rh;
                    let zb = (zt - tp).max(0.0);
                    if zt - zb <= 1e-6 {
                        continue;
                    }
                    let (_, box_m) = box_union(&[Aabb { lo: [x0, ylo_t, zb], hi: [x1, yhi_t, zt] }]);
                    treads.append(&box_m);
                }
            }

            let mut combined_local = Mesh::default();
            let mut palette = Vec::new();
            push_part(&mut combined_local, &mut palette, PartRole::Waist, &waist_mat, stringers);
            push_part(&mut combined_local, &mut palette, PartRole::Tread, &tread_mat, treads);
            if combined_local.triangles.is_empty() {
                return None;
            }
            let vol = combined_local.volume();
            let placed = frame.place(combined_local)?;
            Some((vol, placed, palette))
        }
    }
}

fn build_stair(cx: &Cx, e: &Entity) -> Option<Built> {
    let stair_rc = cx.get(e.id)?;
    let flight_ids = cx.db.input::<StairFlightsOfInput>(&e.id).unwrap_or_default();
    let landing_ids = cx.db.input::<StairLandingsOfInput>(&e.id).unwrap_or_default();
    if flight_ids.is_empty() && landing_ids.is_empty() {
        return crate::arch::stair(cx, e).map(|(geom, mesh)| Built::new(e, Quantities::Stair(geom), mesh));
    }
    let flights = stair_flights_specs(cx, &stair_rc)?;
    let first = flights.first()?;
    let risers: u64 = flights.iter().map(|f| f.risers).sum();
    let mut volume = 0.0;
    for f in &flights {
        if let Some((v, _, _)) = build_flight_mesh_and_palette(cx, f) {
            volume += v;
        }
    }
    for lid in landing_ids.iter() {
        if let Some(le) = cx.get(*lid).filter(|le| le.kind == "StairLanding") {
            if let Some(b) = build_stair_landing(cx, &le) {
                volume += b.mesh.volume();
            }
        }
    }
    let geom = StairGeom {
        id: e.id,
        name: entity_name(e),
        riser: first.rh,
        tread: first.tread,
        risers,
        volume,
    };
    Some(Built::new(e, Quantities::Stair(geom), Mesh::default()))
}

fn build_stair_flight(cx: &Cx, e: &Entity) -> Option<Built> {
    let stair_ent = target(cx, e, "stair", "Stair")?;
    let flights = stair_flights_specs(cx, &stair_ent)?;
    let spec = flights.iter().find(|f| f.id == e.id)?;
    let (_, mesh, palette) = build_flight_mesh_and_palette(cx, spec)?;
    Some(Built::with_materials(e, Quantities::None, mesh, palette))
}

fn build_stair_landing(cx: &Cx, e: &Entity) -> Option<Built> {
    let stair_ent = target(cx, e, "stair", "Stair")?;
    let outer = ring(prop(cx, e, "boundary").as_ref())?;
    let elev = num(cx, e, "elevation")?;
    let thickness = num(cx, e, "thickness")?;
    if !(thickness > 0.0 && elev.is_finite()) {
        return None;
    }
    let z0 = elev - thickness;
    let z1 = elev;
    let poly = Polygon::new(outer.iter().map(|&[x, y]| Point2::new(x, y)).collect());
    let tris2 = poly.triangulate();
    if tris2.is_empty() {
        return None;
    }
    let n = outer.len();
    let nu = n as u32;
    let mut positions = Vec::with_capacity(n * 2);
    for &z in &[z0, z1] {
        positions.extend(outer.iter().map(|&[x, y]| Point3::new(x, y, z)));
    }
    let mut triangles = Vec::with_capacity(tris2.len() * 2 + n * 2);
    for t in tris2 {
        let [a, b, c] = t.map(|i| i as u32);
        triangles.push([a + nu, b + nu, c + nu]);
        triangles.push([a, c, b]);
    }
    for i in 0..nu {
        let j = (i + 1) % nu;
        triangles.push([i, j, j + nu]);
        triangles.push([i, j + nu, i + nu]);
    }
    let mut mesh = Mesh::new(positions, triangles);
    let mat = if e.props.contains_key("material") {
        material::resolve(cx, e, "material", &[], PartRole::Waist)
    } else {
        material::resolve(cx, &stair_ent, "material", &[], PartRole::Waist)
    };
    mesh.set_single_part(PartRole::Waist, 0);
    Some(Built::with_materials(e, Quantities::None, mesh, vec![mat]))
}

// ============================================================================
// Parametric Railing (3D polyline `path` OR `stair` + `side`)
// ============================================================================

fn lerp3(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), a[2] + t * (b[2] - a[2])]
}

fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt()
}

fn append_tube(out: &mut Mesh, a: [f64; 3], b: [f64; 3], radius: f64) {
    if radius > 1e-5 {
        if let Some(m) = segment_mesh(a, b, Section::Round { diameter: 2.0 * radius }) {
            out.append(&m);
        }
    }
}

fn build_path_railing(pts: &[[f64; 3]], height: f64, post_spacing: f64, r: f64) -> Option<Mesh> {
    if pts.len() < 2 {
        return None;
    }
    let h_axis = (height - r).max(2.0 * r);
    let h_post = (h_axis - 1.1 * r).max(r);
    let h_mid = 0.5 * h_post;
    let mut out = Mesh::default();

    for seg_i in 0..(pts.len() - 1) {
        let (a, b) = (pts[seg_i], pts[seg_i + 1]);
        let len = dist3(a, b);
        if len <= 1e-6 {
            continue;
        }
        let nbays = (len / post_spacing - 1e-9).ceil().max(1.0).min(1024.0) as usize;

        // Top handrail segment.
        append_tube(&mut out, [a[0], a[1], a[2] + h_axis], [b[0], b[1], b[2] + h_axis], r);

        // Vertical posts spaced <= post_spacing.
        let k_start = if seg_i == 0 { 0 } else { 1 };
        for k in k_start..=nbays {
            let p = lerp3(a, b, k as f64 / nbays as f64);
            append_tube(&mut out, p, [p[0], p[1], p[2] + h_post], r);
        }

        // Mid-rail and vertical balusters strictly inside each bay (disjoint from posts).
        for k in 0..nbays {
            let p0 = lerp3(a, b, k as f64 / nbays as f64);
            let p1 = lerp3(a, b, (k + 1) as f64 / nbays as f64);
            let bay_h = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
            if bay_h <= 3.0 * r {
                continue;
            }
            let trim = (1.15 * r / bay_h).min(0.4);
            let q0 = lerp3(p0, p1, trim);
            let q1 = lerp3(p0, p1, 1.0 - trim);
            append_tube(&mut out, [q0[0], q0[1], q0[2] + h_mid], [q1[0], q1[1], q1[2] + h_mid], 0.7 * r);

            let n_bal = ((bay_h / 0.25).floor() as usize).clamp(1, 16);
            for bi in 1..=n_bal {
                let tb = bi as f64 / (n_bal + 1) as f64;
                let pb = lerp3(p0, p1, tb);
                let z_lo1 = pb[2] + 0.05_f64.min(0.2 * h_mid);
                let z_hi1 = pb[2] + h_mid - 0.85 * r;
                if z_hi1 > z_lo1 + 1e-4 {
                    append_tube(&mut out, [pb[0], pb[1], z_lo1], [pb[0], pb[1], z_hi1], 0.45 * r);
                }
                let z_lo2 = pb[2] + h_mid + 0.85 * r;
                let z_hi2 = pb[2] + h_post;
                if z_hi2 > z_lo2 + 1e-4 {
                    append_tube(&mut out, [pb[0], pb[1], z_lo2], [pb[0], pb[1], z_hi2], 0.45 * r);
                }
            }
        }
    }
    (!out.triangles.is_empty()).then_some(out)
}

fn build_stair_railing(
    flights: &[FlightSpec],
    sides: &[f64],
    height: f64,
    post_spacing: f64,
    r: f64,
) -> Option<Mesh> {
    if flights.is_empty() || sides.is_empty() {
        return None;
    }
    let mut out = Mesh::default();
    let h_axis = (height - r).max(2.0 * r);

    for &side_sign in sides {
        let mut prev_top: Option<([f64; 3], f64)> = None;
        for f in flights {
            let y_off = side_sign * (f.width / 2.0 - r).max(0.0);
            let rail_a = f.local_point(0.0, y_off, f.z_nosing_line(0.0) + h_axis);
            let rail_b = f.local_point(f.run_end, y_off, f.z_nosing_line(f.run_end) + h_axis);
            append_tube(&mut out, rail_a, rail_b, r);

            // Connect handrail smoothly across an intermediate landing when consecutive flights align.
            if let Some((prev_b, prev_z_floor)) = prev_top {
                let gap = dist3(prev_b, rail_a);
                if gap > 2.5 * r && gap <= 4.0 && (f.z0 - prev_z_floor).abs() <= 2.0 * f.rh + 1e-3 {
                    let trim = (1.1 * r / gap).min(0.4);
                    append_tube(&mut out, lerp3(prev_b, rail_a, trim), lerp3(prev_b, rail_a, 1.0 - trim), 0.9 * r);
                }
            }
            prev_top = Some((rail_b, f.z0 + f.risers as f64 * f.rh));

            // Select post treads spaced <= post_spacing along the flight run.
            let step_stride = ((post_spacing / f.tread).floor() as u64).max(1);
            let mut post_steps: Vec<u64> = Vec::new();
            let mut k = 1u64;
            while k < f.risers {
                post_steps.push(k);
                k += step_stride;
            }
            post_steps.push(f.risers);
            post_steps.dedup();

            let post_base = |step: u64, s_mid: f64| -> f64 {
                let z_tread = f.z0 + step as f64 * f.rh;
                match f.structure {
                    StairStructure::OpenRiser => z_tread
                        .max(f.z_nosing_line((s_mid - r).max(0.0)))
                        .max(f.z_nosing_line((s_mid + r).min(f.run_end))),
                    _ => z_tread,
                }
            };

            // Place posts and intermediate balusters centered on horizontal treads (zero tread/stringer penetration).
            for step in 1..=f.risers {
                let (x0, x1) = (f.x_step(step - 1), f.x_step(step));
                if x1 - x0 <= 2.0 * r {
                    continue;
                }
                let s_mid = 0.5 * (x0 + x1);
                let z_tread = post_base(step, s_mid);
                let z_handrail = f.z_nosing_line(s_mid) + h_axis;
                let z_post_top = z_handrail - 1.15 * r;
                if z_post_top <= z_tread + 1e-3 {
                    continue;
                }
                if post_steps.contains(&step) {
                    append_tube(
                        &mut out,
                        f.local_point(s_mid, y_off, z_tread),
                        f.local_point(s_mid, y_off, z_post_top),
                        r,
                    );
                } else {
                    let z_mid = 0.5 * (z_tread + z_post_top);
                    if z_mid - 0.85 * r > z_tread + 1e-3 {
                        append_tube(
                            &mut out,
                            f.local_point(s_mid, y_off, z_tread),
                            f.local_point(s_mid, y_off, z_mid - 0.85 * r),
                            0.45 * r,
                        );
                    }
                    if z_post_top > z_mid + 0.85 * r + 1e-3 {
                        append_tube(
                            &mut out,
                            f.local_point(s_mid, y_off, z_mid + 0.85 * r),
                            f.local_point(s_mid, y_off, z_post_top),
                            0.45 * r,
                        );
                    }
                }
            }

            // Sloped mid-rail segments between consecutive post treads.
            for win in post_steps.windows(2) {
                let s0 = 0.5 * (f.x_step(win[0] - 1) + f.x_step(win[0]));
                let s1 = 0.5 * (f.x_step(win[1] - 1) + f.x_step(win[1]));
                if s1 - s0 <= 3.0 * r {
                    continue;
                }
                let z0 = 0.5 * (post_base(win[0], s0) + (f.z_nosing_line(s0) + h_axis - 1.15 * r));
                let z1 = 0.5 * (post_base(win[1], s1) + (f.z_nosing_line(s1) + h_axis - 1.15 * r));
                let p0 = f.local_point(s0, y_off, z0);
                let p1 = f.local_point(s1, y_off, z1);
                let trim = (1.15 * r / (s1 - s0)).min(0.4);
                append_tube(&mut out, lerp3(p0, p1, trim), lerp3(p0, p1, 1.0 - trim), 0.7 * r);
            }
        }
    }
    (!out.triangles.is_empty()).then_some(out)
}

fn build_railing(cx: &Cx, e: &Entity) -> Option<Built> {
    let height = num_or(cx, e, "height", 1.0)?;
    let post_spacing = num_or(cx, e, "post_spacing", 1.2)?;
    let rail_radius = num_or(cx, e, "rail_radius", 0.025)?;
    if !(height > 0.05 && post_spacing > 0.05 && rail_radius > 1e-4 && 2.5 * rail_radius < height) {
        return None;
    }

    let mut mesh = if let Some(path_val) = prop(cx, e, "path") {
        let flat = num_list(Some(&path_val))?;
        if flat.len() < 6 || flat.len() % 3 != 0 {
            return None;
        }
        let z_lvl = if e.props.contains_key("level") && !e.props.contains_key("stair") {
            elevation(cx, e, "level")?
        } else {
            0.0
        };
        let mut pts: Vec<[f64; 3]> = Vec::with_capacity(flat.len() / 3);
        for c in flat.chunks(3) {
            let p = [c[0], c[1], c[2] + z_lvl];
            if pts.last().map_or(true, |&q| dist3(p, q) > 1e-6) {
                pts.push(p);
            }
        }
        build_path_railing(&pts, height, post_spacing, rail_radius)?
    } else if e.props.contains_key("stair") {
        let stair_ent = target(cx, e, "stair", "Stair")?;
        let sides: &[f64] = match prop(cx, e, "side") {
            None => &[1.0, -1.0],
            Some(Value::Text(s)) => match s.as_str() {
                "left" => &[1.0],
                "right" => &[-1.0],
                "both" => &[1.0, -1.0],
                _ => return None,
            },
            _ => return None,
        };
        let flights = stair_flights_specs(cx, &stair_ent)?;
        build_stair_railing(&flights, sides, height, post_spacing, rail_radius)?
    } else {
        return None;
    };

    let mat = material::resolve(cx, e, "material", &[], PartRole::Railing);
    mesh.set_single_part(PartRole::Railing, 0);
    Some(Built::with_materials(e, Quantities::None, mesh, vec![mat]))
}
