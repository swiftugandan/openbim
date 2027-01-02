//! Exact-predicate $O((E + I) \log E)$ Bentley–Ottmann 2D sweep-line arrangement,
//! winding classification, loop extraction, and hole nesting.
//!
//! Every intersection point is constructed as a depth-1 homogeneous exact point
//! `(X / W, Y / W)` over [`crate::big::Dyadic`] directly from the two original
//! `f64` input segments, with rigorous 1-ulp interval enclosures ([`crate::exact::Iv`])
//! resolving virtually all predicates in floating point and falling back to exact
//! arithmetic only when an interval straddles zero. Thus bit-widths never cascade
//! and all degeneracies (collinear overlaps, T-junctions, coincident vertices,
//! vertical segments, pinch vertices, and zero-area slivers) are handled
//! deterministically without panics or non-manifold boundaries.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::exact::{add, ex, mul, round_div, sign, sub, Ex, Iv};
use crate::predicates::{orient2d, Expansion};
use crate::types::Point2;

/// Input directed segment for [`arrange_and_classify`], carrying a `C`-channel
/// integer winding weight `dw` (added on the left side relative to the right side).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seg2In<const C: usize> {
    pub a: [f64; 2],
    pub b: [f64; 2],
    pub dw: [i64; C],
}

/// One non-overlapping, non-crossing arranged edge with exact winding vectors on
/// both sides. Endpoints are canonicalized so `pts[u] < pts[v]` in exact `(x, y)` order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArrangedEdge<const C: usize> {
    pub u: usize,
    pub v: usize,
    /// Net winding delta `w_left - w_right` across canonical direction `u -> v`.
    pub dw: [i64; C],
    /// Exact winding vector immediately to the left of `u -> v` (`+y` for non-vertical, `-x` for vertical).
    pub w_left: [i64; C],
    /// Exact winding vector immediately to the right of `u -> v` (`-y` for non-vertical, `+x` for vertical).
    pub w_right: [i64; C],
}

/// Normalize `-0.0` to `+0.0`.
#[inline]
fn norm0(x: f64) -> f64 {
    if x == 0.0 { 0.0 } else { x }
}

#[inline]
fn cmp_f64_pt(a: [f64; 2], b: [f64; 2]) -> Ordering {
    norm0(a[0]).total_cmp(&norm0(b[0])).then_with(|| norm0(a[1]).total_cmp(&norm0(b[1])))
}

#[derive(Clone, Debug)]
struct Exact2 {
    x: Ex,
    y: Ex,
    w: Ex, // strictly positive
}

#[derive(Clone, Debug)]
enum PtRepr {
    Input { p: [f64; 2] },
    Cross { rx: f64, ry: f64, iv: [Iv; 2], exact: Box<Exact2> },
}

impl PtRepr {
    #[inline]
    fn input(p: [f64; 2]) -> Self {
        PtRepr::Input { p: [norm0(p[0]), norm0(p[1])] }
    }

    #[inline]
    fn approx(&self) -> [f64; 2] {
        match self {
            PtRepr::Input { p } => *p,
            PtRepr::Cross { rx, ry, .. } => [*rx, *ry],
        }
    }

    #[inline]
    fn iv_coord(&self, k: usize) -> Iv {
        match self {
            PtRepr::Input { p } => Iv::point(p[k]),
            PtRepr::Cross { iv, .. } => iv[k],
        }
    }

    fn exact_coord(&self, k: usize) -> Ex {
        match self {
            PtRepr::Input { p } => ex(p[k]),
            PtRepr::Cross { exact, .. } => {
                if k == 0 { exact.x.clone() } else { exact.y.clone() }
            }
        }
    }

    fn exact_w(&self) -> Ex {
        match self {
            PtRepr::Input { .. } => ex(1.0),
            PtRepr::Cross { exact, .. } => exact.w.clone(),
        }
    }
}

#[inline]
fn cmp_pt_coord(a: &PtRepr, b: &PtRepr, k: usize) -> Ordering {
    if let (PtRepr::Input { p: pa }, PtRepr::Input { p: pb }) = (a, b) {
        return pa[k].total_cmp(&pb[k]);
    }
    if let Some(s) = a.iv_coord(k).sub(b.iv_coord(k)).sign() {
        return s.cmp(&0);
    }
    let lhs = mul(&a.exact_coord(k), &b.exact_w());
    let rhs = mul(&b.exact_coord(k), &a.exact_w());
    sign(&sub(&lhs, &rhs)).cmp(&0)
}

#[inline]
fn cmp_pt(a: &PtRepr, b: &PtRepr) -> Ordering {
    cmp_pt_coord(a, b, 0).then_with(|| cmp_pt_coord(a, b, 1))
}

#[inline]
fn iv_around_safe(val: f64, exact: &Ex) -> Iv {
    if exact.is_zero() {
        Iv::point(0.0)
    } else if val.is_finite() {
        Iv::around(val)
    } else {
        Iv { lo: f64::NEG_INFINITY, hi: f64::INFINITY }
    }
}

