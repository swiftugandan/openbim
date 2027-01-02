//! Exact 2D planar polygon boolean operations (difference & intersection) using a tagged winding
//! planar arrangement — zero 3D CSG booleans (issue #24).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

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

/// Grid-hashed 2D point interning within `eps`.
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

/// Tagged directed edge arrangement: splits all segments at mutual proper crossings and collinear
/// vertices, cancelling opposite copies within the same group while preserving distinct groups so
/// overlapping cutters never cancel each other out.
fn arrange_tagged(pts: &mut PointSet, segs: Vec<(usize, usize, usize)>) -> Vec<(usize, usize, Vec<(usize, i64)>)> {
    let eps = pts.eps;
    let segs: Vec<(usize, usize, usize)> = segs.into_iter().filter(|s| s.0 != s.1).collect();

    let seg_bboxes: Vec<[f64; 4]> = segs
        .iter()
        .map(|s| {
            let (a, b) = (pts.pts[s.0], pts.pts[s.1]);
            [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])]
        })
        .collect();
    let mut order: Vec<usize> = (0..segs.len()).collect();
    order.sort_by(|&i, &j| seg_bboxes[i][0].total_cmp(&seg_bboxes[j][0]));
    let mut new_pts: Vec<P2> = Vec::new();
    for oi in 0..order.len() {
        let i_idx = order[oi];
        let si = segs[i_idx];
        let bi = seg_bboxes[i_idx];
        for &j in &order[oi + 1..] {
            let sj = segs[j];
            let bj = seg_bboxes[j];
            if bj[0] > bi[2] + eps {
                break;
            }
            if bj[1] > bi[3] + eps || bj[3] < bi[1] - eps {
                continue;
            }
            if si.0 == sj.0 || si.0 == sj.1 || si.1 == sj.0 || si.1 == sj.1 {
                continue;
            }
            let (a, b, c, d) = (pts.pts[si.0], pts.pts[si.1], pts.pts[sj.0], pts.pts[sj.1]);
            let (ab, cd) = (sub(b, a), sub(d, c));
            let (lab, lcd) = (ab[0].hypot(ab[1]), cd[0].hypot(cd[1]));
            if lab <= eps || lcd <= eps {
                continue;
            }
            let dc = cross2(ab, sub(c, a)) / lab;
            let dd = cross2(ab, sub(d, a)) / lab;
            let da = cross2(cd, sub(a, c)) / lcd;
            let db = cross2(cd, sub(b, c)) / lcd;
            let proper = |x: f64, y: f64| (x > eps && y < -eps) || (x < -eps && y > eps);
            if proper(dc, dd) && proper(da, db) {
                let s = da / (da - db);
                new_pts.push([a[0] + ab[0] * s, a[1] + ab[1] * s]);
            }
        }
    }
    for p in new_pts {
        pts.insert(p);
    }

    // Split every segment at all vertices lying on it.
    let p = &pts.pts;
    let mut by_x: Vec<usize> = (0..p.len()).collect();
    by_x.sort_by(|&i, &j| p[i][0].total_cmp(&p[j][0]));
    let xs: Vec<f64> = by_x.iter().map(|&i| p[i][0]).collect();

    let mut net: HashMap<(usize, usize), Vec<(usize, i64)>> = HashMap::new();
    for &(ia, ib, grp) in &segs {
        let (a, b) = (p[ia], p[ib]);
        let ab = sub(b, a);
        let l2 = dot2(ab, ab);
        if !(l2 > 0.0) {
            continue;
        }
        let len = l2.sqrt();
        let (x0, x1) = (a[0].min(b[0]) - eps, a[0].max(b[0]) + eps);
        let (y0, y1) = (a[1].min(b[1]) - eps, a[1].max(b[1]) + eps);
        let start = xs.partition_point(|&x| x < x0);
        let mut inner: Vec<(f64, usize)> = Vec::new();
        for &k in &by_x[start..] {
            let q = p[k];
            if q[0] > x1 {
                break;
            }
            if k == ia || k == ib || q[1] < y0 || q[1] > y1 {
                continue;
            }
            let aq = sub(q, a);
            let t = dot2(aq, ab) / l2;
            if t * len <= eps || (1.0 - t) * len <= eps {
                continue;
            }
            if (cross2(ab, aq) / len).abs() <= eps {
                inner.push((t, k));
            }
        }
        inner.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut prev = ia;
        for k in inner.into_iter().map(|x| x.1).chain(std::iter::once(ib)) {
            if k != prev {
                let (key, s) = if prev < k { ((prev, k), 1i64) } else { ((k, prev), -1i64) };
                let entry = net.entry(key).or_default();
                if let Some(pos) = entry.iter().position(|&(g, _)| g == grp) {
                    entry[pos].1 += s;
                    if entry[pos].1 == 0 {
                        entry.swap_remove(pos);
                    }
                } else {
                    entry.push((grp, s));
                }
                prev = k;
            }
        }
    }
    let mut edges: Vec<(usize, usize, Vec<(usize, i64)>)> = net
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|((a, b), mut v)| {
            v.sort_by_key(|&(g, _)| g);
            (a, b, v)
        })
        .collect();
    edges.sort_by_key(|&(a, b, _)| (a, b));
    edges
}

