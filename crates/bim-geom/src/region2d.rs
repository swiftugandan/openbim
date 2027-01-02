//! Planar regions from directed segments under the positive fill rule (crate-internal).
//!
//! Directed segments (closed curves, possibly overlapping, touching or crossing each other) are
//! turned into the region `{p : winding(p) ≥ 1}` as simple loops via the exact-predicate
//! $O((E + I) \log E)$ Bentley–Ottmann sweep line in [`crate::sweep2d`]: points are snapped
//! within a tolerance, segments are split at mutual crossings and T-junctions, opposite copies of
//! an edge cancel, edges bounding `{winding ≥ 1}` are kept, walked into simple loops, and nested
//! with holes assigned to their smallest enclosing outer loop.

use std::collections::HashMap;

use crate::polygon::Polygon;
use crate::sweep2d::{self, Seg2In};
use crate::types::Point2;

pub(crate) type P2 = [f64; 2];

/// One region: an outer loop (counter-clockwise) and its holes (clockwise); `area` is net.
pub(crate) struct Region2 {
    pub outer: Vec<P2>,
    pub holes: Vec<Vec<P2>>,
    pub area: f64,
}

/// 2D points merged within a tolerance (grid hashed).
pub(crate) struct PointSet {
    pub pts: Vec<P2>,
    pub eps: f64,
    grid: HashMap<(i64, i64), Vec<usize>>,
}

impl PointSet {
    pub fn new(eps: f64) -> Self {
        PointSet { pts: Vec::new(), eps, grid: HashMap::new() }
    }

    fn cell(&self, p: P2) -> (i64, i64) {
        ((p[0] / self.eps).floor() as i64, (p[1] / self.eps).floor() as i64)
    }

    pub fn insert(&mut self, p: P2) -> usize {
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

/// The region `{winding ≥ 1}` of the directed segments `segs` between points of `pts`. Loops
/// thinner than the snapping tolerance `pts.eps` (area at most `eps × perimeter / 2`, i.e. mean
/// width at most `eps`) are numerical slivers and dropped; the test is per loop, so small but
/// genuine regions of a large or far-away input are kept.
pub(crate) fn positive_regions(pts: PointSet, segs: Vec<(usize, usize)>) -> Vec<Region2> {
    let eps = pts.eps;
    let in_segs: Vec<Seg2In<1>> = segs
        .into_iter()
        .filter(|&(a, b)| a != b)
        .map(|(a, b)| Seg2In { a: pts.pts[a], b: pts.pts[b], dw: [1] })
        .collect();
    if in_segs.is_empty() {
        return Vec::new();
    }
    let (apts, arranged) = sweep2d::arrange_and_classify(&in_segs);
    let boundary: Vec<(usize, usize)> = arranged
        .into_iter()
        .filter_map(|e| {
            let l_in = e.w_left[0] >= 1;
            let r_in = e.w_right[0] >= 1;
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
        .map(|(outer, holes, area)| Region2 { outer, holes, area })
        .collect()
}

/// For a polygon whose rings cross each other or themselves, the regions it bounds under the
/// positive fill rule (after orienting the outer ring counter-clockwise and the holes clockwise
/// by their signed area, as the solid constructors do), as simple polygons with holes. `None`
/// when no two edges cross properly (the polygon is used as given).
pub(crate) fn resolve_crossings(polygon: &Polygon) -> Option<Vec<Polygon>> {
    if polygon.outer.len() < 3 {
        return None;
    }
    let rings: Vec<&Vec<Point2>> =
        std::iter::once(&polygon.outer).chain(polygon.holes.iter().filter(|h| h.len() >= 3)).collect();
    let mut segs_chk: Vec<(P2, P2)> = Vec::new();
    for r in &rings {
        for i in 0..r.len() {
            let a = r[i];
            let b = r[(i + 1) % r.len()];
            segs_chk.push(([a.x, a.y], [b.x, b.y]));
        }
    }
    if !sweep2d::has_proper_crossing(&segs_chk) {
        return None;
    }
    // Length tolerance relative to the profile's extent, floored at a few ulps of its coordinates.
    let all = || rings.iter().flat_map(|r| r.iter());
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in all() {
        lo = [lo[0].min(p.x), lo[1].min(p.y)];
        hi = [hi[0].max(p.x), hi[1].max(p.y)];
    }
    let extent = (hi[0] - lo[0]).hypot(hi[1] - lo[1]);
    if !(extent > 0.0 && extent.is_finite()) {
        return None;
    }
    let mag = all().fold(0.0f64, |m, p| m.max(p.x.abs()).max(p.y.abs()));
    let eps = (1e-12 * extent).max(64.0 * f64::EPSILON * mag);
    let mut pts = PointSet::new(eps);
    let mut segs = Vec::new();
    for (k, r) in rings.iter().enumerate() {
        let ids: Vec<usize> = r.iter().map(|p| pts.insert([p.x, p.y])).collect();
        let area = crate::polygon::signed_area(r);
        let flip = if k == 0 { area < 0.0 } else { area > 0.0 };
        for i in 0..ids.len() {
            let (a, b) = (ids[i], ids[(i + 1) % ids.len()]);
            segs.push(if flip { (b, a) } else { (a, b) });
        }
    }
    let to_pts = |r: &Vec<P2>| r.iter().map(|p| Point2::new(p[0], p[1])).collect::<Vec<_>>();
    Some(
        positive_regions(pts, segs)
            .iter()
            .map(|r| Polygon { outer: to_pts(&r.outer), holes: r.holes.iter().map(to_pts).collect() })
            .collect(),
    )
}
