//! Flat depth-first SAH bounding volume hierarchy over instance AABBs for fast frustum culling.

use bim_spatial::Aabb;

const BINS: usize = 16;
const MAX_LEAF: usize = 4;
const MAX_DEGENERATE_LEAF: usize = 8;
const TRAVERSAL_COST: f64 = 1.0;

#[derive(Clone, Copy, Debug)]
struct Item {
    bounds: Aabb,
    id: u32,
}

impl Item {
    #[inline(always)]
    fn c2(&self, axis: usize) -> f64 {
        self.bounds.min[axis] + self.bounds.max[axis]
    }
}

#[derive(Clone, Copy, Debug)]
struct BvhNode {
    bounds: Aabb,
    /// Parent node index, or `u32::MAX` for the root.
    parent: u32,
    /// Leaf: first index in `items`; inner: index of right child (left child is `node_idx + 1`).
    offset: u32,
    /// Leaf: number of items (`> 0`); inner: `0`.
    count: u32,
}

#[derive(Clone, Copy)]
struct Bin {
    bounds: Aabb,
    count: usize,
}

impl Bin {
    const EMPTY: Bin = Bin { bounds: Aabb::EMPTY, count: 0 };
}

#[inline]
fn bin_of(c: f64, lo: f64, scale: f64, nb: usize) -> usize {
    let b = ((c - lo) * scale) as usize;
    b.min(nb - 1)
}

/// Six inward-facing half-space planes `[a, b, c, d]` where `a*x + b*y + c*z + d >= 0` is inside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frustum {
    planes: [[f64; 4]; 6],
}

impl Frustum {
    /// Creates a frustum from six planes with `a*x + b*y + c*z + d >= 0` defining the interior.
    pub fn new(planes: [[f64; 4]; 6]) -> Self {
        Self { planes }
    }

    /// Returns the six defining planes.
    pub fn planes(&self) -> &[[f64; 4]; 6] {
        &self.planes
    }

    /// Tests an AABB against the active planes indicated by `mask`.
    /// Returns `(intersects_or_inside, child_mask)` where bits cleared in `child_mask` are planes
    /// for which the entire box lies inside (so descendants need not re-test those planes).
    #[inline]
    fn test_aabb(&self, b: &Aabb, mask: u8) -> (bool, u8) {
        let mut out_mask = mask;
        let mut bit = 1u8;
        for pl in &self.planes {
            if (mask & bit) != 0 {
                let (px, nx) = if pl[0] >= 0.0 {
                    (b.max[0], b.min[0])
                } else {
                    (b.min[0], b.max[0])
                };
                let (py, ny) = if pl[1] >= 0.0 {
                    (b.max[1], b.min[1])
                } else {
                    (b.min[1], b.max[1])
                };
                let (pz, nz) = if pl[2] >= 0.0 {
                    (b.max[2], b.min[2])
                } else {
                    (b.min[2], b.max[2])
                };
                let pmax = pl[0] * px + pl[1] * py + pl[2] * pz + pl[3];
                if pmax < 0.0 {
                    return (false, 0);
                }
                let nmin = pl[0] * nx + pl[1] * ny + pl[2] * nz + pl[3];
                if nmin >= 0.0 {
                    out_mask &= !bit;
                }
            }
            bit <<= 1;
        }
        (true, out_mask)
    }
}

/// SAH BVH over per-instance world AABBs with `O(log N)` ancestor refit and frustum culling.
#[derive(Clone, Debug, Default)]
pub(crate) struct InstanceBvh {
    nodes: Vec<BvhNode>,
    items: Vec<Item>,
    /// Indexed by instance index; `u32::MAX` when excluded (empty box).
    inst_to_leaf: Vec<u32>,
    /// Indexed by instance index; `u32::MAX` when excluded (empty box).
    inst_to_pos: Vec<u32>,
    refits_since_rebuild: usize,
    needs_rebuild: bool,
}