/// Evaluates `pred(&winding_per_group)` on the left and right sides of every arranged edge, keeping
/// edges where `left != right`, oriented so the kept region is strictly on the left.
fn select_boundary_edges(
    pts: &[P2],
    edges: &[(usize, usize, Vec<(usize, i64)>)],
    ngroups: usize,
    pred: impl Fn(&[i64]) -> bool,
) -> Vec<(usize, usize)> {
    let edge_bbs: Vec<[f64; 4]> = edges
        .iter()
        .map(|&(a, b, _)| {
            let (pa, pb) = (pts[a], pts[b]);
            [pa[0].min(pb[0]), pa[1].min(pb[1]), pa[0].max(pb[0]), pa[1].max(pb[1])]
        })
        .collect();
    let mut out = Vec::new();
    let mut w_ray = vec![0i64; ngroups];
    let mut w_left = vec![0i64; ngroups];
    let mut w_right = vec![0i64; ngroups];
    for (k, &(ia, ib, ref mults)) in edges.iter().enumerate() {
        let (a, b) = (pts[ia], pts[ib]);
        let ab = sub(b, a);
        if ab[0].abs() <= 1e-15 && ab[1].abs() <= 1e-15 {
            continue;
        }
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        w_ray.fill(0);
        if ab[1].abs() >= ab[0].abs() {
            // Shoot +x ray (at least 45 deg from edge direction).
            for (j, &(ja, jb, ref jmults)) in edges.iter().enumerate() {
                let bb = edge_bbs[j];
                if j == k || bb[3] <= mid[1] || bb[1] > mid[1] || bb[2] <= mid[0] {
                    continue;
                }
                let (pa, pb) = (pts[ja], pts[jb]);
                if (pa[1] > mid[1]) == (pb[1] > mid[1]) {
                    continue;
                }
                let x = pa[0] + (pb[0] - pa[0]) * ((mid[1] - pa[1]) / (pb[1] - pa[1]));
                if x > mid[0] {
                    let s = if pb[1] > pa[1] { 1i64 } else { -1i64 };
                    for &(g, mj) in jmults {
                        w_ray[g] += s * mj;
                    }
                }
            }
            if ab[1] < 0.0 {
                // +x is on the left side of the edge.
                w_left.copy_from_slice(&w_ray);
                w_right.copy_from_slice(&w_ray);
                for &(g, m) in mults {
                    w_right[g] -= m;
                }
            } else {
                // +x is on the right side of the edge.
                w_right.copy_from_slice(&w_ray);
                w_left.copy_from_slice(&w_ray);
                for &(g, m) in mults {
                    w_left[g] += m;
                }
            }
        } else {
            // Shoot +y ray (at least 45 deg from edge direction).
            for (j, &(ja, jb, ref jmults)) in edges.iter().enumerate() {
                let bb = edge_bbs[j];
                if j == k || bb[0] >= mid[0] || bb[2] < mid[0] || bb[3] <= mid[1] {
                    continue;
                }
                let (pa, pb) = (pts[ja], pts[jb]);
                if (pa[0] < mid[0]) == (pb[0] < mid[0]) {
                    continue;
                }
                let y = pa[1] + (pb[1] - pa[1]) * ((mid[0] - pa[0]) / (pb[0] - pa[0]));
                if y > mid[1] {
                    let s = if pb[0] < pa[0] { 1i64 } else { -1i64 };
                    for &(g, mj) in jmults {
                        w_ray[g] += s * mj;
                    }
                }
            }
            if ab[0] > 0.0 {
                // +y is on the left side of the edge.
                w_left.copy_from_slice(&w_ray);
                w_right.copy_from_slice(&w_ray);
                for &(g, m) in mults {
                    w_right[g] -= m;
                }
            } else {
                // +y is on the right side of the edge.
                w_right.copy_from_slice(&w_ray);
                w_left.copy_from_slice(&w_ray);
                for &(g, m) in mults {
                    w_left[g] += m;
                }
            }
        }
        let l_in = pred(&w_left);
        let r_in = pred(&w_right);
        if l_in && !r_in {
            out.push((ia, ib));
        } else if !l_in && r_in {
            out.push((ib, ia));
        }
    }
    out
}

