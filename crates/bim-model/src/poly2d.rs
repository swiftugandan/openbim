//! Exact 2D planar polygon boolean operations (`union`, `difference`, `intersection`) backed by
//! `bim_geom::sweep2d`'s $O((E + I) \log E)$ exact-predicate Bentley–Ottmann sweep-line
//! arrangement — zero $O(E^2)$ fallback stalls, zero 3D CSG booleans, keeping convex fast paths.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use bim_geom::sweep2d::{self, Seg2In};
use bim_geom::{orient2d, Point2, Polygon};

use crate::mesh;

static POLY_BOOL_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Total number of polygon boolean (`subtract_polygons`) invocations with active cutters.
#[doc(hidden)]
pub fn poly_bool_calls() -> usize {
    POLY_BOOL_CALLS.load(Ordering::Relaxed)
}

pub type P2 = [f64; 2];

/// One simple 2D region: counter-clockwise `outer` ring and clockwise `holes`.
#[derive(Debug, Clone, PartialEq)]
pub struct Region2D {
    pub outer: Vec<P2>,
    pub holes: Vec<Vec<P2>>,
}

/// Axis-aligned 2D bounding box `[min_x, min_y, max_x, max_y]`.
#[inline]
pub fn poly_bbox(ring: &[P2]) -> [f64; 4] {
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for &p in ring {
        b[0] = b[0].min(p[0]);
        b[1] = b[1].min(p[1]);
        b[2] = b[2].max(p[0]);
        b[3] = b[3].max(p[1]);
    }
    b
}

#[inline]
pub fn bbox_overlaps(a: [f64; 4], b: [f64; 4], tol: f64) -> bool {
    a[0] <= b[2] + tol && a[2] >= b[0] - tol && a[1] <= b[3] + tol && a[3] >= b[1] - tol
}

#[inline]
pub fn region_area(r: &Region2D) -> f64 {
    mesh::ring_area(&r.outer) - r.holes.iter().map(|h| mesh::ring_area(h).abs()).sum::<f64>()
}

#[inline]
pub fn normalize_ccw(mut ring: Vec<P2>) -> Option<Vec<P2>> {
    ring = mesh::dedup_ring(ring);
    if ring.len() < 3 {
        return None;
    }
    let a = mesh::ring_area(&ring);
    if !(a.abs() > 1e-14 && a.is_finite()) {
        return None;
    }
    if a < 0.0 {
        ring.reverse();
    }
    Some(ring)
}

#[cfg(test)]
#[inline]
fn normalize_cw(ring: Vec<P2>) -> Option<Vec<P2>> {
    let mut r = normalize_ccw(ring)?;
    r.reverse();
    Some(r)
}

/// Whether `pt` lies inside `outer \ holes` (using even-odd point-in-polygon with `Polygon`).
#[inline]
pub fn region_contains_parts(outer: &[P2], holes: &[Vec<P2>], pt: P2) -> bool {
    let p = Point2::new(pt[0], pt[1]);
    let poly = Polygon::with_holes(
        outer.iter().map(|&q| Point2::new(q[0], q[1])).collect(),
        holes.iter().map(|h| h.iter().map(|&q| Point2::new(q[0], q[1])).collect()).collect(),
    );
    poly.contains(p)
}

#[inline]
fn p2(p: P2) -> Point2 {
    Point2::new(p[0], p[1])
}

#[inline]
fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

