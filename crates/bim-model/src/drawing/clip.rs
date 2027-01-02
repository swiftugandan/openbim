//! Clipping a closed triangle mesh to a half-space, capped by its section.

use std::collections::HashMap;

use bim_geom::{Point3, Polygon3, Solid, Vec3};
use crate::Mesh;

/// The part of `mesh` with depth `p·f ≥ c`, as a [`Solid`] whose faces are the clipped triangles
/// plus the `cap` regions (the section by the plane, outer loops counter-clockwise about `−f`).
/// `None` when nothing of the mesh lies on the far side; the mesh itself when nothing lies on the
/// near side.
///
/// Vertices within a small tolerance of the plane count as kept. A crossing point is computed
/// once per mesh edge from its endpoints in a fixed order, so neighbouring triangles share it
/// exactly and the clipped faces stay edge-to-edge.
pub(crate) fn clip_far(mesh: &Mesh, f: Vec3, c: f64, cap: &[Polygon3]) -> Option<Solid> {
    let (lo, hi) = mesh.bounds()?;
    let extent = (hi - lo).norm();
    let tol = 1e-9 * (extent + c.abs()).max(1e-3);
    let depth: Vec<f64> = mesh.positions.iter().map(|p| p.to_vec().dot(f) - c).collect();
    let near: Vec<bool> = depth.iter().map(|&d| d < -tol).collect();
    if !near.iter().any(|&n| n) {
        return Some(mesh.to_solid());
    }
    if mesh.triangles.iter().flatten().all(|&i| near[i as usize]) {
        return None;
    }

    let mut points: Vec<Point3> = mesh.positions.clone();
    let mut crossings: HashMap<(usize, usize), usize> = HashMap::new();
    let mut crossing = |i: usize, j: usize, points: &mut Vec<Point3>| -> usize {
        let kept = if near[i] { j } else { i };
        if depth[kept].abs() <= tol {
            return kept;
        }
        let key = (i.min(j), i.max(j));
        *crossings.entry(key).or_insert_with(|| {
            let (a, b) = key;
            let t = -depth[a] / (depth[b] - depth[a]);
            let (pa, pb) = (points[a], points[b]);
            points.push(pa + (pb - pa) * t);
            points.len() - 1
        })
    };

    let mut faces: Vec<Vec<Vec<usize>>> = Vec::new();
    for tri in &mesh.triangles {
        let t = tri.map(|i| i as usize);
        let kept = t.map(|i| !near[i]);
        if kept.iter().all(|&k| k) {
            faces.push(vec![t.to_vec()]);
            continue;
        }
        if !kept.iter().any(|&k| k) {
            continue;
        }
        let mut poly: Vec<usize> = Vec::with_capacity(4);
        for e in 0..3 {
            let (i, j) = (t[e], t[(e + 1) % 3]);
            if !near[i] {
                poly.push(i);
            }
            if near[i] != near[j] {
                let x = crossing(i, j, &mut points);
                poly.push(x);
            }
        }
        poly.dedup();
        while poly.len() > 1 && poly.first() == poly.last() {
            poly.pop();
        }
        if poly.len() >= 3 {
            faces.push(vec![poly]);
        }
    }

    for region in cap {
        let mut face = Vec::new();
        for ring in std::iter::once(&region.outer).chain(region.holes.iter()) {
            if ring.len() < 3 {
                continue;
            }
            let base = points.len();
            points.extend(ring.iter().copied());
            face.push((base..points.len()).collect::<Vec<usize>>());
        }
        if !face.is_empty() && region.outer.len() >= 3 {
            faces.push(face);
        }
    }
    Some(Solid::from_faces(points, faces))
}

