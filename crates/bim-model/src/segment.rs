//! MEP segment solids (spec/schema.md, "Derived geometry rules"): a `Segment` runs from the `x y z`
//! of its `from` Port to that of its `to` Port, as a prism of its cross-section.
//!
//! * `round`: a 16-gon prism with every vertex at radius `diameter / 2` from the axis (so the pipe
//!   is slightly thinner between the vertices than `diameter`).
//! * `rect`: a box with `width` horizontal and perpendicular to the axis and `height` vertical.
//!
//! Both are right prisms: the end caps are perpendicular to the axis, which therefore need not be
//! horizontal. The cross-section is laid out in the frame `(u, v)`: `u = axis × z` normalised (the
//! horizontal direction to the right of the axis; `x` for a vertical axis) and `v = axis × u`.
//! Seen from the `to` end, `u` then `v` run counter-clockwise, so `u × v = axis`. For a
//! horizontal axis `v` is exactly `−z`, `u` is exactly horizontal and the rectangle's `width`
//! runs along `u` and its `height` along `v`; for a sloped duct `v` is the in-section direction
//! closest to vertical, and for a vertical one `width` runs along `x` and `height` along `y`.
//!
//! The mesh has one vertex per corner of each end ring and no others (a cap is a fan of the ring),
//! so it is closed, consistently oriented (outward) and a 2-manifold by construction. Round
//! vertex `k` of a ring is at angle `2πk/16` from `u` towards `v`.
//!
//! A segment without a solid is simply not an element: a port that is missing or not a Port, a
//! coordinate or size that is missing or not finite, a non-positive size, an unknown `shape`, or
//! two ports at the same place. Nothing here needs the segment's `system` or hydraulics.

use bim_doc::{Entity, Value};
use bim_geom::Point3;

use crate::build::{num, target, Cx};
use crate::Mesh;

/// Sides of the polygon that a round segment's circle is cut into.
pub const ROUND_SIDES: usize = 16;

/// Shortest segment that has a solid (m).
const MIN_LENGTH: f64 = 1e-9;