#[inline]
fn cross2(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

#[inline]
fn dot2(a: P2, b: P2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn segments_meet(a: P2, b: P2, c: P2, d: P2) -> bool {
    let (o1, o2) = (orient2d(p2(a), p2(b), p2(c)), orient2d(p2(a), p2(b), p2(d)));
    let (o3, o4) = (orient2d(p2(c), p2(d), p2(a)), orient2d(p2(c), p2(d), p2(b)));
    let within = |p: P2, q: P2, r: P2| {
        r[0] >= p[0].min(q[0]) && r[0] <= p[0].max(q[0]) && r[1] >= p[1].min(q[1]) && r[1] <= p[1].max(q[1])
    };
    if o1 * o2 < 0.0 && o3 * o4 < 0.0 {
        return true;
    }
    (o1 == 0.0 && within(a, b, c))
        || (o2 == 0.0 && within(a, b, d))
        || (o3 == 0.0 && within(c, d, a))
        || (o4 == 0.0 && within(c, d, b))
}

fn rings_meet(r: &[P2], s: &[P2]) -> bool {
    (0..r.len()).any(|i| (0..s.len()).any(|j| segments_meet(r[i], r[(i + 1) % r.len()], s[j], s[(j + 1) % s.len()])))
}

/// Grid-hashed 2D point interning within `eps` ($O(1)$ amortized per vertex).
struct PointSet {
    pts: Vec<P2>,
    eps: f64,
    grid: HashMap<(i64, i64), Vec<usize>>,
}

impl PointSet {
    fn new(eps: f64) -> Self {
        PointSet { pts: Vec::new(), eps, grid: HashMap::new() }
    }

    fn cell(&self, p: P2) -> (i64, i64) {
        ((p[0] / self.eps).floor() as i64, (p[1] / self.eps).floor() as i64)
    }

    fn insert(&mut self, p: P2) -> usize {
        let (cx, cy) = self.cell(p);
        let mut best: Option<(f64, usize)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(ids) = self.grid.get(&(cx + dx, cy + dy)) {
                    for &i in ids {
                        let q = self.pts[i];
                        let d = (q[0] - p[0]).hypot(q[1] - p[1]);
                        if d <= self.eps && best.map_or(true, |b| d < b.0) {
                            best = Some((d, i));
                        }
                    }
                }
            }
        }
        if let Some((_, i)) = best {
            return i;
        }
        let i = self.pts.len();
        self.pts.push(p);
        self.grid.entry((cx, cy)).or_default().push(i);
        i
    }
}

fn compute_eps(rings: &[&[P2]]) -> Option<f64> {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let mut mag = 0.0f64;
    for r in rings {
        for &p in *r {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
            mag = mag.max(p[0].abs()).max(p[1].abs());
        }
    }
    let extent = (hi[0] - lo[0]).hypot(hi[1] - lo[1]);
    if !(extent > 0.0 && extent.is_finite()) {
        return None;
    }
    Some((1e-10 * extent).clamp(1e-9, 1e-7).max(64.0 * f64::EPSILON * mag))
}

/// Evaluates an exact $O((E + I) \log E)$ Bentley–Ottmann arrangement over `C` winding channels.
fn eval_sweep<const C: usize>(
    tagged_rings: &[(&[P2], usize)],
    pred: impl Fn(&[i64; C]) -> bool,
) -> Vec<Region2D> {
    if tagged_rings.is_empty() {
        return Vec::new();
    }
    let refs: Vec<&[P2]> = tagged_rings.iter().map(|&(r, _)| r).collect();
    let Some(eps) = compute_eps(&refs) else {
        return Vec::new();
    };
    let mut pts = PointSet::new(eps);
    let mut segs: Vec<Seg2In<C>> = Vec::new();
    for &(r, ch) in tagged_rings {
        let ids: Vec<usize> = r.iter().map(|&p| pts.insert(p)).collect();
        let mut dw = [0i64; C];
        dw[ch] = 1;
        for i in 0..ids.len() {
            let (a, b) = (ids[i], ids[(i + 1) % ids.len()]);
            if a != b {
                segs.push(Seg2In { a: pts.pts[a], b: pts.pts[b], dw });
            }
        }
    }
    if segs.is_empty() {
        return Vec::new();
    }
    let (apts, arranged) = sweep2d::arrange_and_classify(&segs);
    let boundary: Vec<(usize, usize)> = arranged
        .into_iter()
        .filter_map(|e| {
            let l_in = pred(&e.w_left);
            let r_in = pred(&e.w_right);
            if l_in && !r_in {
                Some((e.u, e.v))
            } else if !l_in && r_in {
                Some((e.v, e.u))
            } else {
                None
            }
        })
        .collect();
    let loops = sweep2d::walk_loops(&apts, &boundary);
    sweep2d::nest_loops(&apts, loops, eps)
        .into_iter()
        .map(|(outer, holes, _)| Region2D { outer, holes })
        .collect()
}