/// The part of `mesh` within the depth slab `c_near ≤ p·f ≤ c_far`, capped by `near_cap` and
/// `far_cap`. `None` when nothing lies inside the slab.
pub(crate) fn clip_slab(
    mesh: &Mesh,
    f: Vec3,
    c_near: Option<f64>,
    c_far: Option<f64>,
    near_cap: &[Polygon3],
    far_cap: &[Polygon3],
) -> Option<Solid> {
    match (c_near, c_far) {
        (None, None) => Some(mesh.to_solid()),
        (Some(cn), None) => clip_far(mesh, f, cn, near_cap),
        (None, Some(cf)) => clip_far(mesh, -f, -cf, far_cap),
        (Some(cn), Some(cf)) => {
            if cf < cn {
                return None;
            }
            let (lo, hi) = mesh.bounds()?;
            let extent = (hi - lo).norm();
            let tol = 1e-9 * (extent + cn.abs().max(cf.abs())).max(1e-3);
            let mut min_d = f64::INFINITY;
            let mut max_d = f64::NEG_INFINITY;
            for p in &mesh.positions {
                let d = p.to_vec().dot(f);
                min_d = min_d.min(d);
                max_d = max_d.max(d);
            }
            if max_d < cn - tol || min_d > cf + tol {
                return None;
            }
            if min_d >= cn - tol && max_d <= cf + tol {
                return Some(mesh.to_solid());
            }
            if max_d <= cf + tol {
                return clip_far(mesh, f, cn, near_cap);
            }
            if min_d >= cn - tol {
                return clip_far(mesh, -f, -cf, far_cap);
            }
            // Mesh straddles both planes: Sutherland-Hodgman clip each triangle against
            // p·f >= cn and p·f <= cf.
            let mut points: Vec<Point3> = Vec::new();
            let mut faces: Vec<Vec<Vec<usize>>> = Vec::new();
            let clip_poly = |poly: &[Point3], normal: Vec3, offset: f64| -> Vec<Point3> {
                if poly.is_empty() {
                    return Vec::new();
                }
                let mut out = Vec::with_capacity(poly.len() + 1);
                let n = poly.len();
                for i in 0..n {
                    let a = poly[i];
                    let b = poly[(i + 1) % n];
                    let da = a.to_vec().dot(normal) - offset;
                    let db = b.to_vec().dot(normal) - offset;
                    let ka = da >= -tol;
                    let kb = db >= -tol;
                    if ka {
                        out.push(a);
                    }
                    if ka != kb {
                        let denom = da - db;
                        if denom.abs() > 1e-18 {
                            let t = (da / denom).clamp(0.0, 1.0);
                            out.push(a + (b - a) * t);
                        }
                    }
                }
                out
            };
            for tri in &mesh.triangles {
                let p0 = [
                    mesh.positions[tri[0] as usize],
                    mesh.positions[tri[1] as usize],
                    mesh.positions[tri[2] as usize],
                ];
                let p1 = clip_poly(&p0, f, cn);
                if p1.len() < 3 {
                    continue;
                }
                let p2 = clip_poly(&p1, -f, -cf);
                if p2.len() < 3 {
                    continue;
                }
                let base = points.len();
                points.extend(p2);
                faces.push(vec![(base..points.len()).collect()]);
            }
            for cap in [near_cap, far_cap] {
                for region in cap {
                    let mut face = Vec::new();
                    for ring in std::iter::once(&region.outer).chain(region.holes.iter()) {
                        if ring.len() < 3 {
                            continue;
                        }
                        let base = points.len();
                        points.extend(ring.iter().copied());
                        face.push((base..points.len()).collect::<Vec<usize>>());
                    }
                    if !face.is_empty() && region.outer.len() >= 3 {
                        faces.push(face);
                    }
                }
            }
            if faces.is_empty() {
                None
            } else {
                Some(Solid::from_faces(points, faces))
            }
        }
    }
}

// ------------------------------------------------------------------ 2D detail crop clipping

use super::{Drawing, HatchRegion, Item, Shape, SymbolPrim, P2};