impl InstanceBvh {
    /// Rebuilds the BVH from the slice of per-instance world AABBs (empty boxes are skipped).
    pub(crate) fn rebuild(&mut self, all_bounds: &[Aabb]) {
        let total = all_bounds.len();
        self.nodes.clear();
        self.items.clear();
        self.inst_to_leaf.clear();
        self.inst_to_leaf.resize(total, u32::MAX);
        self.inst_to_pos.clear();
        self.inst_to_pos.resize(total, u32::MAX);
        self.refits_since_rebuild = 0;
        self.needs_rebuild = false;

        let mut items: Vec<Item> = all_bounds
            .iter()
            .enumerate()
            .filter(|(_, b)| !b.is_empty())
            .map(|(id, &bounds)| Item { bounds, id: id as u32 })
            .collect();

        let n = items.len();
        if n == 0 {
            return;
        }
        assert!(n < u32::MAX as usize, "too many instances for BVH");

        self.nodes.reserve(2 * n / MAX_LEAF.max(2) + 2);
        // Stack: (start, end, parent_node, is_right_child)
        let mut work: Vec<(usize, usize, u32, bool)> = vec![(0, n, u32::MAX, false)];
        let mut bins = [[Bin::EMPTY; BINS]; 3];
        let mut right_area = [0.0f64; BINS];
        let mut right_count = [0usize; BINS];

        while let Some((s, e, parent, is_right)) = work.pop() {
            let me = self.nodes.len();
            if is_right {
                self.nodes[parent as usize].offset = me as u32;
            }
            let mut bounds = Aabb::EMPTY;
            let mut cb = Aabb::EMPTY;
            for it in &items[s..e] {
                bounds = bounds.union(&it.bounds);
                cb.add_point([it.c2(0), it.c2(1), it.c2(2)]);
            }
            let count = e - s;
            let leaf = BvhNode {
                bounds,
                parent,
                offset: s as u32,
                count: count as u32,
            };
            if count <= 1 {
                self.nodes.push(leaf);
                for (k, it) in items[s..e].iter().enumerate() {
                    self.inst_to_leaf[it.id as usize] = me as u32;
                    self.inst_to_pos[it.id as usize] = (s + k) as u32;
                }
                continue;
            }

            let nb = if count <= 2 * BINS { BINS / 2 } else { BINS };
            let mut scale = [0.0f64; 3];
            for axis in 0..3 {
                let ext = cb.max[axis] - cb.min[axis];
                scale[axis] = if ext > 0.0 { nb as f64 / ext } else { 0.0 };
            }
            for axis_bins in bins.iter_mut() {
                axis_bins[..nb].fill(Bin::EMPTY);
            }
            for it in &items[s..e] {
                for axis in 0..3 {
                    let b = bin_of(it.c2(axis), cb.min[axis], scale[axis], nb);
                    let bin = &mut bins[axis][b];
                    bin.count += 1;
                    bin.bounds = bin.bounds.union(&it.bounds);
                }
            }

            let mut best: Option<(f64, usize, usize)> = None;
            for axis in 0..3 {
                if scale[axis] == 0.0 {
                    continue;
                }
                let bs = &bins[axis];
                let mut acc = Aabb::EMPTY;
                let mut cnt = 0usize;
                for k in (1..nb).rev() {
                    acc = acc.union(&bs[k].bounds);
                    cnt += bs[k].count;
                    right_area[k] = acc.surface_area();
                    right_count[k] = cnt;
                }
                let mut acc = Aabb::EMPTY;
                let mut cnt = 0usize;
                for k in 1..nb {
                    acc = acc.union(&bs[k - 1].bounds);
                    cnt += bs[k - 1].count;
                    if cnt == 0 || right_count[k] == 0 {
                        continue;
                    }
                    let cost = acc.surface_area() * cnt as f64 + right_area[k] * right_count[k] as f64;
                    if best.map_or(true, |(c, _, _)| cost < c) {
                        best = Some((cost, axis, k));
                    }
                }
            }

            let mid = match best {
                Some((cost, axis, k)) => {
                    let area = bounds.surface_area();
                    let split_cost = TRAVERSAL_COST * area + cost;
                    let leaf_cost = count as f64 * area;
                    if count <= MAX_LEAF && leaf_cost <= split_cost {
                        self.nodes.push(leaf);
                        for (j, it) in items[s..e].iter().enumerate() {
                            self.inst_to_leaf[it.id as usize] = me as u32;
                            self.inst_to_pos[it.id as usize] = (s + j) as u32;
                        }
                        continue;
                    }
                    let (lo, sc) = (cb.min[axis], scale[axis]);
                    let slice = &mut items[s..e];
                    let mut l = 0;
                    let mut r = slice.len();
                    while l < r {
                        if bin_of(slice[l].c2(axis), lo, sc, nb) < k {
                            l += 1;
                        } else {
                            r -= 1;
                            slice.swap(l, r);
                        }
                    }
                    s + l
                }
                None => {
                    if count <= MAX_DEGENERATE_LEAF {
                        self.nodes.push(leaf);
                        for (j, it) in items[s..e].iter().enumerate() {
                            self.inst_to_leaf[it.id as usize] = me as u32;
                            self.inst_to_pos[it.id as usize] = (s + j) as u32;
                        }
                        continue;
                    }
                    s + count / 2
                }
            };

            debug_assert!(s < mid && mid < e);
            self.nodes.push(BvhNode {
                bounds,
                parent,
                offset: 0,
                count: 0,
            });
            work.push((mid, e, me as u32, true));
            work.push((s, mid, me as u32, false));
        }

        self.items = items;
    }