fn classify_ring(r: &[P2], q: P2, eps: f64) -> i32 {
    let mut inside = false;
    for i in 0..r.len() {
        let (a, b) = (r[i], r[(i + 1) % r.len()]);
        let ab = sub(b, a);
        let l2 = dot2(ab, ab);
        if l2 > 0.0 {
            let t = (dot2(sub(q, a), ab) / l2).clamp(0.0, 1.0);
            let c = [a[0] + ab[0] * t, a[1] + ab[1] * t];
            let d = sub(q, c);
            if d[0].hypot(d[1]) <= eps {
                return 0;
            }
        }
        if (a[1] > q[1]) != (b[1] > q[1]) {
            let x = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if q[0] < x {
                inside = !inside;
            }
        }
    }
    if inside {
        1
    } else {
        -1
    }
}

fn is_convex_ccw(ring: &[P2]) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    (0..n).all(|i| {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        let c = ring[(i + 2) % n];
        cross2(sub(b, a), sub(c, b)) >= -1e-12
    })
}

fn clip_poly_to_convex(subject: &[P2], clip: &[P2]) -> Vec<P2> {
    let mut cur = subject.to_vec();
    let n = clip.len();
    for i in 0..n {
        let (a, b) = (clip[i], clip[(i + 1) % n]);
        let e = sub(b, a);
        let le = e[0].hypot(e[1]);
        if le <= 1e-12 {
            continue;
        }
        let nx = -e[1] / le;
        let ny = e[0] / le;
        let c = -(nx * a[0] + ny * a[1]);
        cur = mesh::clip_half_plane(&cur, c, nx, ny);
        if cur.len() < 3 {
            return Vec::new();
        }
    }
    cur
}

/// Computes `⋃ polys` exactly in 2D via exact-predicate Bentley–Ottmann sweep line.
#[allow(dead_code)]
pub fn union_polygons(polys: &[Vec<P2>]) -> Vec<Region2D> {
    let norm: Vec<Vec<P2>> = polys.iter().filter_map(|p| normalize_ccw(p.clone())).collect();
    if norm.is_empty() {
        return Vec::new();
    }
    if norm.len() == 1 {
        return vec![Region2D { outer: norm.into_iter().next().unwrap(), holes: Vec::new() }];
    }
    let tagged: Vec<(&[P2], usize)> = norm.iter().map(|r| (r.as_slice(), 0)).collect();
    eval_sweep::<1>(&tagged, |w| w[0] >= 1)
}

/// Computes `a ∩ b` exactly in 2D, keeping the convex clipping fast path when both rings are convex.
#[allow(dead_code)]
pub fn intersect_polygons(a: &[P2], b: &[P2]) -> Vec<Region2D> {
    let (Some(a), Some(b)) = (normalize_ccw(a.to_vec()), normalize_ccw(b.to_vec())) else {
        return Vec::new();
    };
    if !bbox_overlaps(poly_bbox(&a), poly_bbox(&b), 1e-6) {
        return Vec::new();
    }
    if is_convex_ccw(&a) && is_convex_ccw(&b) {
        let clipped = clip_poly_to_convex(&a, &b);
        return normalize_ccw(clipped)
            .map(|outer| vec![Region2D { outer, holes: Vec::new() }])
            .unwrap_or_default();
    }
    eval_sweep::<2>(&[(a.as_slice(), 0), (b.as_slice(), 1)], |w| w[0] >= 1 && w[1] >= 1)
}