fn crop_contains(rect: [f64; 4], p: P2) -> bool {
    const EPS: f64 = 1e-6;
    p[0] >= rect[0] - EPS && p[0] <= rect[2] + EPS && p[1] >= rect[1] - EPS && p[1] <= rect[3] + EPS
}

/// Liang–Barsky clip of segment `[a, b]` to axis-aligned rect `[x0, y0, x1, y1]`.
pub(crate) fn clip_segment_2d(a: P2, b: P2, r: [f64; 4]) -> Option<[P2; 2]> {
    let [x0, y0, x1, y1] = r;
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for (p, q) in [(-dx, a[0] - x0), (dx, x1 - a[0]), (-dy, a[1] - y0), (dy, y1 - a[1])] {
        if p.abs() <= 1e-12 {
            if q < -1e-9 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                if t > t1 {
                    return None;
                }
                t0 = t0.max(t);
            } else {
                if t < t0 {
                    return None;
                }
                t1 = t1.min(t);
            }
        }
    }
    let p0 = [a[0] + t0 * dx, a[1] + t0 * dy];
    let p1 = [a[0] + t1 * dx, a[1] + t1 * dy];
    ((p1[0] - p0[0]).hypot(p1[1] - p0[1]) > 1e-6).then_some([p0, p1])
}

/// Sutherland–Hodgman clip of a closed polygon ring to axis-aligned rect `[x0, y0, x1, y1]`.
pub(crate) fn clip_ring_2d(ring: &[P2], r: [f64; 4]) -> Vec<P2> {
    let [x0, y0, x1, y1] = r;
    let mut pts: Vec<P2> = ring.to_vec();
    for edge in 0..4 {
        if pts.is_empty() {
            break;
        }
        let inside = |p: P2| match edge {
            0 => p[0] >= x0,
            1 => p[0] <= x1,
            2 => p[1] >= y0,
            _ => p[1] <= y1,
        };
        let intersect = |a: P2, b: P2| -> P2 {
            match edge {
                0 | 1 => {
                    let x = if edge == 0 { x0 } else { x1 };
                    let t = if (b[0] - a[0]).abs() > 1e-12 { (x - a[0]) / (b[0] - a[0]) } else { 0.0 };
                    [x, a[1] + t * (b[1] - a[1])]
                }
                _ => {
                    let y = if edge == 2 { y0 } else { y1 };
                    let t = if (b[1] - a[1]).abs() > 1e-12 { (y - a[1]) / (b[1] - a[1]) } else { 0.0 };
                    [a[0] + t * (b[0] - a[0]), y]
                }
            }
        };
        let mut out = Vec::with_capacity(pts.len() + 1);
        let mut prev = *pts.last().unwrap();
        let mut prev_in = inside(prev);
        for &cur in &pts {
            let cur_in = inside(cur);
            if cur_in {
                if !prev_in {
                    out.push(intersect(prev, cur));
                }
                out.push(cur);
            } else if prev_in {
                out.push(intersect(prev, cur));
            }
            prev = cur;
            prev_in = cur_in;
        }
        pts = out;
    }
    let mut dedup: Vec<P2> = Vec::with_capacity(pts.len());
    for p in pts {
        if dedup.last().is_none_or(|&q| (p[0] - q[0]).hypot(p[1] - q[1]) > 1e-6) {
            dedup.push(p);
        }
    }
    while dedup.len() > 1 && (dedup[0][0] - dedup.last().unwrap()[0]).hypot(dedup[0][1] - dedup.last().unwrap()[1]) <= 1e-6 {
        dedup.pop();
    }
    if dedup.len() >= 3 { dedup } else { Vec::new() }
}

