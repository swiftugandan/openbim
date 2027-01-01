//! Roofs and stairs (spec/schema.md, "Stairs & Railings", "Roofs & RoofPlanes"): the `Roof`,
//! `RoofPlane`, `Stair`, `StairFlight`, `StairLanding` and `Railing` rows of the kind-dispatch
//! table. T9.3 extends this module (relational `Roof` → `RoofPlane` mitres, fascia/soffit/gutter,
//! `Stair` → `StairFlight` + `StairLanding`, railings) behind the same [`build`] entry point; until
//! then `RoofPlane`, `StairFlight`, `StairLanding` and `Railing` have no solid of their own.
//!
//! * **Roof.** Underside `z(x, y) = level.elevation + base + slope * ((x, y) - (x0, y0)) · (cos angle, sin angle)`,
//!   where `(x0, y0)` is the first vertex of the raw `boundary` list; spans the footprint vertically
//!   up by `thickness`. Volume = `plan_area * thickness`, sloped top area = `plan_area * sqrt(1 + slope^2)`.
//! * **Stair.** [`crate::arch::stair`].

use bim_doc::Entity;
use bim_geom::{Point2, Point3, Polygon};

use crate::build::{elevation, num, num_list, num_or, prop, ring, Built, Cx, Quantities};
use crate::{entity_name, mesh, Mesh, RoofGeom};

/// Builds a roof or stair kind (the roof/stair rows of the kind-dispatch table).
pub(crate) fn build(cx: &Cx, e: &Entity) -> Option<Built> {
    match e.kind.as_str() {
        "Roof" => roof(cx, e).map(|(geom, mesh)| Built::new(e, Quantities::Roof(geom), mesh)),
        "Stair" => crate::arch::stair(cx, e).map(|(geom, mesh)| Built::new(e, Quantities::Stair(geom), mesh)),
        // RoofPlane, StairFlight, StairLanding, Railing: T9.3.
        _ => None,
    }
}

/// The quantities and closed outward-oriented solid of a `Roof`.
pub(crate) fn roof(cx: &Cx, e: &Entity) -> Option<(RoofGeom, Mesh)> {
    let z_level = elevation(cx, e, "level")?;
    let boundary = prop(cx, e, "boundary")?;
    let flat = num_list(Some(&boundary))?;
    if flat.len() < 6 || flat.len() % 2 != 0 {
        return None;
    }
    // Capture (x0, y0) from the raw boundary before dedup/collinear cleanup or CCW reversal.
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
    let n = outer.len();
    let mut positions = Vec::with_capacity(n * 2);
    let mut top = Vec::with_capacity(n);
    for &[x, y] in &outer {
        let zb = z_level + base + slope * ((x - x0) * ca + (y - y0) * sa);
        let zt = zb + thickness;
        if !(zb.is_finite() && zt.is_finite() && zt > zb) {
            return None;
        }
        positions.push(Point3::new(x, y, zb));
        top.push(Point3::new(x, y, zt));
    }
    positions.extend(top);

    let poly = Polygon::new(outer.iter().map(|&[x, y]| Point2::new(x, y)).collect());
    let tris2 = poly.triangulate();
    if tris2.is_empty() {
        return None;
    }
    let nu = n as u32;
    let mut triangles = Vec::with_capacity(tris2.len() * 2 + n * 2);
    for t in tris2 {
        let [a, b, c] = t.map(|i| i as u32);
        triangles.push([a + nu, b + nu, c + nu]); // top (+z component)
        triangles.push([a, c, b]); // underside (-z component)
    }
    for i in 0..nu {
        let j = (i + 1) % nu;
        triangles.push([i, j, j + nu]);
        triangles.push([i, j + nu, i + nu]);
    }
    let plan_area = mesh::ring_area(&outer);
    if !(plan_area > 0.0 && plan_area.is_finite()) {
        return None;
    }
    let geom = RoofGeom {
        id: e.id,
        name: entity_name(e),
        area: plan_area * (1.0 + slope * slope).sqrt(),
        volume: plan_area * thickness,
    };
    Some((geom, Mesh::new(positions, triangles)))
}