/// Computes `outer \ (⋃ cutters)` exactly in 2D. Keeps the convex clipping and small-interior-hole
/// fast paths; all non-convex or interacting inputs run through exact-predicate $O((E + I) \log E)$
/// Bentley–Ottmann sweep line. Handles overlapping cutters, collinear/shared edges, T-junctions,
/// cutters crossing or touching the boundary, vertical segments, pinch vertices, and disconnected
/// output components.
pub fn subtract_polygons(outer: &[P2], cutters: &[Vec<P2>]) -> Vec<Region2D> {
    let Some(outer) = normalize_ccw(outer.to_vec()) else {
        return Vec::new();
    };
    let outer_bb = poly_bbox(&outer);
    let outer_convex = is_convex_ccw(&outer);
    let mut active: Vec<Vec<P2>> = Vec::with_capacity(cutters.len());
    let mut active_bbs: Vec<[f64; 4]> = Vec::with_capacity(cutters.len());
    for c in cutters {
        let Some(c_ccw) = normalize_ccw(c.clone()) else { continue };
        let c_bb = poly_bbox(&c_ccw);
        if !bbox_overlaps(outer_bb, c_bb, 1e-6) {
            continue;
        }
        if outer_convex && is_convex_ccw(&c_ccw) {
            let clipped = clip_poly_to_convex(&c_ccw, &outer);
            if let Some(cl) = normalize_ccw(clipped) {
                active_bbs.push(poly_bbox(&cl));
                active.push(cl);
            }
        } else {
            active_bbs.push(c_bb);
            active.push(c_ccw);
        }
    }
    if active.is_empty() {
        return vec![Region2D { outer, holes: Vec::new() }];
    }
    POLY_BOOL_CALLS.fetch_add(1, Ordering::Relaxed);
    // Small-input fast path: all cutters strictly inside `outer` and pairwise strictly disjoint.
    // Bounded in vertex count so large non-convex polygons never hit O(E²) rings_meet checks.
    let total_cutter_verts: usize = active.iter().map(Vec::len).sum();
    if outer.len() <= 32 && active.len() <= 16 && total_cutter_verts <= 128 {
        let simple = active.iter().all(|h| !rings_meet(h, &outer) && classify_ring(&outer, h[0], 1e-9) > 0)
            && (0..active.len()).all(|i| {
                (i + 1..active.len()).all(|j| {
                    if !bbox_overlaps(active_bbs[i], active_bbs[j], 0.0) {
                        return true;
                    }
                    !rings_meet(&active[i], &active[j])
                        && classify_ring(&active[i], active[j][0], 1e-9) <= 0
                        && classify_ring(&active[j], active[i][0], 1e-9) <= 0
                })
            });
        if simple {
            let holes = active
                .into_iter()
                .map(|mut h| {
                    h.reverse();
                    h
                })
                .collect();
            return vec![Region2D { outer, holes }];
        }
    }
    // 2-channel exact Bentley–Ottmann: ch 0 = outer (CCW), ch 1 = all cutters (CCW).
    // Because every cutter is normalized CCW, w[1] >= 1 iff a point lies in ⋃ cutters.
    let mut tagged: Vec<(&[P2], usize)> = Vec::with_capacity(1 + active.len());
    tagged.push((outer.as_slice(), 0));
    for c in &active {
        tagged.push((c.as_slice(), 1));
    }
    eval_sweep::<2>(&tagged, |w| w[0] >= 1 && w[1] <= 0)
}