/// Walks directed boundary edges into simple closed loops, taking the sharpest left turn at any
/// degree-4+ vertex so filled regions touching at a pinch vertex remain cleanly separated.
fn walk_loops(pts: &[P2], edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let npts = pts.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); npts];
    for (k, &(a, _)) in edges.iter().enumerate() {
        adj[a].push(k);
    }
    let mut used = vec![false; edges.len()];
    let mut loops = Vec::new();
    for start_e in 0..edges.len() {
        if used[start_e] {
            continue;
        }
        let mut path: Vec<usize> = vec![edges[start_e].0];
        let mut pos: HashMap<usize, usize> = HashMap::new();
        pos.insert(edges[start_e].0, 0);
        let mut cur_e = start_e;
        loop {
            used[cur_e] = true;
            let u = edges[cur_e].0;
            let v = edges[cur_e].1;
            if let Some(&idx) = pos.get(&v) {
                loops.push(path[idx..].to_vec());
                for old_v in path.drain(idx + 1..) {
                    pos.remove(&old_v);
                }
            } else {
                pos.insert(v, path.len());
                path.push(v);
            }
            // Pick unused outgoing edge from v with smallest clockwise angle from `back = u - v`
            // (sharpest left turn, keeping the filled interior on the left).
            let back = sub(pts[u], pts[v]);
            let mut next_e: Option<(f64, usize)> = None;
            for &cand in &adj[v] {
                if used[cand] {
                    continue;
                }
                let out_v = sub(pts[edges[cand].1], pts[v]);
                let mut cw = cross2(out_v, back).atan2(dot2(out_v, back));
                if cw <= 0.0 {
                    cw += std::f64::consts::TAU;
                }
                if next_e.map_or(true, |b| cw < b.0) {
                    next_e = Some((cw, cand));
                }
            }
            match next_e {
                Some((_, e)) => cur_e = e,
                None => break,
            }
        }
    }
    loops
}

