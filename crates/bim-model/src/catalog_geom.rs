//! Solids and quantities for catalogue-driven elements: `Roof` and `Furniture` (spec/schema.md,
//! spec/catalogs.md).
//!
//! * **Roof.** Underside `z(x, y) = level.elevation + base + slope * ((x, y) - (x0, y0)) · (cos angle, sin angle)`,
//!   where `(x0, y0)` is the first vertex of the raw `boundary` list; spans the footprint vertically
//!   up by `thickness`. Volume = `plan_area * thickness`, sloped top area = `plan_area * sqrt(1 + slope^2)`.
//! * **Furniture.** Cuboid of effective `size` `[width, depth, height]` (own prop else `product`'s)
//!   centred on `(x, y)` in plan, width along `angle`, base at `level.elevation + z_offset`.

use bim_doc::Entity;
use bim_geom::{Point2, Point3, Polygon};

use crate::build::{elevation, num, num_list, num_or, prop, ring, Cx};
use crate::extension::box_mesh;
use crate::{entity_name, mesh, Mesh, RoofGeom};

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
    Some((geom, Mesh { positions, triangles }))
}

/// The closed outward-oriented cuboid solid of a `Furniture` entity.
pub(crate) fn furniture(cx: &Cx, e: &Entity) -> Option<Mesh> {
    let z_level = elevation(cx, e, "level")?;
    let z0 = z_level + num_or(cx, e, "z_offset", 0.0)?;
    let (x, y, angle) = (num(cx, e, "x")?, num(cx, e, "y")?, num(cx, e, "angle")?);
    let size_val = prop(cx, e, "size")?;
    let size = num_list(Some(&size_val))?;
    let [w, d, h] = <[f64; 3]>::try_from(size).ok()?;
    let mut m = box_mesh([0.0, 0.0, h / 2.0], [w, d, h])?;
    let (ca, sa) = (angle.cos(), angle.sin());
    for p in &mut m.positions {
        let wx = x + p.x * ca - p.y * sa;
        let wy = y + p.x * sa + p.y * ca;
        let wz = z0 + p.z;
        if !(wx.is_finite() && wy.is_finite() && wz.is_finite()) {
            return None;
        }
        *p = Point3::new(wx, wy, wz);
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use bim_doc::{EntityId, Op, Value};

    use crate::{Model, Session};

    fn id(s: &str) -> EntityId {
        EntityId::derive(s)
    }
    fn n(x: f64) -> Value {
        Value::Num(x)
    }
    fn r(s: &str) -> Value {
        Value::Ref(id(s))
    }
    fn set(seed: &str, key: &str, value: Value) -> Op {
        Op::Set { id: id(seed), key: key.into(), value }
    }
    fn create(ops: &mut Vec<Op>, seed: &str, kind: &str, props: &[(&str, Value)]) {
        ops.push(Op::Create { id: id(seed), kind: kind.into() });
        ops.push(set(seed, "_name", Value::Text(seed.into())));
        for (k, v) in props {
            ops.push(set(seed, k, v.clone()));
        }
    }

    #[test]
    fn roof_solid_is_closed_and_matches_closed_form() {
        let mut ops = Vec::new();
        create(&mut ops, "L1", "Level", &[("elevation", n(3.0))]);
        let pts = [10.0, 0.0, 16.0, 0.0, 17.0, 3.0, 13.0, 5.0, 10.0, 3.0];
        let slope = 0.35_f64;
        let thick = 0.22_f64;
        create(
            &mut ops,
            "R1",
            "Roof",
            &[
                ("level", r("L1")),
                ("boundary", Value::List(pts.iter().map(|&v| n(v)).collect())),
                ("slope", n(slope)),
                ("angle", n(0.6)),
                ("thickness", n(thick)),
                ("base", n(0.4)),
            ],
        );
        let mut s = Session::new();
        s.apply(ops);
        let m = s.mesh("R1").unwrap();
        assert!(m.is_closed());
        assert!(m.to_solid().is_closed_manifold());
        let model = s.model();
        assert_eq!(model.roofs.len(), 1);
        let rg = &model.roofs[0];
        let plan_area = rg.volume / thick;
        assert!((m.volume() - rg.volume).abs() < 1e-9);
        assert!((rg.area - plan_area * (1.0 + slope * slope).sqrt()).abs() < 1e-9);
        let (lo, _) = m.bounds().unwrap();
        assert!((lo.z - 3.4).abs() < 1e-9, "first vertex sits at level + base = 3.4, got {}", lo.z);
    }

    #[test]
    fn product_updates_recompute_opening_host_wall_and_furniture_incrementally() {
        let mut ops = Vec::new();
        create(&mut ops, "L0", "Level", &[("elevation", n(0.0))]);
        create(
            &mut ops,
            "WT",
            "WallType",
            &[
                ("layer_thickness", Value::List(vec![n(0.2)])),
                ("layer_material", Value::List(vec![Value::Text("block".into())])),
            ],
        );
        create(&mut ops, "D1", "Product", &[("category", Value::Text("door".into())), ("width", n(0.9)), ("height", n(2.0))]);
        create(
            &mut ops,
            "SOFA",
            "Product",
            &[("category", Value::Text("furniture".into())), ("size", Value::List(vec![n(2.0), n(0.9), n(0.8)]))],
        );
        create(
            &mut ops,
            "W1",
            "Wall",
            &[("level", r("L0")), ("type", r("WT")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(6.0)), ("y2", n(0.0)), ("height", n(3.0))],
        );
        create(&mut ops, "O1", "Opening", &[("host", r("W1")), ("offset", n(1.0)), ("sill", n(0.0)), ("product", r("D1"))]);
        create(
            &mut ops,
            "F1",
            "Furniture",
            &[("level", r("L0")), ("x", n(5.0)), ("y", n(5.0)), ("angle", n(0.0)), ("product", r("SOFA"))],
        );
        create(
            &mut ops,
            "F2",
            "Furniture",
            &[
                ("level", r("L0")),
                ("x", n(10.0)),
                ("y", n(5.0)),
                ("angle", n(0.0)),
                ("product", r("SOFA")),
                ("size", Value::List(vec![n(1.0), n(0.5), n(0.4)])),
            ],
        );
        let mut s = Session::new();
        s.apply(ops);
        assert!((s.solid("W1").unwrap().volume() - 0.2 * (18.0 - 0.9 * 2.0)).abs() < 1e-9);
        assert!((s.solid("F1").unwrap().volume() - 2.0 * 0.9 * 0.8).abs() < 1e-9);
        assert!((s.solid("F2").unwrap().volume() - 1.0 * 0.5 * 0.4).abs() < 1e-9);

        let stats = s.apply(vec![set("D1", "width", n(1.1))]);
        assert_eq!(stats.solids, vec!["O1".to_string(), "W1".to_string()]);
        assert!((s.solid("W1").unwrap().volume() - 0.2 * (18.0 - 1.1 * 2.0)).abs() < 1e-9);

        let stats = s.apply(vec![set("SOFA", "size", Value::List(vec![n(2.2), n(1.0), n(0.9)]))]);
        assert!(stats.solids.contains(&"F1".to_string()));
        assert!(!stats.solids.contains(&"W1".to_string()));
        assert!((s.solid("F1").unwrap().volume() - 2.2 * 1.0 * 0.9).abs() < 1e-9);
        assert!((s.solid("F2").unwrap().volume() - 1.0 * 0.5 * 0.4).abs() < 1e-9);

        let fresh = Model::compile(s.document());
        assert_eq!(s.model(), fresh);
    }
}
