//! Roofs, mitred `RoofPlane` assemblies, `RoofOpening` voids, `Chimney` stacks, multi-flight
//! `Stair`s (`StairFlight` + `StairLanding`), and parametric `Railing`s
//! (spec/schema.md, "Stairs & Railings", "Roofs, RoofPlanes & RoofOpenings", "Chimneys").

use std::sync::Arc;

use bim_doc::{Entity, EntityId, Value};
use bim_geom::{Point2, Point3, Polygon};

use crate::arch::Frame;
use crate::build::{elevation, num, num_list, num_or, prop, ring, target, Built, Cx, Quantities, WallIn};
use crate::material::{self, MaterialDef, PartRole};
use crate::mesh::{self, box_union, Aabb, Mesh, RoofClip, RoofPlaneClip};
use crate::poly2d::{self, Region2D};
use crate::query::{
    ChimneyFootprint, KindList, RoofOpeningsOfInput, RoofPlaneAutoVoids2D, RoofPlaneRawRegions2D,
    RoofPlaneRegions2D, RoofPlanesOfInput, StairFlightsOfInput, StairLandingsOfInput,
};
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

/// Curved barrel-vault profile metadata attached to a [`RoofPlaneSpec`].
#[derive(Clone)]
pub(crate) struct VaultSpec {
    pub radius: f64,
    pub u_run: [f64; 2],
    pub s_mid: f64,
    pub half_span: f64,
    pub h_spring: f64,
    pub z_spring: f64,
    pub half_angle: f64,
    pub arc_len: f64,
    pub segs: usize,
}

impl VaultSpec {
    #[inline]
    pub fn eval_s(&self, s: f64) -> f64 {
        let ds = (s - self.s_mid).clamp(-self.radius, self.radius);
        self.z_spring + (self.radius * self.radius - ds * ds).max(0.0).sqrt() - self.h_spring
    }
}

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
    pub vault: Option<VaultSpec>,
}

impl RoofPlaneSpec {
    #[inline]
    pub fn eval(&self, x: f64, y: f64) -> f64 {
        if let Some(v) = &self.vault {
            return v.eval_s(x * v.u_run[0] + y * v.u_run[1]);
        }
        self.z_base + self.gx * (x - self.x0) + self.gy * (y - self.y0)
    }

    /// Ratio of true curved/sloped surface area to projected horizontal plan area.
    #[inline]
    pub fn area_factor(&self) -> f64 {
        if let Some(v) = &self.vault {
            let span = (2.0 * v.half_span).max(1e-12);
            return v.arc_len / span;
        }
        (1.0 + self.slope * self.slope).sqrt()
    }
}

/// Deduplicates a flat `[x0, y0, ...]` boundary into its authored edge vertices (preserving edge
/// indices for `RoofPlane.anchor_edge`, dropping only consecutive/closing duplicates).
fn raw_boundary_vertices(boundary: &Value) -> Option<Vec<[f64; 2]>> {
    let flat = num_list(Some(boundary))?;
    if flat.len() < 6 || flat.len() % 2 != 0 {
        return None;
    }
    let pts: Vec<[f64; 2]> = flat.chunks(2).map(|c| [c[0], c[1]]).collect();
    let dedup = mesh::dedup_ring(pts);
    (dedup.len() >= 3).then_some(dedup)
}

/// Validates declarative `RoofPlane` v4 properties (`anchor_edge`, `eave_elevation` vs
/// `ridge_elevation`, and `vault_radius`).
pub(crate) fn diagnose_roof_plane_v4(cx: &Cx, e: &Entity) -> Option<crate::ModelDiagnostic> {
    let name = entity_name(e);
    let make = |code: &str, prop: &str, msg: String| crate::ModelDiagnostic {
        entity: name.clone(),
        code: code.to_string(),
        prop: Some(prop.to_string()),
        message: msg,
    };
    let has_eave = e.props.contains_key("eave_elevation");
    let has_ridge = e.props.contains_key("ridge_elevation");
    if has_eave && has_ridge {
        return Some(make(
            "geom.conflicting_props",
            "ridge_elevation",
            format!("RoofPlane `{name}`: `eave_elevation` and `ridge_elevation` are mutually exclusive"),
        ));
    }
    if let Some(boundary) = prop(cx, e, "boundary") {
        if let Some(raw_pts) = raw_boundary_vertices(&boundary) {
            if let Some(ae_v) = prop(cx, e, "anchor_edge") {
                match ae_v {
                    Value::Num(x) if x.is_finite() && x.fract() == 0.0 && x >= 0.0 && (x as usize) < raw_pts.len() => {}
                    _ => {
                        return Some(make(
                            "geom.invalid_anchor_edge",
                            "anchor_edge",
                            format!("RoofPlane `{name}`: `anchor_edge` must be an integer in 0..{}", raw_pts.len()),
                        ));
                    }
                }
            }
            if let Some(vr_v) = prop(cx, e, "vault_radius") {
                let angle = num_or(cx, e, "angle", 0.0).unwrap_or(0.0);
                let (ca, sa) = (angle.cos(), angle.sin());
                let (mut s_min, mut s_max) = (f64::INFINITY, f64::NEG_INFINITY);
                for &[x, y] in &raw_pts {
                    let s = x * ca + y * sa;
                    s_min = s_min.min(s);
                    s_max = s_max.max(s);
                }
                let half_span = 0.5 * (s_max - s_min);
                match vr_v {
                    Value::Num(r) if r.is_finite() && r > 0.0 && r >= half_span - 1e-6 => {}
                    Value::Num(r) => {
                        return Some(make(
                            "geom.invalid_vault_radius",
                            "vault_radius",
                            format!(
                                "RoofPlane `{name}`: `vault_radius` ({r:.3} m) must be >= half span ({half_span:.3} m)"
                            ),
                        ));
                    }
                    _ => {
                        return Some(make(
                            "geom.invalid_vault_radius",
                            "vault_radius",
                            format!("RoofPlane `{name}`: `vault_radius` must be a positive finite number"),
                        ));
                    }
                }
            }
        }
    }
    None
}

fn parse_plane_spec(cx: &Cx, e: &Entity, z_level: f64) -> Option<RoofPlaneSpec> {
    let boundary = prop(cx, e, "boundary")?;
    let raw_pts = raw_boundary_vertices(&boundary)?;
    let outer = ring(Some(&boundary))?;
    let slope = num(cx, e, "slope")?;
    let angle = num(cx, e, "angle")?;
    let thickness = num(cx, e, "thickness")?;
    let has_eave = e.props.contains_key("eave_elevation");
    let has_ridge = e.props.contains_key("ridge_elevation");
    if has_eave && has_ridge {
        return None;
    }
    let anchor_idx = match prop(cx, e, "anchor_edge") {
        None => 0usize,
        Some(Value::Num(x)) if x.is_finite() && x.fract() == 0.0 && x >= 0.0 && (x as usize) < raw_pts.len() => x as usize,
        Some(_) => return None,
    };
    if !(slope >= 0.0 && thickness > 0.0) || !z_level.is_finite() {
        return None;
    }
    let (ca, sa) = (angle.cos(), angle.sin());
    let u_run = [ca, sa];

    let vault = match prop(cx, e, "vault_radius") {
        None => None,
        Some(Value::Num(r)) if r.is_finite() && r > 0.0 => {
            let (mut s_min, mut s_max) = (f64::INFINITY, f64::NEG_INFINITY);
            for &[x, y] in &outer {
                let s = x * ca + y * sa;
                s_min = s_min.min(s);
                s_max = s_max.max(s);
            }
            let half_span = 0.5 * (s_max - s_min);
            if !(half_span > 1e-6) || r < half_span - 1e-6 {
                return None;
            }
            let s_mid = 0.5 * (s_min + s_max);
            let h_spring = (r * r - half_span * half_span).max(0.0).sqrt();
            let rise = r - h_spring;
            let z_spring = if has_ridge {
                let ridge_elev = num(cx, e, "ridge_elevation")?;
                z_level + ridge_elev - rise
            } else {
                let eave_elev = num_or(cx, e, "eave_elevation", 0.0)?;
                z_level + eave_elev
            };
            if !z_spring.is_finite() {
                return None;
            }
            let half_angle = (half_span / r).clamp(0.0, 1.0).asin();
            let arc_len = 2.0 * r * half_angle;
            let segs = ((2.0 * half_angle / 0.03).ceil() as usize).clamp(24, 96);
            Some(VaultSpec {
                radius: r,
                u_run,
                s_mid,
                half_span,
                h_spring,
                z_spring,
                half_angle,
                arc_len,
                segs,
            })
        }
        Some(_) => return None,
    };

    let (gx, gy) = (slope * ca, slope * sa);
    let p_a = raw_pts[anchor_idx];
    let p_b = raw_pts[(anchor_idx + 1) % raw_pts.len()];
    let pa_proj = p_a[0] * ca + p_a[1] * sa;
    let pb_proj = p_b[0] * ca + p_b[1] * sa;

    let (x0, y0, z_base) = if let Some(ref v) = vault {
        (v.s_mid * ca, v.s_mid * sa, v.z_spring)
    } else if has_ridge {
        let ridge_elev = num(cx, e, "ridge_elevation")?;
        let anchor = if pb_proj > pa_proj { p_b } else { p_a };
        (anchor[0], anchor[1], z_level + ridge_elev)
    } else {
        let eave_elev = num_or(cx, e, "eave_elevation", 0.0)?;
        let anchor = if pb_proj < pa_proj { p_b } else { p_a };
        (anchor[0], anchor[1], z_level + eave_elev)
    };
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
        vault,
    })
}

/// Collects all valid `RoofPlaneSpec`s of `Roof` `roof_ent` (or a single standalone plane when
/// `roof_ent` has no `RoofPlane` children and carries legacy `boundary` props directly).
fn roof_plane_specs_at(cx: &Cx, roof_ent: &Arc<Entity>, z_level: f64) -> Option<(Vec<RoofPlaneSpec>, bool)> {
    let child_ids = cx.db.input::<RoofPlanesOfInput>(&roof_ent.id).unwrap_or_default();
    if !child_ids.is_empty() {
        let specs: Vec<RoofPlaneSpec> = child_ids
            .iter()
            .filter_map(|id| cx.get(*id))
            .filter(|pe| pe.kind == "RoofPlane")
            .filter_map(|pe| parse_plane_spec(cx, &pe, z_level))
            .collect();
        return Some((specs, true));
    }
    if let Some(spec) = parse_plane_spec(cx, roof_ent, z_level) {
        return Some((vec![spec], false));
    }
    Some((Vec::new(), true))
}

fn roof_plane_specs(cx: &Cx, roof_ent: &Arc<Entity>) -> Option<(f64, Vec<RoofPlaneSpec>, bool)> {
    let z_level = elevation(cx, roof_ent, "level")?;
    let (specs, has_children) = roof_plane_specs_at(cx, roof_ent, z_level)?;
    Some((z_level, specs, has_children))
}

/// Stratum 1 elevation-independent clipped 2D rings and authored `RoofOpening` holes of a
/// `RoofPlane` or standalone `Roof` (zero dependency on `Elevation` or Stratum 2).
#[derive(Debug, Clone, PartialEq)]
pub struct RoofPlaneRaw2DData {
    pub clipped_rings: Vec<Vec<[f64; 2]>>,
    pub opening_holes: Vec<Vec<[f64; 2]>>,
    pub regions: Vec<Region2D>,
}

/// Body of [`crate::query::RoofPlaneRawRegions2D`]: computes clipped 2D rings minus
/// `RoofOpening`s at `z_level = 0.0` (Stratum 1, zero cross-element dependencies).
pub(crate) fn roof_plane_raw_regions_2d(cx: &Cx, id: EntityId) -> Option<RoofPlaneRaw2DData> {
    let e = cx.get(id)?;
    match e.kind.as_str() {
        "Roof" => {
            let (specs, has_children) = roof_plane_specs_at(cx, &e, 0.0)?;
            if has_children {
                return None;
            }
            let spec = specs.first()?;
            let clipped_rings = vec![spec.outer.clone()];
            let opening_holes = roof_opening_holes(cx, id);
            let regions = subtract_roof_openings(&clipped_rings, &opening_holes);
            Some(RoofPlaneRaw2DData { clipped_rings, opening_holes, regions })
        }
        "RoofPlane" => {
            let roof_ent = target(cx, &e, "roof", "Roof")?;
            let (specs, _) = roof_plane_specs_at(cx, &roof_ent, 0.0)?;
            let idx = specs.iter().position(|s| s.id == id)?;
            let all_rings: Vec<Vec<Vec<[f64; 2]>>> = (0..specs.len()).map(|i| clipped_plane_rings(i, &specs)).collect();
            let clipped_rings = all_rings[idx].clone();
            if clipped_rings.is_empty() {
                return Some(RoofPlaneRaw2DData {
                    clipped_rings,
                    opening_holes: Vec::new(),
                    regions: Vec::new(),
                });
            }
            let mut opening_holes = roof_opening_holes(cx, roof_ent.id);
            opening_holes.extend(roof_opening_holes(cx, id));
            let regions = subtract_roof_openings(&clipped_rings, &opening_holes);
            Some(RoofPlaneRaw2DData { clipped_rings, opening_holes, regions })
        }
        _ => None,
    }
}

