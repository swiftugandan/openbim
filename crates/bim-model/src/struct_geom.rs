//! Structural and site geometry (spec/schema.md, "Foundations", `Site`): the `Foundation` and
//! `Site` rows of the kind-dispatch table. T13.2 extends this module.
//!
//! * **Foundation `strip`.** A rectangular footing `width` wide centred under its host `Wall`'s
//!   centreline from `(x1,y1)` to `(x2,y2)`, top at the wall base − `depth`, `thickness` deep.
//! * **Foundation `pad`.** A `width` × `width` block centred under its host `Column` at `(x, y)`,
//!   top at the column base − `depth`, `thickness` deep.
//! * **Site.** The optional terrain surface: `terrain_vertices` (`x, y, z, …`, absolute) and
//!   `terrain_triangles` (`i0, i1, i2, …`). When `earth_depth > 0` (default `1.5` m; `0` disables
//!   the skirt), extrudes the terrain downward to `min_z − earth_depth` into a watertight closed
//!   2-manifold earth solid (grass top + soil side walls + flat bottom cap). Excluded from `bim clash`.
//!
//! Missing, non-finite or non-positive sizes (`depth` may be 0 and defaults to 0), an unknown
//! `kind`, or a host of the wrong kind leave the foundation without a solid.

use std::collections::HashMap;

use bim_doc::{Entity, Value};
use bim_geom::Point3;

use crate::build::{elevation, num, num_list, num_or, target, Built, Cx, Quantities};
use crate::material::{self, MaterialDef, PartRole};
use crate::mesh::{cut_prism, Mesh};

/// Builds a `Foundation` or a `Site`.
pub(crate) fn build(cx: &Cx, e: &Entity) -> Option<Built> {
    match e.kind.as_str() {
        "Foundation" => Some(Built::new(e, Quantities::None, foundation(cx, e)?)),
        "Site" => {
            let (mesh, palette) = terrain(cx, e)?;
            Some(Built::with_materials(e, Quantities::None, mesh, palette))
        }
        _ => None,
    }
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

fn terrain(cx: &Cx, e: &Entity) -> Option<(Mesh, Vec<MaterialDef>)> {
    let v = num_list(e.props.get("terrain_vertices"))?;
    let t = num_list(e.props.get("terrain_triangles"))?;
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

    let top_mat = material::resolve(cx, e, "material", &[], PartRole::Terrain);
    let earth_depth = num_or(cx, e, "earth_depth", 1.5).unwrap_or(1.5).max(0.0);
    if earth_depth <= 1e-6 {
        let mut m = Mesh::new(raw_positions, raw_triangles);
        m.set_single_part(PartRole::Terrain, 0);
        return Some((m, vec![top_mat]));
    }

    // Deduplicate bit-identical vertices and drop unreferenced points so boundary edges match cleanly.
    let mut key_to_idx: HashMap<[u64; 3], u32> = HashMap::new();
    let mut positions: Vec<Point3> = Vec::with_capacity(raw_positions.len());
    let mut map_vert = |idx: u32| -> u32 {
        let p = raw_positions[idx as usize];
        let key = [
            if p.x == 0.0 { 0.0f64.to_bits() } else { p.x.to_bits() },
            if p.y == 0.0 { 0.0f64.to_bits() } else { p.y.to_bits() },
            if p.z == 0.0 { 0.0f64.to_bits() } else { p.z.to_bits() },
        ];
        *key_to_idx.entry(key).or_insert_with(|| {
            let id = positions.len() as u32;
            positions.push(p);
            id
        })
    };
    let mut top_tris: Vec<[u32; 3]> = Vec::with_capacity(raw_triangles.len());
    for tr in raw_triangles {
        let tri = [map_vert(tr[0]), map_vert(tr[1]), map_vert(tr[2])];
        if tri[0] != tri[1] && tri[1] != tri[2] && tri[0] != tri[2] {
            top_tris.push(tri);
        }
    }
    if top_tris.is_empty() {
        return None;
    }

    // Check if the input mesh is already a closed solid (e.g. round-tripped from IFC).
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
            let top_z_eps = 1e-4;
            let n_tris = m.triangles.len();
            let mut is_top = vec![false; n_tris];
            for (ti, tr) in m.triangles.iter().enumerate() {
                let [a, b, c] = tr.map(|i| m.positions[i as usize]);
                let nx = (b.y - a.y) * (c.z - a.z) - (b.z - a.z) * (c.y - a.y);
                let ny = (b.z - a.z) * (c.x - a.x) - (b.x - a.x) * (c.z - a.z);
                let nz = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
                let nlen = (nx * nx + ny * ny + nz * nz).sqrt();
                is_top[ti] = nlen > top_z_eps && (nz / nlen) > 0.25;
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

    // Ensure upward (+z) winding across the terrain top surface.
    let signed_xy_area: f64 = top_tris
        .iter()
        .map(|tr| {
            let [a, b, c] = tr.map(|i| positions[i as usize]);
            (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
        })
        .sum();
    if signed_xy_area.abs() <= 1e-12 {
        let mut m = Mesh::new(positions, top_tris);
        m.set_single_part(PartRole::Terrain, 0);
        return Some((m, vec![top_mat]));
    }
    if signed_xy_area < 0.0 {
        for tr in &mut top_tris {
            tr.swap(1, 2);
        }
    }

    // Collect directed edges of the top surface to identify open boundary edges.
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

    let min_z = positions.iter().map(|p| p.z).fold(f64::INFINITY, f64::min);
    let z_bot = min_z - earth_depth;
    if !z_bot.is_finite() || boundary_edges.is_empty() {
        let mut m = Mesh::new(positions, top_tris);
        m.set_single_part(PartRole::Terrain, 0);
        return Some((m, vec![top_mat]));
    }

    let nv = positions.len() as u32;
    let mut all_positions = Vec::with_capacity(positions.len() * 2);
    all_positions.extend_from_slice(&positions);
    all_positions.extend(positions.iter().map(|p| Point3::new(p.x, p.y, z_bot)));

    let top_tri_count = top_tris.len();
    let mut all_tris = Vec::with_capacity(top_tri_count * 2 + boundary_edges.len() * 2);
    // 1. Top grass surface (PartRole::Terrain, material 0).
    all_tris.extend_from_slice(&top_tris);
    // 2. Soil side walls along every open boundary edge (PartRole::Terrain, material 1).
    for &(u, v) in &boundary_edges {
        all_tris.push([v, u, u + nv]);
        all_tris.push([v, u + nv, v + nv]);
    }
    // 3. Flat bottom cap mirroring top triangles at z_bot with downward (-z) winding.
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
