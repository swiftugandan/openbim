//! Structural and site geometry (spec/schema.md, "Foundations", `Site`): the `Foundation` and
//! `Site` rows of the kind-dispatch table. T13.2 extends this module.
//!
//! * **Foundation `strip`.** A rectangular footing `width` wide centred under its host `Wall`'s
//!   centreline from `(x1,y1)` to `(x2,y2)`, top at the wall base − `depth`, `thickness` deep.
//! * **Foundation `pad`.** A `width` × `width` block centred under its host `Column` at `(x, y)`,
//!   top at the column base − `depth`, `thickness` deep.
//! * **Site.** The optional terrain surface: `terrain_vertices` (`x, y, z, …`, absolute) and
//!   `terrain_triangles` (`i0, i1, i2, …`). An open surface (never in a hard clash); none without
//!   a valid terrain.
//!
//! Missing, non-finite or non-positive sizes (`depth` may be 0 and defaults to 0), an unknown
//! `kind`, or a host of the wrong kind leave the foundation without a solid.

use bim_doc::{Entity, Value};
use bim_geom::Point3;

use crate::build::{elevation, num, num_list, num_or, target, Built, Cx, Quantities};
use crate::mesh::{cut_prism, Mesh};

/// Builds a `Foundation` or a `Site`.
pub(crate) fn build(cx: &Cx, e: &Entity) -> Option<Built> {
    let mesh = match e.kind.as_str() {
        "Foundation" => foundation(cx, e)?,
        "Site" => terrain(e)?,
        _ => return None,
    };
    Some(Built::new(e, Quantities::None, mesh))
}

fn foundation(cx: &Cx, e: &Entity) -> Option<Mesh> {
    let width = num(cx, e, "width").filter(|&x| x > 0.0)?;
    let thickness = num(cx, e, "thickness").filter(|&x| x > 0.0)?;
    let depth = num_or(cx, e, "depth", 0.0)?;
    let poly: Vec<[f64; 2]>;
    let top: f64;
    match e.props.get("kind") {
        Some(Value::Text(k)) if k == "strip" => {
            let wall = target(cx, e, "host", "Wall")?;
            let w = cx.db.get::<crate::query::WallInput>(&wall.id).as_ref().clone()?;
            let joins = cx
                .db
                .input::<crate::query::WallJoinsOfInput>(&wall.id)
                .map(|j| (**j).clone())
                .unwrap_or_default();
            let hw = width / 2.0;
            let mut cuts: Vec<([f64; 2], [f64; 2])> = Vec::new();
            let mut ext = [0.0, 0.0];
            for k_end in 0..2 {
                let (t_join, ref l_joins) = joins.ends[k_end];
                if t_join.is_none() {
                    if let Some(&(other_id, ko)) = l_joins.last() {
                        if let Some(ow) = cx.db.get::<crate::query::WallInput>(&other_id).as_ref().clone() {
                            let d1 = if k_end == 0 { w.u } else { [-w.u[0], -w.u[1]] };
                            let d2 = if ko == 0 { ow.u } else { [-ow.u[0], -ow.u[1]] };
                            let n = [d1[0] - d2[0], d1[1] - d2[1]];
                            if n[0] * n[0] + n[1] * n[1] > 1e-24 {
                                cuts.push((n, w.end(k_end)));
                                ext[k_end] = 4.0 * width + 1.0;
                            }
                        }
                    }
                }
            }
            let (s0, s1) = (-ext[0], w.len + ext[1]);
            let mut local_poly = vec![[s0, -hw], [s1, -hw], [s1, hw], [s0, hw]];
            for &(n, origin) in &cuts {
                let diff = [w.a[0] - origin[0], w.a[1] - origin[1]];
                let c = n[0] * diff[0] + n[1] * diff[1];
                let ns = n[0] * w.u[0] + n[1] * w.u[1];
                let nl = n[0] * w.left[0] + n[1] * w.left[1];
                local_poly = crate::mesh::clip_half_plane(&local_poly, c, ns, nl);
                if local_poly.len() < 3 {
                    return None;
                }
            }
            poly = local_poly.into_iter().map(|p| w.place(p[0], p[1])).collect();
            top = w.z0 - depth;
        }
        Some(Value::Text(k)) if k == "pad" => {
            let col = target(cx, e, "host", "Column")?;
            let (x, y) = (num(cx, &col, "x")?, num(cx, &col, "y")?);
            let zb = elevation(cx, &col, "base")?;
            let h = width / 2.0;
            poly = vec![[x - h, y - h], [x + h, y - h], [x + h, y + h], [x - h, y + h]];
            top = zb - depth;
        }
        _ => return None,
    }
    if !top.is_finite() {
        return None;
    }
    let (_, m) = cut_prism(&poly, top - thickness, thickness, &[], true);
    Some(m).filter(|m| !m.triangles.is_empty())
}

fn terrain(e: &Entity) -> Option<Mesh> {
    let v = num_list(e.props.get("terrain_vertices"))?;
    let t = num_list(e.props.get("terrain_triangles"))?;
    if v.len() < 9 || v.len() % 3 != 0 || t.is_empty() || t.len() % 3 != 0 {
        return None;
    }
    let n = v.len() / 3;
    let positions: Vec<Point3> = v.chunks(3).map(|c| Point3::new(c[0], c[1], c[2])).collect();
    let mut triangles = Vec::with_capacity(t.len() / 3);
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
            triangles.push(tri);
        }
    }
    if triangles.is_empty() {
        return None;
    }
    Some(Mesh::new(positions, triangles))
}