/// Body of [`crate::query::RoofPlaneRawFootprint`]: Stratum 1 world-XY rings, slope coefficients,
/// and Z bounds of a `RoofPlane` or standalone `Roof`. Zero penetrator dependencies.
pub(crate) fn roof_plane_raw_footprint(
    cx: &Cx,
    id: EntityId,
) -> Option<crate::host_graph::RoofPlaneRawFootprintData> {
    let e = cx.get(id)?;
    let (roof_id, is_standalone, spec, clipped_rings) = match e.kind.as_str() {
        "Roof" => {
            let roof_rc = cx.get(id)?;
            let (_, specs, has_children) = roof_plane_specs(cx, &roof_rc)?;
            if has_children {
                return None;
            }
            let spec = specs.first()?.clone();
            let raw = cx.db.get::<RoofPlaneRawRegions2D>(&id).as_ref().clone()?;
            (id, true, spec, raw.clipped_rings.clone())
        }
        "RoofPlane" => {
            let roof_ent = target(cx, &e, "roof", "Roof")?;
            let (_, specs, _) = roof_plane_specs(cx, &roof_ent)?;
            let spec = specs.iter().find(|s| s.id == id)?.clone();
            let raw = cx.db.get::<RoofPlaneRawRegions2D>(&id).as_ref().clone()?;
            (roof_ent.id, false, spec, raw.clipped_rings.clone())
        }
        _ => return None,
    };
    if clipped_rings.is_empty() {
        return None;
    }
    let mut bbox = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut z_bottom = f64::INFINITY;
    let mut z_top = f64::NEG_INFINITY;
    for r in &clipped_rings {
        for &[x, y] in r {
            bbox[0] = bbox[0].min(x);
            bbox[1] = bbox[1].min(y);
            bbox[2] = bbox[2].max(x);
            bbox[3] = bbox[3].max(y);
            let z = spec.eval(x, y);
            z_bottom = z_bottom.min(z);
            z_top = z_top.max(z + spec.thickness);
        }
    }
    if let Some(v) = &spec.vault {
        let crown = v.z_spring + (v.radius - v.h_spring);
        z_top = z_top.max(crown + spec.thickness);
        z_bottom = z_bottom.min(v.z_spring);
    }
    Some(crate::host_graph::RoofPlaneRawFootprintData {
        id,
        roof_id,
        is_standalone,
        rings: clipped_rings,
        bbox,
        z_bottom,
        z_top,
        thickness: spec.thickness,
        x0: spec.x0,
        y0: spec.y0,
        gx: spec.gx,
        gy: spec.gy,
        z_base: spec.z_base,
    })
}