/// Exact intersection point of two non-parallel input segments `s1` and `s2` (returns `None`
/// if parallel or non-finite). Always computed at depth 1 from original `f64` input endpoints.
fn intersect_lines_exact(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Option<PtRepr> {
    let abx = sub(&ex(b[0]), &ex(a[0]));
    let aby = sub(&ex(b[1]), &ex(a[1]));
    let cdx = sub(&ex(d[0]), &ex(c[0]));
    let cdy = sub(&ex(d[1]), &ex(c[1]));
    let den = sub(&mul(&abx, &cdy), &mul(&aby, &cdx));
    let ds = sign(&den);
    if ds == 0 {
        return None;
    }
    let acx = sub(&ex(c[0]), &ex(a[0]));
    let acy = sub(&ex(c[1]), &ex(a[1]));
    // t = (ac × cd) / (ab × cd), P = a + t * (b - a) = (a * den + (ac × cd) * ab) / den.
    let num_t = sub(&mul(&acx, &cdy), &mul(&acy, &cdx));
    let mut x = add(&mul(&ex(a[0]), &den), &mul(&num_t, &abx));
    let mut y = add(&mul(&ex(a[1]), &den), &mul(&num_t, &aby));
    let mut w = den;
    if ds < 0 {
        x = x.neg();
        y = y.neg();
        w = w.neg();
    }
    let rx = norm0(round_div(&x, &w)?);
    let ry = norm0(round_div(&y, &w)?);
    let iv = [iv_around_safe(rx, &x), iv_around_safe(ry, &y)];
    Some(PtRepr::Cross { rx, ry, iv, exact: Box::new(Exact2 { x, y, w }) })
}

/// Exact slope comparison of two non-vertical segments (`b.x > a.x`).
#[inline]
fn cmp_slope_seg(a1: [f64; 2], b1: [f64; 2], a2: [f64; 2], b2: [f64; 2]) -> Ordering {
    let dx1 = Iv::point(b1[0]).sub(Iv::point(a1[0]));
    let dy1 = Iv::point(b1[1]).sub(Iv::point(a1[1]));
    let dx2 = Iv::point(b2[0]).sub(Iv::point(a2[0]));
    let dy2 = Iv::point(b2[1]).sub(Iv::point(a2[1]));
    if let Some(s) = dy1.mul(dx2).sub(dy2.mul(dx1)).sign() {
        return s.cmp(&0);
    }
    // Exact expansion fallback (no Dyadic heap churn unless needed).
    let edx1 = Expansion::diff(b1[0], a1[0]);
    let edy1 = Expansion::diff(b1[1], a1[1]);
    let edx2 = Expansion::diff(b2[0], a2[0]);
    let edy2 = Expansion::diff(b2[1], a2[1]);
    edy1.mul(&edx2).sub(&edy2.mul(&edx1)).sign().cmp(&0)
}

/// Compares `y_seg(p.x)` against `p.y` for a non-vertical segment with `a[0] < b[0]`.
#[inline]
fn cmp_seg_y_to_pt(a: [f64; 2], b: [f64; 2], p: &PtRepr) -> Ordering {
    match p {
        PtRepr::Input { p: pt } => {
            let o = orient2d(Point2::new(a[0], a[1]), Point2::new(b[0], b[1]), Point2::new(pt[0], pt[1]));
            // Since b.x > a.x, orient2d > 0 means p lies above seg (y_seg < p.y).
            if o > 0.0 {
                Ordering::Less
            } else if o < 0.0 {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        }
        PtRepr::Cross { iv, exact, .. } => {
            let dx = Iv::point(b[0]).sub(Iv::point(a[0]));
            let dy = Iv::point(b[1]).sub(Iv::point(a[1]));
            let orient_iv = dx.mul(iv[1].sub(Iv::point(a[1]))).sub(dy.mul(iv[0].sub(Iv::point(a[0]))));
            if let Some(s) = orient_iv.sign() {
                return (-s).cmp(&0);
            }
            let edx = sub(&ex(b[0]), &ex(a[0]));
            let edy = sub(&ex(b[1]), &ex(a[1]));
            let py_term = sub(&exact.y, &mul(&ex(a[1]), &exact.w));
            let px_term = sub(&exact.x, &mul(&ex(a[0]), &exact.w));
            let s = sign(&sub(&mul(&edx, &py_term), &mul(&edy, &px_term)));
            (-s).cmp(&0)
        }
    }
}

/// Exact proper-straddling or boundary-touch test on two non-vertical segments (returns `Some(cross)`
/// only if their lines are non-parallel and their closed spans intersect).
fn seg_intersection_exact(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Option<PtRepr> {
    // Quick bbox reject.
    if a[0].max(b[0]) < c[0].min(d[0])
        || c[0].max(d[0]) < a[0].min(b[0])
        || a[1].max(b[1]) < c[1].min(d[1])
        || c[1].max(d[1]) < a[1].min(b[1])
    {
        return None;
    }
    let pa = Point2::new(a[0], a[1]);
    let pb = Point2::new(b[0], b[1]);
    let pc = Point2::new(c[0], c[1]);
    let pd = Point2::new(d[0], d[1]);
    let o1 = orient2d(pa, pb, pc);
    let o2 = orient2d(pa, pb, pd);
    if (o1 > 0.0 && o2 > 0.0) || (o1 < 0.0 && o2 < 0.0) {
        return None;
    }
    let o3 = orient2d(pc, pd, pa);
    let o4 = orient2d(pc, pd, pb);
    if (o3 > 0.0 && o4 > 0.0) || (o3 < 0.0 && o4 < 0.0) {
        return None;
    }
    if o1 == 0.0 && o2 == 0.0 {
        return None; // collinear: overlaps handled directly at event endpoints
    }
    intersect_lines_exact(a, b, c, d)
}

/// Exact intersection of vertical line `x = vx` with non-vertical segment `(a, b)` where `a[0] < b[0]`.
fn intersect_vert_exact(vx: f64, a: [f64; 2], b: [f64; 2]) -> Option<PtRepr> {
    if vx <= a[0] || vx >= b[0] {
        return None;
    }
    let dx = sub(&ex(b[0]), &ex(a[0]));
    let dy = sub(&ex(b[1]), &ex(a[1]));
    let w = dx;
    let x = mul(&ex(vx), &w);
    let y = add(&mul(&ex(a[1]), &w), &mul(&dy, &sub(&ex(vx), &ex(a[0]))));
    let (x, y, w) = if sign(&w) < 0 { (x.neg(), y.neg(), w.neg()) } else { (x, y, w) };
    let rx = norm0(vx);
    let ry = norm0(round_div(&y, &w)?);
    let iv = [Iv::point(rx), iv_around_safe(ry, &y)];
    Some(PtRepr::Cross { rx, ry, iv, exact: Box::new(Exact2 { x, y, w }) })
}

/// Deterministic splitmix64 priority for arena-backed Treap (no PRNG dependency).
#[inline]
fn treap_prio(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

const NONE: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct TNode {
    key: u32,
    prio: u64,
    left: u32,
    right: u32,
}

/// Minimal arena-backed Treap supporting comparator-parameterized split/merge in $O(\log N)$.
struct Treap {
    nodes: Vec<TNode>,
    root: u32,
}

impl Treap {
    fn new(cap: usize) -> Self {
        Treap { nodes: Vec::with_capacity(cap), root: NONE }
    }

    fn alloc(&mut self, key: u32) -> u32 {
        let id = self.nodes.len() as u32;
        self.nodes.push(TNode { key, prio: treap_prio(id as u64 ^ (key as u64).rotate_left(17)), left: NONE, right: NONE });
        id
    }

    fn merge(&mut self, a: u32, b: u32) -> u32 {
        if a == NONE {
            return b;
        }
        if b == NONE {
            return a;
        }
        if self.nodes[a as usize].prio >= self.nodes[b as usize].prio {
            let r = self.merge(self.nodes[a as usize].right, b);
            self.nodes[a as usize].right = r;
            a
        } else {
            let l = self.merge(a, self.nodes[b as usize].left);
            self.nodes[b as usize].left = l;
            b
        }
    }

    /// Splits `root` into `(lt, eq, gt)` according to `cmp(node.key)`.
    fn split3(&mut self, root: u32, cmp: &impl Fn(u32) -> Ordering) -> (u32, u32, u32) {
        if root == NONE {
            return (NONE, NONE, NONE);
        }
        let k = self.nodes[root as usize].key;
        let l = self.nodes[root as usize].left;
        let r = self.nodes[root as usize].right;
        match cmp(k) {
            Ordering::Less => {
                let (rl, rm, rr) = self.split3(r, cmp);
                self.nodes[root as usize].right = rl;
                (root, rm, rr)
            }
            Ordering::Greater => {
                let (ll, lm, lr) = self.split3(l, cmp);
                self.nodes[root as usize].left = lr;
                (ll, lm, root)
            }
            Ordering::Equal => {
                let (ll, lm, lr) = self.split3(l, cmp);
                let (rl, rm, rr) = self.split3(r, cmp);
                self.nodes[root as usize].left = NONE;
                self.nodes[root as usize].right = NONE;
                let lm_root = self.merge(lm, root);
                let mid = self.merge(lm_root, rm);
                let left = self.merge(ll, lr);
                let right = self.merge(rl, rr);
                (left, mid, right)
            }
        }
    }

    /// Splits `root` into `(lt, ge)` where `lt` has `cmp(key) == Less`.
    fn split_lt(&mut self, root: u32, cmp: &impl Fn(u32) -> Ordering) -> (u32, u32) {
        if root == NONE {
            return (NONE, NONE);
        }
        let k = self.nodes[root as usize].key;
        match cmp(k) {
            Ordering::Less => {
                let (rl, rr) = self.split_lt(self.nodes[root as usize].right, cmp);
                self.nodes[root as usize].right = rl;
                (root, rr)
            }
            _ => {
                let (ll, lr) = self.split_lt(self.nodes[root as usize].left, cmp);
                self.nodes[root as usize].left = lr;
                (ll, root)
            }
        }
    }

    fn min_key(&self, mut node: u32) -> Option<u32> {
        if node == NONE {
            return None;
        }
        while self.nodes[node as usize].left != NONE {
            node = self.nodes[node as usize].left;
        }
        Some(self.nodes[node as usize].key)
    }

    fn max_key(&self, mut node: u32) -> Option<u32> {
        if node == NONE {
            return None;
        }
        while self.nodes[node as usize].right != NONE {
            node = self.nodes[node as usize].right;
        }
        Some(self.nodes[node as usize].key)
    }

    fn pop_min(&mut self) -> Option<u32> {
        if self.root == NONE {
            return None;
        }
        let mut stack = Vec::new();
        let mut cur = self.root;
        while self.nodes[cur as usize].left != NONE {
            stack.push(cur);
            cur = self.nodes[cur as usize].left;
        }
        let k = self.nodes[cur as usize].key;
        let replacement = self.nodes[cur as usize].right;
        if let Some(parent) = stack.last().copied() {
            self.nodes[parent as usize].left = replacement;
        } else {
            self.root = replacement;
        }
        Some(k)
    }

    fn find_eq(&self, mut node: u32, cmp: &impl Fn(u32) -> Ordering) -> Option<u32> {
        while node != NONE {
            let n = &self.nodes[node as usize];
            match cmp(n.key) {
                Ordering::Less => node = n.right,
                Ordering::Greater => node = n.left,
                Ordering::Equal => return Some(n.key),
            }
        }
        None
    }

    fn insert_by(&mut self, key: u32, cmp: &impl Fn(u32) -> Ordering) {
        let (l, r) = self.split_lt(self.root, cmp);
        let nd = self.alloc(key);
        let lr = self.merge(l, nd);
        self.root = self.merge(lr, r);
    }

    fn collect_in_order(&self, node: u32, out: &mut Vec<u32>) {
        if node == NONE {
            return;
        }
        let n = self.nodes[node as usize];
        self.collect_in_order(n.left, out);
        out.push(n.key);
        self.collect_in_order(n.right, out);
    }

    /// Walks elements strictly with `cmp(key) == Less` (used for vertical segment crossings).
    fn collect_while_lt(&self, node: u32, cmp: &impl Fn(u32) -> Ordering, out: &mut Vec<u32>) {
        if node == NONE {
            return;
        }
        let n = self.nodes[node as usize];
        self.collect_while_lt(n.left, cmp, out);
        if cmp(n.key) == Ordering::Less {
            out.push(n.key);
            self.collect_while_lt(n.right, cmp, out);
        }
    }

    fn from_sorted(&mut self, keys: &[u32]) -> u32 {
        // O(k) Cartesian tree construction for sorted keys.
        let mut st: Vec<u32> = Vec::with_capacity(keys.len());
        for &k in keys {
            let nd = self.alloc(k);
            let mut last = NONE;
            while let Some(&top) = st.last() {
                if self.nodes[top as usize].prio < self.nodes[nd as usize].prio {
                    last = st.pop().unwrap();
                } else {
                    break;
                }
            }
            self.nodes[nd as usize].left = last;
            if let Some(&top) = st.last() {
                self.nodes[top as usize].right = nd;
            }
            st.push(nd);
        }
        st.first().copied().unwrap_or(NONE)
    }
}

/// Arena-backed augmented Treap storing subtree winding sums `[i64; C]` for $O(\log E)$
/// prefix-winding queries during Phase 3.
#[derive(Clone, Copy)]
struct SumNode<const C: usize> {
    key: u32,
    prio: u64,
    left: u32,
    right: u32,
    delta: [i64; C],
    sum: [i64; C],
}

struct SumTreap<const C: usize> {
    nodes: Vec<SumNode<C>>,
    root: u32,
}

impl<const C: usize> SumTreap<C> {
    fn new(cap: usize) -> Self {
        SumTreap { nodes: Vec::with_capacity(cap), root: NONE }
    }

    #[inline]
    fn pull(&mut self, idx: u32) {
        let n = self.nodes[idx as usize];
        let mut sum = n.delta;
        if n.left != NONE {
            let ls = self.nodes[n.left as usize].sum;
            for c in 0..C {
                sum[c] += ls[c];
            }
        }
        if n.right != NONE {
            let rs = self.nodes[n.right as usize].sum;
            for c in 0..C {
                sum[c] += rs[c];
            }
        }
        self.nodes[idx as usize].sum = sum;
    }

    fn alloc(&mut self, key: u32, delta: [i64; C]) -> u32 {
        let id = self.nodes.len() as u32;
        self.nodes.push(SumNode {
            key,
            prio: treap_prio(id as u64 ^ (key as u64).rotate_left(23)),
            left: NONE,
            right: NONE,
            delta,
            sum: delta,
        });
        id
    }

    fn merge(&mut self, a: u32, b: u32) -> u32 {
        if a == NONE {
            return b;
        }
        if b == NONE {
            return a;
        }
        if self.nodes[a as usize].prio >= self.nodes[b as usize].prio {
            let r = self.merge(self.nodes[a as usize].right, b);
            self.nodes[a as usize].right = r;
            self.pull(a);
            a
        } else {
            let l = self.merge(a, self.nodes[b as usize].left);
            self.nodes[b as usize].left = l;
            self.pull(b);
            b
        }
    }

    fn split_lt(&mut self, root: u32, cmp: &impl Fn(u32) -> Ordering) -> (u32, u32) {
        if root == NONE {
            return (NONE, NONE);
        }
        let k = self.nodes[root as usize].key;
        match cmp(k) {
            Ordering::Less => {
                let (rl, rr) = self.split_lt(self.nodes[root as usize].right, cmp);
                self.nodes[root as usize].right = rl;
                self.pull(root);
                (root, rr)
            }
            _ => {
                let (ll, lr) = self.split_lt(self.nodes[root as usize].left, cmp);
                self.nodes[root as usize].left = lr;
                self.pull(root);
                (ll, root)
            }
        }
    }

    fn insert(&mut self, key: u32, delta: [i64; C], cmp: &impl Fn(u32) -> Ordering) {
        let (l, r) = self.split_lt(self.root, cmp);
        let nd = self.alloc(key, delta);
        let lr = self.merge(l, nd);
        self.root = self.merge(lr, r);
    }

    fn remove_eq(&mut self, root: u32, target: u32, cmp: &impl Fn(u32) -> Ordering) -> u32 {
        if root == NONE {
            return NONE;
        }
        let k = self.nodes[root as usize].key;
        if k == target {
            return self.merge(self.nodes[root as usize].left, self.nodes[root as usize].right);
        }
        match cmp(k) {
            Ordering::Less => {
                let r = self.remove_eq(self.nodes[root as usize].right, target, cmp);
                self.nodes[root as usize].right = r;
                self.pull(root);
                root
            }
            Ordering::Greater => {
                let l = self.remove_eq(self.nodes[root as usize].left, target, cmp);
                self.nodes[root as usize].left = l;
                self.pull(root);
                root
            }
            Ordering::Equal => {
                // Rare tie in comparator; check both subtrees.
                let l = self.remove_eq(self.nodes[root as usize].left, target, cmp);
                let r = self.remove_eq(self.nodes[root as usize].right, target, cmp);
                self.nodes[root as usize].left = l;
                self.nodes[root as usize].right = r;
                self.pull(root);
                root
            }
        }
    }

    /// Returns the sum of `delta` over all nodes with `cmp(key) == Less`.
    fn prefix_sum(&self, cmp: &impl Fn(u32) -> Ordering) -> [i64; C] {
        let mut acc = [0i64; C];
        let mut cur = self.root;
        while cur != NONE {
            let n = &self.nodes[cur as usize];
            match cmp(n.key) {
                Ordering::Less => {
                    if n.left != NONE {
                        let ls = self.nodes[n.left as usize].sum;
                        for c in 0..C {
                            acc[c] += ls[c];
                        }
                    }
                    for c in 0..C {
                        acc[c] += n.delta[c];
                    }
                    cur = n.right;
                }
                _ => cur = n.left,
            }
        }
        acc
    }

    /// Returns the key of the largest node with `cmp(key) == Less`.
    fn predecessor(&self, cmp: &impl Fn(u32) -> Ordering) -> Option<u32> {
        let mut best = None;
        let mut cur = self.root;
        while cur != NONE {
            let n = &self.nodes[cur as usize];
            match cmp(n.key) {
                Ordering::Less => {
                    best = Some(n.key);
                    cur = n.right;
                }
                _ => cur = n.left,
            }
        }
        best
    }
}

struct SweepSeg<const C: usize> {
    a: [f64; 2], // canonical input endpoint (a < b)
    b: [f64; 2],
    u: usize, // canonical PtId of a
    v: usize, // canonical PtId of b
    vertical: bool,
    dw: [i64; C],
}

/// Runs exact-predicate Bentley–Ottmann arrangement + winding classification in $O((E + I) \log E)$.
pub fn arrange_and_classify<const C: usize>(input: &[Seg2In<C>]) -> (Vec<[f64; 2]>, Vec<ArrangedEdge<C>>) {
    if input.is_empty() {
        return (Vec::new(), Vec::new());
    }

    // 1. Collect and lexicographically deduplicate all input endpoints in O(E log E).
    let mut raw_pts: Vec<[f64; 2]> = Vec::with_capacity(input.len() * 2);
    for s in input {
        if !(s.a[0].is_finite() && s.a[1].is_finite() && s.b[0].is_finite() && s.b[1].is_finite()) {
            continue;
        }
        if cmp_f64_pt(s.a, s.b) != Ordering::Equal && s.dw.iter().any(|&w| w != 0) {
            raw_pts.push([norm0(s.a[0]), norm0(s.a[1])]);
            raw_pts.push([norm0(s.b[0]), norm0(s.b[1])]);
        }
    }
    if raw_pts.is_empty() {
        return (Vec::new(), Vec::new());
    }
    raw_pts.sort_by(|&a, &b| cmp_f64_pt(a, b));
    raw_pts.dedup_by(|a, b| cmp_f64_pt(*a, *b) == Ordering::Equal);

    let mut pts: Vec<PtRepr> = raw_pts.iter().copied().map(PtRepr::input).collect();
    let lookup_pt = |p: [f64; 2]| -> usize {
        raw_pts.binary_search_by(|&q| cmp_f64_pt(q, p)).expect("deduped input point")
    };

    // 2. Build canonical segments (u < v) and bucket starts by PtId.
    let mut segs: Vec<SweepSeg<C>> = Vec::with_capacity(input.len());
    let mut starts_nv: Vec<Vec<u32>> = vec![Vec::new(); pts.len()];
    let mut starts_v: Vec<Vec<u32>> = vec![Vec::new(); pts.len()];
    for s in input {
        if !(s.a[0].is_finite() && s.a[1].is_finite() && s.b[0].is_finite() && s.b[1].is_finite()) {
            continue;
        }
        if !s.dw.iter().any(|&w| w != 0) {
            continue;
        }
        let ord = cmp_f64_pt(s.a, s.b);
        if ord == Ordering::Equal {
            continue;
        }
        let (a, b, dw) = if ord == Ordering::Less {
            ([norm0(s.a[0]), norm0(s.a[1])], [norm0(s.b[0]), norm0(s.b[1])], s.dw)
        } else {
            let mut neg = [0i64; C];
            for c in 0..C {
                neg[c] = -s.dw[c];
            }
            ([norm0(s.b[0]), norm0(s.b[1])], [norm0(s.a[0]), norm0(s.a[1])], neg)
        };
        let u = lookup_pt(a);
        let v = lookup_pt(b);
        let vertical = a[0] == b[0];
        let sid = segs.len() as u32;
        segs.push(SweepSeg { a, b, u, v, vertical, dw });
        if vertical {
            starts_v[u].push(sid);
        } else {
            starts_nv[u].push(sid);
        }
    }
    if segs.is_empty() {
        return (Vec::new(), Vec::new());
    }

    // 3. Bentley–Ottmann sweep.
    let mut queue = Treap::new(pts.len() * 2);
    let initial_events: Vec<u32> = (0..pts.len() as u32).collect();
    queue.root = queue.from_sorted(&initial_events);

    let mut status = Treap::new(segs.len());
    let mut splits: Vec<Vec<usize>> = segs.iter().map(|s| vec![s.u, s.v]).collect();
    let mut active_verts: Vec<u32> = Vec::new();
    let mut last_x: Option<PtRepr> = None;

    let enqueue_cross = |queue: &mut Treap, pts: &mut Vec<PtRepr>, cur_pt: &PtRepr, cand: PtRepr| {
        if cmp_pt(&cand, cur_pt) != Ordering::Greater {
            return;
        }
        if queue.find_eq(queue.root, &|ek| cmp_pt(&pts[ek as usize], &cand)).is_some() {
            return;
        }
        let pid = pts.len() as u32;
        pts.push(cand);
        let p_ref = &pts[pid as usize];
        queue.insert_by(pid, &|ek| cmp_pt(&pts[ek as usize], p_ref));
    };

    let mut mid_ids: Vec<u32> = Vec::new();
    let mut reinsert: Vec<u32> = Vec::new();
    let mut vert_hits: Vec<u32> = Vec::new();

    while let Some(ev_u32) = queue.pop_min() {
        let ev = ev_u32 as usize;
        let cur_pt = pts[ev].clone();

        // Advance vertical-segment active list when sweep X moves right.
        let same_x = last_x.as_ref().is_some_and(|lx| cmp_pt_coord(lx, &cur_pt, 0) == Ordering::Equal);
        if !same_x {
            active_verts.clear();
            last_x = Some(cur_pt.clone());
        } else {
            active_verts.retain(|&vs| {
                let s = &segs[vs as usize];
                let top = &pts[s.v];
                let ord = cmp_pt_coord(top, &cur_pt, 1);
                if ord == Ordering::Greater {
                    splits[vs as usize].push(ev);
                    true
                } else {
                    false
                }
            });
        }

        // Split status line into segments below, passing through, and above `cur_pt`.
        let (left, mid, right) = status.split3(status.root, &|sid| {
            let s = &segs[sid as usize];
            cmp_seg_y_to_pt(s.a, s.b, &cur_pt)
        });
        mid_ids.clear();
        status.collect_in_order(mid, &mut mid_ids);

        reinsert.clear();
        for &sid in &mid_ids {
            splits[sid as usize].push(ev);
            let s = &segs[sid as usize];
            if cmp_pt(&pts[s.v], &cur_pt) == Ordering::Greater {
                reinsert.push(sid);
            }
        }
        if let Some(nv) = starts_nv.get(ev) {
            reinsert.extend_from_slice(nv);
        }

        let pred_opt = status.max_key(left);
        let succ_opt = status.min_key(right);

        if reinsert.is_empty() {
            if let (Some(pr), Some(su)) = (pred_opt, succ_opt) {
                let (sp, ss) = (&segs[pr as usize], &segs[su as usize]);
                if let Some(c) = seg_intersection_exact(sp.a, sp.b, ss.a, ss.b) {
                    enqueue_cross(&mut queue, &mut pts, &cur_pt, c);
                }
            }
            status.root = status.merge(left, right);
        } else {
            reinsert.sort_by(|&i, &j| {
                let (si, sj) = (&segs[i as usize], &segs[j as usize]);
                cmp_slope_seg(si.a, si.b, sj.a, sj.b).then_with(|| i.cmp(&j))
            });
            if let Some(pr) = pred_opt {
                let (sp, sf) = (&segs[pr as usize], &segs[reinsert[0] as usize]);
                if let Some(c) = seg_intersection_exact(sp.a, sp.b, sf.a, sf.b) {
                    enqueue_cross(&mut queue, &mut pts, &cur_pt, c);
                }
            }
            if let Some(su) = succ_opt {
                let (sl, ss) = (&segs[*reinsert.last().unwrap() as usize], &segs[su as usize]);
                if let Some(c) = seg_intersection_exact(sl.a, sl.b, ss.a, ss.b) {
                    enqueue_cross(&mut queue, &mut pts, &cur_pt, c);
                }
            }
            let rt = status.from_sorted(&reinsert);
            let lr = status.merge(left, rt);
            status.root = status.merge(lr, right);
        }

        // Handle vertical segments starting at `cur_pt`: intersect strictly with `right` below `v.b.y`.
        if let Some(vs_list) = starts_v.get(ev) {
            if !vs_list.is_empty() {
                let vx = cur_pt.approx()[0];
                for &vs in vs_list {
                    let s_vert = &segs[vs as usize];
                    let top_pt = &pts[s_vert.v];
                    vert_hits.clear();
                    status.collect_while_lt(
                        right,
                        &|sid| {
                            let s = &segs[sid as usize];
                            cmp_seg_y_to_pt(s.a, s.b, top_pt)
                        },
                        &mut vert_hits,
                    );
                    for &hs in &vert_hits {
                        let sh = &segs[hs as usize];
                        if let Some(c) = intersect_vert_exact(vx, sh.a, sh.b) {
                            enqueue_cross(&mut queue, &mut pts, &cur_pt, c);
                        }
                    }
                    active_verts.push(vs);
                }
            }
        }
    }

    // 4. Split segments at collected events and merge collinear overlapping edges.
    let mut edge_map: HashMap<(usize, usize), (usize, [i64; C])> = HashMap::new();
    for (sid, mut sp) in splits.into_iter().enumerate() {
        sp.sort_by(|&i, &j| cmp_pt(&pts[i], &pts[j]));
        sp.dedup();
        let dw = segs[sid].dw;
        for win in sp.windows(2) {
            let (u, v) = (win[0], win[1]);
            if u == v {
                continue;
            }
            let entry = edge_map.entry((u, v)).or_insert((sid, [0i64; C]));
            for c in 0..C {
                entry.1[c] += dw[c];
            }
        }
    }
    let mut sub_edges: Vec<(usize, usize, usize, [i64; C])> = edge_map
        .into_iter()
        .filter(|(_, (_, dw))| dw.iter().any(|&w| w != 0))
        .map(|((u, v), (orig, dw))| (u, v, orig, dw))
        .collect();
    if sub_edges.is_empty() {
        return (pts.iter().map(PtRepr::approx).collect(), Vec::new());
    }
    sub_edges.sort_by_key(|&(u, v, _, _)| (u, v));

    // 5. Second sweep: O(E log E) exact winding classification using augmented SumTreap.
    // Collect distinct X coordinates across arranged edge endpoints.
    let mut x_ids: Vec<usize> = Vec::with_capacity(sub_edges.len() * 2);
    for &(u, v, _, _) in &sub_edges {
        x_ids.push(u);
        x_ids.push(v);
    }
    x_ids.sort_by(|&i, &j| cmp_pt_coord(&pts[i], &pts[j], 0));
    x_ids.dedup_by(|&mut i, &mut j| cmp_pt_coord(&pts[i], &pts[j], 0) == Ordering::Equal);

    let x_bucket = |pid: usize| -> usize {
        x_ids.binary_search_by(|&q| cmp_pt_coord(&pts[q], &pts[pid], 0)).expect("x bucket")
    };
    let mut start_nv_b: Vec<Vec<u32>> = vec![Vec::new(); x_ids.len()];
    let mut end_nv_b: Vec<Vec<u32>> = vec![Vec::new(); x_ids.len()];
    let mut vert_b: Vec<Vec<u32>> = vec![Vec::new(); x_ids.len()];
    for (ei, &(u, v, orig, _)) in sub_edges.iter().enumerate() {
        if segs[orig].vertical {
            vert_b[x_bucket(u)].push(ei as u32);
        } else {
            start_nv_b[x_bucket(u)].push(ei as u32);
            end_nv_b[x_bucket(v)].push(ei as u32);
        }
    }

    let mut w_left_out = vec![[0i64; C]; sub_edges.len()];
    let mut w_right_out = vec![[0i64; C]; sub_edges.len()];
    let mut wtree: SumTreap<C> = SumTreap::new(sub_edges.len());

    // Exact midpoint helper for vertical edges (exact dyadic average of endpoints).
    let vert_mid_pt = |u: usize, v: usize| -> PtRepr {
        let pu = &pts[u];
        let pv = &pts[v];
        let wu = pu.exact_w();
        let wv = pv.exact_w();
        let w = mul(&ex(2.0), &mul(&wu, &wv));
        let x = mul(&pu.exact_coord(0), &mul(&ex(2.0), &wv));
        let y = add(&mul(&pu.exact_coord(1), &wv), &mul(&pv.exact_coord(1), &wu));
        let rx = round_div(&x, &w).unwrap_or(0.5 * (pu.approx()[0] + pv.approx()[0]));
        let ry = round_div(&y, &w).unwrap_or(0.5 * (pu.approx()[1] + pv.approx()[1]));
        let iv = [iv_around_safe(rx, &x), iv_around_safe(ry, &y)];
        PtRepr::Cross { rx: norm0(rx), ry: norm0(ry), iv, exact: Box::new(Exact2 { x, y, w }) }
    };

    for b in 0..x_ids.len() {
        // (a) Query vertical edges at this X before removing/inserting non-vertical edges.
        //     `treap` currently holds all non-vertical edges spanning `x - ε`.
        for &ei in &vert_b[b] {
            let (u, v, _, dw) = sub_edges[ei as usize];
            let mid = vert_mid_pt(u, v);
            let wl = wtree.prefix_sum(&|other| {
                let (_, _, orig_o, _) = sub_edges[other as usize];
                let so = &segs[orig_o];
                cmp_seg_y_to_pt(so.a, so.b, &mid)
            });
            let mut wr = wl;
            for c in 0..C {
                wr[c] -= dw[c];
            }
            w_left_out[ei as usize] = wl;
            w_right_out[ei as usize] = wr;
        }

        // (b) Remove non-vertical edges ending at this X.
        for &ei in &end_nv_b[b] {
            let (_, v, orig, _) = sub_edges[ei as usize];
            let se = &segs[orig];
            let pv = &pts[v];
            wtree.root = wtree.remove_eq(wtree.root, ei, &|other| {
                let (_, _, orig_o, _) = sub_edges[other as usize];
                let so = &segs[orig_o];
                cmp_seg_y_to_pt(so.a, so.b, pv)
                    .then_with(|| cmp_slope_seg(se.a, se.b, so.a, so.b))
                    .then_with(|| other.cmp(&ei))
            });
        }

        // (c) Insert non-vertical edges starting at this X.
        for &ei in &start_nv_b[b] {
            let (u, _, orig, dw) = sub_edges[ei as usize];
            let se = &segs[orig];
            let pu = &pts[u];
            wtree.insert(ei, dw, &|other| {
                let (_, _, orig_o, _) = sub_edges[other as usize];
                let so = &segs[orig_o];
                cmp_seg_y_to_pt(so.a, so.b, pu)
                    .then_with(|| cmp_slope_seg(so.a, so.b, se.a, se.b))
                    .then_with(|| other.cmp(&ei))
            });
        }

        // (d) Query winding vectors for non-vertical edges starting at this X.
        for &ei in &start_nv_b[b] {
            let (u, _, orig, dw) = sub_edges[ei as usize];
            let se = &segs[orig];
            let pu = &pts[u];
            let wr = wtree.prefix_sum(&|other| {
                let (_, _, orig_o, _) = sub_edges[other as usize];
                let so = &segs[orig_o];
                cmp_seg_y_to_pt(so.a, so.b, pu)
                    .then_with(|| cmp_slope_seg(so.a, so.b, se.a, se.b))
                    .then_with(|| other.cmp(&ei))
            });
            let mut wl = wr;
            for c in 0..C {
                wl[c] += dw[c];
            }
            w_right_out[ei as usize] = wr;
            w_left_out[ei as usize] = wl;
        }
    }

    let approx_pts: Vec<[f64; 2]> = pts.iter().map(PtRepr::approx).collect();
    let arranged: Vec<ArrangedEdge<C>> = sub_edges
        .into_iter()
        .enumerate()
        .map(|(i, (u, v, _, dw))| ArrangedEdge { u, v, dw, w_left: w_left_out[i], w_right: w_right_out[i] })
        .collect();
    (approx_pts, arranged)
}

/// Returns `true` iff any two segments in `segs` properly cross (interiors meet at a single point).
/// Uses a Bentley–Ottmann sweep line that exits immediately upon finding the first crossing:
/// $O(E \log E)$.
pub fn has_proper_crossing(segs_in: &[([f64; 2], [f64; 2])]) -> bool {
    if segs_in.len() < 2 {
        return false;
    }
    let is_proper = |a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]| -> bool {
        let (pa, pb, pc, pd) = (Point2::new(a[0], a[1]), Point2::new(b[0], b[1]), Point2::new(c[0], c[1]), Point2::new(d[0], d[1]));
        let (o1, o2) = (orient2d(pa, pb, pc), orient2d(pa, pb, pd));
        let (o3, o4) = (orient2d(pc, pd, pa), orient2d(pc, pd, pb));
        let opp = |x: f64, y: f64| x != 0.0 && y != 0.0 && (x > 0.0) != (y > 0.0);
        opp(o1, o2) && opp(o3, o4)
    };
    let mut raw_pts: Vec<[f64; 2]> = Vec::with_capacity(segs_in.len() * 2);
    for &(a, b) in segs_in {
        if cmp_f64_pt(a, b) != Ordering::Equal {
            raw_pts.push([norm0(a[0]), norm0(a[1])]);
            raw_pts.push([norm0(b[0]), norm0(b[1])]);
        }
    }
    if raw_pts.is_empty() {
        return false;
    }
    raw_pts.sort_by(|&a, &b| cmp_f64_pt(a, b));
    raw_pts.dedup_by(|a, b| cmp_f64_pt(*a, *b) == Ordering::Equal);
    let pts: Vec<PtRepr> = raw_pts.iter().copied().map(PtRepr::input).collect();
    let lookup = |p: [f64; 2]| raw_pts.binary_search_by(|&q| cmp_f64_pt(q, p)).unwrap();

    struct S {
        a: [f64; 2],
        b: [f64; 2],
        u: usize,
        v: usize,
    }
    let mut segs: Vec<S> = Vec::with_capacity(segs_in.len());
    let mut starts_nv: Vec<Vec<u32>> = vec![Vec::new(); pts.len()];
    let mut starts_v: Vec<Vec<u32>> = vec![Vec::new(); pts.len()];
    for &(sa, sb) in segs_in {
        let ord = cmp_f64_pt(sa, sb);
        if ord == Ordering::Equal {
            continue;
        }
        let (a, b) = if ord == Ordering::Less {
            ([norm0(sa[0]), norm0(sa[1])], [norm0(sb[0]), norm0(sb[1])])
        } else {
            ([norm0(sb[0]), norm0(sb[1])], [norm0(sa[0]), norm0(sa[1])])
        };
        let u = lookup(a);
        let v = lookup(b);
        let sid = segs.len() as u32;
        segs.push(S { a, b, u, v });
        if a[0] == b[0] {
            starts_v[u].push(sid);
        } else {
            starts_nv[u].push(sid);
        }
    }

    let mut status = Treap::new(segs.len());
    let mut mid_ids: Vec<u32> = Vec::new();
    let mut reinsert: Vec<u32> = Vec::new();
    let mut vert_hits: Vec<u32> = Vec::new();

    for ev in 0..pts.len() {
        let cur_pt = &pts[ev];
        let (left, mid, right) = status.split3(status.root, &|sid| {
            let s = &segs[sid as usize];
            cmp_seg_y_to_pt(s.a, s.b, cur_pt)
        });
        mid_ids.clear();
        status.collect_in_order(mid, &mut mid_ids);
        reinsert.clear();
        for &sid in &mid_ids {
            if segs[sid as usize].v > ev {
                reinsert.push(sid);
            }
        }
        reinsert.extend_from_slice(&starts_nv[ev]);

        // Check any vertical segment starting here against `right` strictly below `v.b.y`.
        for &vs in &starts_v[ev] {
            let sv = &segs[vs as usize];
            let top_pt = &pts[sv.v];
            vert_hits.clear();
            status.collect_while_lt(
                right,
                &|sid| cmp_seg_y_to_pt(segs[sid as usize].a, segs[sid as usize].b, top_pt),
                &mut vert_hits,
            );
            for &hs in &vert_hits {
                let sh = &segs[hs as usize];
                if is_proper(sv.a, sv.b, sh.a, sh.b) {
                    return true;
                }
            }
        }

        let pred_opt = status.max_key(left);
        let succ_opt = status.min_key(right);
        if reinsert.is_empty() {
            if let (Some(pr), Some(su)) = (pred_opt, succ_opt) {
                if is_proper(segs[pr as usize].a, segs[pr as usize].b, segs[su as usize].a, segs[su as usize].b) {
                    return true;
                }
            }
            status.root = status.merge(left, right);
        } else {
            reinsert.sort_by(|&i, &j| {
                cmp_slope_seg(segs[i as usize].a, segs[i as usize].b, segs[j as usize].a, segs[j as usize].b)
                    .then_with(|| i.cmp(&j))
            });
            if let Some(pr) = pred_opt {
                let sp = &segs[pr as usize];
                let sf = &segs[reinsert[0] as usize];
                if is_proper(sp.a, sp.b, sf.a, sf.b) {
                    return true;
                }
            }
            if let Some(su) = succ_opt {
                let sl = &segs[*reinsert.last().unwrap() as usize];
                let ss = &segs[su as usize];
                if is_proper(sl.a, sl.b, ss.a, ss.b) {
                    return true;
                }
            }
            let rt = status.from_sorted(&reinsert);
            let lr = status.merge(left, rt);
            status.root = status.merge(lr, right);
        }
        // Check if two segments passing through `ev` cross properly (mid_ids crossing each other).
        // With no prior crossing before `ev`, any proper crossing among `mid_ids` would be at `ev`,
        // which can only happen if one starts strictly before `ev` and another ends strictly after `ev`
        // AND they have different slopes (checked immediately here!).
        if mid_ids.len() >= 2 {
            let mut crossing_interior: Vec<u32> = Vec::new();
            for &sid in &mid_ids {
                if segs[sid as usize].u < ev && segs[sid as usize].v > ev {
                    crossing_interior.push(sid);
                }
            }
            if crossing_interior.len() >= 2 {
                let s0 = &segs[crossing_interior[0] as usize];
                for &sid in &crossing_interior[1..] {
                    let s1 = &segs[sid as usize];
                    if is_proper(s0.a, s0.b, s1.a, s1.b) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Walks directed boundary edges into simple closed loops in $O(E \log E)$, choosing the
/// sharpest left turn at pinch vertices (degree ≥ 4) so filled regions remain cleanly separated.
pub fn walk_loops(pts: &[[f64; 2]], edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    if edges.is_empty() {
        return Vec::new();
    }
    let mut adj: Vec<Vec<(f64, usize)>> = vec![Vec::new(); pts.len()];
    for (k, &(u, v)) in edges.iter().enumerate() {
        let ang = (pts[v][1] - pts[u][1]).atan2(pts[v][0] - pts[u][0]);
        adj[u].push((ang, k));
    }
    // Sort outgoing edges CCW by angle once -> O(E log E) total.
    for list in &mut adj {
        if list.len() > 1 {
            list.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        }
    }
    let mut used = vec![false; edges.len()];
    let mut loops = Vec::new();
    let mut path: Vec<usize> = Vec::new();
    let mut pos: HashMap<usize, usize> = HashMap::new();

    for start_e in 0..edges.len() {
        if used[start_e] {
            continue;
        }
        path.clear();
        path.push(edges[start_e].0);
        pos.clear();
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
            let list = &adj[v];
            if list.is_empty() {
                break;
            }
            // Outgoing angle immediately clockwise of `back = u - v` is the sharpest left turn.
            let next_e = if list.len() == 1 {
                let (_, cand) = list[0];
                if used[cand] { None } else { Some(cand) }
            } else if list.len() <= 8 {
                let back_ang = (pts[u][1] - pts[v][1]).atan2(pts[u][0] - pts[v][0]);
                let mut best: Option<(f64, usize)> = None;
                for &(ang, cand) in list {
                    if used[cand] {
                        continue;
                    }
                    let mut cw = back_ang - ang;
                    if cw <= 0.0 {
                        cw += std::f64::consts::TAU;
                    }
                    if best.map_or(true, |b| cw < b.0) {
                        best = Some((cw, cand));
                    }
                }
                best.map(|b| b.1)
            } else {
                // High-degree vertex: binary search CCW-sorted list and step clockwise in amortized O(log d).
                let back_ang = (pts[u][1] - pts[v][1]).atan2(pts[u][0] - pts[v][0]);
                let idx = list.partition_point(|&(ang, _)| ang < back_ang);
                let len = list.len();
                let mut chosen = None;
                for step in 1..=len {
                    let cand_pos = (idx + len - step) % len;
                    let (_, cand) = list[cand_pos];
                    if !used[cand] {
                        chosen = Some(cand);
                        break;
                    }
                }
                chosen
            };
            match next_e {
                Some(e) => cur_e = e,
                None => break,
            }
        }
    }
    loops
}

#[inline]
fn signed_area_2d(r: &[[f64; 2]]) -> f64 {
    let Some(&o) = r.first() else { return 0.0 };
    let mut s = 0.0;
    for i in 1..r.len().saturating_sub(1) {
        let ax = r[i][0] - o[0];
        let ay = r[i][1] - o[1];
        let bx = r[i + 1][0] - o[0];
        let by = r[i + 1][1] - o[1];
        s += ax * by - ay * bx;
    }
    0.5 * s
}

/// Single-pass $O(N)$ collinear vertex simplification for a closed ring.
pub fn simplify_ring(pts: Vec<[f64; 2]>, eps: f64) -> Vec<[f64; 2]> {
    if pts.len() < 3 {
        return pts;
    }
    let is_collinear = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| -> bool {
        let (acx, acy) = (c[0] - a[0], c[1] - a[1]);
        let lac = acx.hypot(acy);
        if !(lac > 0.0) {
            return true;
        }
        let cross = acx * (b[1] - a[1]) - acy * (b[0] - a[0]);
        let dot = (b[0] - a[0]) * (c[0] - b[0]) + (b[1] - a[1]) * (c[1] - b[1]);
        (cross / lac).abs() <= eps && dot > 0.0
    };
    let mut st: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for p in pts {
        while st.len() >= 2 && is_collinear(st[st.len() - 2], st[st.len() - 1], p) {
            st.pop();
        }
        st.push(p);
    }
    // Trim wrap-around collinear vertices cleanly at the seam.
    let mut start = 0usize;
    loop {
        let len = st.len() - start;
        if len < 3 {
            break;
        }
        if is_collinear(st[st.len() - 1], st[start], st[start + 1]) {
            start += 1;
        } else if is_collinear(st[st.len() - 2], st[st.len() - 1], st[start]) {
            st.pop();
        } else {
            break;
        }
    }
    if start > 0 {
        st.drain(..start);
    }
    st
}

/// Nests simple CCW outer loops and CW hole loops in $O((E + H) \log E)$ via sweep line,
/// returning `(outer, holes, net_area)` for every outer region.
pub fn nest_loops(pts: &[[f64; 2]], loops: Vec<Vec<usize>>, eps: f64) -> Vec<(Vec<[f64; 2]>, Vec<Vec<[f64; 2]>>, f64)> {
    let mut outers: Vec<(f64, Vec<[f64; 2]>)> = Vec::new();
    let mut holes: Vec<(f64, Vec<[f64; 2]>)> = Vec::new();
    for l in loops {
        let r = simplify_ring(l.iter().map(|&i| pts[i]).collect(), eps);
        if r.len() < 3 {
            continue;
        }
        let a = signed_area_2d(&r);
        let perim: f64 = (0..r.len())
            .map(|i| (r[(i + 1) % r.len()][0] - r[i][0]).hypot(r[(i + 1) % r.len()][1] - r[i][1]))
            .sum();
        let area_eps = 0.5 * eps * perim;
        if a > area_eps {
            outers.push((a, r));
        } else if a < -area_eps {
            holes.push((a, r));
        }
    }
    outers.sort_by(|a, b| a.0.total_cmp(&b.0));
    if outers.is_empty() {
        return Vec::new();
    }
    if holes.is_empty() || outers.len() == 1 {
        let mut regions: Vec<(Vec<[f64; 2]>, Vec<Vec<[f64; 2]>>, f64)> =
            outers.into_iter().map(|(a, r)| (r, Vec::new(), a)).collect();
        if regions.len() == 1 {
            for (ha, h) in holes {
                regions[0].1.push(h);
                regions[0].2 += ha;
            }
        }
        return regions;
    }

    // Multiple outer rings + holes: sweep all non-vertical outer edges + one query point per
    // hole ring in O((E + H) log E) to build the exact containment forest. Each outer ring's
    // parent is determined right when its leftmost bottom edge is inserted (no earlier edge of
    // that outer ring can exist at or left of its min-(x, y) vertex).
    struct OEdge {
        a: [f64; 2],
        b: [f64; 2],
        outer_idx: usize,
        is_bottom: bool, // true if canonical a->b has outer_idx immediately above it
        is_outer_anchor: bool,
    }
    let mut oedges: Vec<OEdge> = Vec::new();
    let mut hole_queries: Vec<([f64; 2], usize)> = Vec::with_capacity(holes.len());
    for (oi, (_, r)) in outers.iter().enumerate() {
        let n = r.len();
        let mut anchor_idx: Option<usize> = None;
        let mut anchor_key: Option<([f64; 2], f64)> = None;
        for i in 0..n {
            let (p0, p1) = (r[i], r[(i + 1) % n]);
            let ord = cmp_f64_pt(p0, p1);
            if ord == Ordering::Equal || p0[0] == p1[0] {
                continue;
            }
            let (a, b, is_bottom) = if ord == Ordering::Less { (p0, p1, true) } else { (p1, p0, false) };
            let idx = oedges.len();
            oedges.push(OEdge { a, b, outer_idx: oi, is_bottom, is_outer_anchor: false });
            if is_bottom {
                let slope = (b[1] - a[1]) / (b[0] - a[0]);
                let better = match anchor_key {
                    None => true,
                    Some((ka, ks)) => match cmp_f64_pt(a, ka) {
                        Ordering::Less => true,
                        Ordering::Equal => slope < ks,
                        Ordering::Greater => false,
                    },
                };
                if better {
                    anchor_key = Some((a, slope));
                    anchor_idx = Some(idx);
                }
            }
        }
        if let Some(ai) = anchor_idx {
            oedges[ai].is_outer_anchor = true;
        }
    }
    for (hi, (_, h)) in holes.iter().enumerate() {
        let n = h.len();
        let mut qpt = None;
        for i in 0..n {
            let (p0, p1) = (h[i], h[(i + 1) % n]);
            if p0[0] != p1[0] {
                let m = [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])];
                qpt = Some(m);
                if p1[0] < p0[0] {
                    break;
                }
            }
        }
        if let Some(mp) = qpt {
            hole_queries.push((mp, hi));
        }
    }

    // Event list sorted by X, with removals before hole queries before insertions.
    // Insertions at the same X are ordered by ascending Y then ascending slope so enclosing
    // outer bottom edges are always inserted (and their parents resolved) before inner ones.
    enum Ev {
        End(u32),
        HoleQuery(usize),
        Insert(u32),
    }
    let mut events: Vec<(f64, u8, f64, f64, Ev)> = Vec::with_capacity(oedges.len() * 2 + hole_queries.len());
    for (i, e) in oedges.iter().enumerate() {
        let slope = (e.b[1] - e.a[1]) / (e.b[0] - e.a[0]);
        events.push((e.a[0], 2, e.a[1], slope, Ev::Insert(i as u32)));
        events.push((e.b[0], 0, e.b[1], -slope, Ev::End(i as u32)));
    }
    for (qi, &(pt, _)) in hole_queries.iter().enumerate() {
        events.push((pt[0], 1, pt[1], 0.0, Ev::HoleQuery(qi)));
    }
    events.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.total_cmp(&b.2))
            .then_with(|| a.3.total_cmp(&b.3))
    });

    let mut parent_outer: Vec<Option<usize>> = vec![None; outers.len()];
    let mut hole_owner: Vec<Option<usize>> = vec![None; holes.len()];
    let mut tree: SumTreap<1> = SumTreap::new(oedges.len());

    let cmp_edge_pt = |ei: u32, p: [f64; 2]| -> Ordering {
        let e = &oedges[ei as usize];
        let o = orient2d(Point2::new(e.a[0], e.a[1]), Point2::new(e.b[0], e.b[1]), Point2::new(p[0], p[1]));
        if o > 0.0 {
            Ordering::Less
        } else if o < 0.0 {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    };

    for (_, _, _, _, ev) in events {
        match ev {
            Ev::End(ei) => {
                let e = &oedges[ei as usize];
                tree.root = tree.remove_eq(tree.root, ei, &|other| {
                    let eo = &oedges[other as usize];
                    cmp_edge_pt(other, e.b)
                        .then_with(|| cmp_slope_seg(e.a, e.b, eo.a, eo.b))
                        .then_with(|| other.cmp(&ei))
                });
            }
            Ev::Insert(ei) => {
                let e = &oedges[ei as usize];
                if e.is_outer_anchor {
                    let owner = tree
                        .predecessor(&|other| {
                            let eo = &oedges[other as usize];
                            cmp_edge_pt(other, e.a)
                                .then_with(|| cmp_slope_seg(eo.a, eo.b, e.a, e.b))
                                .then_with(|| other.cmp(&ei))
                        })
                        .and_then(|pred| {
                            let pe = &oedges[pred as usize];
                            if pe.is_bottom { Some(pe.outer_idx) } else { parent_outer[pe.outer_idx] }
                        });
                    parent_outer[e.outer_idx] = owner;
                }
                tree.insert(ei, [0], &|other| {
                    let eo = &oedges[other as usize];
                    cmp_edge_pt(other, e.a)
                        .then_with(|| cmp_slope_seg(eo.a, eo.b, e.a, e.b))
                        .then_with(|| other.cmp(&ei))
                });
            }
            Ev::HoleQuery(qi) => {
                let (pt, hi) = hole_queries[qi];
                let owner = tree
                    .predecessor(&|other| cmp_edge_pt(other, pt))
                    .and_then(|pred| {
                        let pe = &oedges[pred as usize];
                        if pe.is_bottom { Some(pe.outer_idx) } else { parent_outer[pe.outer_idx] }
                    });
                hole_owner[hi] = owner;
            }
        }
    }

    let mut regions: Vec<(Vec<[f64; 2]>, Vec<Vec<[f64; 2]>>, f64)> =
        outers.into_iter().map(|(a, r)| (r, Vec::new(), a)).collect();
    for ((ha, h), owner) in holes.into_iter().zip(hole_owner) {
        if let Some(k) = owner {
            regions[k].1.push(h);
            regions[k].2 += ha;
        }
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_vertical_collinear_and_t_junctions() {
        // Two overlapping CCW squares: [0,2]x[0,2] (ch 0) and [1,3]x[0,2] (ch 1).
        let sq = |x0: f64, y0: f64, x1: f64, y1: f64, ch: usize| -> Vec<Seg2In<2>> {
            let mut dw = [0i64; 2];
            dw[ch] = 1;
            vec![
                Seg2In { a: [x0, y0], b: [x1, y0], dw },
                Seg2In { a: [x1, y0], b: [x1, y1], dw },
                Seg2In { a: [x1, y1], b: [x0, y1], dw },
                Seg2In { a: [x0, y1], b: [x0, y0], dw },
            ]
        };
        let mut segs = sq(0.0, 0.0, 2.0, 2.0, 0);
        segs.extend(sq(1.0, 0.0, 3.0, 2.0, 1));
        let (pts, edges) = arrange_and_classify(&segs);
        let diff_edges: Vec<(usize, usize)> = edges
            .iter()
            .filter_map(|e| {
                let l = e.w_left[0] >= 1 && e.w_left[1] <= 0;
                let r = e.w_right[0] >= 1 && e.w_right[1] <= 0;
                if l && !r {
                    Some((e.u, e.v))
                } else if !l && r {
                    Some((e.v, e.u))
                } else {
                    None
                }
            })
            .collect();
        let loops = walk_loops(&pts, &diff_edges);
        let regs = nest_loops(&pts, loops, 1e-9);
        assert_eq!(regs.len(), 1);
        assert!((regs[0].2 - 2.0).abs() < 1e-12, "area {}", regs[0].2);
    }

    #[test]
    fn diagonal_star_crossing_preserves_exact_area() {
        // Two overlapping rotated squares centred at (0,0) with half-side 1.
        let rsq = |ang: f64, ch: usize| -> Vec<Seg2In<2>> {
            let mut dw = [0i64; 2];
            dw[ch] = 1;
            let cs: Vec<[f64; 2]> = (0..4)
                .map(|k| {
                    let a = ang + (k as f64) * std::f64::consts::FRAC_PI_2;
                    [a.cos(), a.sin()]
                })
                .collect();
            (0..4).map(|k| Seg2In { a: cs[k], b: cs[(k + 1) % 4], dw }).collect()
        };
        let mut segs = rsq(0.0, 0);
        segs.extend(rsq(std::f64::consts::FRAC_PI_4, 1));
        let (pts, edges) = arrange_and_classify(&segs);
        // Intersection of two unit-radius squares rotated 45 deg is a regular octagon of apothem 1/sqrt(2):
        // area = 8 * (sqrt(2) - 1) * (1/sqrt(2))^2 = 4 * (sqrt(2) - 1).
        let int_edges: Vec<(usize, usize)> = edges
            .iter()
            .filter_map(|e| {
                let l = e.w_left[0] >= 1 && e.w_left[1] >= 1;
                let r = e.w_right[0] >= 1 && e.w_right[1] >= 1;
                if l && !r { Some((e.u, e.v)) } else if !l && r { Some((e.v, e.u)) } else { None }
            })
            .collect();
        let loops = walk_loops(&pts, &int_edges);
        let regs = nest_loops(&pts, loops, 1e-11);
        let area: f64 = regs.iter().map(|r| r.2).sum();
        let want = 4.0 * (2.0f64.sqrt() - 1.0);
        assert!((area - want).abs() < 1e-11, "got {area} want {want}");
    }
}
