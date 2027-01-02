//! Structural and site geometry (spec/schema.md, "Foundations", `Site`): the `Foundation` and
//! `Site` rows of the kind-dispatch table.
//!
//! * **Foundation `strip`.** A rectangular footing `width` wide centred under its host `Wall`'s
//!   centreline from `(x1,y1)` to `(x2,y2)`, top at the wall base − `depth`, `thickness` deep.
//!   When `stepped` is `true`, follows the graded `Site` terrain elevation in discrete horizontal
//!   steps (`STEP_H = 0.20 m`) joined with vertical riser overlaps via [`box_union`] (closed
//!   pinch-free 2-manifold).
//! * **Foundation `pad`.** A `width` × `width` block centred under its host `Column` at `(x, y)`,
//!   top at the column base − `depth`, `thickness` deep.
//! * **Site.** Graded terrain surface via [`crate::site::site_mesh`] (honoring all `GradingPad`
//!   entities and watertight `earth_depth` extrusion).
//!
//! Missing, non-finite or non-positive sizes (`depth` may be 0 and defaults to 0), an unknown
//! `kind`, or a host of the wrong kind leave the foundation without a solid.

use bim_doc::{Entity, Value};
use bim_geom::Point3;

use crate::build::{elevation, num, num_or, target, Built, Cx, Quantities};
use crate::mesh::{box_union, cut_prism, Aabb, Mesh};

/// Vertical step increment for `Foundation.stepped` strip footings (standard 200 mm masonry course).
pub(crate) const FOUNDATION_STEP_H: f64 = 0.20;

/// Builds a `Foundation` or a `Site`.
pub(crate) fn build(cx: &Cx, e: &Entity) -> Option<Built> {
    match e.kind.as_str() {
        "Foundation" => Some(Built::new(e, Quantities::None, foundation(cx, e)?)),
        "Site" => {
            let (mesh, palette) = crate::site::site_mesh(cx, e)?;
            Some(Built::with_materials(e, Quantities::None, mesh, palette))
        }
        _ => None,
    }
}

/// Builds a stepped strip footing in wall-local `(s, l, z)` frame following local `Site` terrain
/// grade in discrete horizontal steps of [`FOUNDATION_STEP_H`], overlapping adjacent steps
/// vertically so the union is always a pinch-free closed outward 2-manifold.
fn stepped_strip_foundation(cx: &Cx, w: &crate::build::WallIn, width: f64, depth: f64, thickness: f64) -> Option<Mesh> {
    let n_seg = ((w.len / 0.5).ceil() as usize).clamp(4, 128);
    let ds = w.len / n_seg as f64;
    let mut raw_runs: Vec<(f64, f64, f64)> = Vec::with_capacity(n_seg);
    let mut any_terrain = false;
    for i in 0..n_seg {
        let s0 = i as f64 * ds;
        let s1 = if i + 1 == n_seg { w.len } else { (i + 1) as f64 * ds };
        let sm = 0.5 * (s0 + s1);
        let p = w.place(sm, 0.0);
        let z_top_raw = if let Some(zt) = crate::site::sample_any_site_z(cx, p[0], p[1]) {
            any_terrain = true;
            zt - depth
        } else {
            w.z0 - depth
        };
        let z_step = (z_top_raw / FOUNDATION_STEP_H).floor() * FOUNDATION_STEP_H;
        if let Some(last) = raw_runs.last_mut() {
            if (last.2 - z_step).abs() <= 1e-9 {
                last.1 = s1;
                continue;
            }
        }
        raw_runs.push((s0, s1, z_step));
    }
    if !any_terrain || raw_runs.len() <= 1 {
        return None;
    }

    let hw = width / 2.0;
    let mut boxes: Vec<Aabb> = Vec::with_capacity(raw_runs.len());
    for (i, &(s0, s1, z_top)) in raw_runs.iter().enumerate() {
        let mut z_bot = z_top - thickness;
        // Extend higher step underside downward to overlap neighbor step vertically by at least
        // 0.5 * thickness so risers never create non-manifold pinch edges.
        if i > 0 {
            let prev_top = raw_runs[i - 1].2;
            if prev_top < z_top - 1e-9 {
                z_bot = z_bot.min(prev_top - 0.5 * thickness);
            }
        }
        if i + 1 < raw_runs.len() {
            let next_top = raw_runs[i + 1].2;
            if next_top < z_top - 1e-9 {
                z_bot = z_bot.min(next_top - 0.5 * thickness);
            }
        }
        boxes.push(Aabb {
            lo: [s0, -hw, z_bot],
            hi: [s1, hw, z_top],
        });
    }
    let (_, mut local) = box_union(&boxes);
    if local.triangles.is_empty() {
        return None;
    }
    for p in &mut local.positions {
        let g = w.place(p.x, p.y);
        *p = Point3::new(g[0], g[1], p.z);
    }
    Some(local)
}

fn foundation(cx: &Cx, e: &Entity) -> Option<Mesh> {
    let width = num(cx, e, "width").filter(|&x| x > 0.0)?;
    let thickness = num(cx, e, "thickness").filter(|&x| x > 0.0)?;
    let depth = num_or(cx, e, "depth", 0.0)?;
    let stepped = matches!(e.props.get("stepped"), Some(Value::Bool(true)));
    let poly: Vec<[f64; 2]>;
    let top: f64;
    match e.props.get("kind") {
        Some(Value::Text(k)) if k == "strip" => {
            let wall = target(cx, e, "host", "Wall")?;
            let w = cx.db.get::<crate::query::WallInput>(&wall.id).as_ref().clone()?;
            if stepped {
                if let Some(m) = stepped_strip_foundation(cx, &w, width, depth, thickness) {
                    return Some(m);
                }
            }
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