/// A segment's cross-section.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Section {
    /// A [`ROUND_SIDES`]-gon whose vertices are at radius `diameter / 2`.
    Round { diameter: f64 },
    /// A rectangle `width` across (horizontal) and `height` up.
    Rect { width: f64, height: f64 },
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(a: [f64; 3]) -> f64 {
    dot3(a, a).sqrt()
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Rotates `vec` around unit `axis` by `angle` radians (Rodrigues' rotation formula).
fn rotate_around(vec: [f64; 3], axis: [f64; 3], angle: f64) -> [f64; 3] {
    let (s, c) = angle.sin_cos();
    let k_cross_v = cross(axis, vec);
    let k_dot_v = dot3(axis, vec);
    add(add(scale(vec, c), scale(k_cross_v, s)), scale(axis, k_dot_v * (1.0 - c)))
}

fn initial_frame(axis: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    // `axis × z` is horizontal and perpendicular to the axis; it vanishes for a vertical axis.
    let side = cross(axis, [0.0, 0.0, 1.0]);
    let side_len = (side[0] * side[0] + side[1] * side[1]).sqrt();
    let u = if side_len > 1e-12 { [side[0] / side_len, side[1] / side_len, 0.0] } else { [1.0, 0.0, 0.0] };
    let v = cross(axis, u);
    (u, v)
}

fn section_valid(section: Section) -> bool {
    match section {
        Section::Round { diameter } => diameter.is_finite() && diameter > 0.0,
        Section::Rect { width, height } => width.is_finite() && width > 0.0 && height.is_finite() && height > 0.0,
    }
}

fn section_profile(section: Section) -> Vec<(f64, f64)> {
    match section {
        Section::Round { diameter } => {
            let r = diameter / 2.0;
            (0..ROUND_SIDES)
                .map(|k| {
                    let theta = 2.0 * std::f64::consts::PI * k as f64 / ROUND_SIDES as f64;
                    (r * theta.cos(), r * theta.sin())
                })
                .collect()
        }
        Section::Rect { width, height } => {
            let (hw, hh) = (width / 2.0, height / 2.0);
            vec![(hw, hh), (-hw, hh), (-hw, -hh), (hw, -hh)]
        }
    }
}

/// The closed, outward-oriented prism from `a` to `b` with cross-section `section`, or `None` when
/// the segment is degenerate: `|b − a| ≤ 1e-9`, a size that is not a positive finite number or a
/// non-finite coordinate.
pub fn segment_mesh(a: [f64; 3], b: [f64; 3], section: Section) -> Option<Mesh> {
    let d = sub(b, a);
    let length = norm(d);
    if !section_valid(section) || !length.is_finite() || !(length > MIN_LENGTH) {
        return None;
    }
    let axis = d.map(|x| x / length);
    let (u, v) = initial_frame(axis);
    let profile = section_profile(section);
    let at = |cu: f64, cv: f64| add(scale(u, cu), scale(v, cv));
    let ring: Vec<[f64; 3]> = profile.into_iter().map(|(cu, cv)| at(cu, cv)).collect();
    let n = ring.len() as u32;
    let mut mesh = Mesh::default();
    for end in [a, b] {
        mesh.positions.extend(ring.iter().map(|r| Point3::new(end[0] + r[0], end[1] + r[1], end[2] + r[2])));
    }
    for k in 1..n - 1 {
        mesh.triangles.push([n, n + k, n + k + 1]); // the cap at `b`, facing along the axis
        mesh.triangles.push([0, k + 1, k]); // the cap at `a`, facing against it
    }
    for k in 0..n {
        let k1 = (k + 1) % n;
        mesh.triangles.push([k, k1, n + k1]);
        mesh.triangles.push([k, n + k1, n + k]);
    }
    Some(mesh)
}

/// The closed, outward-oriented swept tube along a 3D polyline `points` with mitred elbows at
/// interior bends, or `None` if `section` is invalid, any coordinate is non-finite, or the
/// polyline has total length ≤ 1e-9.
pub fn segment_polyline_mesh(points: &[[f64; 3]], section: Section) -> Option<Mesh> {
    if !section_valid(section) || points.len() < 2 {
        return None;
    }
    for p in points {
        if !p.iter().all(|c| c.is_finite()) {
            return None;
        }
    }
    // Deduplicate consecutive near-identical vertices.
    let mut dedup: Vec<[f64; 3]> = Vec::with_capacity(points.len());
    dedup.push(points[0]);
    for &p in &points[1..] {
        if norm(sub(p, *dedup.last().unwrap())) > MIN_LENGTH {
            dedup.push(p);
        }
    }
    if dedup.len() < 2 {
        return None;
    }
    // Drop collinear interior vertices (0° bends) so every interior vertex is a genuine bend.
    let mut clean: Vec<[f64; 3]> = Vec::with_capacity(dedup.len());
    clean.push(dedup[0]);
    for i in 1..dedup.len() - 1 {
        let prev = *clean.last().unwrap();
        let cur = dedup[i];
        let next = dedup[i + 1];
        let d_in = sub(cur, prev);
        let d_out = sub(next, cur);
        let l_in = norm(d_in);
        let l_out = norm(d_out);
        if l_in <= MIN_LENGTH || l_out <= MIN_LENGTH {
            continue;
        }
        let cos_a = dot3(d_in, d_out) / (l_in * l_out);
        if cos_a < 1.0 - 1e-9 {
            clean.push(cur);
        }
    }
    clean.push(*dedup.last().unwrap());
    if clean.len() < 2 {
        return None;
    }
    if clean.len() == 2 {
        return segment_mesh(clean[0], clean[1], section);
    }

    let legs = clean.len() - 1;
    let mut dirs = Vec::with_capacity(legs);
    let mut lens = Vec::with_capacity(legs);
    for i in 0..legs {
        let d = sub(clean[i + 1], clean[i]);
        let l = norm(d);
        if !(l > MIN_LENGTH) {
            return None;
        }
        dirs.push(scale(d, 1.0 / l));
        lens.push(l);
    }

    let profile = section_profile(section);
    let n = profile.len() as u32;
    let (mut u, mut v) = initial_frame(dirs[0]);

    let mut rings: Vec<Vec<[f64; 3]>> = Vec::with_capacity(clean.len());
    // Ring 0 at start port (perpendicular to dirs[0]).
    rings.push(
        profile
            .iter()
            .map(|&(cu, cv)| add(clean[0], add(scale(u, cu), scale(v, cv))))
            .collect(),
    );

    // Interior mitred rings with parallel-transported frames.
    for i in 1..clean.len() - 1 {
        let t_in = dirs[i - 1];
        let t_out = dirs[i];
        let bisector = add(t_in, t_out);
        let bis_len = norm(bisector);
        if bis_len > 1e-6 {
            let n_m = scale(bisector, 1.0 / bis_len);
            let denom = dot3(t_in, n_m).max(1e-6);
            let max_shift = 0.45 * lens[i - 1].min(lens[i]);
            let ring: Vec<[f64; 3]> = profile
                .iter()
                .map(|&(cu, cv)| {
                    let r_vec = add(scale(u, cu), scale(v, cv));
                    let shift = (-dot3(r_vec, n_m) / denom).clamp(-max_shift, max_shift);
                    add(clean[i], add(r_vec, scale(t_in, shift)))
                })
                .collect();
            rings.push(ring);

            // Parallel-transport (u, v) from t_in to t_out around t_in × t_out.
            let rot_axis = cross(t_in, t_out);
            let rot_len = norm(rot_axis);
            if rot_len > 1e-12 {
                let axis_u = scale(rot_axis, 1.0 / rot_len);
                let angle = dot3(t_in, t_out).clamp(-1.0, 1.0).acos();
                let u_rot = rotate_around(u, axis_u, angle);
                let u_orth = sub(u_rot, scale(t_out, dot3(u_rot, t_out)));
                let u_len = norm(u_orth);
                if u_len > 1e-12 {
                    u = scale(u_orth, 1.0 / u_len);
                }
                v = cross(t_out, u);
            }
        } else {
            // 180° hairpin reversal fallback: perpendicular ring and flipped u.
            rings.push(
                profile
                    .iter()
                    .map(|&(cu, cv)| add(clean[i], add(scale(u, cu), scale(v, cv))))
                    .collect(),
            );
            u = scale(u, -1.0);
            v = cross(t_out, u);
        }
    }

    // Final ring at end port (perpendicular to dirs[legs - 1]).
    let last = *clean.last().unwrap();
    rings.push(
        profile
            .iter()
            .map(|&(cu, cv)| add(last, add(scale(u, cu), scale(v, cv))))
            .collect(),
    );

    let m = rings.len() as u32;
    let mut mesh = Mesh::default();
    mesh.positions.reserve((m * n) as usize);
    for ring in &rings {
        for p in ring {
            mesh.positions.push(Point3::new(p[0], p[1], p[2]));
        }
    }
    let last_base = (m - 1) * n;
    for k in 1..n - 1 {
        mesh.triangles.push([last_base, last_base + k, last_base + k + 1]); // end cap
        mesh.triangles.push([0, k + 1, k]); // start cap
    }
    for r in 0..m - 1 {
        let base_a = r * n;
        let base_b = (r + 1) * n;
        for k in 0..n {
            let k1 = (k + 1) % n;
            mesh.triangles.push([base_a + k, base_a + k1, base_b + k1]);
            mesh.triangles.push([base_a + k, base_b + k1, base_b + k]);
        }
    }
    Some(mesh)
}

/// The position of the Port that the Ref prop `key` of `e` refers to.
fn port_position(cx: &Cx, e: &Entity, key: &str) -> Option<[f64; 3]> {
    let port = target(cx, e, key, "Port")?;
    Some([num(cx, &port, "x")?, num(cx, &port, "y")?, num(cx, &port, "z")?])
}

/// Flattened `waypoints` list `[x1, y1, z1, ...]` of a `Segment`, if present.
/// Returns `None` if `waypoints` is present but malformed.
fn parse_waypoints(e: &Entity) -> Option<Vec<[f64; 3]>> {
    match e.props.get("waypoints") {
        None => Some(Vec::new()),
        Some(Value::List(items)) if items.len() % 3 == 0 => {
            let mut pts = Vec::with_capacity(items.len() / 3);
            for chunk in items.chunks_exact(3) {
                let (Value::Num(x), Value::Num(y), Value::Num(z)) = (&chunk[0], &chunk[1], &chunk[2]) else {
                    return None;
                };
                if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                    return None;
                }
                pts.push([*x, *y, *z]);
            }
            Some(pts)
        }
        Some(_) => None,
    }
}

/// The solid of the `Segment` entity `e`, if it has one.
pub(crate) fn segment_element(cx: &Cx, e: &Entity) -> Option<Mesh> {
    let (a, b) = (port_position(cx, e, "from")?, port_position(cx, e, "to")?);
    let section = match e.props.get("shape") {
        Some(Value::Text(s)) if s == "round" => Section::Round { diameter: num(cx, e, "diameter")? },
        Some(Value::Text(s)) if s == "rect" => Section::Rect { width: num(cx, e, "width")?, height: num(cx, e, "height")? },
        _ => return None,
    };
    let waypoints = parse_waypoints(e)?;
    if waypoints.is_empty() {
        segment_mesh(a, b, section)
    } else {
        let mut pts = Vec::with_capacity(waypoints.len() + 2);
        pts.push(a);
        pts.extend(waypoints);
        pts.push(b);
        segment_polyline_mesh(&pts, section)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(m: &Mesh, i: usize) -> [f64; 3] {
        [m.positions[i].x, m.positions[i].y, m.positions[i].z]
    }

    fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    /// The 16-gon's area for circumradius `r`.
    fn a16(r: f64) -> f64 {
        8.0 * (std::f64::consts::PI / 8.0).sin() * r * r
    }

    /// (distance along the axis from `a`, distance from the axis line) of every vertex.
    fn along_and_radial(m: &Mesh, a: [f64; 3], b: [f64; 3]) -> Vec<(f64, f64)> {
        let d = sub(b, a);
        let len = dot(d, d).sqrt();
        let ax = d.map(|x| x / len);
        (0..m.positions.len())
            .map(|i| {
                let rel = sub(p(m, i), a);
                let t = dot(rel, ax);
                let radial = [rel[0] - t * ax[0], rel[1] - t * ax[1], rel[2] - t * ax[2]];
                (t, dot(radial, radial).sqrt())
            })
            .collect()
    }

    const AXES: [([f64; 3], [f64; 3]); 7] = [
        ([2.0, -1.0, 1.5], [2.0, 1.0, 1.5]),   // +y
        ([1.0, 0.18, 0.5], [3.0, 0.18, 0.5]),  // +x
        ([5.0, 3.0, 1.0], [2.0, 3.0, 1.0]),    // -x
        ([0.0, 0.0, 0.0], [3.0, 4.0, 0.0]),    // horizontal diagonal
        ([1.0, 2.0, 3.0], [1.0, 2.0, 7.0]),    // +z
        ([1.0, 2.0, 7.0], [1.0, 2.0, 3.0]),    // -z
        ([-1.0, 2.0, 0.5], [2.0, 0.0, 3.0]),   // sloped
    ];

    #[test]
    fn a_round_segment_is_a_closed_16_gon_prism_with_vertices_at_the_radius() {
        for (a, b) in AXES {
            let d = 0.1;
            let m = segment_mesh(a, b, Section::Round { diameter: d }).unwrap();
            let len = dot(sub(b, a), sub(b, a)).sqrt();
            assert!(m.is_closed(), "{a:?} -> {b:?}");
            assert!(m.to_solid().is_closed_manifold(), "{a:?} -> {b:?}");
            assert_eq!((m.positions.len(), m.triangles.len()), (32, 60), "{a:?} -> {b:?}");
            let rt = along_and_radial(&m, a, b);
            for (i, &(t, r)) in rt.iter().enumerate() {
                assert!((r - d / 2.0).abs() < 1e-12, "vertex {i}: radius {r}");
                let want = if i < 16 { 0.0 } else { len };
                assert!((t - want).abs() < 1e-12, "vertex {i}: {t} vs {want}");
            }
            // Positive: outward-oriented (an inward mesh has the negated volume).
            let want = a16(d / 2.0) * len;
            assert!((m.volume() - want).abs() < 1e-12 * want, "{a:?} -> {b:?}: {} vs {want}", m.volume());
            // The ring is a regular 16-gon: neighbouring vertices are one side apart.
            let side = 2.0 * (d / 2.0) * (std::f64::consts::PI / 16.0).sin();
            for k in 0..16 {
                let e = sub(p(&m, k), p(&m, (k + 1) % 16));
                assert!((dot(e, e).sqrt() - side).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn a_round_segment_starts_on_the_horizontal_side_of_its_axis() {
        // Vertex 0 lies in the horizontal plane through the axis, on the right of the direction.
        let m = segment_mesh([1.0, 0.18, 0.5], [3.0, 0.18, 0.5], Section::Round { diameter: 0.1 }).unwrap();
        let v0 = p(&m, 0);
        assert!((v0[0] - 1.0).abs() < 1e-15 && (v0[1] - 0.13).abs() < 1e-15 && (v0[2] - 0.5).abs() < 1e-15, "{v0:?}");
        // The prism is thinner than the circle only between vertices: the apothem is R cos(π/16).
        let m = segment_mesh([0.0; 3], [1.0, 0.0, 0.0], Section::Round { diameter: 2.0 }).unwrap();
        let zs: Vec<f64> = (0..16).map(|k| p(&m, k)[2]).collect();
        assert!((zs.iter().cloned().fold(f64::MIN, f64::max) - 1.0).abs() < 1e-12, "a vertex is at the top");
    }

    #[test]
    fn a_rect_segment_is_a_box_with_horizontal_width_and_vertical_height() {
        for (a, b) in AXES {
            let (w, h) = (0.4, 0.3);
            let m = segment_mesh(a, b, Section::Rect { width: w, height: h }).unwrap();
            let len = dot(sub(b, a), sub(b, a)).sqrt();
            assert!(m.is_closed() && m.to_solid().is_closed_manifold(), "{a:?} -> {b:?}");
            assert_eq!((m.positions.len(), m.triangles.len()), (8, 12));
            assert!((m.volume() - w * h * len).abs() < 1e-12, "{a:?} -> {b:?}: {}", m.volume());
            let ax = sub(b, a).map(|x| x / len);
            let horizontal = ax[2].abs() < 1e-12;
            let vertical = ax[0].abs() < 1e-12 && ax[1].abs() < 1e-12;
            let ptp = |f: &dyn Fn(usize) -> f64| {
                let vals: Vec<f64> = (0..8).map(f).collect();
                vals.iter().cloned().fold(f64::MIN, f64::max) - vals.iter().cloned().fold(f64::MAX, f64::min)
            };
            if horizontal {
                // `width` across the axis in the horizontal plane, `height` straight up.
                let across = [ax[1], -ax[0], 0.0];
                assert!((ptp(&|i| dot(p(&m, i), across)) - w).abs() < 1e-12, "{a:?} -> {b:?}");
                assert!((ptp(&|i| p(&m, i)[2]) - h).abs() < 1e-12, "{a:?} -> {b:?}");
                for i in 0..8 {
                    assert!((p(&m, i)[2] - a[2]).abs() - h / 2.0 < 1e-12);
                }
            }
            if vertical {
                assert!((ptp(&|i| p(&m, i)[0]) - w).abs() < 1e-12 && (ptp(&|i| p(&m, i)[1]) - h).abs() < 1e-12);
            }
            // The caps are perpendicular to the axis whatever the slope.
            for (t, _) in along_and_radial(&m, a, b) {
                assert!(t.abs() < 1e-12 || (t - len).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn horizontal_rect_ducts_have_exact_coordinates() {
        let m = segment_mesh([4.0, -1.0, 1.0], [4.0, 1.0, 1.0], Section::Rect { width: 0.4, height: 0.3 }).unwrap();
        for i in 0..8 {
            let q = p(&m, i);
            assert!([3.8, 4.2].contains(&q[0]) && [-1.0, 1.0].contains(&q[1]) && [0.85, 1.15].contains(&q[2]), "{q:?}");
        }
    }

    #[test]
    fn degenerate_segments_have_no_solid() {
        let ok = Section::Round { diameter: 0.1 };
        assert!(segment_mesh([0.0; 3], [1.0, 0.0, 0.0], ok).is_some());
        assert!(segment_mesh([1.0, 2.0, 3.0], [1.0, 2.0, 3.0], ok).is_none(), "zero length");
        assert!(segment_mesh([0.0; 3], [5e-10, 0.0, 0.0], ok).is_none(), "shorter than a nanometre");
        assert!(segment_mesh([0.0; 3], [2e-9, 0.0, 0.0], ok).is_some());
        for bad in [0.0, -0.1, f64::NAN, f64::INFINITY] {
            assert!(segment_mesh([0.0; 3], [1.0, 0.0, 0.0], Section::Round { diameter: bad }).is_none(), "{bad}");
            assert!(segment_mesh([0.0; 3], [1.0, 0.0, 0.0], Section::Rect { width: bad, height: 0.1 }).is_none(), "{bad}");
            assert!(segment_mesh([0.0; 3], [1.0, 0.0, 0.0], Section::Rect { width: 0.1, height: bad }).is_none(), "{bad}");
        }
        assert!(segment_mesh([0.0, f64::NAN, 0.0], [1.0, 0.0, 0.0], ok).is_none());
        assert!(segment_mesh([0.0; 3], [f64::INFINITY, 0.0, 0.0], ok).is_none());
    }

    #[test]
    fn routed_polyline_round_and_rect_are_closed_manifold_with_exact_volume() {
        let pts = [[0.0, 0.0, 0.2], [4.0, 0.0, 0.2], [4.0, 3.0, 0.2], [4.0, 3.0, 2.7]];
        let total_len = 4.0 + 3.0 + 2.5;

        let d = 0.05;
        let m_round = segment_polyline_mesh(&pts, Section::Round { diameter: d }).unwrap();
        assert!(m_round.is_closed(), "round polyline mesh must be closed");
        assert!(m_round.to_solid().is_closed_manifold(), "round polyline mesh must be a 2-manifold");
        let want_round = a16(d / 2.0) * total_len;
        assert!(
            (m_round.volume() - want_round).abs() < 1e-9 * want_round,
            "round polyline volume {} vs {want_round}",
            m_round.volume()
        );

        let (w, h) = (0.3, 0.2);
        let m_rect = segment_polyline_mesh(&pts, Section::Rect { width: w, height: h }).unwrap();
        assert!(m_rect.is_closed(), "rect polyline mesh must be closed");
        assert!(m_rect.to_solid().is_closed_manifold(), "rect polyline mesh must be a 2-manifold");
        let want_rect = w * h * total_len;
        assert!(
            (m_rect.volume() - want_rect).abs() < 1e-9 * want_rect,
            "rect polyline volume {} vs {want_rect}",
            m_rect.volume()
        );
    }
}
