//! Canonical solid extraction, flat face tessellation, and proper-rigid (`SO(3)`) congruence
//! matching with tolerance `1e-6`.

use std::collections::{BTreeMap, HashMap};

use bim_geom::{Point3, Solid, Vec3};

/// Relative position tolerance for proper-rigid congruence matching.
pub(crate) const CONGRUENCE_TOL: f64 = 1e-6;

/// 3x3 matrix in row-major order (`m[row][col]`).
pub(crate) type Mat3 = [[f64; 3]; 3];

pub(crate) const MAT3_IDENTITY: Mat3 = [
    [1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, 1.0],
];

#[inline]
pub(crate) fn mul_mat3_vec(m: Mat3, v: Vec3) -> Vec3 {
    Vec3::new(
        m[0][0] * v.x + m[0][1] * v.y + m[0][2] * v.z,
        m[1][0] * v.x + m[1][1] * v.y + m[1][2] * v.z,
        m[2][0] * v.x + m[2][1] * v.y + m[2][2] * v.z,
    )
}

#[inline]
fn mul_mat3(a: Mat3, b: Mat3) -> Mat3 {
    let mut out = [[0.0; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    out
}

#[inline]
fn transpose_mat3(m: Mat3) -> Mat3 {
    [
        [m[0][0], m[1][0], m[2][0]],
        [m[0][1], m[1][1], m[2][1]],
        [m[0][2], m[1][2], m[2][2]],
    ]
}

/// Builds a matrix whose columns are `(u, v, w)`.
#[inline]
fn mat3_from_cols(u: Vec3, v: Vec3, w: Vec3) -> Mat3 {
    [
        [u.x, v.x, w.x],
        [u.y, v.y, w.y],
        [u.z, v.z, w.z],
    ]
}

/// Re-orthonormalizes a rotation matrix with right-handed Gram-Schmidt so `det(R) = +1`.
pub(crate) fn orthonormalize_proper(r: Mat3) -> Mat3 {
    let c0 = Vec3::new(r[0][0], r[1][0], r[2][0])
        .normalized()
        .unwrap_or(Vec3::X);
    let raw1 = Vec3::new(r[0][1], r[1][1], r[2][1]);
    let c1 = (raw1 - c0 * raw1.dot(c0))
        .normalized()
        .unwrap_or_else(|| {
            let axis = if c0.x.abs() <= c0.y.abs() { Vec3::X } else { Vec3::Y };
            c0.cross(axis).normalized().unwrap_or(Vec3::Y)
        });
    let c2 = c0.cross(c1);
    mat3_from_cols(c0, c1, c2)
}

/// Packs a proper rigid transform `(r, t)` into a column-major 4x4 `f32` matrix.
pub(crate) fn pack_transform_f32(r: Mat3, t: Vec3) -> [f32; 16] {
    [
        r[0][0] as f32, r[1][0] as f32, r[2][0] as f32, 0.0,
        r[0][1] as f32, r[1][1] as f32, r[2][1] as f32, 0.0,
        r[0][2] as f32, r[1][2] as f32, r[2][2] as f32, 0.0,
        t.x as f32,     t.y as f32,     t.z as f32,     1.0,
    ]
}

/// Canonicalizes a cyclic vertex loop by rotating it so its smallest vertex index comes first,
/// preserving cyclic direction (and therefore face winding).
fn canonical_loop(loop_idx: &[usize]) -> Vec<usize> {
    if loop_idx.is_empty() {
        return Vec::new();
    }
    let mut best = 0;
    for i in 1..loop_idx.len() {
        if loop_idx[i] < loop_idx[best] {
            best = i;
        }
    }
    let mut out = Vec::with_capacity(loop_idx.len());
    out.extend_from_slice(&loop_idx[best..]);
    out.extend_from_slice(&loop_idx[..best]);
    out
}

use crate::MaterialUniform;

#[inline]
fn mix64(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[inline]
fn palette_hash_single(mat_id: u32) -> u64 {
    mix64((mat_id as u64) + 1)
}

fn palette_hash_from_tris(valid_tris: &[([usize; 3], Vec3, f64, u32)]) -> u64 {
    let Some(&(_, _, _, first)) = valid_tris.first() else {
        return 0;
    };
    if valid_tris.iter().all(|&(_, _, _, m)| m == first) {
        return palette_hash_single(first);
    }
    let mut mats: Vec<u32> = valid_tris.iter().map(|&(_, _, _, m)| m).collect();
    mats.sort_unstable();
    mats.dedup();
    mats.into_iter().fold(0u64, |h, m| mix64(h ^ ((m as u64) + 1)))
}

#[derive(Clone, Debug)]
struct CanonFace {
    normal: Vec3,
    material_id: u32,
    outer: Vec<usize>,
    holes: Vec<Vec<usize>>,
    /// Sorted canonical hole loops (each rotated to its minimum vertex index).
    canon_outer: Vec<usize>,
    canon_holes: Vec<Vec<usize>>,
}

#[derive(Clone, Debug)]
struct EdgeSig {
    frame: Mat3,
    material_id: u32,
    len: f64,
    prev_len: f64,
    face_area: f64,
    has_twin: bool,
    twin_area: f64,
    corner_cos: f64,
    corner_sin: f64,
    dihedral_cos: f64,
    dihedral_sin: f64,
}

/// Tessellated flat-shaded canonical mesh stored per family in centered `f64` coordinates (for
/// high-precision world transform) plus `f32` positions, `u32` indices, per-triangle material IDs,
/// and contiguous leading opaque triangle count (`0..opaque_tris` opaque, `opaque_tris..` transmissive).
#[derive(Clone, Debug)]
pub(crate) struct FamilyMesh {
    pub(crate) positions_f64: Vec<Vec3>,
    pub(crate) normals_f64: Vec<Vec3>,
    pub(crate) positions_f32: Vec<f32>,
    pub(crate) indices: Vec<u32>,
    pub(crate) triangle_materials: Vec<u32>,
    pub(crate) opaque_tris: u32,
}

/// Intrinsic rigid-motion description of a solid, centered at its volume (or area/vertex) centroid.
#[derive(Clone, Debug)]
pub(crate) struct PreparedSolid {
    pub(crate) center: Vec3,
    palette_hash: u64,
    scale: f64,
    volume: f64,
    area: f64,
    verts: Vec<Vec3>,
    verts_sorted_x: Vec<(f64, usize)>,
    sorted_radii: Vec<f64>,
    sorted_edge_lens: Vec<f64>,
    faces: Vec<CanonFace>,
    /// Lookup from `(canon_outer, canon_holes)` to face index for `O(1)` face bijection checks.
    face_map: HashMap<(Vec<usize>, Vec<Vec<usize>>), usize>,
    total_loops: usize,
    edge_sigs: Vec<EdgeSig>,
    anchor_edge: usize,
    /// Flat-shaded tessellation in centered local space; extracted once and moved into `Family`.
    mesh: FamilyMesh,
}

impl PreparedSolid {
    pub(crate) fn from_solid_with_material(solid: &Solid, material_id: u32, is_transmissive: bool) -> Self {
        let mut valid_faces: Vec<(usize, Vec3, f64, Vec<Vec<usize>>)> = Vec::new();
        let mut used_verts: HashMap<usize, usize> = HashMap::new();
        let mut raw_points: Vec<Vec3> = Vec::new();

        for (fi, face) in solid.faces.iter().enumerate() {
            if face.triangles.is_empty() || face.loops.is_empty() {
                continue;
            }
            let mut n_sum = Vec3::ZERO;
            for t in &face.triangles {
                let a = solid.vertices[t[0]].point.to_vec();
                let b = solid.vertices[t[1]].point.to_vec();
                let c = solid.vertices[t[2]].point.to_vec();
                n_sum += (b - a).cross(c - a);
            }
            let n_norm = n_sum.norm();
            let normal = match n_sum.normalized() {
                Some(n) => n,
                None => continue,
            };
            let area = 0.5 * n_norm;

            let mut loops = Vec::with_capacity(face.loops.len());
            for &start in &face.loops {
                let lv = solid.loop_vertices(start);
                if lv.len() >= 3 {
                    let mapped: Vec<usize> = lv
                        .into_iter()
                        .map(|orig_v| {
                            *used_verts.entry(orig_v).or_insert_with(|| {
                                let idx = raw_points.len();
                                raw_points.push(solid.vertices[orig_v].point.to_vec());
                                idx
                            })
                        })
                        .collect();
                    loops.push(mapped);
                }
            }
            if loops.is_empty() {
                continue;
            }
            valid_faces.push((fi, normal, area, loops));
        }

        if valid_faces.is_empty() {
            return empty_prepared();
        }

        // Compute volume, surface area, and centroid using a vertex-average reference point for
        // numerical conditioning (identical Eberly divergence formula as bim_geom::Solid).
        let v_avg = raw_points.iter().fold(Vec3::ZERO, |acc, &p| acc + p) / raw_points.len() as f64;
        let (mut bmin, mut bmax) = (raw_points[0], raw_points[0]);
        for &p in &raw_points[1..] {
            bmin = Vec3::new(bmin.x.min(p.x), bmin.y.min(p.y), bmin.z.min(p.z));
            bmax = Vec3::new(bmax.x.max(p.x), bmax.y.max(p.y), bmax.z.max(p.z));
        }
        let extent = (bmax - bmin).norm().max(1.0);
        let mut vol6 = 0.0;
        let mut area2 = 0.0;
        let mut net_normal = Vec3::ZERO;
        let mut vol_moment = Vec3::ZERO;
        let mut area_moment = Vec3::ZERO;
        for &(fi, _, _, _) in &valid_faces {
            for t in &solid.faces[fi].triangles {
                let a = solid.vertices[t[0]].point.to_vec() - v_avg;
                let b = solid.vertices[t[1]].point.to_vec() - v_avg;
                let c = solid.vertices[t[2]].point.to_vec() - v_avg;
                let n = (b - a).cross(c - a);
                let tri_area2 = n.norm();
                vol6 += a.dot(n);
                area2 += tri_area2;
                net_normal += n;
                let f2 = |w0: f64, w1: f64, w2: f64| {
                    w0 * w0 + w0 * w1 + w1 * w1 + w1 * w2 + w2 * w2 + w2 * w0
                };
                vol_moment.x += n.x * f2(a.x, b.x, c.x);
                vol_moment.y += n.y * f2(a.y, b.y, c.y);
                vol_moment.z += n.z * f2(a.z, b.z, c.z);
                area_moment += (a + b + c) * (tri_area2 / 3.0);
            }
        }
        let total_area = area2 / 2.0;
        let closed_surface = area2 > 1e-15 && net_normal.norm() <= 1e-6 * area2;
        let volume = if closed_surface { vol6 / 6.0 } else { 0.0 };
        let area_center = if area2 > 1e-15 { v_avg + area_moment / area2 } else { v_avg };
        let margin = 1e-3 * extent;
        let center = if closed_surface && volume.abs() > 1e-6 * total_area * extent {
            let cand = v_avg + (vol_moment / 24.0) / volume;
            let in_bounds = cand.x.is_finite()
                && cand.y.is_finite()
                && cand.z.is_finite()
                && cand.x >= bmin.x - margin
                && cand.x <= bmax.x + margin
                && cand.y >= bmin.y - margin
                && cand.y <= bmax.y + margin
                && cand.z >= bmin.z - margin
                && cand.z <= bmax.z + margin;
            if in_bounds { cand } else { area_center }
        } else {
            area_center
        };

        let verts: Vec<Vec3> = raw_points.iter().map(|&p| p - center).collect();
        let mut sorted_radii: Vec<f64> = verts.iter().map(|v| v.norm()).collect();
        sorted_radii.sort_by(f64::total_cmp);
        let scale = sorted_radii.last().copied().unwrap_or(1.0).max(1.0);

        let mut verts_sorted_x: Vec<(f64, usize)> =
            verts.iter().enumerate().map(|(i, v)| (v.x, i)).collect();
        verts_sorted_x.sort_by(|a, b| a.0.total_cmp(&b.0));

        // Build canonical faces and flat-shaded tessellation.
        let mut faces = Vec::with_capacity(valid_faces.len());
        let mut face_map = HashMap::with_capacity(valid_faces.len());
        let mut total_loops = 0usize;

        let mut positions_f64 = Vec::new();
        let mut normals_f64 = Vec::new();
        let mut positions_f32 = Vec::new();
        let mut indices = Vec::new();
        let mut face_vert_remap: Vec<(usize, u32)> = Vec::new();

        // Directed edge info for building local half-edge signatures with twin dihedral angles.
        struct RawEdge {
            origin: usize,
            dest: usize,
            face: usize,
            dir: Vec3,
            len: f64,
            prev_dir: Vec3,
            prev_len: f64,
            face_area: f64,
            normal: Vec3,
        }
        let mut raw_edges = Vec::new();
        let mut directed_map: HashMap<(usize, usize), usize> = HashMap::new();

        for (local_fi, &(orig_fi, normal, f_area, ref loops)) in valid_faces.iter().enumerate() {
            total_loops += loops.len();
            let outer = loops[0].clone();
            let holes: Vec<Vec<usize>> = loops[1..].to_vec();
            let canon_outer = canonical_loop(&outer);
            let mut canon_holes: Vec<Vec<usize>> = holes.iter().map(|h| canonical_loop(h)).collect();
            canon_holes.sort();
            face_map.insert((canon_outer.clone(), canon_holes.clone()), local_fi);
            faces.push(CanonFace {
                normal,
                material_id,
                outer,
                holes,
                canon_outer,
                canon_holes,
            });

            for lp in loops {
                let m = lp.len();
                for k in 0..m {
                    let prev_v = lp[(k + m - 1) % m];
                    let origin = lp[k];
                    let dest = lp[(k + 1) % m];
                    let e_vec = verts[dest] - verts[origin];
                    let p_vec = verts[origin] - verts[prev_v];
                    let len = e_vec.norm();
                    let prev_len = p_vec.norm();
                    let (Some(dir), Some(prev_dir)) = (e_vec.normalized(), p_vec.normalized()) else {
                        continue;
                    };
                    let idx = raw_edges.len();
                    directed_map.entry((origin, dest)).or_insert(idx);
                    raw_edges.push(RawEdge {
                        origin,
                        dest,
                        face: local_fi,
                        dir,
                        len,
                        prev_dir,
                        prev_len,
                        face_area: f_area,
                        normal,
                    });
                }
            }

            // Flat-shaded vertices for this face: duplicate per face so sharp edges keep exact normals.
            face_vert_remap.clear();
            for t in &solid.faces[orig_fi].triangles {
                for &sv in t {
                    let lv = match face_vert_remap.iter().find(|&&(s, _)| s == sv) {
                        Some(&(_, l)) => l,
                        None => {
                            let l = positions_f64.len() as u32;
                            let p = solid.vertices[sv].point.to_vec() - center;
                            positions_f64.push(p);
                            normals_f64.push(normal);
                            positions_f32.push(p.x as f32);
                            positions_f32.push(p.y as f32);
                            positions_f32.push(p.z as f32);
                            face_vert_remap.push((sv, l));
                            l
                        }
                    };
                    indices.push(lv);
                }
            }
        }

        let mut edge_sigs = Vec::with_capacity(raw_edges.len());
        let mut sorted_edge_lens = Vec::with_capacity(raw_edges.len());
        let mut anchor_edge = 0usize;
        let mut best_anchor = (-1.0f64, -1.0f64, 0usize);

        for re in &raw_edges {
            let v_axis = match re.normal.cross(re.dir).normalized() {
                Some(v) => v,
                None => continue,
            };
            let w_axis = re.dir.cross(v_axis);
            let frame = mat3_from_cols(re.dir, v_axis, w_axis);

            let (has_twin, twin_area, dihedral_cos, dihedral_sin) =
                match directed_map.get(&(re.dest, re.origin)) {
                    Some(&ti) => {
                        let tw = &raw_edges[ti];
                        (
                            true,
                            tw.face_area,
                            re.normal.dot(tw.normal),
                            re.normal.cross(tw.normal).dot(re.dir),
                        )
                    }
                    None => (false, 0.0, 0.0, 0.0),
                };

            let back = -re.prev_dir;
            let corner_cos = back.dot(re.dir);
            let corner_sin = back.cross(re.dir).dot(re.normal);

            let key = (re.len, re.face_area, faces[re.face].outer.len());
            if key.0 > best_anchor.0
                || (key.0 == best_anchor.0 && key.1 > best_anchor.1)
                || (key.0 == best_anchor.0 && key.1 == best_anchor.1 && key.2 > best_anchor.2)
            {
                best_anchor = key;
                anchor_edge = edge_sigs.len();
            }

            sorted_edge_lens.push(re.len);
            edge_sigs.push(EdgeSig {
                frame,
                material_id,
                len: re.len,
                prev_len: re.prev_len,
                face_area: re.face_area,
                has_twin,
                twin_area,
                corner_cos,
                corner_sin,
                dihedral_cos,
                dihedral_sin,
            });
        }
        sorted_edge_lens.sort_by(f64::total_cmp);

        let nt = indices.len() / 3;
        let triangle_materials = vec![material_id; nt];
        let opaque_tris = if is_transmissive { 0 } else { nt as u32 };

        PreparedSolid {
            center,
            palette_hash: palette_hash_single(material_id),
            scale,
            volume,
            area: total_area,
            verts,
            verts_sorted_x,
            sorted_radii,
            sorted_edge_lens,
            faces,
            face_map,
            total_loops,
            edge_sigs,
            anchor_edge,
            mesh: FamilyMesh {
                positions_f64,
                normals_f64,
                positions_f32,
                indices,
                triangle_materials,
                opaque_tris,
            },
        }
    }

    fn into_family(self) -> Family {
        let mesh = self.mesh;
        let is_tri_only = self.faces.iter().all(|f| f.holes.is_empty() && f.outer.len() == 3);
        let tri_map = if is_tri_only {
            let mut m = HashMap::with_capacity(self.faces.len());
            for (i, f) in self.faces.iter().enumerate() {
                let c = &f.canon_outer;
                m.insert([c[0], c[1], c[2]], i);
            }
            m
        } else {
            HashMap::new()
        };
        Family {
            shape: FamilyShape {
                palette_hash: self.palette_hash,
                scale: self.scale,
                volume: self.volume,
                area: self.area,
                verts: self.verts,
                sorted_radii: self.sorted_radii,
                sorted_edge_lens: self.sorted_edge_lens,
                faces: self.faces,
                is_tri_only,
                tri_map,
                total_loops: self.total_loops,
                edge_sigs: self.edge_sigs,
                anchor_edge: self.anchor_edge,
            },
            mesh,
        }
    }

    /// Builds a [`PreparedSolid`] directly from an indexed triangle mesh (skipping half-edge `Solid` construction).
    pub(crate) fn from_mesh_with_materials(
        positions: &[Point3],
        triangles: &[[u32; 3]],
        material_ids: &[u32],
        materials: &[MaterialUniform],
    ) -> Self {
        let mut valid_tris: Vec<([usize; 3], Vec3, f64, u32)> = Vec::with_capacity(triangles.len());
        let mut remap = vec![usize::MAX; positions.len()];
        let mut raw_points: Vec<Vec3> = Vec::with_capacity(positions.len());

        for (ti, t) in triangles.iter().enumerate() {
            let (i0, i1, i2) = (t[0] as usize, t[1] as usize, t[2] as usize);
            if i0 >= positions.len() || i1 >= positions.len() || i2 >= positions.len() {
                continue;
            }
            let a = positions[i0].to_vec();
            let b = positions[i1].to_vec();
            let c = positions[i2].to_vec();
            let n_sum = (b - a).cross(c - a);
            let n_norm = n_sum.norm();
            let Some(normal) = n_sum.normalized() else {
                continue;
            };
            let mut map_v = |orig: usize| {
                let cur = remap[orig];
                if cur != usize::MAX {
                    cur
                } else {
                    let idx = raw_points.len();
                    raw_points.push(positions[orig].to_vec());
                    remap[orig] = idx;
                    idx
                }
            };
            let v0 = map_v(i0);
            let v1 = map_v(i1);
            let v2 = map_v(i2);
            let mat_id = material_ids.get(ti).copied().unwrap_or(0);
            valid_tris.push(([v0, v1, v2], normal, 0.5 * n_norm, mat_id));
        }

        if valid_tris.is_empty() {
            return empty_prepared();
        }

        let palette_hash = palette_hash_from_tris(&valid_tris);
        let (center, volume, total_area) = compute_mesh_mass_props(&raw_points, &valid_tris);
        let verts: Vec<Vec3> = raw_points.iter().map(|&p| p - center).collect();
        let mut sorted_radii: Vec<f64> = verts.iter().map(|v| v.norm()).collect();
        sorted_radii.sort_by(f64::total_cmp);
        let scale = sorted_radii.last().copied().unwrap_or(1.0).max(1.0);
        let mut verts_sorted_x: Vec<(f64, usize)> = verts.iter().enumerate().map(|(i, v)| (v.x, i)).collect();
        verts_sorted_x.sort_by(|a, b| a.0.total_cmp(&b.0));

        let nt = valid_tris.len();
        let mut faces = Vec::with_capacity(nt);
        let mut face_map = HashMap::with_capacity(nt);
        let mut positions_f64 = Vec::with_capacity(nt * 3);
        let mut normals_f64 = Vec::with_capacity(nt * 3);
        let mut positions_f32 = Vec::with_capacity(nt * 9);
        let mut indices = Vec::with_capacity(nt * 3);
        let mut triangle_materials = Vec::with_capacity(nt);

        struct RawEdge {
            origin: usize,
            dest: usize,
            material_id: u32,
            dir: Vec3,
            len: f64,
            prev_dir: Vec3,
            prev_len: f64,
            face_area: f64,
            normal: Vec3,
        }
        let mut raw_edges = Vec::with_capacity(nt * 3);
        let mut directed_map: HashMap<(usize, usize), usize> = HashMap::with_capacity(nt * 3);
        let mut flat_cache: Vec<Vec<(u32, Vec3)>> = vec![Vec::new(); raw_points.len()];

        let is_trans = |m: u32| materials.get(m as usize).is_some_and(|u| u.is_transmissive());
        let any_trans = !materials.is_empty() && valid_tris.iter().any(|&(_, _, _, m)| is_trans(m));

        for (local_fi, &(lp, normal, f_area, mat_id)) in valid_tris.iter().enumerate() {
            let canon_outer = canonical_tri(lp);
            face_map.insert((canon_outer.to_vec(), Vec::new()), local_fi);
            faces.push(CanonFace {
                normal,
                material_id: mat_id,
                outer: lp.to_vec(),
                holes: Vec::new(),
                canon_outer: canon_outer.to_vec(),
                canon_holes: Vec::new(),
            });
            for k in 0..3 {
                let prev_v = lp[(k + 2) % 3];
                let origin = lp[k];
                let dest = lp[(k + 1) % 3];
                let e_vec = verts[dest] - verts[origin];
                let p_vec = verts[origin] - verts[prev_v];
                let len = e_vec.norm();
                let prev_len = p_vec.norm();
                if let (Some(dir), Some(prev_dir)) = (e_vec.normalized(), p_vec.normalized()) {
                    let idx = raw_edges.len();
                    directed_map.entry((origin, dest)).or_insert(idx);
                    raw_edges.push(RawEdge {
                        origin,
                        dest,
                        material_id: mat_id,
                        dir,
                        len,
                        prev_dir,
                        prev_len,
                        face_area: f_area,
                        normal,
                    });
                }
            }
            if !any_trans || !is_trans(mat_id) {
                for &origin in &lp {
                    let lv = match flat_cache[origin].iter().find(|&&(_, n)| n.dot(normal) > 1.0 - 1e-12) {
                        Some(&(cached, _)) => cached,
                        None => {
                            let idx = positions_f64.len() as u32;
                            let p = verts[origin];
                            positions_f64.push(p);
                            normals_f64.push(normal);
                            positions_f32.push(p.x as f32);
                            positions_f32.push(p.y as f32);
                            positions_f32.push(p.z as f32);
                            flat_cache[origin].push((idx, normal));
                            idx
                        }
                    };
                    indices.push(lv);
                }
                triangle_materials.push(mat_id);
            }
        }

        let opaque_tris = triangle_materials.len() as u32;
        if any_trans {
            for &(lp, normal, _, mat_id) in &valid_tris {
                if !is_trans(mat_id) {
                    continue;
                }
                for &origin in &lp {
                    let lv = match flat_cache[origin].iter().find(|&&(_, n)| n.dot(normal) > 1.0 - 1e-12) {
                        Some(&(cached, _)) => cached,
                        None => {
                            let idx = positions_f64.len() as u32;
                            let p = verts[origin];
                            positions_f64.push(p);
                            normals_f64.push(normal);
                            positions_f32.push(p.x as f32);
                            positions_f32.push(p.y as f32);
                            positions_f32.push(p.z as f32);
                            flat_cache[origin].push((idx, normal));
                            idx
                        }
                    };
                    indices.push(lv);
                }
                triangle_materials.push(mat_id);
            }
        }

        let mut edge_sigs = Vec::with_capacity(raw_edges.len());
        let mut sorted_edge_lens = Vec::with_capacity(raw_edges.len());
        let mut anchor_edge = 0usize;
        let mut best_anchor = (-1.0f64, -1.0f64, 0usize);

        for re in &raw_edges {
            let Some(v_axis) = re.normal.cross(re.dir).normalized() else { continue };
            let w_axis = re.dir.cross(v_axis);
            let frame = mat3_from_cols(re.dir, v_axis, w_axis);
            let (has_twin, twin_area, dihedral_cos, dihedral_sin) = match directed_map.get(&(re.dest, re.origin)) {
                Some(&ti) => {
                    let tw = &raw_edges[ti];
                    (true, tw.face_area, re.normal.dot(tw.normal), re.normal.cross(tw.normal).dot(re.dir))
                }
                None => (false, 0.0, 0.0, 0.0),
            };
            let back = -re.prev_dir;
            let corner_cos = back.dot(re.dir);
            let corner_sin = back.cross(re.dir).dot(re.normal);
            let key = (re.len, re.face_area, 3usize);
            if key.0 > best_anchor.0
                || (key.0 == best_anchor.0 && key.1 > best_anchor.1)
                || (key.0 == best_anchor.0 && key.1 == best_anchor.1 && key.2 > best_anchor.2)
            {
                best_anchor = key;
                anchor_edge = edge_sigs.len();
            }
            sorted_edge_lens.push(re.len);
            edge_sigs.push(EdgeSig {
                frame,
                material_id: re.material_id,
                len: re.len,
                prev_len: re.prev_len,
                face_area: re.face_area,
                has_twin,
                twin_area,
                corner_cos,
                corner_sin,
                dihedral_cos,
                dihedral_sin,
            });
        }
        sorted_edge_lens.sort_by(f64::total_cmp);

        PreparedSolid {
            center,
            palette_hash,
            scale,
            volume,
            area: total_area,
            verts,
            verts_sorted_x,
            sorted_radii,
            sorted_edge_lens,
            faces,
            face_map,
            total_loops: nt,
            edge_sigs,
            anchor_edge,
            mesh: FamilyMesh {
                positions_f64,
                normals_f64,
                positions_f32,
                indices,
                triangle_materials,
                opaque_tris,
            },
        }
    }
}

fn empty_prepared() -> PreparedSolid {
    PreparedSolid {
        center: Vec3::ZERO,
        palette_hash: 0,
        scale: 1.0,
        volume: 0.0,
        area: 0.0,
        verts: Vec::new(),
        verts_sorted_x: Vec::new(),
        sorted_radii: Vec::new(),
        sorted_edge_lens: Vec::new(),
        faces: Vec::new(),
        face_map: HashMap::new(),
        total_loops: 0,
        edge_sigs: Vec::new(),
        anchor_edge: 0,
        mesh: FamilyMesh {
            positions_f64: Vec::new(),
            normals_f64: Vec::new(),
            positions_f32: Vec::new(),
            indices: Vec::new(),
            triangle_materials: Vec::new(),
            opaque_tris: 0,
        },
    }
}

#[inline]
fn canonical_tri(t: [usize; 3]) -> [usize; 3] {
    if t[0] <= t[1] && t[0] <= t[2] {
        t
    } else if t[1] <= t[2] {
        [t[1], t[2], t[0]]
    } else {
        [t[2], t[0], t[1]]
    }
}

fn compute_mesh_mass_props(raw_points: &[Vec3], valid_tris: &[([usize; 3], Vec3, f64, u32)]) -> (Vec3, f64, f64) {
    let v_avg = raw_points.iter().fold(Vec3::ZERO, |acc, &p| acc + p) / raw_points.len() as f64;
    let (mut bmin, mut bmax) = (raw_points[0], raw_points[0]);
    for &p in &raw_points[1..] {
        bmin = Vec3::new(bmin.x.min(p.x), bmin.y.min(p.y), bmin.z.min(p.z));
        bmax = Vec3::new(bmax.x.max(p.x), bmax.y.max(p.y), bmax.z.max(p.z));
    }
    let extent = (bmax - bmin).norm().max(1.0);
    let mut vol6 = 0.0;
    let mut area2 = 0.0;
    let mut net_normal = Vec3::ZERO;
    let mut vol_moment = Vec3::ZERO;
    let mut area_moment = Vec3::ZERO;
    for &(lp, _, _, _) in valid_tris {
        let a = raw_points[lp[0]] - v_avg;
        let b = raw_points[lp[1]] - v_avg;
        let c = raw_points[lp[2]] - v_avg;
        let n = (b - a).cross(c - a);
        let tri_area2 = n.norm();
        vol6 += a.dot(n);
        area2 += tri_area2;
        net_normal += n;
        let f2 = |w0: f64, w1: f64, w2: f64| w0 * w0 + w0 * w1 + w1 * w1 + w1 * w2 + w2 * w2 + w2 * w0;
        vol_moment.x += n.x * f2(a.x, b.x, c.x);
        vol_moment.y += n.y * f2(a.y, b.y, c.y);
        vol_moment.z += n.z * f2(a.z, b.z, c.z);
        area_moment += (a + b + c) * (tri_area2 / 3.0);
    }
    let total_area = area2 / 2.0;
    let closed_surface = area2 > 1e-15 && net_normal.norm() <= 1e-6 * area2;
    let volume = if closed_surface { vol6 / 6.0 } else { 0.0 };
    let area_center = if area2 > 1e-15 { v_avg + area_moment / area2 } else { v_avg };
    let margin = 1e-3 * extent;
    let center = if closed_surface && volume.abs() > 1e-6 * total_area * extent {
        let cand = v_avg + (vol_moment / 24.0) / volume;
        let in_bounds = cand.x.is_finite()
            && cand.y.is_finite()
            && cand.z.is_finite()
            && cand.x >= bmin.x - margin
            && cand.x <= bmax.x + margin
            && cand.y >= bmin.y - margin
            && cand.y <= bmax.y + margin
            && cand.z >= bmin.z - margin
            && cand.z <= bmax.z + margin;
        if in_bounds { cand } else { area_center }
    } else {
        area_center
    };
    (center, volume, total_area)
}

const CARDINAL_Z_ROTS: [Mat3; 4] = [
    MAT3_IDENTITY,
    [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
    [[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]],
    [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
];

#[derive(Clone, Debug)]
struct FamilyShape {
    palette_hash: u64,
    scale: f64,
    volume: f64,
    area: f64,
    verts: Vec<Vec3>,
    sorted_radii: Vec<f64>,
    sorted_edge_lens: Vec<f64>,
    faces: Vec<CanonFace>,
    is_tri_only: bool,
    tri_map: HashMap<[usize; 3], usize>,
    total_loops: usize,
    edge_sigs: Vec<EdgeSig>,
    anchor_edge: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Family {
    shape: FamilyShape,
    pub(crate) mesh: FamilyMesh,
}

/// Registry of congruence families indexed by `(palette_hash, surface_area_bits, fam_id)`.
#[derive(Clone, Debug, Default)]
pub(crate) struct FamilyRegistry {
    families: Vec<Family>,
    /// Ordered by `(palette_hash, surface_area_bits, fam_id)`.
    by_area: BTreeMap<(u64, u64, u32), ()>,
}

impl FamilyRegistry {
    pub(crate) fn len(&self) -> usize {
        self.families.len()
    }

    pub(crate) fn get_mesh(&self, fam: u32) -> &FamilyMesh {
        &self.families[fam as usize].mesh
    }

    /// Moves canonical packed arrays out of a newly-inserted family mesh so `RenderScene`
    /// holds the sole copy (`positions_f64` stays for exact bounds/translation matching).
    pub(crate) fn take_mesh_arrays(&mut self, fam: u32) -> (Vec<f32>, Vec<f32>, Vec<u32>, Vec<u32>) {
        let m = &mut self.families[fam as usize].mesh;
        let pos = std::mem::take(&mut m.positions_f32);
        let nrm: Vec<f32> = std::mem::take(&mut m.normals_f64)
            .into_iter()
            .flat_map(|n| [n.x as f32, n.y as f32, n.z as f32])
            .collect();
        let idx = std::mem::take(&mut m.indices);
        let mat = std::mem::take(&mut m.triangle_materials);
        (pos, nrm, idx, mat)
    }

    /// Fast exact check for whether `(positions, triangles, material_ids)` equals family `fam`
    /// rotated by `rot` plus a pure translation (avoids congruence search during vertical level shifts).
    pub(crate) fn try_match_translation(
        &self,
        fam: u32,
        rot: Mat3,
        positions: &[Point3],
        triangles: &[[u32; 3]],
        material_ids: &[u32],
    ) -> Option<Vec3> {
        let shape = &self.families[fam as usize].shape;
        if !shape.is_tri_only || shape.verts.is_empty() || positions.len() != shape.verts.len() || triangles.len() != shape.faces.len() {
            return None;
        }
        let first_p = positions[0].to_vec();
        let trans = first_p - mul_mat3_vec(rot, shape.verts[0]);
        let tol = CONGRUENCE_TOL * shape.scale;
        let tol2 = tol * tol;
        for (i, &lv) in shape.verts.iter().enumerate() {
            let expected = mul_mat3_vec(rot, lv) + trans;
            if (positions[i].to_vec() - expected).norm2() > tol2 {
                return None;
            }
        }
        for (i, t) in triangles.iter().enumerate() {
            let f = &shape.faces[i];
            let mat = material_ids.get(i).copied().unwrap_or(0);
            if f.material_id != mat || t[0] as usize != f.outer[0] || t[1] as usize != f.outer[1] || t[2] as usize != f.outer[2] {
                return None;
            }
        }
        Some(trans)
    }

    /// Fast path for indexed triangle meshes: checks cardinal Z-rotations (`0, 90, 180, 270 deg`)
    /// without building `edge_sigs` or `FamilyMesh`, falling back to full congruence matching on miss.
    pub(crate) fn find_or_insert_mesh_with_materials(
        &mut self,
        positions: &[Point3],
        triangles: &[[u32; 3]],
        material_ids: &[u32],
        materials: &[MaterialUniform],
    ) -> (u32, Mat3, Vec3) {
        if triangles.is_empty() || positions.is_empty() {
            return self.find_or_insert(empty_prepared());
        }
        if !self.families.is_empty() {
            let mut valid_tris: Vec<([usize; 3], Vec3, f64, u32)> = Vec::with_capacity(triangles.len());
            let mut remap = vec![usize::MAX; positions.len()];
            let mut raw_points: Vec<Vec3> = Vec::with_capacity(positions.len());
            for (ti, t) in triangles.iter().enumerate() {
                let (i0, i1, i2) = (t[0] as usize, t[1] as usize, t[2] as usize);
                if i0 >= positions.len() || i1 >= positions.len() || i2 >= positions.len() {
                    continue;
                }
                let a = positions[i0].to_vec();
                let b = positions[i1].to_vec();
                let c = positions[i2].to_vec();
                let n_sum = (b - a).cross(c - a);
                let n_norm = n_sum.norm();
                let Some(normal) = n_sum.normalized() else { continue };
                let mut map_v = |orig: usize| {
                    let cur = remap[orig];
                    if cur != usize::MAX {
                        cur
                    } else {
                        let idx = raw_points.len();
                        raw_points.push(positions[orig].to_vec());
                        remap[orig] = idx;
                        idx
                    }
                };
                let mat_id = material_ids.get(ti).copied().unwrap_or(0);
                valid_tris.push(([map_v(i0), map_v(i1), map_v(i2)], normal, 0.5 * n_norm, mat_id));
            }
            if valid_tris.is_empty() {
                return self.find_or_insert(empty_prepared());
            }
            let palette_hash = palette_hash_from_tris(&valid_tris);
            let (center, volume, total_area) = compute_mesh_mass_props(&raw_points, &valid_tris);
            let verts: Vec<Vec3> = raw_points.iter().map(|&p| p - center).collect();
            let scale = verts.iter().map(|v| v.norm()).fold(1.0f64, f64::max);
            let area = total_area.max(0.0);
            let area_window = (1e-4 * area).max(1e-4 * scale * CONGRUENCE_TOL * scale).max(1e-5);
            let lo = (area - area_window).max(0.0).to_bits();
            let hi = (area + area_window).to_bits();

            let mut matched = Vec::new();
            let mut v_map = Vec::new();
            let mut inv_map = Vec::new();
            let mut sorted_x: Vec<(f64, usize)> = Vec::new();
            for &(_, _, fam_id) in self.by_area.range((palette_hash, lo, 0)..=(palette_hash, hi, u32::MAX)).map(|(k, _)| k) {
                let rep = &self.families[fam_id as usize].shape;
                if !rep.is_tri_only || rep.verts.len() != verts.len() || rep.faces.len() != valid_tris.len() {
                    continue;
                }
                let tol = CONGRUENCE_TOL * rep.scale;
                let vol_tol = (1e-4 * rep.volume.abs()).max(1e-4 * rep.scale * rep.scale * tol).max(1e-7);
                let area_tol = (1e-4 * rep.area).max(1e-4 * rep.scale * tol).max(1e-7);
                if (rep.volume - volume).abs() > vol_tol || (rep.area - total_area).abs() > area_tol {
                    continue;
                }
                if sorted_x.is_empty() {
                    sorted_x.extend(verts.iter().enumerate().map(|(i, v)| (v.x, i)));
                    sorted_x.sort_by(|a, b| a.0.total_cmp(&b.0));
                }
                matched.resize(verts.len(), false);
                v_map.resize(verts.len(), 0);
                inv_map.resize(verts.len(), 0);
                let tol2 = tol * tol;
                for &r in &CARDINAL_Z_ROTS {
                    // Map other -> rep by checking vertex bijection under r^T (fast, zero alloc).
                    let rt = transpose_mat3(r);
                    let mut ok = true;
                    // Fast ordered-vertex check before sorted_x search (covers identical vertex ordering).
                    for (i, &p) in rep.verts.iter().enumerate() {
                        let q = mul_mat3_vec(r, p);
                        if (q - verts[i]).norm2() > tol2 {
                            ok = false;
                            break;
                        }
                        v_map[i] = i;
                        inv_map[i] = i;
                    }
                    if !ok {
                        matched.fill(false);
                        ok = true;
                        for (i, &p) in rep.verts.iter().enumerate() {
                            let q = mul_mat3_vec(r, p);
                            let idx_lo = sorted_x.partition_point(|&(x, _)| x < q.x - tol);
                            let mut best: Option<(f64, usize)> = None;
                            for &(x, j) in &sorted_x[idx_lo..] {
                                if x > q.x + tol {
                                    break;
                                }
                                if matched[j] {
                                    continue;
                                }
                                let d2 = (q - verts[j]).norm2();
                                if d2 <= tol2 && best.map_or(true, |(bd, _)| d2 < bd) {
                                    best = Some((d2, j));
                                }
                            }
                            match best {
                                Some((_, j)) => {
                                    matched[j] = true;
                                    v_map[i] = j;
                                    inv_map[j] = i;
                                }
                                None => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                    }
                    if !ok {
                        continue;
                    }
                    // Verify triangle bijection + outward normals + per-triangle material using `rep.tri_map` (zero alloc!).
                    let mut faces_ok = true;
                    for &(lp, onorm, _, omat) in &valid_tris {
                        let mapped = canonical_tri([inv_map[lp[0]], inv_map[lp[1]], inv_map[lp[2]]]);
                        let Some(&rep_fi) = rep.tri_map.get(&mapped) else {
                            faces_ok = false;
                            break;
                        };
                        let rf = &rep.faces[rep_fi];
                        if rf.material_id != omat || mul_mat3_vec(rt, onorm).dot(rf.normal) < 1.0 - 1e-4 {
                            faces_ok = false;
                            break;
                        }
                    }
                    if faces_ok {
                        return (fam_id, r, center);
                    }
                }
            }
        }
        self.find_or_insert(PreparedSolid::from_mesh_with_materials(
            positions,
            triangles,
            material_ids,
            materials,
        ))
    }

    /// Finds an existing family congruent to `solid` under a proper rigid motion (`det(R) = +1`),
    /// or inserts `solid` as a new family. Returns `(family_id, rotation, translation)`.
    pub(crate) fn find_or_insert(&mut self, solid: PreparedSolid) -> (u32, Mat3, Vec3) {
        let ph = solid.palette_hash;
        let area = solid.area.max(0.0);
        let center = solid.center;
        let area_window = (1e-4 * area).max(1e-4 * solid.scale * CONGRUENCE_TOL * solid.scale).max(1e-5);
        let lo = (area - area_window).max(0.0).to_bits();
        let hi = (area + area_window).to_bits();

        for &(_, _, fam_id) in self.by_area.range((ph, lo, 0)..=(ph, hi, u32::MAX)).map(|(k, _)| k) {
            let fam = &self.families[fam_id as usize];
            if let Some(rot) = match_proper_rigid(&fam.shape, &solid) {
                return (fam_id, rot, center);
            }
        }

        let fam_id = self.families.len() as u32;
        self.by_area.insert((ph, area.to_bits(), fam_id), ());
        self.families.push(solid.into_family());
        (fam_id, MAT3_IDENTITY, center)
    }
}

/// Attempts to find a proper rigid rotation `R` (`R^T R = I`, `det(R) = +1`) such that
/// `R * rep ≈ other` within `CONGRUENCE_TOL * rep.scale` on all vertices, faces, and materials.
fn match_proper_rigid(rep: &FamilyShape, other: &PreparedSolid) -> Option<Mat3> {
    if rep.palette_hash != other.palette_hash
        || rep.verts.len() != other.verts.len()
        || rep.faces.len() != other.faces.len()
        || rep.total_loops != other.total_loops
        || rep.edge_sigs.len() != other.edge_sigs.len()
    {
        return None;
    }
    if rep.verts.is_empty() {
        return Some(MAT3_IDENTITY);
    }

    let tol = CONGRUENCE_TOL * rep.scale;
    let vol_tol = (1e-4 * rep.volume.abs())
        .max(1e-4 * rep.scale * rep.scale * tol)
        .max(1e-7);
    let area_tol = (1e-4 * rep.area)
        .max(1e-4 * rep.scale * tol)
        .max(1e-7);
    if (rep.volume - other.volume).abs() > vol_tol || (rep.area - other.area).abs() > area_tol {
        return None;
    }
    let rad_tol = 2.0 * tol;
    for (&a, &b) in rep.sorted_radii.iter().zip(&other.sorted_radii) {
        if (a - b).abs() > rad_tol {
            return None;
        }
    }
    let edge_tol = 4.0 * tol;
    for (&a, &b) in rep.sorted_edge_lens.iter().zip(&other.sorted_edge_lens) {
        if (a - b).abs() > edge_tol {
            return None;
        }
    }

    let mut matched = vec![false; other.verts.len()];
    let mut v_map = vec![0usize; rep.verts.len()];

    // Fast path: purely translated copies keep the identity rotation bit-exact.
    if let Some(r) = verify_rotation(rep, other, MAT3_IDENTITY, tol, &mut matched, &mut v_map) {
        return Some(r);
    }

    if rep.edge_sigs.is_empty() {
        return None;
    }
    let anchor = &rep.edge_sigs[rep.anchor_edge];
    let anchor_t = transpose_mat3(anchor.frame);
    let len_tol = 4.0 * tol;
    let farea_tol = (12.0 * tol * rep.scale).max(1e-5 * anchor.face_area).max(1e-7);
    let tarea_tol = (12.0 * tol * rep.scale).max(1e-5 * anchor.twin_area).max(1e-7);
    let trig_tol = 1e-3;

    for cand in &other.edge_sigs {
        if cand.material_id != anchor.material_id
            || cand.has_twin != anchor.has_twin
            || (cand.len - anchor.len).abs() > len_tol
            || (cand.prev_len - anchor.prev_len).abs() > len_tol
            || (cand.face_area - anchor.face_area).abs() > farea_tol
            || (cand.has_twin && (cand.twin_area - anchor.twin_area).abs() > tarea_tol)
            || (cand.corner_cos - anchor.corner_cos).abs() > trig_tol
            || (cand.corner_sin - anchor.corner_sin).abs() > trig_tol
            || (cand.dihedral_cos - anchor.dihedral_cos).abs() > trig_tol
            || (cand.dihedral_sin - anchor.dihedral_sin).abs() > trig_tol
        {
            continue;
        }
        let r0 = orthonormalize_proper(mul_mat3(cand.frame, anchor_t));
        if let Some(r) = verify_rotation(rep, other, r0, tol, &mut matched, &mut v_map) {
            return Some(r);
        }
    }

    None
}

fn verify_rotation(
    rep: &FamilyShape,
    other: &PreparedSolid,
    r0: Mat3,
    tol: f64,
    matched: &mut [bool],
    v_map: &mut [usize],
) -> Option<Mat3> {
    let mut r = r0;
    if !match_vertices(rep, other, r, tol, matched, v_map) {
        // Guard against anchor-edge leverage amplification on slightly perturbed geometries.
        if !match_vertices(rep, other, r, 10.0 * tol, matched, v_map) {
            return None;
        }
        r = horn_rotation(&rep.verts, &other.verts, v_map);
        if !match_vertices(rep, other, r, tol, matched, v_map) {
            return None;
        }
    }

    if !match_faces(rep, other, r, v_map) {
        return None;
    }
    Some(r)
}

fn match_vertices(
    rep: &FamilyShape,
    other: &PreparedSolid,
    r: Mat3,
    tol: f64,
    matched: &mut [bool],
    v_map: &mut [usize],
) -> bool {
    matched.fill(false);
    let tol2 = tol * tol;
    let sorted = &other.verts_sorted_x;
    for (i, &p) in rep.verts.iter().enumerate() {
        let q = mul_mat3_vec(r, p);
        let lo = sorted.partition_point(|&(x, _)| x < q.x - tol);
        let mut best: Option<(f64, usize)> = None;
        for &(x, j) in &sorted[lo..] {
            if x > q.x + tol {
                break;
            }
            if matched[j] {
                continue;
            }
            let d2 = (q - other.verts[j]).norm2();
            if d2 <= tol2 && best.map_or(true, |(bd, _)| d2 < bd) {
                best = Some((d2, j));
            }
        }
        match best {
            Some((_, j)) => {
                matched[j] = true;
                v_map[i] = j;
            }
            None => return false,
        }
    }
    true
}

fn match_faces(rep: &FamilyShape, other: &PreparedSolid, r: Mat3, v_map: &[usize]) -> bool {
    let mut mapped_outer = Vec::new();
    let mut mapped_holes = Vec::new();
    for f in &rep.faces {
        mapped_outer.clear();
        mapped_outer.extend(f.outer.iter().map(|&v| v_map[v]));
        let canon_outer = canonical_loop(&mapped_outer);

        mapped_holes.clear();
        for h in &f.holes {
            let mh: Vec<usize> = h.iter().map(|&v| v_map[v]).collect();
            mapped_holes.push(canonical_loop(&mh));
        }
        mapped_holes.sort();

        let Some(&other_fi) = other.face_map.get(&(canon_outer, mapped_holes.clone())) else {
            return false;
        };
        let of = &other.faces[other_fi];
        if f.material_id != of.material_id {
            return false;
        }
        // Verify outward normal agrees (rejects any inside-out or mirrored face mapping).
        if mul_mat3_vec(r, f.normal).dot(of.normal) < 1.0 - 1e-4 {
            return false;
        }
        debug_assert_eq!(of.canon_outer.len(), f.canon_outer.len());
        debug_assert_eq!(of.canon_holes.len(), f.canon_holes.len());
    }
    true
}

/// Horn's (1987) closed-form quaternion method for the optimal proper rotation `R` (`det(R) = +1`)
/// minimizing `sum_i ||R * a[i] - b[v_map[i]]||^2`.
fn horn_rotation(a: &[Vec3], b: &[Vec3], v_map: &[usize]) -> Mat3 {
    let mut s = [[0.0f64; 3]; 3];
    for (i, &ai) in a.iter().enumerate() {
        let bi = b[v_map[i]];
        let av = [ai.x, ai.y, ai.z];
        let bv = [bi.x, bi.y, bi.z];
        for r in 0..3 {
            for c in 0..3 {
                s[r][c] += av[r] * bv[c];
            }
        }
    }
    let (sxx, sxy, sxz) = (s[0][0], s[0][1], s[0][2]);
    let (syx, syy, syz) = (s[1][0], s[1][1], s[1][2]);
    let (szx, szy, szz) = (s[2][0], s[2][1], s[2][2]);

    let mut n = [
        [sxx + syy + szz, syz - szy,       szx - sxz,       sxy - syx],
        [syz - szy,       sxx - syy - szz, sxy + syx,       szx + sxz],
        [szx - sxz,       sxy + syx,      -sxx + syy - szz, syz + szy],
        [sxy - syx,       szx + sxz,       syz + szy,      -sxx - syy + szz],
    ];
    let mut vecs = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];

    // Symmetric 4x4 Jacobi eigendecomposition.
    for _ in 0..50 {
        let mut p = 0;
        let mut q = 1;
        let mut max_off = 0.0f64;
        for i in 0..4 {
            for j in (i + 1)..4 {
                let val = n[i][j].abs();
                if val > max_off {
                    max_off = val;
                    p = i;
                    q = j;
                }
            }
        }
        if max_off < 1e-15 {
            break;
        }
        let diff = n[q][q] - n[p][p];
        let t = if diff.abs() < 1e-30 {
            1.0
        } else {
            let phi = diff / (2.0 * n[p][q]);
            let sign = if phi >= 0.0 { 1.0 } else { -1.0 };
            sign / (phi.abs() + (1.0 + phi * phi).sqrt())
        };
        let c = 1.0 / (1.0 + t * t).sqrt();
        let sn = t * c;

        let npp = n[p][p];
        let nqq = n[q][q];
        let npq = n[p][q];
        n[p][p] = npp - t * npq;
        n[q][q] = nqq + t * npq;
        n[p][q] = 0.0;
        n[q][p] = 0.0;

        for k in 0..4 {
            if k != p && k != q {
                let nkp = n[k][p];
                let nkq = n[k][q];
                n[k][p] = c * nkp - sn * nkq;
                n[p][k] = n[k][p];
                n[k][q] = sn * nkp + c * nkq;
                n[q][k] = n[k][q];
            }
        }
        for row in &mut vecs {
            let vp = row[p];
            let vq = row[q];
            row[p] = c * vp - sn * vq;
            row[q] = sn * vp + c * vq;
        }
    }

    let mut best_col = 0;
    for c in 1..4 {
        if n[c][c] > n[best_col][best_col] {
            best_col = c;
        }
    }
    let w = vecs[0][best_col];
    let x = vecs[1][best_col];
    let y = vecs[2][best_col];
    let z = vecs[3][best_col];
    let norm = (w * w + x * x + y * y + z * z).sqrt();
    if norm == 0.0 {
        return MAT3_IDENTITY;
    }
    let (w, x, y, z) = (w / norm, x / norm, y / norm, z / norm);
    let r = [
        [
            w * w + x * x - y * y - z * z,
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            w * w - x * x + y * y - z * z,
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            w * w - x * x - y * y + z * z,
        ],
    ];
    orthonormalize_proper(r)
}