    /// Applies incremental bounds changes, refitting ancestors in `O(log N)` when possible and
    /// falling back to a full SAH rebuild when instances are added, empty-status changes, or too
    /// many refits have accumulated.
    pub(crate) fn sync(&mut self, all_bounds: &[Aabb], changed: &[usize]) {
        if changed.is_empty() && !self.needs_rebuild {
            return;
        }
        let threshold = all_bounds.len() / 8 + 64;
        if self.needs_rebuild
            || self.inst_to_leaf.len() != all_bounds.len()
            || self.refits_since_rebuild + changed.len() > threshold
        {
            self.rebuild(all_bounds);
            return;
        }

        for &inst in changed {
            let new_b = all_bounds[inst];
            let leaf_idx = self.inst_to_leaf[inst];
            if new_b.is_empty() != (leaf_idx == u32::MAX) {
                self.rebuild(all_bounds);
                return;
            }
            if leaf_idx == u32::MAX {
                continue;
            }
            let pos = self.inst_to_pos[inst] as usize;
            if self.items[pos].bounds == new_b {
                continue;
            }
            self.items[pos].bounds = new_b;
            let leaf = &self.nodes[leaf_idx as usize];
            let start = leaf.offset as usize;
            let end = start + leaf.count as usize;
            let mut lb = Aabb::EMPTY;
            for it in &self.items[start..end] {
                lb = lb.union(&it.bounds);
            }
            let parent = self.nodes[leaf_idx as usize].parent;
            if self.nodes[leaf_idx as usize].bounds == lb {
                continue;
            }
            self.nodes[leaf_idx as usize].bounds = lb;
            let mut cur = parent;
            while cur != u32::MAX {
                let ci = cur as usize;
                let left = self.nodes[ci + 1].bounds;
                let right = self.nodes[self.nodes[ci].offset as usize].bounds;
                let combined = left.union(&right);
                if self.nodes[ci].bounds == combined {
                    break;
                }
                self.nodes[ci].bounds = combined;
                cur = self.nodes[ci].parent;
            }
            self.refits_since_rebuild += 1;
        }
    }