/// Computes `poly ∩ region` (`poly ∩ (region.outer \ ⋃ region.holes)`) exactly in 2D.
#[cfg(test)]
pub fn intersect_region_with_poly(poly: &[P2], region: &Region2D) -> Vec<Region2D> {
    let Some(a) = normalize_ccw(poly.to_vec()) else {
        return Vec::new();
    };
    let Some(b_outer) = normalize_ccw(region.outer.clone()) else {
        return Vec::new();
    };
    if !bbox_overlaps(poly_bbox(&a), poly_bbox(&b_outer), 1e-6) {
        return Vec::new();
    }
    let norm_holes: Vec<Vec<P2>> = region.holes.iter().filter_map(|h| normalize_ccw(h.clone())).collect();
    let mut tagged: Vec<(&[P2], usize)> = Vec::with_capacity(2 + norm_holes.len());
    tagged.push((a.as_slice(), 0));
    tagged.push((b_outer.as_slice(), 1));
    for h in &norm_holes {
        tagged.push((h.as_slice(), 2));
    }
    eval_sweep::<3>(&tagged, |w| w[0] >= 1 && w[1] >= 1 && w[2] <= 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<P2> {
        vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    fn total_area(rs: &[Region2D]) -> f64 {
        rs.iter().map(region_area).sum()
    }

    /// Comb polygon with `teeth` vertical notches (4 * teeth + 2 vertices).
    fn comb(teeth: usize, ox: f64, oy: f64, w: f64, h: f64) -> Vec<P2> {
        let step = w / teeth as f64;
        let mut pts = Vec::with_capacity(4 * teeth + 2);
        pts.push([ox, oy]);
        pts.push([ox + w, oy]);
        pts.push([ox + w, oy + h * 0.25]);
        for k in (0..teeth).rev() {
            let x0 = ox + (k as f64) * step + step * 0.2;
            let x1 = ox + (k as f64) * step + step * 0.8;
            pts.push([x1, oy + h * 0.25]);
            pts.push([x1, oy + h]);
            pts.push([x0, oy + h]);
            pts.push([x0, oy + h * 0.25]);
        }
        pts.push([ox, oy + h * 0.25]);
        pts
    }

    #[test]
    fn overlapping_and_edge_touching_cutters() {
        let slab = rect(0.0, 0.0, 10.0, 6.0);
        // Two overlapping interior cutouts: [1,3]x[1,3] U [2,4]x[1,3] = [1,4]x[1,3] (area 6).
        let rs = subtract_polygons(&slab, &[rect(1.0, 1.0, 3.0, 3.0), rect(2.0, 1.0, 4.0, 3.0)]);
        assert!((total_area(&rs) - 54.0).abs() < 1e-9, "got {}", total_area(&rs));

        // Two L-joined perimeter strips overlapping at the corner [0,0.1]x[0,0.1].
        let rs2 = subtract_polygons(&slab, &[rect(0.0, 0.0, 10.0, 0.1), rect(0.0, 0.0, 0.1, 6.0)]);
        let want = 10.0 * 6.0 - (10.0 * 0.1 + 0.1 * 6.0 - 0.1 * 0.1);
        assert!((total_area(&rs2) - want).abs() < 1e-9, "got {} want {want}", total_area(&rs2));

        // Cutter splitting slab completely into two disconnected pieces.
        let rs3 = subtract_polygons(&slab, &[rect(4.0, -1.0, 6.0, 7.0)]);
        assert_eq!(rs3.len(), 2);
        assert!((total_area(&rs3) - 48.0).abs() < 1e-9);
    }

    #[test]
    fn checkerboard_pinch_vertex_splits_cleanly() {
        let outer = rect(0.0, 0.0, 2.0, 2.0);
        let rs = subtract_polygons(&outer, &[rect(0.0, 0.0, 1.0, 1.0), rect(1.0, 1.0, 2.0, 2.0)]);
        assert_eq!(rs.len(), 2, "expected 2 disconnected squares, got {}", rs.len());
        assert!((total_area(&rs) - 2.0).abs() < 1e-9);
        assert!(rs.iter().all(|r| r.holes.is_empty()));
    }

    #[test]
    fn union_intersection_and_degeneracies() {
        // Adjacent touching rectangles merge seamlessly (collinear shared edge cancels).
        let u = union_polygons(&[rect(0.0, 0.0, 2.0, 3.0), rect(2.0, 0.0, 5.0, 3.0)]);
        assert_eq!(u.len(), 1);
        assert!((total_area(&u) - 15.0).abs() < 1e-9);

        // Two overlapping combs with T-junctions and collinear overlaps.
        let c1 = comb(8, 0.0, 0.0, 16.0, 4.0);
        let c2 = comb(8, 0.0, 0.0, 16.0, 4.0);
        assert!(total_area(&subtract_polygons(&c1, &[c2.clone()])) < 1e-9);
        let u2 = union_polygons(&[c1.clone(), c2.clone()]);
        let a1 = mesh::ring_area(&c1);
        assert!((total_area(&u2) - a1).abs() < 1e-9);
        let i2 = intersect_polygons(&c1, &c2);
        assert!((total_area(&i2) - a1).abs() < 1e-9);

        // Non-convex cutter leaving an island inside a hole inside outer.
        let outer = rect(0.0, 0.0, 10.0, 10.0);
        // Cut a hollow square ring [2,8]^2 \ [4,6]^2 using 4 overlapping bars.
        let bars = vec![
            rect(2.0, 2.0, 8.0, 4.0),
            rect(2.0, 6.0, 8.0, 8.0),
            rect(2.0, 2.0, 4.0, 8.0),
            rect(6.0, 2.0, 8.0, 8.0),
        ];
        let rs = subtract_polygons(&outer, &bars);
        // Expected: outer ring [0,10]^2 with hole [2,8]^2 (area 64) + island [4,6]^2 (area 4) = 68.
        assert_eq!(rs.len(), 2, "expected frame + island, got {}", rs.len());
        assert!((total_area(&rs) - 68.0).abs() < 1e-9, "got {}", total_area(&rs));

        // Zero-area sliver cutter changes nothing.
        let rs_sliver = subtract_polygons(&outer, &[vec![[1.0, 1.0], [5.0, 1.0], [9.0, 1.0]]]);
        assert_eq!(rs_sliver.len(), 1);
        assert!((total_area(&rs_sliver) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn intersection_with_holed_region() {
        let slab = Region2D {
            outer: rect(0.0, 0.0, 10.0, 6.0),
            holes: vec![normalize_cw(rect(2.0, 2.0, 4.0, 4.0)).unwrap()],
        };
        let strip = rect(0.0, 2.5, 10.0, 3.5);
        let rs = intersect_region_with_poly(&strip, &slab);
        assert!((total_area(&rs) - 8.0).abs() < 1e-9, "got {}", total_area(&rs));
    }

    #[test]
    fn bentley_ottmann_non_convex_scaling_is_sub_quadratic() {
        // Build large non-convex comb polygons with 64, 256, and 1024 edges and subtract a
        // crossing comb-like notch strip (O(E) intersections, exercising the full Bentley–Ottmann
        // sweep line rather than convex fast paths).
        let run = |teeth: usize| -> std::time::Duration {
            let base = comb(teeth, 0.0, 0.0, 100.0, 10.0);
            let cutter = rect(-1.0, 5.0, 101.0, 7.0);
            let expected = {
                let tooth_w = 0.6 * (100.0 / teeth as f64);
                let base_area = 100.0 * 2.5 + (teeth as f64) * tooth_w * 7.5;
                let cut_area = (teeth as f64) * tooth_w * 2.0;
                base_area - cut_area
            };
            let t0 = std::time::Instant::now();
            let res = subtract_polygons(&base, &[cutter]);
            let dt = t0.elapsed();
            let got = total_area(&res);
            assert!((got - expected).abs() < 1e-6 * expected, "teeth={teeth}: got {got} want {expected}");
            dt
        };
        // Warmup
        let _ = run(16);
        let t_64 = run(16); // ~66 edges
        let t_256 = run(64); // ~258 edges
        let t_1024 = run(256); // ~1026 edges
        eprintln!(
            "BENCH_BO edges_66={:.3}ms edges_258={:.3}ms edges_1026={:.3}ms",
            t_64.as_secs_f64() * 1e3,
            t_256.as_secs_f64() * 1e3,
            t_1024.as_secs_f64() * 1e3,
        );
        // Only assert strict exponent in release mode where timings are clean (debug has overhead).
        #[cfg(not(debug_assertions))]
        {
            let ratio_4x = t_1024.as_secs_f64() / t_256.as_secs_f64().max(1e-6);
            let exponent = ratio_4x.log(1026.0 / 258.0);
            eprintln!("BENCH_BO exponent_258_to_1026={exponent:.3}");
            assert!(
                exponent < 1.6,
                "expected sub-quadratic Bentley–Ottmann scaling (exp < 1.6), got {exponent:.3} (ratio={ratio_4x:.2})"
            );
        }
    }
}