fn clip_arc_to_lines(center: P2, radius: f64, start_angle: f64, end_angle: f64, r: [f64; 4]) -> Vec<[P2; 2]> {
    let rad = radius.abs();
    if !(rad > 1e-6) {
        return Vec::new();
    }
    let sweep = end_angle - start_angle;
    let steps = ((sweep.abs() / (std::f64::consts::PI / 18.0)).ceil() as usize).clamp(8, 72);
    let mut out = Vec::new();
    let mut prev = [center[0] + rad * start_angle.cos(), center[1] + rad * start_angle.sin()];
    for i in 1..=steps {
        let a = start_angle + sweep * (i as f64 / steps as f64);
        let cur = [center[0] + rad * a.cos(), center[1] + rad * a.sin()];
        if let Some(s) = clip_segment_2d(prev, cur, r) {
            out.push(s);
        }
        prev = cur;
    }
    out
}

fn circle_fully_inside(center: P2, radius: f64, r: [f64; 4]) -> bool {
    let rad = radius.abs();
    center[0] - rad >= r[0] && center[0] + rad <= r[2] && center[1] - rad >= r[1] && center[1] + rad <= r[3]
}

fn circle_disjoint(center: P2, radius: f64, r: [f64; 4]) -> bool {
    let rad = radius.abs();
    center[0] + rad < r[0] || center[0] - rad > r[2] || center[1] + rad < r[1] || center[1] - rad > r[3]
}