/// Body of [`crate::query::RoofPlaneRegions2D`]: Stratum 3 final 2D regions subtracting both
/// authored `RoofOpening`s (Stratum 1) and `HostInterfaceGraph` auto-voids (Stratum 2).
/// Pure `Level.elevation` shifts hit early-cutoff on `RoofPlaneAutoVoids2D` (zero booleans).
pub(crate) fn roof_plane_regions_2d(cx: &Cx, id: EntityId) -> Option<Vec<Region2D>> {
    let raw = cx.db.get::<RoofPlaneRawRegions2D>(&id).as_ref().clone()?;
    if raw.clipped_rings.is_empty() {
        return Some(Vec::new());
    }
    let auto_voids = cx.db.get::<RoofPlaneAutoVoids2D>(&id);
    if auto_voids.is_empty() {
        return Some(raw.regions.clone());
    }
    let mut holes = Vec::with_capacity(raw.opening_holes.len() + auto_voids.len());
    holes.extend(raw.opening_holes.iter().cloned());
    holes.extend(auto_voids.iter().cloned());
    Some(subtract_roof_openings(&raw.clipped_rings, &holes))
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
    if pa.vault.is_some() {
        return vec![pa.outer.clone()];
    }
    let mut cuts: Vec<[f64; 3]> = Vec::new();
    for (j, pb) in specs.iter().enumerate() {
        if j == idx || pb.vault.is_some() {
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

fn explicit_or_builtin(cx: &Cx, e: &Entity, key: &str, fb: MaterialDef) -> MaterialDef {
    material::material_entity(cx, e.props.get(key))
        .map(|m| MaterialDef::from_entity(&m, &fb))
        .unwrap_or(fb)
}

/// Computes the signed tangent offset `s` at corner `p` so the line `p + u*out_n + s*t`
/// meets the adjacent edge's offset line `p + u*adj_n` (exact bisector mitre for any angle
/// and both outward `u > 0` and inward `u < 0`).
fn mitre_offset(u: f64, out_n: [f64; 2], t: [f64; 2], adj_n: [f64; 2], max_s: f64) -> f64 {
    let denom = t[0] * adj_n[0] + t[1] * adj_n[1];
    if denom.abs() <= 1e-4 {
        return 0.0;
    }
    let dot_n = out_n[0] * adj_n[0] + out_n[1] * adj_n[1];
    (u * (1.0 - dot_n) / denom).clamp(-max_s, max_s)
}

/// Finds the outward normal of an eave/gable edge adjacent to `corner` on either the same
/// plane `idx` or a sibling `RoofPlane` (for clean hip-roof corners with zero overlap).
fn adjacent_sibling_eave_normal(
    corner: [f64; 2],
    exclude_n: [f64; 2],
    idx: usize,
    specs: &[RoofPlaneSpec],
    all_rings: &[Vec<Vec<[f64; 2]>>],
) -> Option<[f64; 2]> {
    for (j, rings) in all_rings.iter().enumerate() {
        if j == idx {
            continue;
        }
        let down_j = [-specs[j].angle.cos(), -specs[j].angle.sin()];
        for r in rings {
            let n = r.len();
            for e in 0..n {
                let (a, b) = (r[e], r[(e + 1) % n]);
                let da = (a[0] - corner[0]).hypot(a[1] - corner[1]);
                let db = (b[0] - corner[0]).hypot(b[1] - corner[1]);
                if da > 1e-4 && db > 1e-4 {
                    continue;
                }
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let len = dx.hypot(dy);
                if len <= 1e-5 {
                    continue;
                }
                let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                if edge_is_shared_with_sibling(mid, j, all_rings) {
                    continue;
                }
                let out_n = [dy / len, -dx / len];
                let is_eave_or_gable = if specs[j].slope > 1e-9 {
                    out_n[0] * down_j[0] + out_n[1] * down_j[1] > -0.5
                } else {
                    true
                };
                if !is_eave_or_gable {
                    continue;
                }
                let dot = out_n[0] * exclude_n[0] + out_n[1] * exclude_n[1];
                if dot < 0.99 && dot > -0.99 {
                    return Some(out_n);
                }
            }
        }
    }
    None
}

#[derive(Clone, Copy)]
struct ActiveEdge {
    idx: usize,
    p0: [f64; 2],
    p1: [f64; 2],
    t: [f64; 2],
    len: f64,
    out_n: [f64; 2],
    kind: u8, // 0 = fascia, 1 = bargeboard
}

/// Builds a single closed watertight mesh by sweeping a 2D `(u_out, dz)` profile continuously
/// along a chain of consecutive boundary edges, sharing one mitred vertex ring at each interior
/// corner (zero internal cap faces, zero corner overlaps).
#[allow(clippy::too_many_arguments)]
fn sweep_mitred_chain(
    spec: &RoofPlaneSpec,
    chain: &[ActiveEdge],
    closed_loop: bool,
    profile: &[[f64; 2]],
    start_adj_n: Option<[f64; 2]>,
    end_adj_n: Option<[f64; 2]>,
    end_inset: f64,
    horizontal_in_u: bool,
) -> Option<Mesh> {
    let m = profile.len();
    let ne = chain.len();
    if m < 3 || ne == 0 {
        return None;
    }
    let poly2 = Polygon::new(profile.iter().map(|&[u, z]| Point2::new(u, z)).collect());
    let cap_tris = poly2.triangulate();
    if cap_tris.is_empty() {
        return None;
    }

    let n_rings = if closed_loop { ne } else { ne + 1 };
    let mut positions = Vec::with_capacity(n_rings * m);

    let ring_at = |positions: &mut Vec<Point3>, p: [f64; 2], edge: &ActiveEdge, adj_n: Option<[f64; 2]>, inset_dir: f64| {
        let max_s = 0.48 * edge.len;
        let z_ref = spec.eval(p[0], p[1]);
        for &[u, dz] in profile {
            let s = match adj_n {
                Some(an) => mitre_offset(u, edge.out_n, edge.t, an, max_s),
                None => 0.0,
            } + inset_dir * end_inset;
            let px = p[0] + u * edge.out_n[0] + s * edge.t[0];
            let py = p[1] + u * edge.out_n[1] + s * edge.t[1];
            let z = if horizontal_in_u { z_ref } else { spec.eval(px, py) };
            positions.push(Point3::new(px, py, z + dz));
        }
    };

    if closed_loop {
        for i in 0..ne {
            let prev = &chain[(i + ne - 1) % ne];
            let curr = &chain[i];
            ring_at(&mut positions, curr.p0, curr, Some(prev.out_n), 0.0);
        }
    } else {
        let first = &chain[0];
        ring_at(&mut positions, first.p0, first, start_adj_n, if start_adj_n.is_none() { 1.0 } else { 0.0 });
        for i in 1..ne {
            let prev = &chain[i - 1];
            let curr = &chain[i];
            ring_at(&mut positions, curr.p0, curr, Some(prev.out_n), 0.0);
        }
        let last = &chain[ne - 1];
        ring_at(&mut positions, last.p1, last, end_adj_n, if end_adj_n.is_none() { -1.0 } else { 0.0 });
    }

    let mu = m as u32;
    let seg_count = if closed_loop { ne } else { ne };
    let mut triangles = Vec::with_capacity(seg_count * m * 2 + if closed_loop { 0 } else { cap_tris.len() * 2 });
    for i in 0..seg_count {
        let r0 = (i as u32) * mu;
        let r1 = (((i + 1) % n_rings) as u32) * mu;
        for j in 0..mu {
            let jn = (j + 1) % mu;
            triangles.push([r0 + j, r0 + jn, r1 + jn]);
            triangles.push([r0 + j, r1 + jn, r1 + j]);
        }
    }
    if !closed_loop {
        let r_end = ((n_rings - 1) as u32) * mu;
        for t in cap_tris {
            let [a, b, c] = t.map(|i| i as u32);
            triangles.push([a, c, b]);
            triangles.push([r_end + a, r_end + b, r_end + c]);
        }
    }

    let mut out = Mesh::new(positions, triangles);
    if out.volume() < 0.0 {
        for t in &mut out.triangles {
            t.swap(1, 2);
        }
    }
    (out.volume() > 1e-12).then_some(out)
}

/// Splits `active` edges (in CCW order around ring of length `n_ring`) into maximal consecutive
/// chains sharing the same `kind` (if `split_by_kind` is true). Returns `(chain, is_closed_loop)`.
fn group_edge_chains(active: &[ActiveEdge], n_ring: usize, split_by_kind: bool) -> Vec<(Vec<ActiveEdge>, bool)> {
    if active.is_empty() {
        return Vec::new();
    }
    let same_grp = |a: &ActiveEdge, b: &ActiveEdge| {
        (a.idx + 1) % n_ring == b.idx && (!split_by_kind || a.kind == b.kind)
    };
    if active.len() == n_ring && active.iter().enumerate().all(|(i, e)| same_grp(e, &active[(i + 1) % n_ring])) {
        return vec![(active.to_vec(), true)];
    }
    let mut chains: Vec<Vec<ActiveEdge>> = Vec::new();
    for &ae in active {
        if let Some(last_chain) = chains.last_mut() {
            if same_grp(last_chain.last().unwrap(), &ae) {
                last_chain.push(ae);
                continue;
            }
        }
        chains.push(vec![ae]);
    }
    if chains.len() >= 2 && same_grp(chains.last().unwrap().last().unwrap(), &chains[0][0]) {
        let tail = chains.pop().unwrap();
        let mut merged = tail;
        merged.extend(chains.remove(0));
        chains.insert(0, merged);
    }
    chains.into_iter().map(|c| (c, false)).collect()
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

/// Clips a convex 2D polygon against the half-plane `dot(p, u_run) >= s_cut` (keep_pos = true)
/// or `dot(p, u_run) <= s_cut` (keep_pos = false), using canonical edge ordering so neighboring
/// triangles produce bit-identical split vertices (zero T-junctions).
fn clip_poly_s(poly: &[[f64; 2]], u_run: [f64; 2], s_cut: f64, keep_pos: bool) -> Vec<[f64; 2]> {
    let sign = if keep_pos { 1.0 } else { -1.0 };
    let val = |p: [f64; 2]| sign * (p[0] * u_run[0] + p[1] * u_run[1] - s_cut);
    let n = poly.len();
    let mut out = Vec::with_capacity(n + 1);
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let va = val(a);
        let vb = val(b);
        if va >= -1e-12 {
            out.push(a);
        }
        if (va >= -1e-12) != (vb >= -1e-12) {
            // Canonicalize endpoint order for exact bit-identical shared edge splits.
            let (p0, p1, f0, f1) = if (a[0], a[1]) <= (b[0], b[1]) {
                (a, b, va, vb)
            } else {
                (b, a, vb, va)
            };
            let denom = f0 - f1;
            let t = if denom.abs() > 1e-18 { (f0 / denom).clamp(0.0, 1.0) } else { 0.5 };
            out.push([p0[0] + t * (p1[0] - p0[0]), p0[1] + t * (p1[1] - p0[1])]);
        }
    }
    mesh::dedup_ring(out)
}

/// Extrudes a barrel-vault [`RoofPlaneSpec`] over an arbitrary 2D [`Region2D`] (honoring
/// `RoofOpening`s and Stratum 2 auto-voids) as a guaranteed closed outward 2-manifold mesh.
fn extrude_vault_region(spec: &RoofPlaneSpec, vault: &VaultSpec, region: &Region2D) -> Option<Mesh> {
    let norm_holes: Vec<Vec<[f64; 2]>> = region
        .holes
        .iter()
        .filter_map(|h| poly2d::normalize_ccw(h.clone()))
        .collect();
    let poly = Polygon::with_holes(
        region.outer.iter().map(|&[x, y]| Point2::new(x, y)).collect(),
        norm_holes.iter().map(|h| h.iter().map(|&[x, y]| Point2::new(x, y)).collect()).collect(),
    );
    let base_tris = poly.triangulate();
    if base_tris.is_empty() {
        return None;
    }
    let flat = poly.vertices();

    // Space strip breakpoints uniformly in vault angle for smooth curvature near springing edges.
    let mut s_cuts: Vec<f64> = Vec::with_capacity(vault.segs.saturating_sub(1));
    for k in 1..vault.segs {
        let theta = -vault.half_angle + 2.0 * vault.half_angle * (k as f64 / vault.segs as f64);
        s_cuts.push(vault.s_mid + vault.radius * theta.sin());
    }

    // Split every base triangle along all crossed `s_cuts`.
    let mut cells: Vec<Vec<[f64; 2]>> = Vec::with_capacity(base_tris.len() * 4);
    for t in base_tris {
        let tri = vec![
            [flat[t[0]].x, flat[t[0]].y],
            [flat[t[1]].x, flat[t[1]].y],
            [flat[t[2]].x, flat[t[2]].y],
        ];
        let s_lo = tri.iter().map(|p| p[0] * vault.u_run[0] + p[1] * vault.u_run[1]).fold(f64::INFINITY, f64::min);
        let s_hi = tri.iter().map(|p| p[0] * vault.u_run[0] + p[1] * vault.u_run[1]).fold(f64::NEG_INFINITY, f64::max);
        let mut cur = tri;
        for &sc in &s_cuts {
            if sc <= s_lo + 1e-8 || sc >= s_hi - 1e-8 {
                continue;
            }
            let left = clip_poly_s(&cur, vault.u_run, sc, false);
            let right = clip_poly_s(&cur, vault.u_run, sc, true);
            if left.len() >= 3 && mesh::ring_area(&left) > 1e-13 {
                cells.push(left);
            }
            if right.len() >= 3 && mesh::ring_area(&right) > 1e-13 {
                cur = right;
            } else {
                cur.clear();
                break;
            }
        }
        if cur.len() >= 3 && mesh::ring_area(&cur) > 1e-13 {
            cells.push(cur);
        }
    }
    if cells.is_empty() {
        return None;
    }

    // Intern 2D vertices on a 1e-9 grid so adjacent clipped strips share exact vertex indices.
    let mut grid: std::collections::HashMap<(i64, i64), Vec<u32>> = std::collections::HashMap::new();
    let mut pts2: Vec<[f64; 2]> = Vec::new();
    let eps = 1e-8_f64;
    let mut intern = |p: [f64; 2]| -> u32 {
        let cx = (p[0] / eps).floor() as i64;
        let cy = (p[1] / eps).floor() as i64;
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(bucket) = grid.get(&(cx + dx, cy + dy)) {
                    for &idx in bucket {
                        let q = pts2[idx as usize];
                        if (q[0] - p[0]).hypot(q[1] - p[1]) <= eps {
                            return idx;
                        }
                    }
                }
            }
        }
        let id = pts2.len() as u32;
        pts2.push(p);
        grid.entry((cx, cy)).or_default().push(id);
        id
    };

    let mut raw_idx_cells: Vec<Vec<u32>> = Vec::with_capacity(cells.len());
    for cell in &cells {
        let mut ring_ids: Vec<u32> = Vec::with_capacity(cell.len());
        for &p in cell {
            let id = intern(p);
            if ring_ids.last().copied() != Some(id) {
                ring_ids.push(id);
            }
        }
        while ring_ids.len() > 1 && ring_ids.first() == ring_ids.last() {
            ring_ids.pop();
        }
        if ring_ids.len() >= 3 {
            raw_idx_cells.push(ring_ids);
        }
    }
    drop(intern);
    let mut idx_cells: Vec<Vec<u32>> = Vec::with_capacity(raw_idx_cells.len());
    for mut ring_ids in raw_idx_cells {
        let area = mesh::ring_area(&ring_ids.iter().map(|&i| pts2[i as usize]).collect::<Vec<_>>());
        if area > 1e-13 {
            idx_cells.push(ring_ids);
        } else if area < -1e-13 {
            ring_ids.reverse();
            idx_cells.push(ring_ids);
        }
    }
    if idx_cells.is_empty() {
        return None;
    }

    // Conform any split vertex lying strictly inside a neighboring cell edge to eliminate T-junctions.
    let mut edges: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
    for c in &idx_cells {
        for e in 0..c.len() {
            edges.insert((c[e], c[(e + 1) % c.len()]));
        }
    }

    let n2 = pts2.len() as u32;
    let mut positions = Vec::with_capacity(pts2.len() * 2);
    for &[x, y] in &pts2 {
        positions.push(Point3::new(x, y, vault.eval_s(x * vault.u_run[0] + y * vault.u_run[1])));
    }
    for &[x, y] in &pts2 {
        positions.push(Point3::new(x, y, vault.eval_s(x * vault.u_run[0] + y * vault.u_run[1]) + spec.thickness));
    }

    let mut triangles = Vec::new();
    for c in &idx_cells {
        for k in 1..(c.len() - 1) {
            let (a, b, d) = (c[0], c[k], c[k + 1]);
            triangles.push([a + n2, b + n2, d + n2]); // top (+z)
            triangles.push([a, d, b]); // bottom (-z)
        }
        for e in 0..c.len() {
            let (u, v) = (c[e], c[(e + 1) % c.len()]);
            if !edges.contains(&(v, u)) {
                triangles.push([u, v, v + n2]);
                triangles.push([u, v + n2, u + n2]);
            }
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

/// Extrudes a 2D [`Region2D`] (CCW outer ring + CW holes) vertically between
/// `zb(x, y) = spec.eval(x, y)` and `zb + spec.thickness` as a closed 2-manifold mesh.
fn extrude_sloped_region(spec: &RoofPlaneSpec, region: &Region2D) -> Option<Mesh> {
    if let Some(ref vault) = spec.vault {
        return extrude_vault_region(spec, vault, region);
    }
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

/// Returns the overlapping collinear segment between `(a, b)` and `(c, d)`, if longer than `1e-3`.
fn collinear_overlap(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Option<([f64; 2], [f64; 2])> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy);
    if len <= 1e-4 {
        return None;
    }
    let (ux, uy) = (dx / len, dy / len);
    let dist = |p: [f64; 2]| (-(p[0] - a[0]) * uy + (p[1] - a[1]) * ux).abs();
    if dist(c) > 1e-3 || dist(d) > 1e-3 {
        return None;
    }
    let proj = |p: [f64; 2]| (p[0] - a[0]) * ux + (p[1] - a[1]) * uy;
    let (pc, pd) = (proj(c), proj(d));
    let t0 = pc.min(pd).max(0.0);
    let t1 = pc.max(pd).min(len);
    if t1 - t0 <= 1e-3 {
        return None;
    }
    Some(([a[0] + t0 * ux, a[1] + t0 * uy], [a[0] + t1 * ux, a[1] + t1 * uy]))
}

/// Horizontal width of a chimney lead step-flashing collar extending past the shaft footprint.
const CHIMNEY_FLASHING_W: f64 = 0.06;

/// Builds profiled saddle ridge/hip cap tiles along shared ridge/hip edges (excluding valleys),
/// trimmed cleanly around any `RoofOpening` holes (with per-hole clearance margin).
fn build_ridge_caps(specs: &[RoofPlaneSpec], all_rings: &[Vec<Vec<[f64; 2]>>], holes: &[(Vec<[f64; 2]>, f64)]) -> Mesh {
    struct RidgeSeg {
        p0: [f64; 2],
        p1: [f64; 2],
        i: usize,
        j: usize,
    }
    let mut segs: Vec<RidgeSeg> = Vec::new();
    for i in 0..specs.len() {
        for j in (i + 1)..specs.len() {
            // Skip valleys (max-envelope mitres) and coplanar seams.
            if mitre_sign(&specs[i], &specs[j]) <= 0.0 {
                continue;
            }
            let dgx = specs[j].gx - specs[i].gx;
            let dgy = specs[j].gy - specs[i].gy;
            if dgx.hypot(dgy) <= 1e-6 {
                continue;
            }
            for ri in &all_rings[i] {
                for ei in 0..ri.len() {
                    let (a, b) = (ri[ei], ri[(ei + 1) % ri.len()]);
                    for rj in &all_rings[j] {
                        for ej in 0..rj.len() {
                            let (c, d) = (rj[ej], rj[(ej + 1) % rj.len()]);
                            if let Some((p0, p1)) = collinear_overlap(a, b, c, d) {
                                // Confirm roof top slopes drop or stay flat away from the shared line.
                                let mid = [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])];
                                let (ex, ey) = (p1[0] - p0[0], p1[1] - p0[1]);
                                let el = ex.hypot(ey);
                                let pn = [-ey / el, ex / el];
                                let z_mid_i = specs[i].eval(mid[0], mid[1]) + specs[i].thickness;
                                let z_mid_j = specs[j].eval(mid[0], mid[1]) + specs[j].thickness;
                                if (z_mid_i - z_mid_j).abs() > 0.05 {
                                    continue;
                                }
                                let z_mid = 0.5 * (z_mid_i + z_mid_j);
                                let eps = 0.05;
                                let zp = (specs[i].eval(mid[0] + eps * pn[0], mid[1] + eps * pn[1]) + specs[i].thickness)
                                    .min(specs[j].eval(mid[0] + eps * pn[0], mid[1] + eps * pn[1]) + specs[j].thickness);
                                let zm = (specs[i].eval(mid[0] - eps * pn[0], mid[1] - eps * pn[1]) + specs[i].thickness)
                                    .min(specs[j].eval(mid[0] - eps * pn[0], mid[1] - eps * pn[1]) + specs[j].thickness);
                                if zp > z_mid + 1e-4 || zm > z_mid + 1e-4 {
                                    continue;
                                }
                                let dup = segs.iter().any(|s| {
                                    let d0 = (s.p0[0] - p0[0]).hypot(s.p0[1] - p0[1]);
                                    let d1 = (s.p1[0] - p1[0]).hypot(s.p1[1] - p1[1]);
                                    let r0 = (s.p0[0] - p1[0]).hypot(s.p0[1] - p1[1]);
                                    let r1 = (s.p1[0] - p0[0]).hypot(s.p1[1] - p0[1]);
                                    (d0 < 1e-3 && d1 < 1e-3) || (r0 < 1e-3 && r1 < 1e-3)
                                });
                                if !dup {
                                    segs.push(RidgeSeg { p0, p1, i, j });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if segs.is_empty() {
        return Mesh::default();
    }

    // Group ridge endpoints to identify interior apex / T-ridge junctions (degree >= 2).
    let mut nodes: Vec<([f64; 2], f64, usize)> = Vec::new();
    let mut node_of = |pt: [f64; 2], z: f64| -> usize {
        if let Some((idx, entry)) = nodes.iter_mut().enumerate().find(|(_, (q, _, _))| (q[0] - pt[0]).hypot(q[1] - pt[1]) < 0.02) {
            entry.1 = entry.1.max(z);
            entry.2 += 1;
            idx
        } else {
            let idx = nodes.len();
            nodes.push((pt, z, 1));
            idx
        }
    };
    let mut seg_nodes: Vec<(usize, usize)> = Vec::with_capacity(segs.len());
    for s in &segs {
        let z0 = (specs[s.i].eval(s.p0[0], s.p0[1]) + specs[s.i].thickness)
            .max(specs[s.j].eval(s.p0[0], s.p0[1]) + specs[s.j].thickness);
        let z1 = (specs[s.i].eval(s.p1[0], s.p1[1]) + specs[s.i].thickness)
            .max(specs[s.j].eval(s.p1[0], s.p1[1]) + specs[s.j].thickness);
        seg_nodes.push((node_of(s.p0, z0), node_of(s.p1, z1)));
    }

    let mut out = Mesh::default();
    let w_half = 0.13;
    let t_cap = 0.04;
    let peak_lift = 0.002;
    let junction_trim = 0.145;

    for (idx, s) in segs.iter().enumerate() {
        let (dx, dy) = (s.p1[0] - s.p0[0], s.p1[1] - s.p0[1]);
        let len = dx.hypot(dy);
        if len <= 1e-4 {
            continue;
        }
        let (ux, uy) = (dx / len, dy / len);
        let (n0, n1) = seg_nodes[idx];
        let trim0 = if nodes[n0].2 >= 2 { junction_trim } else { 0.0 };
        let trim1 = if nodes[n1].2 >= 2 { junction_trim } else { 0.0 };
        if len <= trim0 + trim1 + 0.02 {
            continue;
        }
        let q0 = [s.p0[0] + trim0 * ux, s.p0[1] + trim0 * uy];
        let perp = [-uy, ux];
        let (si, sj) = (&specs[s.i], &specs[s.j]);
        let mp_i = si.gx * perp[0] + si.gy * perp[1];
        let mp_j = sj.gx * perp[0] + sj.gy * perp[1];
        let slope_plus = mp_i.min(mp_j).min(0.0);
        let slope_minus = (-mp_i).min(-mp_j).min(0.0);

        let prof: Vec<[f64; 2]> = vec![
            [-w_half, slope_minus * w_half + peak_lift],
            [0.0, peak_lift],
            [w_half, slope_plus * w_half + peak_lift],
            [w_half, slope_plus * w_half + peak_lift + t_cap],
            [0.55 * w_half, slope_plus * 0.55 * w_half + peak_lift + 1.35 * t_cap],
            [0.0, peak_lift + 1.6 * t_cap],
            [-0.55 * w_half, slope_minus * 0.55 * w_half + peak_lift + 1.35 * t_cap],
            [-w_half, slope_minus * w_half + peak_lift + t_cap],
        ];
        let poly2 = Polygon::new(prof.iter().map(|&[u, z]| Point2::new(u, z)).collect());
        let cap_tris = poly2.triangulate();
        if cap_tris.is_empty() {
            continue;
        }
        let m = prof.len();
        let mu = m as u32;
        let sub_len = len - trim0 - trim1;
        let mut occ: Vec<(f64, f64)> = Vec::new();
        for (h, margin) in holes {
            let (mut s_min, mut s_max) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut t_min, mut t_max) = (f64::INFINITY, f64::NEG_INFINITY);
            for &p in h {
                let dp = [p[0] - q0[0], p[1] - q0[1]];
                let t = dp[0] * ux + dp[1] * uy;
                let s = dp[0] * perp[0] + dp[1] * perp[1];
                s_min = s_min.min(s);
                s_max = s_max.max(s);
                t_min = t_min.min(t);
                t_max = t_max.max(t);
            }
            if s_max >= -(w_half + *margin) && s_min <= (w_half + *margin) {
                occ.push((t_min - *margin, t_max + *margin));
            }
        }
        for (ta, tb) in subtract_intervals(sub_len, &occ, 0.02) {
            let ra = [q0[0] + ta * ux, q0[1] + ta * uy];
            let rb = [q0[0] + tb * ux, q0[1] + tb * uy];
            let mut positions = Vec::with_capacity(m * 2);
            for &pt in &[ra, rb] {
                let z_top = (si.eval(pt[0], pt[1]) + si.thickness).max(sj.eval(pt[0], pt[1]) + sj.thickness);
                for &[u, dz] in &prof {
                    positions.push(Point3::new(pt[0] + u * perp[0], pt[1] + u * perp[1], z_top + dz));
                }
            }
            let mut triangles = Vec::with_capacity(cap_tris.len() * 2 + m * 2);
            for t in &cap_tris {
                let [a, b, c] = t.map(|k| k as u32);
                triangles.push([a, c, b]);
                triangles.push([mu + a, mu + b, mu + c]);
            }
            for k in 0..mu {
                let kn = (k + 1) % mu;
                triangles.push([k, kn, mu + kn]);
                triangles.push([k, mu + kn, mu + k]);
            }
            let mut piece = Mesh::new(positions, triangles);
            if piece.volume() < 0.0 {
                for t in &mut piece.triangles {
                    t.swap(1, 2);
                }
            }
            out.append(&piece);
        }
    }

    // Place neat closed 8-sided finial caps over interior ridge/hip junctions (strictly clear of trimmed caps and openings).
    for &(pt, z_apex, deg) in &nodes {
        if deg >= 2 && !holes.iter().any(|(h, margin)| point_in_or_near_ring(h, pt, 0.13 + *margin)) {
            let z0 = z_apex + peak_lift;
            if let Some(cap) = tapered_pot_mesh(pt[0], pt[1], z0, z0 + 0.075, 0.13, 0.07) {
                out.append(&cap);
            }
        }
    }
    out
}

/// Queries actual exterior wall faces inward from `dp_gutter` along `-out_n` and returns the
/// downpipe shaft centreline XY hugging the closest matching wall face (6 mm bracket clearance to
/// prevent hard clashes against masonry/floor edge tolerances while eliminating floating gaps).
fn nearest_exterior_wall_face(
    cx: &Cx,
    dp_gutter: [f64; 2],
    out_n: [f64; 2],
    z_top: f64,
    soffit_width: f64,
    r_dp: f64,
) -> Option<[f64; 2]> {
    let max_reach = (soffit_width + 1.0).max(1.5);
    let standoff = r_dp + 0.006;
    let mut best: Option<(f64, [f64; 2])> = None;
    for (_, wid) in cx.db.get::<KindList>(&"Wall".to_string()).iter() {
        let Some(w) = cx.db.get::<crate::query::WallInput>(wid).as_ref().clone() else { continue };
        let w_top = w.z0 + w.max_h();
        if w.z0 >= z_top - 0.1 || w_top <= z_top - 12.0 {
            continue;
        }
        let z_sample = (0.5 * (w.z0 + w_top.min(z_top)) - w.z0).max(0.0);
        let slant_shift = z_sample * w.slant_angle.tan();
        let (face_pt, inward_dist) = if let Some(arc) = &w.arc {
            let (_s, l, on, left_n) = arc.project_world(dp_gutter);
            let align = left_n[0] * out_n[0] + left_n[1] * out_n[1];
            if align.abs() < 0.7 {
                continue;
            }
            let face_sign = if align >= 0.0 { 1.0 } else { -1.0 };
            let face_l = face_sign * (0.5 * w.t) + slant_shift;
            let fp = [on[0] + face_l * left_n[0], on[1] + face_l * left_n[1]];
            let dist = (dp_gutter[0] - fp[0]) * out_n[0] + (dp_gutter[1] - fp[1]) * out_n[1];
            let _ = l;
            (fp, dist)
        } else {
            let perp_align = (w.u[0] * out_n[0] + w.u[1] * out_n[1]).abs();
            if perp_align > 0.35 {
                continue;
            }
            let rel = [dp_gutter[0] - w.a[0], dp_gutter[1] - w.a[1]];
            let s = rel[0] * w.u[0] + rel[1] * w.u[1];
            if s < -0.25 || s > w.len + 0.25 {
                continue;
            }
            let s_clamped = s.clamp(0.0, w.len);
            let face_sign = if w.left[0] * out_n[0] + w.left[1] * out_n[1] >= 0.0 { 1.0 } else { -1.0 };
            let face_l = face_sign * (0.5 * w.t) + slant_shift;
            let fp = w.place(s_clamped, face_l);
            let dist = (dp_gutter[0] - fp[0]) * out_n[0] + (dp_gutter[1] - fp[1]) * out_n[1];
            (fp, dist)
        };
        if inward_dist >= -0.15 && inward_dist <= max_reach {
            let dp_wall = [face_pt[0] + standoff * out_n[0], face_pt[1] + standoff * out_n[1]];
            if best.map_or(true, |(bd, _)| inward_dist.abs() < bd.abs()) {
                best = Some((inward_dist, dp_wall));
            }
        }
    }
    best.map(|(_, pt)| pt)
}

/// Samples actual local support elevation (`Site` graded terrain, ground/patio `Slab` top, or
/// protruding `Foundation` top) across the downpipe base footprint (`pt` ± `r_dp`), strictly below
/// `z_top - 0.1`, returning the highest valid surface so the bottom cap never dips into sloped grade.
fn support_elevation_at(cx: &Cx, pt: [f64; 2], r_dp: f64, z_top: f64, fallback_z: f64) -> f64 {
    let mut best: Option<f64> = None;
    let mut sample_pts = Vec::with_capacity(9);
    sample_pts.push(pt);
    for k in 0..8 {
        let a = std::f64::consts::TAU * (k as f64 / 8.0);
        sample_pts.push([pt[0] + r_dp * a.cos(), pt[1] + r_dp * a.sin()]);
    }
    for &sp in &sample_pts {
        if let Some(zt) = crate::site::sample_any_site_z(cx, sp[0], sp[1]) {
            if zt < z_top - 0.1 {
                best = Some(best.map_or(zt, |prev| prev.max(zt)));
            }
        }
    }
    for (_, sid) in cx.db.get::<KindList>(&"Slab".to_string()).iter() {
        let Some(sr) = cx.db.get::<crate::query::SlabRawFootprint>(sid).as_ref().clone() else { continue };
        if sr.z_bottom >= z_top - 0.1
            || pt[0] + r_dp < sr.bbox[0]
            || pt[0] - r_dp > sr.bbox[2]
            || pt[1] + r_dp < sr.bbox[1]
            || pt[1] - r_dp > sr.bbox[3]
        {
            continue;
        }
        for &sp in &sample_pts {
            if let Some(zs) = sr.top_z_at(sp[0], sp[1]) {
                if zs < z_top - 0.1 {
                    best = Some(best.map_or(zs, |prev| prev.max(zs)));
                }
            }
        }
    }
    // Check protruding strip/pad foundations directly beneath the downpipe footprint.
    for (_, fid) in cx.db.get::<KindList>(&"Foundation".to_string()).iter() {
        let Some(fe) = cx.get(*fid) else { continue };
        let Some(width) = num(cx, &fe, "width").filter(|&x| x > 0.0) else { continue };
        let depth = num_or(cx, &fe, "depth", 0.0).unwrap_or(0.0);
        let stepped = matches!(fe.props.get("stepped"), Some(Value::Bool(true)));
        match fe.props.get("kind") {
            Some(Value::Text(k)) if k == "strip" => {
                let Some(wall) = target(cx, &fe, "host", "Wall") else { continue };
                let Some(w) = cx.db.get::<crate::query::WallInput>(&wall.id).as_ref().clone() else { continue };
                let rel = [pt[0] - w.a[0], pt[1] - w.a[1]];
                let s = rel[0] * w.u[0] + rel[1] * w.u[1];
                let l = rel[0] * w.left[0] + rel[1] * w.left[1];
                if s >= -r_dp && s <= w.len + r_dp && l.abs() <= 0.5 * width + r_dp {
                    let f_top = if stepped {
                        let zt = crate::site::sample_any_site_z(cx, pt[0], pt[1]).unwrap_or(w.z0);
                        ((zt - depth) / crate::struct_geom::FOUNDATION_STEP_H).floor()
                            * crate::struct_geom::FOUNDATION_STEP_H
                    } else {
                        w.z0 - depth
                    };
                    if f_top < z_top - 0.1 {
                        best = Some(best.map_or(f_top, |prev| prev.max(f_top)));
                    }
                }
            }
            Some(Value::Text(k)) if k == "pad" => {
                let Some(col) = target(cx, &fe, "host", "Column") else { continue };
                let (Some(cx_p), Some(cy_p), Some(zb)) = (num(cx, &col, "x"), num(cx, &col, "y"), elevation(cx, &col, "base")) else { continue };
                let hw = 0.5 * width + r_dp;
                if (pt[0] - cx_p).abs() <= hw && (pt[1] - cy_p).abs() <= hw {
                    let f_top = zb - depth;
                    if f_top < z_top - 0.1 {
                        best = Some(best.map_or(f_top, |prev| prev.max(f_top)));
                    }
                }
            }
            _ => {}
        }
    }
    best.unwrap_or(fallback_z)
}

/// Builds wall- and terrain-aware rainwater downpipes dropping from eave gutters with swan-neck
/// returns hugging the actual host exterior wall face down to local `Site` terrain / patio `Slab`.
fn build_downpipes(
    cx: &Cx,
    specs: &[RoofPlaneSpec],
    all_rings: &[Vec<Vec<[f64; 2]>>],
    fascia_depth: f64,
    soffit_width: f64,
    has_gutter: bool,
    z_roof_level: f64,
) -> Mesh {
    let min_level = cx
        .db
        .get::<KindList>(&"Level".to_string())
        .iter()
        .filter_map(|(_, lid)| cx.elevation(*lid))
        .fold(f64::INFINITY, f64::min);
    let tf = 0.025;
    let u_dp = tf + 0.05;
    let r_dp = 0.038;
    let mut placed: Vec<[f64; 2]> = Vec::new();
    let mut out = Mesh::default();

    for (idx, spec) in specs.iter().enumerate() {
        let down = [-spec.angle.cos(), -spec.angle.sin()];
        for r in &all_rings[idx] {
            for k in 0..r.len() {
                let (p0, p1) = (r[k], r[(k + 1) % r.len()]);
                let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
                let len = dx.hypot(dy);
                if len <= 0.4 {
                    continue;
                }
                let mid = [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])];
                if edge_is_shared_with_sibling(mid, idx, all_rings) {
                    continue;
                }
                let out_n = [dy / len, -dx / len];
                let is_eave = if spec.vault.is_some() {
                    (out_n[0] * down[0] + out_n[1] * down[1]).abs() > 0.5
                } else if spec.slope > 1e-9 {
                    out_n[0] * down[0] + out_n[1] * down[1] > 0.5
                } else {
                    true
                };
                if !is_eave {
                    continue;
                }
                let (tx, ty) = (dx / len, dy / len);
                let inset = (soffit_width + 0.25).min(0.25 * len);
                let ends = [
                    [p0[0] + inset * tx + u_dp * out_n[0], p0[1] + inset * ty + u_dp * out_n[1]],
                    [p1[0] - inset * tx + u_dp * out_n[0], p1[1] - inset * ty + u_dp * out_n[1]],
                ];
                let z_base_eaves = [spec.eval(p0[0], p0[1]), spec.eval(p1[0], p1[1])];
                let fallback_pull_in = if soffit_width > 0.05 { (soffit_width - 0.05).max(0.0) + u_dp } else { 0.0 };
                for (dp_gutter, ze) in ends.into_iter().zip(z_base_eaves) {
                    let cover_t = 0.04_f64.min(spec.thickness * 0.35);
                    let z_top_gutter = (spec.thickness * 0.25).min(0.03).min(spec.thickness - cover_t);
                    let z_top = if has_gutter {
                        ze + z_top_gutter - 0.08 - 0.002
                    } else {
                        ze - fascia_depth - 0.002
                    };
                    let dp_wall = nearest_exterior_wall_face(cx, dp_gutter, out_n, z_top, soffit_width, r_dp)
                        .unwrap_or([dp_gutter[0] - fallback_pull_in * out_n[0], dp_gutter[1] - fallback_pull_in * out_n[1]]);
                    if placed.iter().any(|q| (q[0] - dp_wall[0]).hypot(q[1] - dp_wall[1]) < 0.5) {
                        continue;
                    }
                    let fallback_z = if min_level.is_finite() && min_level < z_top - 0.1 {
                        min_level
                    } else {
                        (z_roof_level.min(0.0)).min(z_top - 2.0)
                    };
                    let z_bot = support_elevation_at(cx, dp_wall, r_dp, z_top, fallback_z);
                    let horiz_offset = (dp_gutter[0] - dp_wall[0]).hypot(dp_gutter[1] - dp_wall[1]);
                    if z_top - z_bot > 0.1 {
                        let mesh_opt = if horiz_offset > 0.02 {
                            let z_neck = (ze - fascia_depth).min(z_top) - 0.04;
                            let z_elbow = z_neck - 0.28;
                            if z_elbow > z_bot + 0.15 && z_neck < z_top - 0.01 {
                                crate::segment::segment_polyline_mesh(
                                    &[
                                        [dp_gutter[0], dp_gutter[1], z_top],
                                        [dp_gutter[0], dp_gutter[1], z_neck],
                                        [dp_wall[0], dp_wall[1], z_elbow],
                                        [dp_wall[0], dp_wall[1], z_bot],
                                    ],
                                    Section::Round { diameter: 2.0 * r_dp },
                                )
                            } else {
                                segment_mesh([dp_wall[0], dp_wall[1], z_bot], [dp_wall[0], dp_wall[1], z_top], Section::Round { diameter: 2.0 * r_dp })
                            }
                        } else {
                            segment_mesh([dp_wall[0], dp_wall[1], z_bot], [dp_wall[0], dp_wall[1], z_top], Section::Round { diameter: 2.0 * r_dp })
                        };
                        if let Some(m) = mesh_opt {
                            out.append(&m);
                            placed.push(dp_wall);
                        }
                    }
                }
            }
        }
    }
    out
}

/// Slices a 2D polygon along the line `dot(pt, u_ridge) == s_ridge`, returning sorted `(s_run_lo, s_run_hi)` spans.
fn slice_ring_along_ridge(ring: &[[f64; 2]], u_ridge: [f64; 2], u_run: [f64; 2], s_ridge: f64) -> Vec<(f64, f64)> {
    let mut hits: Vec<f64> = Vec::new();
    let n = ring.len();
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        let ra = a[0] * u_ridge[0] + a[1] * u_ridge[1] - s_ridge;
        let rb = b[0] * u_ridge[0] + b[1] * u_ridge[1] - s_ridge;
        if (ra <= 0.0 && rb > 0.0) || (rb <= 0.0 && ra > 0.0) {
            let t = ra / (ra - rb);
            let px = a[0] + t * (b[0] - a[0]);
            let py = a[1] + t * (b[1] - a[1]);
            hits.push(px * u_run[0] + py * u_run[1]);
        }
    }
    hits.sort_by(f64::total_cmp);
    hits.chunks_exact(2)
        .filter_map(|c| (c[1] - c[0] > 0.05).then_some((c[0], c[1])))
        .collect()
}

/// Builds a closed 8-vertex timber prism in the `(u_ridge, u_run, z)` frame between `s_ridge ± mw/2`,
/// `s_run ∈ [run0, run1]`, with bottom/top elevations evaluated linearly at both run ends.
#[allow(clippy::too_many_arguments)]
fn timber_member_prism(
    u_ridge: [f64; 2],
    u_run: [f64; 2],
    s_ridge: f64,
    mw: f64,
    run0: f64,
    run1: f64,
    zb0: f64,
    zt0: f64,
    zb1: f64,
    zt1: f64,
) -> Option<Mesh> {
    if !(run1 > run0 + 0.01 && mw > 1e-3 && zt0 > zb0 + 1e-3 && zt1 > zb1 + 1e-3) {
        return None;
    }
    let hw = mw / 2.0;
    let pt = |sr: f64, su: f64, z: f64| Point3::new(sr * u_ridge[0] + su * u_run[0], sr * u_ridge[1] + su * u_run[1], z);
    let positions = vec![
        pt(s_ridge - hw, run0, zb0),
        pt(s_ridge + hw, run0, zb0),
        pt(s_ridge + hw, run1, zb1),
        pt(s_ridge - hw, run1, zb1),
        pt(s_ridge - hw, run0, zt0),
        pt(s_ridge + hw, run0, zt0),
        pt(s_ridge + hw, run1, zt1),
        pt(s_ridge - hw, run1, zt1),
    ];
    let triangles = vec![
        [0, 2, 1], [0, 3, 2], // bottom
        [4, 5, 6], [4, 6, 7], // top
        [0, 1, 5], [0, 5, 4], // start
        [2, 3, 7], [2, 7, 6], // end
        [1, 2, 6], [1, 6, 5], // +ridge side
        [3, 0, 4], [3, 4, 7], // -ridge side
    ];
    let mut m = Mesh::new(positions, triangles);
    if m.volume() < 0.0 {
        for t in &mut m.triangles {
            t.swap(1, 2);
        }
    }
    (m.volume() > 1e-12).then_some(m)
}

/// Builds parametric attic `framing` (`"rafters"` or Fink `"trusses"`), strictly inset `5 mm`
/// beneath the roof underside, inside any attached gable/eave walls, and clear of `RoofOpening`s.
#[allow(clippy::too_many_arguments)]
fn build_attic_framing(
    cx: &Cx,
    roof_id: EntityId,
    specs: &[RoofPlaneSpec],
    all_rings: &[Vec<Vec<[f64; 2]>>],
    holes: &[Vec<[f64; 2]>],
    mode: &str,
    rafter_spacing: f64,
    rafter_depth: f64,
) -> Mesh {
    if !matches!(mode, "rafters" | "trusses") || specs.is_empty() {
        return Mesh::default();
    }
    const INSET: f64 = 0.005; // 5 mm clearance below roof underside and inside gable walls.
    let mw = 0.05;
    let primary = specs
        .iter()
        .max_by(|a, b| {
            let aa = mesh::ring_area(&a.outer) * (if a.slope > 1e-6 { 1.0 } else { 0.01 });
            let ab = mesh::ring_area(&b.outer) * (if b.slope > 1e-6 { 1.0 } else { 0.01 });
            aa.total_cmp(&ab)
        })
        .unwrap();
    let u_run = [primary.angle.cos(), primary.angle.sin()];
    let u_ridge = [-u_run[1], u_run[0]];

    let mut r_min = f64::INFINITY;
    let mut r_max = f64::NEG_INFINITY;
    let mut u_min = f64::INFINITY;
    let mut u_max = f64::NEG_INFINITY;
    for rings in all_rings {
        for r in rings {
            for &p in r {
                let sr = p[0] * u_ridge[0] + p[1] * u_ridge[1];
                let su = p[0] * u_run[0] + p[1] * u_run[1];
                r_min = r_min.min(sr);
                r_max = r_max.max(sr);
                u_min = u_min.min(su);
                u_max = u_max.max(su);
            }
        }
    }
    if !(r_max - r_min > 0.2 && u_max - u_min > 0.2) {
        return Mesh::default();
    }

    // Inset framing envelope strictly inside attached gable/eave walls (if any).
    let mut frame_r_min = r_min + 0.05 + mw / 2.0;
    let mut frame_r_max = r_max - 0.05 - mw / 2.0;
    let mut frame_u_min = u_min + 0.05;
    let mut frame_u_max = u_max - 0.05;
    let span_r = r_max - r_min;
    let span_u = u_max - u_min;

    for (_, wid) in cx.db.get::<KindList>(&"Wall".to_string()).iter() {
        let Some(we) = cx.get(*wid) else { continue };
        let attached = matches!(
            prop(cx, &we, "top_attach"),
            Some(Value::List(items)) if items.iter().any(|v| matches!(v, Value::Ref(id) if *id == roof_id))
        );
        if !attached {
            continue;
        }
        let Some(w) = cx.db.get::<crate::query::WallInput>(wid).as_ref().clone() else { continue };
        let align_r = (w.u[0] * u_ridge[0] + w.u[1] * u_ridge[1]).abs();
        let align_u = (w.u[0] * u_run[0] + w.u[1] * u_run[1]).abs();
        let cx_w = 0.5 * (w.a[0] + w.b[0]);
        let cy_w = 0.5 * (w.a[1] + w.b[1]);
        if align_r < 0.25 {
            let sr = cx_w * u_ridge[0] + cy_w * u_ridge[1];
            if sr - r_min < 0.35 * span_r {
                frame_r_min = frame_r_min.max(sr + w.t / 2.0 + INSET + mw / 2.0);
            } else if r_max - sr < 0.35 * span_r {
                frame_r_max = frame_r_max.min(sr - w.t / 2.0 - INSET - mw / 2.0);
            }
        } else if align_u < 0.25 {
            let su = cx_w * u_run[0] + cy_w * u_run[1];
            if su - u_min < 0.35 * span_u {
                frame_u_min = frame_u_min.max(su + w.t / 2.0 + INSET);
            } else if u_max - su < 0.35 * span_u {
                frame_u_max = frame_u_max.min(su - w.t / 2.0 - INSET);
            }
        }
    }

    if frame_r_max < frame_r_min || frame_u_max - frame_u_min < 0.2 {
        return Mesh::default();
    }

    let eff_span = frame_r_max - frame_r_min;
    let spacing = rafter_spacing.max(0.15);
    let n_bays = ((eff_span / spacing).ceil() as usize).max(1).min(256);
    let mut stations: Vec<f64> = (0..=n_bays).map(|k| frame_r_min + eff_span * (k as f64) / (n_bays as f64)).collect();
    if eff_span < 1e-3 {
        stations.truncate(1);
    }

    let mut out = Mesh::default();
    let rd = rafter_depth.clamp(0.04, 0.50);
    let z_eval = |spec: &RoofPlaneSpec, sr: f64, su: f64| -> f64 {
        let px = sr * u_ridge[0] + su * u_run[0];
        let py = sr * u_ridge[1] + su * u_run[1];
        spec.eval(px, py)
    };
    let z_min_envelope = |sr: f64, su: f64, fallback: f64| -> f64 {
        let px = sr * u_ridge[0] + su * u_run[0];
        let py = sr * u_ridge[1] + su * u_run[1];
        let mut z = f64::INFINITY;
        for (pi, rings) in all_rings.iter().enumerate() {
            if rings.iter().any(|r| point_in_or_near_ring(r, [px, py], 1e-3)) {
                z = z.min(specs[pi].eval(px, py));
            }
        }
        if z.is_finite() { z } else { fallback }
    };

    let hole_bounds: Vec<(f64, f64, f64, f64)> = holes
        .iter()
        .filter(|h| !h.is_empty())
        .map(|h| {
            let (mut hr_lo, mut hr_hi) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut hu_lo, mut hu_hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for &p in h {
                let sr = p[0] * u_ridge[0] + p[1] * u_ridge[1];
                let su = p[0] * u_run[0] + p[1] * u_run[1];
                hr_lo = hr_lo.min(sr);
                hr_hi = hr_hi.max(sr);
                hu_lo = hu_lo.min(su);
                hu_hi = hu_hi.max(su);
            }
            (hr_lo, hr_hi, hu_lo, hu_hi)
        })
        .collect();

    for &sr in &stations {
        let station_holes: Vec<(f64, f64)> = hole_bounds
            .iter()
            .filter(|&&(hr_lo, hr_hi, hu_lo, hu_hi)| {
                hr_hi >= sr - mw / 2.0 - INSET
                    && hr_lo <= sr + mw / 2.0 + INSET
                    && hu_hi >= frame_u_min
                    && hu_lo <= frame_u_max
            })
            .map(|&(_, _, hu_lo, hu_hi)| (hu_lo - INSET, hu_hi + INSET))
            .collect();
        if mode == "trusses" && !station_holes.is_empty() {
            continue;
        }
        // Collect sloped rafter intervals across all roof planes at this station.
        let mut chord_spans: Vec<(usize, f64, f64, f64, f64)> = Vec::new();
        for (pi, rings) in all_rings.iter().enumerate() {
            let spec = &specs[pi];
            for r in rings {
                for (a, b) in slice_ring_along_ridge(r, u_ridge, u_run, sr) {
                    let lo = a.max(frame_u_min);
                    let hi = b.min(frame_u_max);
                    if hi - lo <= 0.15 {
                        continue;
                    }
                    // Leave a small 5 mm gap at internal ridge lines so opposing rafters do not overlap.
                    let g_lo = if lo > frame_u_min + 0.01 { lo + 0.004 } else { lo };
                    let g_hi = if hi < frame_u_max - 0.01 { hi - 0.004 } else { hi };
                    if g_hi - g_lo <= 0.10 {
                        continue;
                    }
                    let occ: Vec<(f64, f64)> = station_holes
                        .iter()
                        .map(|&(h_lo, h_hi)| (h_lo - g_lo, h_hi - g_lo))
                        .collect();
                    let sub_spans = if occ.is_empty() {
                        vec![(0.0, g_hi - g_lo)]
                    } else {
                        subtract_intervals(g_hi - g_lo, &occ, 0.10)
                    };
                    for (sa, sb) in sub_spans {
                        let s_lo = g_lo + sa;
                        let s_hi = g_lo + sb;
                        // Clamp top corners against both edges of the timber width (±mw/2) for strict 5 mm clearance.
                        let z0 = z_min_envelope(sr - mw / 2.0, s_lo, z_eval(spec, sr, s_lo))
                            .min(z_min_envelope(sr + mw / 2.0, s_lo, z_eval(spec, sr, s_lo)))
                            .min(z_eval(spec, sr, s_lo));
                        let z1 = z_min_envelope(sr - mw / 2.0, s_hi, z_eval(spec, sr, s_hi))
                            .min(z_min_envelope(sr + mw / 2.0, s_hi, z_eval(spec, sr, s_hi)))
                            .min(z_eval(spec, sr, s_hi));
                        let zt0 = z0 - INSET;
                        let zt1 = z1 - INSET;
                        if let Some(m) = timber_member_prism(u_ridge, u_run, sr, mw, s_lo, s_hi, zt0 - rd, zt0, zt1 - rd, zt1) {
                            out.append(&m);
                            chord_spans.push((pi, s_lo, s_hi, zt0, zt1));
                        }
                    }
                }
            }
        }

        if mode != "trusses" || chord_spans.len() < 2 {
            continue;
        }
        // Build Fink "W" truss bottom chord & web struts between the two highest-rising opposing chords.
        chord_spans.sort_by(|a, b| a.1.total_cmp(&b.1));
        let left = chord_spans[0];
        let right = *chord_spans.last().unwrap();
        let (s_a, s_b) = (left.1, right.2);
        let peak_l = left.4;
        let peak_r = right.3;
        let s_peak = if (right.1 - left.2).abs() < 0.2 { 0.5 * (left.2 + right.1) } else { 0.5 * (s_a + s_b) };
        let z_peak_bot = peak_l.min(peak_r) - rd;
        let z_eave_bot = (left.3.min(right.4)) - rd;
        let h_attic = z_peak_bot - z_eave_bot;
        if h_attic < 0.18 || s_b - s_a < 0.8 {
            continue;
        }

        let chord_d = rd.min(0.11);
        let z_tie_top = z_eave_bot + chord_d;
        // Compute exact horizontal positions where the sloped top-chord undersides clear `z_tie_top`.
        let slope_l = (left.4 - left.3) / (left.2 - left.1);
        let slope_r = (right.3 - right.4) / (right.2 - right.1);
        if slope_l <= 0.05 || slope_r <= 0.05 {
            continue;
        }
        let s_tie_lo = s_a + ((z_tie_top - (left.3 - rd)).max(0.0)) / slope_l + 0.015;
        let s_tie_hi = s_b - ((z_tie_top - (right.4 - rd)).max(0.0)) / slope_r - 0.015;
        if s_tie_hi - s_tie_lo <= 0.4 {
            continue;
        }
        if let Some(tie) = timber_member_prism(u_ridge, u_run, sr, mw, s_tie_lo, s_tie_hi, z_eave_bot, z_tie_top, z_eave_bot, z_tie_top) {
            out.append(&tie);
        }

        // Fink W-web struts connecting thirds of bottom chord to mid-spans and peak of top chords.
        let b1 = s_tie_lo + (s_tie_hi - s_tie_lo) / 3.0;
        let b2 = s_tie_lo + 2.0 * (s_tie_hi - s_tie_lo) / 3.0;
        let t1 = 0.5 * (left.1 + left.2);
        let z_t1 = 0.5 * (left.3 + left.4) - rd;
        let t2 = 0.5 * (right.1 + right.2);
        let z_t2 = 0.5 * (right.3 + right.4) - rd;
        let to_world = |su: f64, z: f64| [sr * u_ridge[0] + su * u_run[0], sr * u_ridge[1] + su * u_run[1], z];

        let struts = [
            (to_world(b1, z_tie_top), to_world(t1, z_t1)),
            (to_world(b1, z_tie_top), to_world(s_peak, z_peak_bot)),
            (to_world(b2, z_tie_top), to_world(s_peak, z_peak_bot)),
            (to_world(b2, z_tie_top), to_world(t2, z_t2)),
        ];
        for (pa, pb) in struts {
            let d = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
            let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if l > 0.14 {
                let trim = 0.035 / l;
                let qa = [pa[0] + trim * d[0], pa[1] + trim * d[1], pa[2] + trim * d[2]];
                let qb = [pb[0] - trim * d[0], pb[1] - trim * d[1], pb[2] - trim * d[2]];
                if let Some(m) = segment_mesh(qa, qb, Section::Rect { width: mw * 0.85, height: 0.045 }) {
                    // Guard every vertex strictly below roof underside - INSET.
                    let ok = m.positions.iter().all(|v| {
                        let vr = v.x * u_ridge[0] + v.y * u_ridge[1];
                        let vu = v.x * u_run[0] + v.y * u_run[1];
                        v.z <= z_min_envelope(vr, vu, v.z + INSET + 1.0) - INSET + 1e-6
                    });
                    if ok {
                        out.append(&m);
                    }
                }
            }
        }
    }
    out
}

fn build_roof(cx: &Cx, e: &Entity) -> Option<Built> {
    let roof_rc = cx.get(e.id)?;
    let (z_level, specs, has_children) = roof_plane_specs(cx, &roof_rc)?;
    let roof_holes = roof_opening_holes(cx, e.id);
    if !has_children {
        // Standalone v1-style Roof carrying boundary/slope/angle/thickness directly on Roof.
        let spec = specs.first()?;
        let regions = cx.db.get::<RoofPlaneRegions2D>(&e.id).as_ref().clone()?;
        let mut mesh = Mesh::default();
        let mut plan_area = 0.0;
        for reg in regions.iter() {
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
            area: plan_area * spec.area_factor(),
            volume: plan_area * spec.thickness,
        };
        return Some(Built::new(e, Quantities::Roof(geom), mesh));
    }
    if specs.is_empty() {
        return None;
    }
    let all_rings: Vec<Vec<Vec<[f64; 2]>>> = (0..specs.len()).map(|i| clipped_plane_rings(i, &specs)).collect();
    let mut all_holes: Vec<Vec<[f64; 2]>> = roof_holes.clone();
    let mut total_area = 0.0;
    let mut total_volume = 0.0;
    for i in 0..specs.len() {
        let plane_holes = roof_opening_holes(cx, specs[i].id);
        all_holes.extend(plane_holes);
        let auto_voids = cx.db.get::<RoofPlaneAutoVoids2D>(&specs[i].id);
        all_holes.extend(auto_voids.iter().cloned());
        let regions = cx.db.get::<RoofPlaneRegions2D>(&specs[i].id).as_ref().clone().unwrap_or_default();
        let plan_area: f64 = regions.iter().map(|r| poly2d::region_area(r).max(0.0)).sum();
        total_area += plan_area * specs[i].area_factor();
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

    // Parent Roof emits shared detailing: ridge/hip caps, corner downpipes, and attic framing.
    let mut combined = Mesh::default();
    let mut palette: Vec<MaterialDef> = Vec::new();
    let has_ridge_cap = !matches!(prop(cx, &roof_rc, "ridge_cap"), Some(Value::Bool(false)));
    if has_ridge_cap && specs.len() >= 2 {
        let mut chimney_bbs: Vec<[f64; 4]> = Vec::new();
        for (_, cid) in cx.db.get::<KindList>(&"Chimney".to_string()).iter() {
            if let Some(fp) = cx.db.get::<ChimneyFootprint>(cid).as_ref() {
                if fp.flashing {
                    chimney_bbs.push(fp.bbox);
                }
            }
        }
        let ridge_holes: Vec<(Vec<[f64; 2]>, f64)> = all_holes
            .iter()
            .map(|h| {
                let hbb = poly2d::poly_bbox(h);
                let hits_chimney = chimney_bbs.iter().any(|&cbb| poly2d::bbox_overlaps(hbb, cbb, 0.02));
                let margin = if hits_chimney { CHIMNEY_FLASHING_W + 0.005 } else { 0.005 };
                (h.clone(), margin)
            })
            .collect();
        let cap_mesh = build_ridge_caps(&specs, &all_rings, &ridge_holes);
        let cover_mat = material::resolve(cx, &roof_rc, "material", &["covering"], PartRole::RoofCover);
        push_part(&mut combined, &mut palette, PartRole::RoofCover, &cover_mat, cap_mesh);
    }

    let has_downpipe = matches!(prop(cx, &roof_rc, "downpipe"), Some(Value::Bool(true)));
    if has_downpipe {
        let fascia_depth = num_or(cx, &roof_rc, "fascia_depth", 0.20).unwrap_or(0.20).max(0.0);
        let soffit_width = num_or(cx, &roof_rc, "soffit_width", 0.0).unwrap_or(0.0).max(0.0);
        let has_gutter = matches!(prop(cx, &roof_rc, "gutter"), Some(Value::Bool(true)));
        let dp_mesh = build_downpipes(cx, &specs, &all_rings, fascia_depth, soffit_width, has_gutter, z_level);
        let gutter_mat = explicit_or_builtin(cx, &roof_rc, "gutter_material", material::builtin("RoofPlane", PartRole::Gutter, None));
        push_part(&mut combined, &mut palette, PartRole::Gutter, &gutter_mat, dp_mesh);
    }

    let framing_mode = match prop(cx, &roof_rc, "framing") {
        Some(Value::Text(s)) => s,
        _ => "none".to_string(),
    };
    if framing_mode == "rafters" || framing_mode == "trusses" {
        let rafter_spacing = num_or(cx, &roof_rc, "rafter_spacing", 0.60).unwrap_or(0.60);
        let rafter_depth = num_or(cx, &roof_rc, "rafter_depth", 0.15).unwrap_or(0.15);
        let fr_mesh = build_attic_framing(cx, e.id, &specs, &all_rings, &all_holes, &framing_mode, rafter_spacing, rafter_depth);
        let fr_mat = explicit_or_builtin(cx, &roof_rc, "framing_material", material::roof_framing_builtin());
        push_part(&mut combined, &mut palette, PartRole::Solid, &fr_mat, fr_mesh);
    }

    if combined.triangles.is_empty() {
        Some(Built::new(e, Quantities::Roof(geom), Mesh::default()))
    } else {
        Some(Built::with_materials(e, Quantities::Roof(geom), combined, palette))
    }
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

    // Subtract both parent Roof openings and individual RoofPlane openings via elevation-independent query.
    let my_regions = cx.db.get::<RoofPlaneRegions2D>(&e.id).as_ref().clone()?;
    if my_regions.is_empty() {
        return None;
    }
    let has_holes = cx.db.input::<RoofOpeningsOfInput>(&roof_ent.id).is_some_and(|v| !v.is_empty())
        || cx.db.input::<RoofOpeningsOfInput>(&e.id).is_some_and(|v| !v.is_empty())
        || !cx.db.get::<RoofPlaneAutoVoids2D>(&e.id).is_empty();

    let fascia_depth = num_or(cx, &roof_ent, "fascia_depth", 0.20)?.max(0.0);
    let bargeboard_depth = match prop(cx, &roof_ent, "bargeboard_depth") {
        Some(Value::Num(x)) if x.is_finite() => x.max(0.0),
        None => if fascia_depth > 1e-6 { 0.20 } else { 0.0 },
        _ => 0.0,
    };
    let soffit_width = num_or(cx, &roof_ent, "soffit_width", 0.0)?.max(0.0);
    let has_gutter = matches!(prop(cx, &roof_ent, "gutter"), Some(Value::Bool(true)));

    let cover_mat = if e.props.contains_key("material") {
        material::resolve(cx, e, "material", &[], PartRole::RoofCover)
    } else {
        material::resolve(cx, &roof_ent, "material", &["covering"], PartRole::RoofCover)
    };
    let fascia_mat = explicit_or_builtin(cx, &roof_ent, "fascia_material", material::builtin("RoofPlane", PartRole::Fascia, None));
    let soffit_mat = explicit_or_builtin(cx, &roof_ent, "soffit_material", material::builtin("RoofPlane", PartRole::Soffit, None));
    let gutter_mat = explicit_or_builtin(cx, &roof_ent, "gutter_material", material::builtin("RoofPlane", PartRole::Gutter, None));

    let mut combined = Mesh::default();
    let mut palette: Vec<MaterialDef> = Vec::new();

    let mut cover_mesh = Mesh::default();
    for reg in my_regions.iter() {
        if let Some(m) = extrude_sloped_region(spec, reg) {
            cover_mesh.append(&m);
        }
    }
    if cover_mesh.triangles.is_empty() {
        return None;
    }
    push_part(&mut combined, &mut palette, PartRole::RoofCover, &cover_mat, cover_mesh);

    if fascia_depth > 1e-6 || bargeboard_depth > 1e-6 || soffit_width > 1e-6 || has_gutter {
        let down = [-spec.angle.cos(), -spec.angle.sin()];
        let tf = 0.025;
        let cover_thickness = 0.04_f64.min(spec.thickness * 0.35);
        let z_top_fascia = (spec.thickness - cover_thickness).max(1e-3);
        let mut fascia_mesh = Mesh::default();
        let mut soffit_mesh = Mesh::default();
        let mut gutter_mesh = Mesh::default();

        for reg in my_regions.iter() {
            let r = &reg.outer;
            let n_ring = r.len();
            let mut trim_edges: Vec<ActiveEdge> = Vec::new();
            let mut eave_edges: Vec<ActiveEdge> = Vec::new();

            for k in 0..n_ring {
                let (p0, p1) = (r[k], r[(k + 1) % n_ring]);
                let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
                let len = dx.hypot(dy);
                if len <= 1e-5 {
                    continue;
                }
                let out_n = [dy / len, -dx / len];
                let mid = [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])];
                // Skip edges introduced by RoofOpening cutouts and ridge/hip/valley shared edges.
                if has_holes && !point_on_ring_boundary(mid, my_rings, 1e-4) {
                    continue;
                }
                if edge_is_shared_with_sibling(mid, idx, &all_rings) {
                    continue;
                }
                let dot_down = out_n[0] * down[0] + out_n[1] * down[1];
                let is_eave = if spec.vault.is_some() {
                    dot_down.abs() > 0.5
                } else if spec.slope > 1e-9 {
                    dot_down > 0.5
                } else {
                    true
                };
                let is_gable = spec.vault.is_none() && spec.slope > 1e-9 && dot_down.abs() <= 0.5;
                let ae = ActiveEdge { idx: k, p0, p1, t: [dx / len, dy / len], len, out_n, kind: if is_eave { 0 } else { 1 } };
                if is_eave {
                    eave_edges.push(ae);
                    if fascia_depth > 1e-6 {
                        trim_edges.push(ae);
                    }
                } else if is_gable && bargeboard_depth > 1e-6 {
                    trim_edges.push(ae);
                }
            }

            // Continuous mitred fascia + bargeboard chains (single fused mesh when depths match).
            let same_depth = (fascia_depth - bargeboard_depth).abs() <= 1e-5;
            for (chain, closed_loop) in group_edge_chains(&trim_edges, n_ring, !same_depth) {
                let is_barge = chain[0].kind == 1 && !same_depth;
                let depth = if is_barge { bargeboard_depth } else { fascia_depth.max(if same_depth { bargeboard_depth } else { 0.0 }) };
                if depth <= 1e-6 {
                    continue;
                }
                let prof = [[0.0, -depth], [tf, -depth], [tf, z_top_fascia], [0.0, z_top_fascia]];
                let start_adj = if closed_loop {
                    None
                } else {
                    adjacent_sibling_eave_normal(chain[0].p0, chain[0].out_n, idx, &specs, &all_rings)
                };
                let end_adj = if closed_loop {
                    None
                } else {
                    adjacent_sibling_eave_normal(chain.last().unwrap().p1, chain.last().unwrap().out_n, idx, &specs, &all_rings)
                };
                let inset = if is_barge && fascia_depth > 1e-6 { 0.0005 } else { 0.0 };
                if let Some(m) = sweep_mitred_chain(spec, &chain, closed_loop, &prof, start_adj, end_adj, inset, false) {
                    fascia_mesh.append(&m);
                }
            }

            // Continuous mitred soffit & gutter chains along eaves only.
            for (chain, closed_loop) in group_edge_chains(&eave_edges, n_ring, false) {
                let start_adj = if closed_loop {
                    None
                } else {
                    adjacent_sibling_eave_normal(chain[0].p0, chain[0].out_n, idx, &specs, &all_rings)
                };
                let end_adj = if closed_loop {
                    None
                } else {
                    adjacent_sibling_eave_normal(chain.last().unwrap().p1, chain.last().unwrap().out_n, idx, &specs, &all_rings)
                };

                if soffit_width > 1e-6 {
                    let ts = 0.02_f64.min(if fascia_depth > 1e-6 { fascia_depth } else { 0.02 });
                    let z_bot = if fascia_depth >= ts { -fascia_depth } else { -ts };
                    let prof = [[-soffit_width, z_bot], [0.0, z_bot], [0.0, z_bot + ts], [-soffit_width, z_bot + ts]];
                    if let Some(m) = sweep_mitred_chain(spec, &chain, closed_loop, &prof, start_adj, end_adj, 0.0, true) {
                        soffit_mesh.append(&m);
                    }
                }

                if has_gutter {
                    let u0 = if fascia_depth > 1e-6 { tf } else { 0.0 };
                    let (wg, hg, tg) = (0.10, 0.08, 0.01);
                    let z_top = (spec.thickness * 0.25).min(0.03).min(z_top_fascia);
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
                    if let Some(m) = sweep_mitred_chain(spec, &chain, closed_loop, &prof, start_adj, end_adj, 0.0, true) {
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
        let fl_w = CHIMNEY_FLASHING_W;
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
    entity: Arc<Entity>,
    stair: Arc<Entity>,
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

fn stair_flights_specs(cx: &Cx, stair_ent: &Arc<Entity>) -> Option<Vec<FlightSpec>> {
    let (zb, zt) = (elevation(cx, stair_ent, "base")?, elevation(cx, stair_ent, "top")?);
    let (structure, waist_thickness) = parse_stair_structure(cx, stair_ent)?;
    let flight_ids = cx.db.input::<StairFlightsOfInput>(&stair_ent.id).unwrap_or_default();
    if flight_ids.is_empty() {
        return Some(Vec::new());
    }
    let raw_flights: Vec<(Arc<Entity>, u64)> = flight_ids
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
            stair: Arc::clone(stair_ent),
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

/// Stratum 1 helper: world-XY footprint polygon and Z span of one `StairFlight`.
pub(crate) fn stair_flight_footprint(
    cx: &Cx,
    stair_ent: &Arc<Entity>,
    flight_id: EntityId,
) -> Option<crate::host_graph::StairVoidFootprintData> {
    let flights = stair_flights_specs(cx, stair_ent)?;
    let f = flights.iter().find(|f| f.id == flight_id)?;
    let hw = f.width / 2.0;
    let p0 = f.local_point(0.0, -hw, f.z0);
    let p1 = f.local_point(f.run_end, -hw, f.z0);
    let p2 = f.local_point(f.run_end, hw, f.z0);
    let p3 = f.local_point(0.0, hw, f.z0);
    let polygon = poly2d::normalize_ccw(vec![[p0[0], p0[1]], [p1[0], p1[1]], [p2[0], p2[1]], [p3[0], p3[1]]])?;
    let bbox = poly2d::poly_bbox(&polygon);
    let z_top = f.z0 + f.risers as f64 * f.rh;
    Some(crate::host_graph::StairVoidFootprintData {
        id: flight_id,
        stair_id: stair_ent.id,
        polygon,
        bbox,
        z_bottom: f.z0,
        z_top,
    })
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

/// Offsets a convex CCW polygon inward by `dist` via exact adjacent edge-line intersections.
/// Returns `None` if the offset collapses or flips orientation.
fn offset_polygon_inward(outer: &[[f64; 2]], dist: f64) -> Option<Vec<[f64; 2]>> {
    let n = outer.len();
    if n < 3 || dist < 0.0 {
        return None;
    }
    if dist <= 1e-9 {
        return Some(outer.to_vec());
    }
    let mut lines: Vec<([f64; 2], [f64; 2])> = Vec::with_capacity(n);
    for i in 0..n {
        let (a, b) = (outer[i], outer[(i + 1) % n]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx.hypot(dy);
        if len <= 1e-6 {
            return None;
        }
        let in_n = [-dy / len, dx / len];
        lines.push(([a[0] + dist * in_n[0], a[1] + dist * in_n[1]], [dx / len, dy / len]));
    }
    let mut inner = Vec::with_capacity(n);
    for i in 0..n {
        let (p0, d0) = lines[(i + n - 1) % n];
        let (p1, d1) = lines[i];
        let det = d0[0] * d1[1] - d0[1] * d1[0];
        if det.abs() <= 1e-6 {
            return None;
        }
        let wx = p1[0] - p0[0];
        let wy = p1[1] - p0[1];
        let t = (wx * d1[1] - wy * d1[0]) / det;
        inner.push([p0[0] + t * d0[0], p0[1] + t * d0[1]]);
    }
    if mesh::ring_area(&inner) <= 1e-4 {
        return None;
    }
    // Reject self-flipped edges.
    for i in 0..n {
        let (oa, ob) = (outer[i], outer[(i + 1) % n]);
        let (ia, ib) = (inner[i], inner[(i + 1) % n]);
        if (ob[0] - oa[0]) * (ib[0] - ia[0]) + (ob[1] - oa[1]) * (ib[1] - ia[1]) <= 1e-5 {
            return None;
        }
    }
    Some(inner)
}

/// Extrudes a closed prism over CCW `ring` between `z_lo` and `z_hi`.
fn extrude_flat_ring(outer: &[[f64; 2]], z_lo: f64, z_hi: f64) -> Option<Mesh> {
    if !(z_hi > z_lo + 1e-5) || outer.len() < 3 {
        return None;
    }
    let poly = Polygon::new(outer.iter().map(|&[x, y]| Point2::new(x, y)).collect());
    let tris2 = poly.triangulate();
    if tris2.is_empty() {
        return None;
    }
    let n = outer.len();
    let nu = n as u32;
    let mut positions = Vec::with_capacity(n * 2);
    for &z in &[z_lo, z_hi] {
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
    let mut m = Mesh::new(positions, triangles);
    if m.volume() < 0.0 {
        for t in &mut m.triangles {
            t.swap(1, 2);
        }
    }
    (m.volume() > 1e-12).then_some(m)
}

/// Extrudes a closed genus-1 wall ring between CCW `outer` and CCW `inner` from `z_lo` to `z_hi`.
fn extrude_annular_ring(outer: &[[f64; 2]], inner: &[[f64; 2]], z_lo: f64, z_hi: f64) -> Option<Mesh> {
    let n = outer.len();
    if n < 3 || inner.len() != n || !(z_hi > z_lo + 1e-5) {
        return None;
    }
    let nu = n as u32;
    let mut positions = Vec::with_capacity(n * 4);
    for &z in &[z_lo, z_hi] {
        positions.extend(outer.iter().map(|&[x, y]| Point3::new(x, y, z)));
    }
    for &z in &[z_lo, z_hi] {
        positions.extend(inner.iter().map(|&[x, y]| Point3::new(x, y, z)));
    }
    // 0..n: outer_bot, n..2n: outer_top, 2n..3n: inner_bot, 3n..4n: inner_top
    let mut triangles = Vec::with_capacity(n * 8);
    for i in 0..nu {
        let j = (i + 1) % nu;
        let (ob, ojb, ot, ojt) = (i, j, nu + i, nu + j);
        let (ib, ijb, it, ijt) = (2 * nu + i, 2 * nu + j, 3 * nu + i, 3 * nu + j);
        // Bottom (-z)
        triangles.push([ob, ib, ijb]);
        triangles.push([ob, ijb, ojb]);
        // Top (+z)
        triangles.push([ot, ojt, ijt]);
        triangles.push([ot, ijt, it]);
        // Outer wall
        triangles.push([ob, ojb, ojt]);
        triangles.push([ob, ojt, ot]);
        // Inner wall (facing inward into enclosure cavity)
        triangles.push([ijb, ib, it]);
        triangles.push([ijb, it, ijt]);
    }
    let mut m = Mesh::new(positions, triangles);
    if m.volume() < 0.0 {
        for t in &mut m.triangles {
            t.swap(1, 2);
        }
    }
    (m.volume() > 1e-12).then_some(m)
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
    let slab_mesh = extrude_flat_ring(&outer, z0, z1)?;

    let slab_mat = if e.props.contains_key("material") {
        material::resolve(cx, e, "material", &[], PartRole::Waist)
    } else {
        material::resolve(cx, &stair_ent, "material", &[], PartRole::Waist)
    };

    let mut combined = Mesh::default();
    let mut palette = Vec::new();
    push_part(&mut combined, &mut palette, PartRole::Waist, &slab_mat, slab_mesh);

    let support = match prop(cx, e, "support") {
        Some(Value::Text(s)) => s,
        _ => "cantilever".to_string(),
    };
    if support == "wall_enclosure" || support == "columns" {
        if let Some(z_base) = elevation(cx, &stair_ent, "base") {
            if z0 > z_base + 0.02 {
                if support == "wall_enclosure" {
                    // Recess outer face 5 mm under landing slab overhang (clean shadow reveal + zero shared seam edges).
                    let wall_outer = if is_convex_ccw(&outer) {
                        offset_polygon_inward(&outer, 0.005).unwrap_or_else(|| outer.clone())
                    } else {
                        outer.clone()
                    };
                    let wall_t = 0.12;
                    let wall_mesh = if is_convex_ccw(&wall_outer) {
                        offset_polygon_inward(&wall_outer, wall_t)
                            .and_then(|inner| extrude_annular_ring(&wall_outer, &inner, z_base, z0))
                            .or_else(|| extrude_flat_ring(&wall_outer, z_base, z0))
                    } else {
                        extrude_flat_ring(&wall_outer, z_base, z0)
                    };
                    if let Some(wm) = wall_mesh {
                        let wall_mat = if e.props.contains_key("material") {
                            slab_mat.clone()
                        } else {
                            material::stair_landing_wall_builtin()
                        };
                        push_part(&mut combined, &mut palette, PartRole::Solid, &wall_mat, wm);
                    }
                } else {
                    // Corner columns tucked neatly inside each landing corner down to stair.base.
                    let n = outer.len();
                    let min_edge = (0..n)
                        .map(|i| {
                            let (a, b) = (outer[i], outer[(i + 1) % n]);
                            (b[0] - a[0]).hypot(b[1] - a[1])
                        })
                        .fold(f64::INFINITY, f64::min);
                    let col_w = 0.12_f64.min(min_edge * 0.35);
                    if col_w > 0.02 {
                        let inset = col_w * 0.5 + 0.02;
                        let centers = offset_polygon_inward(&outer, inset);
                        let mut col_mesh = Mesh::default();
                        for i in 0..n {
                            let c = if let Some(ref cs) = centers {
                                cs[i]
                            } else {
                                let p = outer[i];
                                let prev = outer[(i + n - 1) % n];
                                let next = outer[(i + 1) % n];
                                let (lp, ln) = ((prev[0] - p[0]).hypot(prev[1] - p[1]), (next[0] - p[0]).hypot(next[1] - p[1]));
                                if lp <= 1e-6 || ln <= 1e-6 {
                                    continue;
                                }
                                let bx = (prev[0] - p[0]) / lp + (next[0] - p[0]) / ln;
                                let by = (prev[1] - p[1]) / lp + (next[1] - p[1]) / ln;
                                let bl = bx.hypot(by).max(1e-6);
                                [p[0] + bx / bl * inset, p[1] + by / bl * inset]
                            };
                            let hw = col_w * 0.5;
                            let (_, post) = box_union(&[Aabb {
                                lo: [c[0] - hw, c[1] - hw, z_base],
                                hi: [c[0] + hw, c[1] + hw, z0],
                            }]);
                            col_mesh.append(&post);
                        }
                        let col_mat = material::builtin("Column", PartRole::Solid, None);
                        push_part(&mut combined, &mut palette, PartRole::Solid, &col_mat, col_mesh);
                    }
                }
            }
        }
    }

    Some(Built::with_materials(e, Quantities::None, combined, palette))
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

/// Subtracts occupied 1D intervals `occ` from `[0, total]`, returning sorted open spans `>= min_len`.
fn subtract_intervals(total: f64, occ: &[(f64, f64)], min_len: f64) -> Vec<(f64, f64)> {
    let mut clipped: Vec<(f64, f64)> = occ
        .iter()
        .filter_map(|&(a, b)| {
            let lo = a.max(0.0);
            let hi = b.min(total);
            (hi > lo + 1e-6).then_some((lo, hi))
        })
        .collect();
    clipped.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let mut cursor = 0.0;
    for (lo, hi) in clipped {
        if lo - cursor >= min_len {
            out.push((cursor, lo));
        }
        cursor = cursor.max(hi);
    }
    if total - cursor >= min_len {
        out.push((cursor, total));
    }
    out
}

/// Emits return railing guards along every open (non-flight-connected) edge of each `StairLanding`.
fn build_landing_return_guards(
    flights: &[FlightSpec],
    landings: &[(Vec<[f64; 2]>, f64)],
    height: f64,
    post_spacing: f64,
    r: f64,
) -> Mesh {
    let mut out = Mesh::default();
    let r_inset = (r + 0.01).min(0.05);
    let corner_trim = (r + 0.01).min(0.05);

    for (outer, elev) in landings {
        let n = outer.len();
        if n < 3 {
            continue;
        }
        // Compute open guard segments along each boundary edge.
        let mut raw_segs: Vec<([f64; 3], [f64; 3])> = Vec::new();
        for i in 0..n {
            let (p0, p1) = (outer[i], outer[(i + 1) % n]);
            let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
            let len = dx.hypot(dy);
            if len < 0.20 {
                continue;
            }
            let (tx, ty) = (dx / len, dy / len);
            let in_n = [-ty, tx];

            let mut occ: Vec<(f64, f64)> = Vec::new();
            for f in flights {
                let ends = [
                    (f.local_point(0.0, 0.0, f.z0), f.width),
                    (f.local_point(f.run_end, 0.0, f.z0 + f.risers as f64 * f.rh), f.width),
                ];
                for (pt, w) in ends {
                    if (pt[2] - elev).abs() > f.rh + 0.06 {
                        continue;
                    }
                    let vx = pt[0] - p0[0];
                    let vy = pt[1] - p0[1];
                    let s_proj = vx * tx + vy * ty;
                    let d_perp = (vx * in_n[0] + vy * in_n[1]).abs();
                    if d_perp <= 0.20 && s_proj >= -w * 0.5 && s_proj <= len + w * 0.5 {
                        // Also check width projection onto edge tangent.
                        let half_span = w * 0.5 + 0.03;
                        occ.push((s_proj - half_span, s_proj + half_span));
                    }
                }
            }

            let open_spans = subtract_intervals(len, &occ, 0.15);
            for (s0, s1) in open_spans {
                // Pull back slightly from edge corners so adjacent return guards meet cleanly.
                let a_trim = if s0 <= 1e-4 { corner_trim } else { 0.0 };
                let b_trim = if s1 >= len - 1e-4 { corner_trim } else { 0.0 };
                let t0 = s0 + a_trim;
                let t1 = s1 - b_trim;
                if t1 - t0 < 0.12 {
                    continue;
                }
                let q0 = [p0[0] + t0 * tx + r_inset * in_n[0], p0[1] + t0 * ty + r_inset * in_n[1], *elev];
                let q1 = [p0[0] + t1 * tx + r_inset * in_n[0], p0[1] + t1 * ty + r_inset * in_n[1], *elev];
                raw_segs.push((q0, q1));
            }
        }

        // Chain adjacent guard segments meeting within 0.08 m so corners share one post cleanly.
        let mut used = vec![false; raw_segs.len()];
        for i in 0..raw_segs.len() {
            if used[i] {
                continue;
            }
            used[i] = true;
            let mut chain = vec![raw_segs[i].0, raw_segs[i].1];
            loop {
                let tail = *chain.last().unwrap();
                let mut extended = false;
                for j in 0..raw_segs.len() {
                    if used[j] {
                        continue;
                    }
                    let (a, b) = raw_segs[j];
                    if dist3(tail, a) < 0.08 {
                        let mid = lerp3(tail, a, 0.5);
                        *chain.last_mut().unwrap() = mid;
                        chain.push(b);
                        used[j] = true;
                        extended = true;
                        break;
                    }
                    if dist3(tail, b) < 0.08 {
                        let mid = lerp3(tail, b, 0.5);
                        *chain.last_mut().unwrap() = mid;
                        chain.push(a);
                        used[j] = true;
                        extended = true;
                        break;
                    }
                }
                if !extended {
                    break;
                }
            }
            if let Some(m) = build_path_railing(&chain, height, post_spacing, r) {
                out.append(&m);
            }
        }
    }
    out
}

fn build_stair_railing(
    flights: &[FlightSpec],
    landings: &[(Vec<[f64; 2]>, f64)],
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
    let has_landings = !landings.is_empty();

    for &side_sign in sides {
        let mut prev_top: Option<([f64; 3], f64)> = None;
        for f in flights {
            let y_off = side_sign * (f.width / 2.0 - r).max(0.0);
            let rail_a = f.local_point(0.0, y_off, f.z_nosing_line(0.0) + h_axis);
            let rail_b = f.local_point(f.run_end, y_off, f.z_nosing_line(f.run_end) + h_axis);
            append_tube(&mut out, rail_a, rail_b, r);

            // Only emit the legacy straight inter-flight connector when no StairLanding guards exist.
            if !has_landings {
                if let Some((prev_b, prev_z_floor)) = prev_top {
                    let gap = dist3(prev_b, rail_a);
                    if gap > 2.5 * r && gap <= 4.0 && (f.z0 - prev_z_floor).abs() <= 2.0 * f.rh + 1e-3 {
                        let trim = (1.1 * r / gap).min(0.4);
                        append_tube(&mut out, lerp3(prev_b, rail_a, trim), lerp3(prev_b, rail_a, 1.0 - trim), 0.9 * r);
                    }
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

    if has_landings {
        let guards = build_landing_return_guards(flights, landings, height, post_spacing, r);
        out.append(&guards);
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
        let landing_ids = cx.db.input::<StairLandingsOfInput>(&stair_ent.id).unwrap_or_default();
        let landings: Vec<(Vec<[f64; 2]>, f64)> = landing_ids
            .iter()
            .filter_map(|id| cx.get(*id))
            .filter(|le| le.kind == "StairLanding")
            .filter_map(|le| {
                let b = ring(prop(cx, &le, "boundary").as_ref())?;
                let elev = num(cx, &le, "elevation")?;
                elev.is_finite().then_some((b, elev))
            })
            .collect();
        build_stair_railing(&flights, &landings, sides, height, post_spacing, rail_radius)?
    } else {
        return None;
    };

    let mat = material::resolve(cx, e, "material", &[], PartRole::Railing);
    mesh.set_single_part(PartRole::Railing, 0);
    Some(Built::with_materials(e, Quantities::None, mesh, vec![mat]))
}
