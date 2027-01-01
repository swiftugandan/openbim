//! Exact planar room polygon extraction and `SlabOpening` area subtraction for 2D plan room tags.
//!
//! Mirrors the planar wall-centreline arrangement and inner-face offsetting rules of `bim-arch`
//! (`spec/schema.md` "Rooms" & `spec/cli.md` `bim solve --trade arch`) so plan room tags show
//! exact net areas matching `bim solve --trade arch`.

use std::collections::{BTreeMap, BTreeSet};

use super::P2;
use crate::JOIN_TOL;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Seg {
    a: P2,
    b: P2,
    owner: usize,
}

#[derive(Debug, Clone)]
struct Face {
    vertices: Vec<P2>,
    owners: Vec<usize>,
}

fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn cross(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn dot(a: P2, b: P2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn norm(a: P2) -> f64 {
    dot(a, a).sqrt()
}

fn dist(a: P2, b: P2) -> f64 {
    norm(sub(a, b))
}

fn signed_area2(pts: &[P2]) -> f64 {
    let n = pts.len();
    (0..n).map(|i| cross(pts[i], pts[(i + 1) % n])).sum()
}

fn area(pts: &[P2]) -> f64 {
    signed_area2(pts) / 2.0
}

fn project(p: P2, a: P2, b: P2) -> (f64, f64) {
    let d = sub(b, a);
    let l2 = dot(d, d);
    let t = if l2 > 0.0 { dot(sub(p, a), d) / l2 } else { 0.0 };
    let c = t.clamp(0.0, 1.0);
    (t, dist(p, [a[0] + c * d[0], a[1] + c * d[1]]))
}

fn parallel(d: P2, e: P2) -> bool {
    cross(d, e).abs() <= 1e-12 * norm(d) * norm(e)
}

struct Vertices {
    pts: Vec<P2>,
    tol: f64,
}

impl Vertices {
    fn id(&mut self, p: P2) -> usize {
        if let Some(i) = self.pts.iter().position(|q| dist(*q, p) <= self.tol) {
            return i;
        }
        self.pts.push(p);
        self.pts.len() - 1
    }
}

fn node(segs: &[Seg], tol: f64) -> (Vec<P2>, BTreeMap<(usize, usize), usize>) {
    let mut splits: Vec<Vec<(f64, P2)>> = segs.iter().map(|s| vec![(0.0, s.a), (1.0, s.b)]).collect();
    for i in 0..segs.len() {
        for j in i + 1..segs.len() {
            let (si, sj) = (segs[i], segs[j]);
            for (x, y, k) in [(si, sj, i), (sj, si, j)] {
                for p in [y.a, y.b] {
                    let (t, d) = project(p, x.a, x.b);
                    if d <= tol && dist(p, x.a) > tol && dist(p, x.b) > tol {
                        splits[k].push((t.clamp(0.0, 1.0), p));
                    }
                }
            }
            let (d1, d2) = (sub(si.b, si.a), sub(sj.b, sj.a));
            let den = cross(d1, d2);
            if den.abs() <= 1e-12 * norm(d1) * norm(d2) {
                continue;
            }
            let w = sub(sj.a, si.a);
            let (t, u) = (cross(w, d2) / den, cross(w, d1) / den);
            if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                let p = [si.a[0] + t * d1[0], si.a[1] + t * d1[1]];
                splits[i].push((t, p));
                splits[j].push((u, p));
            }
        }
    }
    let mut verts = Vertices { pts: Vec::new(), tol };
    let mut edges = BTreeMap::new();
    for (s, mut sp) in segs.iter().zip(splits) {
        sp.sort_by(|a, b| a.0.total_cmp(&b.0));
        let ids: Vec<usize> = sp.iter().map(|(_, p)| verts.id(*p)).collect();
        for w in ids.windows(2) {
            if w[0] != w[1] {
                edges.entry((w[0].min(w[1]), w[0].max(w[1]))).or_insert(s.owner);
            }
        }
    }
    (verts.pts, edges)
}

fn prune(edges: &mut BTreeMap<(usize, usize), usize>) {
    loop {
        let mut degree: BTreeMap<usize, usize> = BTreeMap::new();
        for &(u, v) in edges.keys() {
            *degree.entry(u).or_default() += 1;
            *degree.entry(v).or_default() += 1;
        }
        let before = edges.len();
        edges.retain(|&(u, v), _| degree[&u] > 1 && degree[&v] > 1);
        if edges.len() == before {
            return;
        }
    }
}

fn trace(pts: &[P2], edges: &[(usize, usize)]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let he = |h: usize| if h % 2 == 0 { edges[h / 2] } else { (edges[h / 2].1, edges[h / 2].0) };
    let mut out: BTreeMap<usize, Vec<(f64, usize)>> = BTreeMap::new();
    for h in 0..2 * edges.len() {
        let (u, v) = he(h);
        let d = sub(pts[v], pts[u]);
        out.entry(u).or_default().push((d[1].atan2(d[0]), h));
    }
    let mut pos = vec![0; 2 * edges.len()];
    for list in out.values_mut() {
        list.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (k, &(_, h)) in list.iter().enumerate() {
            pos[h] = k;
        }
    }
    let next = |h: usize| {
        let twin = h ^ 1;
        let list = &out[&he(h).1];
        list[(pos[twin] + list.len() - 1) % list.len()].1
    };
    let mut face = vec![usize::MAX; 2 * edges.len()];
    let mut faces = Vec::new();
    for start in 0..2 * edges.len() {
        if face[start] != usize::MAX {
            continue;
        }
        let mut cycle = Vec::new();
        let mut h = start;
        while face[h] == usize::MAX {
            face[h] = faces.len();
            cycle.push(h);
            h = next(h);
        }
        faces.push(cycle);
    }
    (face, faces)
}

fn bounded_faces(segs: &[Seg], tol: f64) -> Vec<Face> {
    let (pts, mut edges) = node(segs, tol);
    loop {
        prune(&mut edges);
        let list: Vec<(usize, usize)> = edges.keys().copied().collect();
        let (face, faces) = trace(&pts, &list);
        let cut: BTreeSet<(usize, usize)> =
            (0..list.len()).filter(|&k| face[2 * k] == face[2 * k + 1]).map(|k| list[k]).collect();
        if !cut.is_empty() {
            edges.retain(|e, _| !cut.contains(e));
            continue;
        }
        let owners: Vec<usize> = edges.values().copied().collect();
        let mut result = Vec::new();
        for cycle in faces {
            let vertices: Vec<P2> =
                cycle.iter().map(|&h| pts[if h % 2 == 0 { list[h / 2].0 } else { list[h / 2].1 }]).collect();
            if signed_area2(&vertices) > 0.0 {
                result.push(Face { vertices, owners: cycle.iter().map(|&h| owners[h / 2]).collect() });
            }
        }
        return result;
    }
}

#[derive(Clone, Copy)]
struct Edge {
    p: P2,
    d: P2,
    h: f64,
}

impl Edge {
    fn end(&self) -> P2 {
        [self.p[0] + self.d[0], self.p[1] + self.d[1]]
    }
    fn normal(&self) -> P2 {
        let n = norm(self.d);
        [-self.d[1] / n, self.d[0] / n]
    }
    fn offset_point(&self, at: P2) -> P2 {
        let n = self.normal();
        [at[0] + n[0] * self.h, at[1] + n[1] * self.h]
    }
    fn continued_by(&self, next: &Edge) -> bool {
        parallel(self.d, next.d) && dot(self.d, next.d) > 0.0 && (self.h - next.h).abs() <= 1e-12
    }
}

fn inner_polygon(vertices: &[P2], half: &[f64]) -> Option<Vec<P2>> {
    let n = vertices.len();
    let mut edges: Vec<Edge> = Vec::new();
    for i in 0..n {
        let d = sub(vertices[(i + 1) % n], vertices[i]);
        if norm(d) == 0.0 {
            continue;
        }
        let e = Edge { p: vertices[i], d, h: half[i] };
        match edges.last_mut() {
            Some(last) if last.continued_by(&e) => last.d = sub(e.end(), last.p),
            _ => edges.push(e),
        }
    }
    if edges.len() >= 2 && edges[edges.len() - 1].continued_by(&edges[0]) {
        let last = edges.pop()?;
        edges[0] = Edge { p: last.p, d: sub(edges[0].end(), last.p), h: last.h };
    }
    if edges.len() < 3 {
        return None;
    }
    let mut out = Vec::with_capacity(edges.len());
    let mut span = Vec::with_capacity(edges.len());
    for i in 0..edges.len() {
        let (a, b) = (edges[(i + edges.len() - 1) % edges.len()], edges[i]);
        if parallel(a.d, b.d) {
            out.push(a.offset_point(b.p));
            out.push(b.offset_point(b.p));
        } else {
            let (pa, pb) = (a.offset_point(a.p), b.offset_point(b.p));
            let t = cross(sub(pb, pa), b.d) / cross(a.d, b.d);
            out.push([pa[0] + t * a.d[0], pa[1] + t * a.d[1]]);
        }
        span.push(out.len() - 1);
    }
    let (m, k) = (edges.len(), out.len());
    let forward = (0..m).all(|i| {
        let start = out[span[i]];
        let next = &edges[(i + 1) % m];
        let first_of_next =
            if parallel(edges[i].d, next.d) { (span[(i + 1) % m] + k - 1) % k } else { span[(i + 1) % m] };
        dot(sub(out[first_of_next], start), edges[i].d) > 0.0
    });
    if !forward || !simple(&out) {
        return None;
    }
    Some(out)
}

fn simple(pts: &[P2]) -> bool {
    let n = pts.len();
    let seg = |i: usize| (pts[i], pts[(i + 1) % n]);
    let orient = |a: P2, b: P2, c: P2| cross(sub(b, a), sub(c, a));
    for i in 0..n {
        for j in i + 1..n {
            if j == i + 1 || (i == 0 && j == n - 1) {
                continue;
            }
            let ((a, b), (c, d)) = (seg(i), seg(j));
            let (o1, o2, o3, o4) = (orient(a, b, c), orient(a, b, d), orient(c, d, a), orient(c, d, b));
            if o1 * o2 <= 0.0 && o3 * o4 <= 0.0 && (o1 != 0.0 || o2 != 0.0 || o3 != 0.0 || o4 != 0.0) {
                return false;
            }
        }
    }
    true
}

fn contains(pts: &[P2], p: P2) -> bool {
    let n = pts.len();
    let mut inside = false;
    for i in 0..n {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if p[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

fn ensure_ccw(pts: &[P2]) -> Vec<P2> {
    if signed_area2(pts) < 0.0 {
        let mut out = pts.to_vec();
        out.reverse();
        out
    } else {
        pts.to_vec()
    }
}

fn intersection_area(subject: &[P2], clip: &[P2]) -> f64 {
    if subject.len() < 3 || clip.len() < 3 {
        return 0.0;
    }
    let clip_ccw = ensure_ccw(clip);
    let mut out = ensure_ccw(subject);
    for i in 0..clip_ccw.len() {
        let a = clip_ccw[i];
        let b = clip_ccw[(i + 1) % clip_ccw.len()];
        let input = std::mem::take(&mut out);
        if input.is_empty() {
            return 0.0;
        }
        let ab = sub(b, a);
        let is_in = |p: P2| cross(ab, sub(p, a)) >= -1e-12;
        let intersect = |p: P2, q: P2| -> P2 {
            let pq = sub(q, p);
            let den = cross(pq, ab);
            if den.abs() < 1e-15 {
                q
            } else {
                let t = cross(sub(a, p), ab) / den;
                [p[0] + t * pq[0], p[1] + t * pq[1]]
            }
        };
        let mut prev = *input.last().unwrap();
        let mut prev_in = is_in(prev);
        for &curr in &input {
            let curr_in = is_in(curr);
            if curr_in {
                if !prev_in {
                    out.push(intersect(prev, curr));
                }
                out.push(curr);
            } else if prev_in {
                out.push(intersect(prev, curr));
            }
            prev = curr;
            prev_in = curr_in;
        }
    }
    if out.len() < 3 { 0.0 } else { area(&out).max(0.0) }
}

/// Computes `(inner_boundary_polygon, gross_area, net_area)` (m², subtracting overlapping
/// `slab_openings`) of the room containing each point in `spaces`, given the walls
/// `(a, b, half_thickness)` on the same level.
pub fn space_rooms(walls: &[(P2, P2, f64)], slab_openings: &[Vec<P2>], spaces: &[P2]) -> Vec<Option<(Vec<P2>, f64, f64)>> {
    if walls.is_empty() || spaces.is_empty() {
        return vec![None; spaces.len()];
    }
    let segs: Vec<Seg> = walls
        .iter()
        .enumerate()
        .filter(|(_, (a, b, _))| dist(*a, *b) > JOIN_TOL)
        .map(|(i, (a, b, _))| Seg { a: *a, b: *b, owner: i })
        .collect();
    let rooms: Vec<(Vec<P2>, f64, f64)> = bounded_faces(&segs, JOIN_TOL)
        .into_iter()
        .filter_map(|face| {
            let half: Vec<f64> = face.owners.iter().map(|&i| walls[i].2).collect();
            let boundary = inner_polygon(&face.vertices, &half)?;
            let gross = area(&boundary);
            if !(gross > 0.0 && gross.is_finite()) {
                return None;
            }
            let void_area: f64 = slab_openings.iter().map(|ob| intersection_area(&boundary, ob)).sum();
            Some((boundary, gross, (gross - void_area).max(0.0)))
        })
        .collect();

    spaces
        .iter()
        .map(|&pt| rooms.iter().find(|(b, _, _)| contains(b, pt)).cloned())
        .collect()
}

/// Computes the net floor area (m², subtracting overlapping `slab_openings`) of the room containing
/// each point in `spaces`, given the walls `(a, b, half_thickness)` on the same level.
pub(crate) fn space_net_areas(walls: &[(P2, P2, f64)], slab_openings: &[Vec<P2>], spaces: &[P2]) -> Vec<Option<f64>> {
    space_rooms(walls, slab_openings, spaces).into_iter().map(|r| r.map(|(_, _, net)| net)).collect()
}