fn simplify(mut r: Vec<P2>, eps: f64) -> Vec<P2> {
    let mut changed = true;
    while changed && r.len() >= 3 {
        changed = false;
        let mut i = 0;
        while i < r.len() && r.len() >= 3 {
            let a = r[(i + r.len() - 1) % r.len()];
            let b = r[i];
            let c = r[(i + 1) % r.len()];
            let ac = sub(c, a);
            let lac = ac[0].hypot(ac[1]);
            if lac > 0.0 && (cross2(ac, sub(b, a)) / lac).abs() <= eps && dot2(sub(b, a), sub(c, b)) > 0.0 {
                r.remove(i);
                changed = true;
            } else {
                i += 1;
            }
        }
    }
    r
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

fn build_regions(pts: &[P2], loops: Vec<Vec<usize>>, eps: f64) -> Vec<Region2D> {
    let mut outers: Vec<(f64, Vec<P2>)> = Vec::new();
    let mut holes: Vec<(f64, Vec<P2>)> = Vec::new();
    for l in loops {
        let r = simplify(l.iter().map(|&i| pts[i]).collect(), eps);
        if r.len() < 3 {
            continue;
        }
        let a = mesh::ring_area(&r);
        let perim: f64 = (0..r.len())
            .map(|i| {
                let d = sub(r[(i + 1) % r.len()], r[i]);
                d[0].hypot(d[1])
            })
            .sum();
        let area_eps = 0.5 * eps * perim;
        if a > area_eps {
            outers.push((a, r));
        } else if a < -area_eps {
            holes.push((a, r));
        }
    }
    outers.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut regions: Vec<Region2D> =
        outers.into_iter().map(|(_, r)| Region2D { outer: r, holes: Vec::new() }).collect();
    for (ha, h) in holes {
        let owner = regions.iter().position(|reg| {
            if mesh::ring_area(&reg.outer) < -ha {
                return false;
            }
            for i in 0..h.len() {
                let (a, b) = (h[i], h[(i + 1) % h.len()]);
                let m = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                match classify_ring(&reg.outer, m, eps) {
                    0 => continue,
                    c => return c > 0,
                }
            }
            false
        });
        if let Some(k) = owner {
            regions[k].holes.push(h);
        }
    }
    regions
}

fn eval_arrangement(rings: &[Vec<P2>], pred: impl Fn(&[i64]) -> bool) -> Vec<Region2D> {
    if rings.is_empty() {
        return Vec::new();
    }
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let mut mag = 0.0f64;
    for r in rings {
        for &p in r {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
            mag = mag.max(p[0].abs()).max(p[1].abs());
        }
    }
    let extent = (hi[0] - lo[0]).hypot(hi[1] - lo[1]);
    if !(extent > 0.0 && extent.is_finite()) {
        return Vec::new();
    }
    let eps = (1e-10 * extent).clamp(1e-9, 1e-7).max(64.0 * f64::EPSILON * mag);
    let mut pts = PointSet::new(eps);
    let mut segs: Vec<(usize, usize, usize)> = Vec::new();
    for (g, r) in rings.iter().enumerate() {
        let ids: Vec<usize> = r.iter().map(|&p| pts.insert(p)).collect();
        for i in 0..ids.len() {
            segs.push((ids[i], ids[(i + 1) % ids.len()], g));
        }
    }
    let arranged = arrange_tagged(&mut pts, segs);
    let boundary = select_boundary_edges(&pts.pts, &arranged, rings.len(), pred);
    let loops = walk_loops(&pts.pts, &boundary);
    build_regions(&pts.pts, loops, eps)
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

/// Computes `outer \ (⋃ cutters)` exactly in 2D. Handles overlapping cutters, collinear/shared
/// edges, cutters crossing or touching the boundary, and disconnected output components.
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
    // Fast path: all cutters strictly inside `outer` and pairwise strictly disjoint.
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
    let mut rings = Vec::with_capacity(1 + active.len());
    rings.push(outer);
    rings.extend(active);
    eval_arrangement(&rings, |w| w[0] >= 1 && w[1..].iter().all(|&c| c <= 0))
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
    let mut rings = vec![a, b_outer];
    for h in &region.holes {
        if let Some(hc) = normalize_ccw(h.clone()) {
            rings.push(hc);
        }
    }
    eval_arrangement(&rings, |w| w[0] >= 1 && w[1] >= 1 && w[2..].iter().all(|&h| h <= 0))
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
    fn intersection_with_holed_region() {
        let slab = Region2D {
            outer: rect(0.0, 0.0, 10.0, 6.0),
            holes: vec![normalize_cw(rect(2.0, 2.0, 4.0, 4.0)).unwrap()],
        };
        let strip = rect(0.0, 2.5, 10.0, 3.5);
        let rs = intersect_region_with_poly(&strip, &slab);
        assert!((total_area(&rs) - 8.0).abs() < 1e-9, "got {}", total_area(&rs));
    }
}
