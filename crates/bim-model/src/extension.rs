//! Extension kind solids (spec/schema.md, "Extension kinds" and "Derived geometry rules").
//!
//! * `box`: axis-aligned cuboid centred at `centre` with edge lengths `size` along x, y, z.
//! * `segment`: round 16-gon prism from `from` to `to` with `diameter`, reusing
//!   [`crate::segment::segment_mesh`].
//!
//! Each coordinate, size or diameter entry is a prop name or a number literal; a solid exists only
//! when every named prop is present (as a finite number) and all extents are strictly positive.

use bim_doc::{Entity, Value};
use bim_geom::Point3;
use bim_schema::{Geometry, Term};

use crate::segment::{segment_mesh, Section};
use crate::Mesh;

/// Evaluates a geometry template entry against `e`'s own props.
fn eval_term(e: &Entity, term: &Term) -> Option<f64> {
    match term {
        Term::Num(x) => x.is_finite().then_some(*x),
        Term::Prop(name) => match e.props.get(name) {
            Some(Value::Num(x)) if x.is_finite() => Some(*x),
            _ => None,
        },
    }
}

fn eval_vec3(e: &Entity, terms: &[Term; 3]) -> Option<[f64; 3]> {
    Some([eval_term(e, &terms[0])?, eval_term(e, &terms[1])?, eval_term(e, &terms[2])?])
}

/// An axis-aligned, closed, outward-oriented cuboid centred at `centre` with edge lengths `size`,
/// or `None` if any coordinate is non-finite, any size is non-positive, or rounding collapses an edge.
pub fn box_mesh(centre: [f64; 3], size: [f64; 3]) -> Option<Mesh> {
    if !centre.iter().chain(&size).all(|x| x.is_finite()) || size.iter().any(|&s| !(s > 0.0)) {
        return None;
    }
    let [x0, y0, z0] = [centre[0] - size[0] / 2.0, centre[1] - size[1] / 2.0, centre[2] - size[2] / 2.0];
    let [x1, y1, z1] = [centre[0] + size[0] / 2.0, centre[1] + size[1] / 2.0, centre[2] + size[2] / 2.0];
    if !(x1 > x0 && y1 > y0 && z1 > z0) {
        return None;
    }
    let positions = vec![
        Point3::new(x0, y0, z0),
        Point3::new(x1, y0, z0),
        Point3::new(x1, y1, z0),
        Point3::new(x0, y1, z0),
        Point3::new(x0, y0, z1),
        Point3::new(x1, y0, z1),
        Point3::new(x1, y1, z1),
        Point3::new(x0, y1, z1),
    ];
    let triangles = vec![
        [0, 2, 1], [0, 3, 2], // -z
        [4, 5, 6], [4, 6, 7], // +z
        [0, 1, 5], [0, 5, 4], // -y
        [2, 3, 7], [2, 7, 6], // +y
        [1, 2, 6], [1, 6, 5], // +x
        [3, 0, 4], [3, 4, 7], // -x
    ];
    Some(Mesh::new(positions, triangles))
}

/// Builds the solid of an extension entity from its declared [`Geometry`] template.
pub(crate) fn extension_element(e: &Entity, geom: &Geometry) -> Option<Mesh> {
    match geom {
        Geometry::Box { centre, size } => box_mesh(eval_vec3(e, centre)?, eval_vec3(e, size)?),
        Geometry::Segment { from, to, diameter } => {
            segment_mesh(eval_vec3(e, from)?, eval_vec3(e, to)?, Section::Round { diameter: eval_term(e, diameter)? })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::EntityId;

    #[test]
    fn box_mesh_is_closed_outward_and_exact() {
        let m = box_mesh([2.0, 1.5, 2.7], [0.3, 0.4, 0.2]).unwrap();
        assert!(m.is_closed());
        assert!(m.to_solid().is_closed_manifold());
        assert!((m.volume() - 0.3 * 0.4 * 0.2).abs() < 1e-12);
        let (lo, hi) = m.bounds().unwrap();
        assert!((lo.x - 1.85).abs() < 1e-12 && (hi.x - 2.15).abs() < 1e-12);
        assert!((lo.y - 1.3).abs() < 1e-12 && (hi.y - 1.7).abs() < 1e-12);
        assert!((lo.z - 2.6).abs() < 1e-12 && (hi.z - 2.8).abs() < 1e-12);
        assert!(box_mesh([0.0; 3], [0.0, 1.0, 1.0]).is_none());
        assert!(box_mesh([0.0; 3], [-0.1, 1.0, 1.0]).is_none());
        assert!(box_mesh([f64::NAN, 0.0, 0.0], [1.0, 1.0, 1.0]).is_none());
        assert!(box_mesh([0.0; 3], [f64::INFINITY, 1.0, 1.0]).is_none());
    }

    #[test]
    fn missing_or_non_numeric_props_yield_no_solid() {
        let mut e = Entity { id: EntityId::derive("S"), kind: "fire:Sprinkler".into(), props: Default::default() };
        e.props.insert("x".into(), Value::Num(1.0));
        e.props.insert("y".into(), Value::Num(2.0));
        e.props.insert("z".into(), Value::Num(3.0));
        let box_geom = Geometry::Box {
            centre: [Term::Prop("x".into()), Term::Prop("y".into()), Term::Prop("z".into())],
            size: [Term::Num(0.3), Term::Prop("w".into()), Term::Num(0.2)],
        };
        assert!(extension_element(&e, &box_geom).is_none());
        e.props.insert("w".into(), Value::Num(0.4));
        let m = extension_element(&e, &box_geom).unwrap();
        assert!((m.volume() - 0.3 * 0.4 * 0.2).abs() < 1e-12);

        let seg_geom = Geometry::Segment {
            from: [Term::Prop("x".into()), Term::Prop("y".into()), Term::Num(0.0)],
            to: [Term::Prop("x".into()), Term::Prop("y".into()), Term::Prop("z".into())],
            diameter: Term::Num(0.15),
        };
        let sm = extension_element(&e, &seg_geom).unwrap();
        let a16 = 8.0 * (std::f64::consts::PI / 8.0).sin() * 0.075 * 0.075;
        assert!(sm.is_closed());
        assert!((sm.volume() - a16 * 3.0).abs() < 1e-12);
    }
}