/// Vector-clips `drawing` strictly to model-space rectangle `[x, y, w, h]`.
pub(crate) fn clip_drawing_to_crop(drawing: &mut Drawing, crop: [f64; 4]) {
    let r = [crop[0], crop[1], crop[0] + crop[2], crop[1] + crop[3]];
    drawing.crop = Some(crop);
    drawing.dim_label_overrides.retain(|_, (p, _)| crop_contains(r, *p));

    let old_hatches = std::mem::take(&mut drawing.hatch_regions);
    drawing.hatch_regions = old_hatches
        .into_iter()
        .filter_map(|hr| {
            let rings: Vec<Vec<P2>> = hr.rings.iter().map(|rg| clip_ring_2d(rg, r)).filter(|rg| rg.len() >= 3).collect();
            (!rings.is_empty()).then_some(HatchRegion { entity: hr.entity, pattern: hr.pattern, rings })
        })
        .collect();

    let old_items = std::mem::take(&mut drawing.items);
    let mut new_items = Vec::with_capacity(old_items.len());
    let old_overrides = std::mem::take(&mut drawing.dim_label_overrides);

    for (idx, it) in old_items.into_iter().enumerate() {
        let shape = match it.shape {
            Shape::Region(rings) => {
                let clipped: Vec<Vec<P2>> = rings.iter().map(|rg| clip_ring_2d(rg, r)).filter(|rg| rg.len() >= 3).collect();
                if clipped.is_empty() { continue; }
                Shape::Region(clipped)
            }
            Shape::Lines(segs) => {
                let clipped: Vec<[P2; 2]> = segs.into_iter().filter_map(|[a, b]| clip_segment_2d(a, b, r)).collect();
                if clipped.is_empty() { continue; }
                Shape::Lines(clipped)
            }
            Shape::Arc { center, radius, start_angle, end_angle, dashed } => {
                if circle_disjoint(center, radius, r) {
                    continue;
                }
                if circle_fully_inside(center, radius, r) {
                    Shape::Arc { center, radius, start_angle, end_angle, dashed }
                } else {
                    let segs = clip_arc_to_lines(center, radius, start_angle, end_angle, r);
                    if segs.is_empty() { continue; }
                    Shape::Lines(segs)
                }
            }
            Shape::Circle { center, radius, fill } => {
                if circle_disjoint(center, radius, r) {
                    continue;
                }
                if circle_fully_inside(center, radius, r) {
                    Shape::Circle { center, radius, fill }
                } else {
                    let segs = clip_arc_to_lines(center, radius, 0.0, std::f64::consts::TAU, r);
                    if segs.is_empty() { continue; }
                    Shape::Lines(segs)
                }
            }
            Shape::Fill { rings, pattern, color } => {
                let clipped: Vec<Vec<P2>> = rings.iter().map(|rg| clip_ring_2d(rg, r)).filter(|rg| rg.len() >= 3).collect();
                if clipped.is_empty() { continue; }
                Shape::Fill { rings: clipped, pattern, color }
            }
            Shape::Text { at, text, height_mm, anchor, rotation } => {
                if !crop_contains(r, at) { continue; }
                Shape::Text { at, text, height_mm, anchor, rotation }
            }
            Shape::Dimension { a, b, text } => {
                let Some([ca, cb]) = clip_segment_2d(a, b, r) else { continue; };
                if let Some(&ov) = old_overrides.get(&idx) {
                    drawing.dim_label_overrides.insert(new_items.len(), ov);
                }
                Shape::Dimension { a: ca, b: cb, text }
            }
            Shape::OffsetDimension { a, b, offset, text } => {
                let (ao, bo) = super::paper::offset_dim_points(a, b, offset);
                if clip_segment_2d(ao, bo, r).is_none()
                    && clip_segment_2d(a, ao, r).is_none()
                    && clip_segment_2d(b, bo, r).is_none()
                {
                    continue;
                }
                if let Some(&ov) = old_overrides.get(&idx) {
                    drawing.dim_label_overrides.insert(new_items.len(), ov);
                }
                Shape::OffsetDimension { a, b, offset, text }
            }
            Shape::Symbol { symbol_type, origin, rotation, primitives } => {
                let mut kept = Vec::with_capacity(primitives.len());
                for sp in primitives {
                    match sp {
                        SymbolPrim::Line([a, b]) => {
                            if let Some(s) = clip_segment_2d(a, b, r) {
                                kept.push(SymbolPrim::Line(s));
                            }
                        }
                        SymbolPrim::Arc { center, radius, start_angle, end_angle, dashed } => {
                            if circle_disjoint(center, radius, r) {
                                continue;
                            }
                            if circle_fully_inside(center, radius, r) {
                                kept.push(SymbolPrim::Arc { center, radius, start_angle, end_angle, dashed });
                            } else {
                                for s in clip_arc_to_lines(center, radius, start_angle, end_angle, r) {
                                    kept.push(SymbolPrim::Line(s));
                                }
                            }
                        }
                        SymbolPrim::Circle { center, radius, fill } => {
                            if circle_disjoint(center, radius, r) {
                                continue;
                            }
                            if circle_fully_inside(center, radius, r) {
                                kept.push(SymbolPrim::Circle { center, radius, fill });
                            } else {
                                for s in clip_arc_to_lines(center, radius, 0.0, std::f64::consts::TAU, r) {
                                    kept.push(SymbolPrim::Line(s));
                                }
                            }
                        }
                        SymbolPrim::Polygon { pts, filled } => {
                            let c = clip_ring_2d(&pts, r);
                            if c.len() >= 3 {
                                kept.push(SymbolPrim::Polygon { pts: c, filled });
                            }
                        }
                        SymbolPrim::Text { at, text, height_mm, anchor, rotation } => {
                            if crop_contains(r, at) {
                                kept.push(SymbolPrim::Text { at, text, height_mm, anchor, rotation });
                            }
                        }
                    }
                }
                if kept.is_empty() { continue; }
                Shape::Symbol { symbol_type, origin, rotation, primitives: kept }
            }
        };
        new_items.push(Item { layer: it.layer, entity: it.entity, shape });
    }
    drawing.items = new_items;

    let old_syms = std::mem::take(&mut drawing.symbols);
    drawing.symbols = old_syms
        .into_iter()
        .filter_map(|(ent, segs)| {
            let clipped: Vec<[P2; 2]> = segs.into_iter().filter_map(|[a, b]| clip_segment_2d(a, b, r)).collect();
            (!clipped.is_empty()).then_some((ent, clipped))
        })
        .collect();
}