    /// Returns sorted, deduplicated instance indices whose world AABB is not completely outside any
    /// frustum plane.
    pub(crate) fn cull(&self, frustum: &Frustum) -> Vec<u32> {
        let mut out = Vec::new();
        if self.nodes.is_empty() {
            return out;
        }
        let mut stack: Vec<(u32, u8)> = Vec::with_capacity(64);
        stack.push((0, 0b11_1111));
        while let Some((ni, mask)) = stack.pop() {
            let node = &self.nodes[ni as usize];
            let next_mask = if mask == 0 {
                0
            } else {
                let (vis, m) = frustum.test_aabb(&node.bounds, mask);
                if !vis {
                    continue;
                }
                m
            };
            if node.count > 0 {
                let start = node.offset as usize;
                let end = start + node.count as usize;
                if next_mask == 0 {
                    for it in &self.items[start..end] {
                        out.push(it.id);
                    }
                } else {
                    for it in &self.items[start..end] {
                        if frustum.test_aabb(&it.bounds, next_mask).0 {
                            out.push(it.id);
                        }
                    }
                }
            } else {
                stack.push((node.offset, next_mask));
                stack.push((ni + 1, next_mask));
            }
        }
        out.sort_unstable();
        out
    }

    /// Root world bounding box of all non-empty instances, or `None` if empty.
    pub(crate) fn bounds(&self) -> Option<Aabb> {
        self.nodes.first().map(|n| n.bounds)
    }

    /// Invokes `visit(id)` for every instance whose AABB is not completely outside any plane in
    /// `planes` (`a*x + b*y + c*z + d >= 0` inside; supports up to 16 planes).
    pub(crate) fn cull_planes_visit(&self, planes: &[[f64; 4]], mut visit: impl FnMut(u32)) {
        if self.nodes.is_empty() {
            return;
        }
        debug_assert!(planes.len() <= 16);
        let init_mask = if planes.len() >= 16 {
            u16::MAX
        } else {
            (1u16 << planes.len()) - 1
        };
        let mut stack: Vec<(u32, u16)> = Vec::with_capacity(64);
        stack.push((0, init_mask));
        while let Some((ni, mask)) = stack.pop() {
            let node = &self.nodes[ni as usize];
            let next_mask = if mask == 0 {
                0
            } else {
                let (vis, m) = test_aabb_planes(&node.bounds, planes, mask);
                if !vis {
                    continue;
                }
                m
            };
            if node.count > 0 {
                let start = node.offset as usize;
                let end = start + node.count as usize;
                if next_mask == 0 {
                    for it in &self.items[start..end] {
                        visit(it.id);
                    }
                } else {
                    for it in &self.items[start..end] {
                        if test_aabb_planes(&it.bounds, planes, next_mask).0 {
                            visit(it.id);
                        }
                    }
                }
            } else {
                stack.push((node.offset, next_mask));
                stack.push((ni + 1, next_mask));
            }
        }
    }
}

#[inline]
fn test_aabb_planes(b: &Aabb, planes: &[[f64; 4]], mask: u16) -> (bool, u16) {
    let mut out_mask = mask;
    let mut bit = 1u16;
    for pl in planes {
        if (mask & bit) != 0 {
            let (px, nx) = if pl[0] >= 0.0 {
                (b.max[0], b.min[0])
            } else {
                (b.min[0], b.max[0])
            };
            let (py, ny) = if pl[1] >= 0.0 {
                (b.max[1], b.min[1])
            } else {
                (b.min[1], b.max[1])
            };
            let (pz, nz) = if pl[2] >= 0.0 {
                (b.max[2], b.min[2])
            } else {
                (b.min[2], b.max[2])
            };
            let pmax = pl[0] * px + pl[1] * py + pl[2] * pz + pl[3];
            if pmax < 0.0 {
                return (false, 0);
            }
            let nmin = pl[0] * nx + pl[1] * ny + pl[2] * nz + pl[3];
            if nmin >= 0.0 {
                out_mask &= !bit;
            }
        }
        bit <<= 1;
    }
    (true, out_mask)
}
