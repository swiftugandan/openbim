//! Deterministic paper-mm annotation layout solver (`spec/cli.md`, T17.2).
//!
//! Resolves exact paper-millimetre bounding boxes for:
//! - `Space` room tags (name + net area), scored via a deterministic pole-of-inaccessibility /
//!   clearance grid inside each room polygon avoiding walls, columns, chimneys, furniture, stairs,
//!   voids, doors/windows, dimensions, grid lines/bubbles, and placed annotations — falling back to
//!   an exterior elbow leader callout when a room is too tight.
//! - `Opening` tag bubbles (`D01`/`W01`), nudged along/across their host wall away from walls,
//!   furniture, stairs, voids, swing arcs, dimensions, and already-placed annotations.
//! - `Dimension` values, staggered cleanly when adjacent narrow bays or grid bubbles overlap.
//! - `Stair` `UP`/`DN` labels, nudged along/across the stair flight away from foreign obstacles
//!   and already-placed annotations.

use std::f64::consts::{FRAC_PI_2, TAU};

use super::paper::{dim_marks, offset_dim_marks, offset_dim_points, text_advance_ratio, Frame, MARGIN, TEXT};
use super::{Drawing, Item, Layer, Shape, SymbolPrim, TextAnchor, ViewKind, ViewSpec, P2};

/// Axis-aligned bounding box in paper millimetres (y-up, arbitrary translation).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RectMm {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl RectMm {
    fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Self { x0: x0.min(x1), y0: y0.min(y1), x1: x0.max(x1), y1: y0.max(y1) }
    }

    fn centered(cx: f64, cy: f64, w: f64, h: f64) -> Self {
        Self::new(cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5)
    }

    fn pad(self, p: f64) -> Self {
        Self { x0: self.x0 - p, y0: self.y0 - p, x1: self.x1 + p, y1: self.y1 + p }
    }

    fn intersects(self, other: Self) -> bool {
        self.x0 < other.x1 && self.x1 > other.x0 && self.y0 < other.y1 && self.y1 > other.y0
    }

    fn center(self) -> P2 {
        [0.5 * (self.x0 + self.x1), 0.5 * (self.y0 + self.y1)]
    }

    fn corners(self) -> [P2; 4] {
        [[self.x0, self.y0], [self.x1, self.y0], [self.x1, self.y1], [self.x0, self.y1]]
    }

    fn dist_to_point(self, p: P2) -> f64 {
        let dx = if p[0] < self.x0 {
            self.x0 - p[0]
        } else if p[0] > self.x1 {
            p[0] - self.x1
        } else {
            0.0
        };
        let dy = if p[1] < self.y0 {
            self.y0 - p[1]
        } else if p[1] > self.y1 {
            p[1] - self.y1
        } else {
            0.0
        };
        dx.hypot(dy)
    }

    fn intersects_segment(self, a: P2, b: P2) -> bool {
        // Liang-Barsky clip test.
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let mut t0 = 0.0f64;
        let mut t1 = 1.0f64;
        let checks = [
            (-dx, a[0] - self.x0),
            (dx, self.x1 - a[0]),
            (-dy, a[1] - self.y0),
            (dy, self.y1 - a[1]),
        ];
        for (p, q) in checks {
            if p.abs() <= 1e-12 {
                if q < 0.0 {
                    return false;
                }
            } else {
                let r = q / p;
                if p < 0.0 {
                    if r > t1 {
                        return false;
                    }
                    t0 = t0.max(r);
                } else {
                    if r < t0 {
                        return false;
                    }
                    t1 = t1.min(r);
                }
            }
        }
        t0 <= t1
    }

    fn dist_to_segment(self, a: P2, b: P2) -> f64 {
        if self.intersects_segment(a, b) {
            return 0.0;
        }
        let mut best = self.dist_to_point(a).min(self.dist_to_point(b));
        let cs = self.corners();
        for c in cs {
            best = best.min(dist_pt_seg(c, a, b));
        }
        for i in 0..4 {
            let e0 = cs[i];
            let e1 = cs[(i + 1) % 4];
            best = best.min(dist_pt_seg(a, e0, e1)).min(dist_pt_seg(b, e0, e1));
        }
        best
    }
}

fn dist_pt_seg(p: P2, a: P2, b: P2) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 1e-12 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

fn point_in_poly(poly: &[P2], p: P2) -> bool {
    let n = poly.len();
    let mut inside = false;
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

fn rect_inside_poly(r: RectMm, poly: &[P2]) -> bool {
    let cs = r.corners();
    let mids = [
        [0.5 * (r.x0 + r.x1), r.y0],
        [0.5 * (r.x0 + r.x1), r.y1],
        [r.x0, 0.5 * (r.y0 + r.y1)],
        [r.x1, 0.5 * (r.y0 + r.y1)],
        r.center(),
    ];
    if !cs.iter().all(|&c| point_in_poly(poly, c)) || !mids.iter().all(|&m| point_in_poly(poly, m)) {
        return false;
    }
    let n = poly.len();
    for i in 0..n {
        if r.intersects_segment(poly[i], poly[(i + 1) % n]) {
            return false;
        }
    }
    true
}

fn text_bbox_mm(at_mm: P2, text: &str, height_mm: f64, anchor: TextAnchor, rot_rad: f64) -> RectMm {
    let w = text_advance_ratio(text).max(0.4) * height_mm;
    let h = height_mm;
    let dx0 = match anchor {
        TextAnchor::Left => 0.0,
        TextAnchor::Center => -w * 0.5,
        TextAnchor::Right => -w,
    };
    let dx1 = dx0 + w;
    let dy0 = -h * 0.5;
    let dy1 = h * 0.5;
    let (sa, ca) = rot_rad.sin_cos();
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for (lx, ly) in [(dx0, dy0), (dx1, dy0), (dx1, dy1), (dx0, dy1)] {
        let px = at_mm[0] + lx * ca - ly * sa;
        let py = at_mm[1] + lx * sa + ly * ca;
        x0 = x0.min(px);
        y0 = y0.min(py);
        x1 = x1.max(px);
        y1 = y1.max(py);
    }
    RectMm::new(x0, y0, x1, y1)
}

#[derive(Debug, Clone)]
pub(crate) struct SpaceHint {
    pub entity: String,
    pub name_idx: usize,
    pub area_idx: Option<usize>,
    pub anchor_model: P2,
    pub line_gap_m: f64,
    pub room_poly: Option<Vec<P2>>,
    pub label_text: String,
    pub area_text: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct OpeningTagHint {
    pub entity: String,
    pub item_idx: usize,
    pub wall_mid_model: P2,
    pub host_dir: P2,
    pub host_normal: P2,
    pub preferred_sign: f64,
    pub wall_half_t: f64,
    pub radius_mm: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct StairLabelHint {
    pub entity: String,
    pub item_idx: usize,
    pub anchor_model: P2,
    pub run_dir: P2,
    pub run_perp: P2,
    pub text: String,
    pub height_mm: f64,
    pub half_run: f64,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct LayoutHints {
    pub spaces: Vec<SpaceHint>,
    pub opening_tags: Vec<OpeningTagHint>,
    pub stair_labels: Vec<StairLabelHint>,
    pub building_bounds_model: Option<[P2; 2]>,
}

#[derive(Debug, Clone)]
struct SegObs {
    a: P2,
    b: P2,
    entity: String,
}

struct SceneObs {
    hard_segs: Vec<SegObs>,
    cut_polys: Vec<(String, Vec<Vec<P2>>)>,
    grid_segs: Vec<[P2; 2]>,
    dim_segs: Vec<[P2; 2]>,
    placed_boxes: Vec<(String, RectMm)>,
}

impl SceneObs {
    fn from_drawing(drawing: &Drawing, hints: &LayoutHints, scale: f64) -> Self {
        let to_mm = |p: P2| [p[0] * scale, p[1] * scale];
        let mut hard_segs: Vec<SegObs> = Vec::new();
        let mut cut_polys: Vec<(String, Vec<Vec<P2>>)> = Vec::new();
        let mut grid_segs: Vec<[P2; 2]> = Vec::new();
        let mut dim_segs: Vec<[P2; 2]> = Vec::new();
        let mut placed_boxes: Vec<(String, RectMm)> = Vec::new();

        let space_item_idxs: std::collections::BTreeSet<usize> = hints
            .spaces
            .iter()
            .flat_map(|s| std::iter::once(s.name_idx).chain(s.area_idx))
            .collect();
        let open_item_idxs: std::collections::BTreeSet<usize> =
            hints.opening_tags.iter().map(|o| o.item_idx).collect();
        let stair_item_idxs: std::collections::BTreeSet<usize> =
            hints.stair_labels.iter().map(|s| s.item_idx).collect();

        // Precompute a reference frame solely for dimension mark offsets.
        let frame = Frame::of(drawing);
        let down_to_mm = |q: P2| [q[0] - MARGIN + frame.lo()[0] * scale, frame.hi()[1] * scale - (q[1] - MARGIN)];

        for (idx, it) in drawing.items.iter().enumerate() {
            if space_item_idxs.contains(&idx) || open_item_idxs.contains(&idx) || stair_item_idxs.contains(&idx) {
                continue;
            }
            match (it.layer, &it.shape) {
                (Layer::Cut, Shape::Region(rings)) => {
                    let mm_rings: Vec<Vec<P2>> =
                        rings.iter().map(|r| r.iter().map(|&p| to_mm(p)).collect()).collect();
                    for r in &mm_rings {
                        for i in 0..r.len() {
                            hard_segs.push(SegObs {
                                a: r[i],
                                b: r[(i + 1) % r.len()],
                                entity: it.entity.clone(),
                            });
                        }
                    }
                    cut_polys.push((it.entity.clone(), mm_rings));
                }
                (Layer::Cut | Layer::Projection | Layer::Hidden, Shape::Lines(segs)) => {
                    for &[a, b] in segs {
                        hard_segs.push(SegObs {
                            a: to_mm(a),
                            b: to_mm(b),
                            entity: it.entity.clone(),
                        });
                    }
                }
                (Layer::Grid, Shape::Lines(segs)) => {
                    for &[a, b] in segs {
                        grid_segs.push([to_mm(a), to_mm(b)]);
                    }
                }
                (Layer::Grid, Shape::Circle { center, radius, .. }) => {
                    let c = to_mm(*center);
                    let r = radius.abs() * scale;
                    placed_boxes.push((it.entity.clone(), RectMm::centered(c[0], c[1], 2.0 * r, 2.0 * r)));
                }
                (Layer::Grid, Shape::Text { .. }) => {
                    // Already covered by its Grid bubble circle.
                }
                (Layer::Dimension, Shape::Dimension { a, b, .. }) => {
                    let marks = dim_marks(frame.down(*a), frame.down(*b));
                    for [p, q] in marks.segments {
                        dim_segs.push([down_to_mm(p), down_to_mm(q)]);
                    }
                }
                (Layer::Dimension, Shape::OffsetDimension { a, b, offset, .. }) => {
                    let (ao, bo) = offset_dim_points(*a, *b, *offset);
                    let marks = offset_dim_marks(frame.down(*a), frame.down(*b), frame.down(ao), frame.down(bo));
                    for [p, q] in marks.segments {
                        dim_segs.push([down_to_mm(p), down_to_mm(q)]);
                    }
                }
                (Layer::Symbol, Shape::Symbol { primitives, .. }) => {
                    for sp in primitives {
                        match sp {
                            SymbolPrim::Line([a, b]) => {
                                hard_segs.push(SegObs {
                                    a: to_mm(*a),
                                    b: to_mm(*b),
                                    entity: it.entity.clone(),
                                });
                            }
                            SymbolPrim::Arc { center, radius, start_angle, end_angle, .. } => {
                                let steps = 12usize;
                                for k in 0..steps {
                                    let t0 = start_angle + (end_angle - start_angle) * (k as f64 / steps as f64);
                                    let t1 = start_angle + (end_angle - start_angle) * ((k + 1) as f64 / steps as f64);
                                    hard_segs.push(SegObs {
                                        a: to_mm([center[0] + radius * t0.cos(), center[1] + radius * t0.sin()]),
                                        b: to_mm([center[0] + radius * t1.cos(), center[1] + radius * t1.sin()]),
                                        entity: it.entity.clone(),
                                    });
                                }
                            }
                            SymbolPrim::Circle { center, radius, .. } => {
                                let c = to_mm(*center);
                                let r = radius.abs() * scale;
                                hard_segs.push(SegObs {
                                    a: [c[0] - r, c[1]],
                                    b: [c[0] + r, c[1]],
                                    entity: it.entity.clone(),
                                });
                                hard_segs.push(SegObs {
                                    a: [c[0], c[1] - r],
                                    b: [c[0], c[1] + r],
                                    entity: it.entity.clone(),
                                });
                            }
                            SymbolPrim::Polygon { pts, .. } => {
                                for i in 0..pts.len() {
                                    hard_segs.push(SegObs {
                                        a: to_mm(pts[i]),
                                        b: to_mm(pts[(i + 1) % pts.len()]),
                                        entity: it.entity.clone(),
                                    });
                                }
                            }
                            SymbolPrim::Text { at, text, height_mm, anchor, rotation } => {
                                let bb = text_bbox_mm(to_mm(*at), text, *height_mm, *anchor, *rotation);
                                placed_boxes.push((it.entity.clone(), bb));
                            }
                        }
                    }
                }
                (Layer::Annotation, Shape::Symbol { symbol_type, primitives, .. }) => {
                    for sp in primitives {
                        match sp {
                            SymbolPrim::Circle { center, radius, .. } => {
                                let c = to_mm(*center);
                                let r = radius.abs() * scale;
                                placed_boxes.push((it.entity.clone(), RectMm::centered(c[0], c[1], 2.0 * r, 2.0 * r)));
                            }
                            SymbolPrim::Text { at, text, height_mm, anchor, rotation } => {
                                let bb = text_bbox_mm(to_mm(*at), text, *height_mm, *anchor, *rotation);
                                placed_boxes.push((it.entity.clone(), bb));
                            }
                            SymbolPrim::Line([a, b]) if symbol_type != "level_datum" && symbol_type != "detail_marker" => {
                                hard_segs.push(SegObs {
                                    a: to_mm(*a),
                                    b: to_mm(*b),
                                    entity: it.entity.clone(),
                                });
                            }
                            SymbolPrim::Line([a, b]) if symbol_type == "level_datum" => {
                                dim_segs.push([to_mm(*a), to_mm(*b)]);
                            }
                            _ => {}
                        }
                    }
                }
                (Layer::Annotation, Shape::Text { at, text, height_mm, anchor, rotation }) => {
                    let bb = text_bbox_mm(to_mm(*at), text, *height_mm, *anchor, *rotation);
                    placed_boxes.push((it.entity.clone(), bb));
                }
                _ => {}
            }
        }

        // Also register legacy symbol line segments if any.
        for (ent, segs) in &drawing.symbols {
            for &[a, b] in segs {
                hard_segs.push(SegObs {
                    a: to_mm(a),
                    b: to_mm(b),
                    entity: ent.clone(),
                });
            }
        }

        Self { hard_segs, cut_polys, grid_segs, dim_segs, placed_boxes }
    }

    fn hits_hard(&self, r: RectMm, ignore_entity: Option<&str>, include_dims: bool) -> bool {
        for (ent, b) in &self.placed_boxes {
            if ignore_entity.is_some_and(|ig| ig == ent.as_str()) && !ent.is_empty() {
                continue;
            }
            if r.intersects(*b) {
                return true;
            }
        }
        for (ent, rings) in &self.cut_polys {
            if ignore_entity.is_some_and(|ig| ig == ent.as_str()) {
                continue;
            }
            let c = r.center();
            if super::inside(rings, c) {
                return true;
            }
            for corner in r.corners() {
                if super::inside(rings, corner) {
                    return true;
                }
            }
        }
        for seg in &self.hard_segs {
            if ignore_entity.is_some_and(|ig| ig == seg.entity.as_str()) {
                continue;
            }
            if r.intersects_segment(seg.a, seg.b) {
                return true;
            }
        }
        if include_dims {
            for &[a, b] in &self.dim_segs {
                if r.intersects_segment(a, b) {
                    return true;
                }
            }
        }
        false
    }

    fn min_clearance(&self, r: RectMm, ignore_entity: Option<&str>, include_dims: bool) -> f64 {
        let mut best = 50.0f64;
        for (ent, b) in &self.placed_boxes {
            if ignore_entity.is_some_and(|ig| ig == ent.as_str()) && !ent.is_empty() {
                continue;
            }
            if r.intersects(*b) {
                return 0.0;
            }
            let dx = (r.x0 - b.x1).max(b.x0 - r.x1).max(0.0);
            let dy = (r.y0 - b.y1).max(b.y0 - r.y1).max(0.0);
            best = best.min(dx.hypot(dy));
        }
        for seg in &self.hard_segs {
            if ignore_entity.is_some_and(|ig| ig == seg.entity.as_str()) {
                continue;
            }
            let d = r.dist_to_segment(seg.a, seg.b);
            best = best.min(d);
            if best <= 0.0 {
                return 0.0;
            }
        }
        if include_dims {
            for &[a, b] in &self.dim_segs {
                best = best.min(r.dist_to_segment(a, b));
                if best <= 0.0 {
                    return 0.0;
                }
            }
        }
        best
    }

    fn grid_crossings(&self, r: RectMm) -> usize {
        self.grid_segs.iter().filter(|&&[a, b]| r.intersects_segment(a, b)).count()
    }
}

/// Runs the deterministic annotation layout solver over `drawing` in place.
pub(crate) fn solve(drawing: &mut Drawing, view: &ViewSpec, hints: &LayoutHints) {
    let scale = drawing.scale.max(1e-6);
    let to_mm = |p: P2| [p[0] * scale, p[1] * scale];
    let from_mm = |p: P2| [p[0] / scale, p[1] / scale];

    let mut obs = SceneObs::from_drawing(drawing, hints, scale);
    let mut new_items: Vec<Item> = Vec::new();

    // ------------------------------------------------------------------ 1. Dimension values
    let frame = Frame::of(drawing);
    let down_to_mm = |q: P2| [q[0] - MARGIN + frame.lo()[0] * scale, frame.hi()[1] * scale - (q[1] - MARGIN)];

    for (idx, it) in drawing.items.iter().enumerate() {
        if it.layer != Layer::Dimension {
            continue;
        }
        let (marks, text) = match &it.shape {
            Shape::Dimension { a, b, text } => (dim_marks(frame.down(*a), frame.down(*b)), text.as_str()),
            Shape::OffsetDimension { a, b, offset, text } => {
                let (ao, bo) = offset_dim_points(*a, *b, *offset);
                (offset_dim_marks(frame.down(*a), frame.down(*b), frame.down(ao), frame.down(bo)), text.as_str())
            }
            _ => continue,
        };
        let ideal_mm = down_to_mm(marks.text_at);
        let rot = marks.text_rotation;
        let (ax, ay) = (rot.cos(), rot.sin()); // along text baseline
        let (nx, ny) = (-rot.sin(), rot.cos()); // outward normal ("above" text line)
        let ideal_box = text_bbox_mm(ideal_mm, text, TEXT, TextAnchor::Center, rot).pad(0.25);
        let bw = ideal_box.x1 - ideal_box.x0;
        let bh = ideal_box.y1 - ideal_box.y0;
        let span = if rot.abs() > 0.7 { bh } else { bw };

        // Check dimension texts against already-placed boxes and other dimension lines.
        let collides = |r: RectMm| {
            obs.placed_boxes.iter().any(|(_, b)| r.intersects(*b))
                || obs.dim_segs.iter().any(|&[a, b]| r.intersects_segment(a, b))
        };

        let chosen = if !obs.placed_boxes.iter().any(|(_, b)| ideal_box.intersects(*b)) {
            ideal_mm
        } else {
            let mut found = None;
            let perp_steps = [0.0, -4.6, 2.8, -7.4];
            let along_steps = [0.0, 0.7 * span, -0.7 * span, 1.3 * span, -1.3 * span, 2.0 * span, -2.0 * span];
            'search: for &dp in &perp_steps {
                for &da in &along_steps {
                    if dp == 0.0 && da == 0.0 {
                        continue;
                    }
                    let c = [ideal_mm[0] + ax * da + nx * dp, ideal_mm[1] + ay * da + ny * dp];
                    let cand = text_bbox_mm(c, text, TEXT, TextAnchor::Center, rot).pad(0.25);
                    if !collides(cand) {
                        found = Some(c);
                        break 'search;
                    }
                }
            }
            let final_c = found.unwrap_or([ideal_mm[0] - nx * 4.6, ideal_mm[1] - ny * 4.6]);
            drawing.dim_label_overrides.insert(idx, (from_mm(final_c), rot));
            final_c
        };
        let final_box = text_bbox_mm(chosen, text, TEXT, TextAnchor::Center, rot).pad(0.2);
        obs.placed_boxes.push((String::new(), final_box));
    }

    if !matches!(view.kind, ViewKind::Plan { .. }) {
        return;
    }

    // ------------------------------------------------------------------ 2. Stair UP/DN labels
    for st in &hints.stair_labels {
        let base_mm = to_mm(st.anchor_model);
        let half_run_mm = (st.half_run * scale).max(2.0);
        let base_bb = text_bbox_mm(base_mm, &st.text, st.height_mm, TextAnchor::Center, 0.0).pad(0.3);
        let chosen = if !obs.hits_hard(base_bb, Some(&st.entity), true) {
            base_mm
        } else {
            let mut best: Option<(f64, P2)> = None;
            for da in [0.0f64, 2.0, -2.0, 4.0, -4.0, 6.0, -6.0, 9.0, -9.0] {
                if da.abs() > half_run_mm + 4.0 {
                    continue;
                }
                for dp in [0.0f64, 2.0, -2.0, 4.0, -4.0, 6.5, -6.5] {
                    let c = [
                        base_mm[0] + st.run_dir[0] * da + st.run_perp[0] * dp,
                        base_mm[1] + st.run_dir[1] * da + st.run_perp[1] * dp,
                    ];
                    let r = text_bbox_mm(c, &st.text, st.height_mm, TextAnchor::Center, 0.0).pad(0.3);
                    if !obs.hits_hard(r, Some(&st.entity), true) {
                        let cost = da.hypot(dp) + 3.0 * obs.grid_crossings(r) as f64;
                        if best.is_none_or(|(bc, _)| cost < bc) {
                            best = Some((cost, c));
                        }
                    }
                }
            }
            best.map(|(_, c)| c).unwrap_or(base_mm)
        };
        if let Some(Item { shape: Shape::Text { at, .. }, .. }) = drawing.items.get_mut(st.item_idx) {
            *at = from_mm(chosen);
        }
        let final_bb = text_bbox_mm(chosen, &st.text, st.height_mm, TextAnchor::Center, 0.0).pad(0.25);
        obs.placed_boxes.push((st.entity.clone(), final_bb));
    }

    // ------------------------------------------------------------------ 3. Space room tags (compact / pole-of-inaccessibility / bounded leader fallback)
    let bldg_mm = hints.building_bounds_model.map(|[lo, hi]| RectMm::new(lo[0] * scale, lo[1] * scale, hi[0] * scale, hi[1] * scale));
    let outer_dim_mm: Option<RectMm> = {
        let mut x0 = f64::INFINITY;
        let mut y0 = f64::INFINITY;
        let mut x1 = f64::NEG_INFINITY;
        let mut y1 = f64::NEG_INFINITY;
        if let Some(bb) = bldg_mm {
            x0 = x0.min(bb.x0);
            y0 = y0.min(bb.y0);
            x1 = x1.max(bb.x1);
            y1 = y1.max(bb.y1);
        }
        for &[a, b] in &obs.dim_segs {
            for p in [a, b] {
                x0 = x0.min(p[0]);
                y0 = y0.min(p[1]);
                x1 = x1.max(p[0]);
                y1 = y1.max(p[1]);
            }
        }
        (x0.is_finite() && x1.is_finite()).then_some(RectMm::new(x0, y0, x1, y1))
    };
    let within_rect = |r: RectMm, bound: RectMm| -> bool {
        r.x0 >= bound.x0 - 0.1 && r.x1 <= bound.x1 + 0.1 && r.y0 >= bound.y0 - 0.1 && r.y1 <= bound.y1 + 0.1
    };

    for sp in &hints.spaces {
        let authored_mm = to_mm(sp.anchor_model);
        let poly_mm: Option<Vec<P2>> = sp.room_poly.as_ref().map(|p| p.iter().map(|&q| to_mm(q)).collect());

        // Try standard size first, then compact sizes so small rooms keep tags cleanly inside.
        let tiers: &[(f64, f64, f64, f64)] = &[
            (2.8, 2.2, (sp.line_gap_m * scale).max(2.6), 0.4),
            (2.1, 1.7, 2.2, 0.25),
            (1.65, 1.35, 1.75, 0.15),
        ];

        let mut chosen_in: Option<(P2, f64, f64, f64, f64, f64, f64)> = None;
        for &(name_h, area_h, gap_mm, pad_mm) in tiers {
            let w_name = text_advance_ratio(&sp.label_text).max(0.5) * name_h;
            let w_area = sp.area_text.as_deref().map(|t| text_advance_ratio(t) * area_h).unwrap_or(0.0);
            let box_w = w_name.max(w_area) + 0.8;
            let (box_h, top_dy, bot_dy) = if sp.area_text.is_some() {
                (gap_mm + 0.5 * name_h + 0.5 * area_h + 0.5, 0.5 * gap_mm, -0.5 * gap_mm)
            } else {
                (name_h + 0.6, 0.0, 0.0)
            };
            let box_at = |cx: f64, cy: f64| RectMm::centered(cx, cy, box_w, box_h);

            if let Some(poly) = poly_mm.as_deref().filter(|p| p.len() >= 3) {
                let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
                for &p in poly {
                    x0 = x0.min(p[0]);
                    y0 = y0.min(p[1]);
                    x1 = x1.max(p[0]);
                    y1 = y1.max(p[1]);
                }
                let room_w = x1 - x0;
                let room_h = y1 - y0;
                if room_w < box_w + pad_mm || room_h < box_h + pad_mm {
                    continue;
                }
                let mut candidates: Vec<P2> = vec![authored_mm, [0.5 * (x0 + x1), 0.5 * (y0 + y1)]];
                let nx = 14usize;
                let ny = 14usize;
                for ix in 1..nx {
                    let fx = ix as f64 / nx as f64;
                    let cx = x0 + fx * room_w;
                    for iy in 1..ny {
                        let fy = iy as f64 / ny as f64;
                        let cy = y0 + fy * room_h;
                        candidates.push([cx, cy]);
                    }
                }
                let mut best_score = f64::NEG_INFINITY;
                let mut best_pt: Option<P2> = None;
                for c in candidates {
                    let r = box_at(c[0], c[1]);
                    if !rect_inside_poly(r, poly) {
                        continue;
                    }
                    if obs.hits_hard(r.pad(pad_mm), Some(&sp.entity), true) {
                        continue;
                    }
                    let clear = obs.min_clearance(r, Some(&sp.entity), true);
                    let boundary_clear = poly
                        .iter()
                        .enumerate()
                        .map(|(i, &a)| r.dist_to_segment(a, poly[(i + 1) % poly.len()]))
                        .fold(f64::INFINITY, f64::min);
                    let eff_clear = clear.min(boundary_clear).min(12.0);
                    let grids = obs.grid_crossings(r) as f64;
                    let d_auth = (c[0] - authored_mm[0]).hypot(c[1] - authored_mm[1]);
                    let score = eff_clear * 2.0 - grids * 12.0 - d_auth * 0.08;
                    if score > best_score {
                        best_score = score;
                        best_pt = Some(c);
                    }
                }
                if let Some(win) = best_pt {
                    let step_x = room_w / (nx as f64 * 3.0);
                    let step_y = room_h / (ny as f64 * 3.0);
                    for dx in [-step_x, 0.0, step_x] {
                        for dy in [-step_y, 0.0, step_y] {
                            let c = [win[0] + dx, win[1] + dy];
                            let r = box_at(c[0], c[1]);
                            if !rect_inside_poly(r, poly) {
                                continue;
                            }
                            if obs.hits_hard(r.pad(pad_mm), Some(&sp.entity), true) {
                                continue;
                            }
                            let clear = obs.min_clearance(r, Some(&sp.entity), true);
                            let boundary_clear = poly
                                .iter()
                                .enumerate()
                                .map(|(i, &a)| r.dist_to_segment(a, poly[(i + 1) % poly.len()]))
                                .fold(f64::INFINITY, f64::min);
                            let eff_clear = clear.min(boundary_clear).min(12.0);
                            let grids = obs.grid_crossings(r) as f64;
                            let d_auth = (c[0] - authored_mm[0]).hypot(c[1] - authored_mm[1]);
                            let score = eff_clear * 2.0 - grids * 12.0 - d_auth * 0.08;
                            if score > best_score {
                                best_score = score;
                                best_pt = Some(c);
                            }
                        }
                    }
                    chosen_in = best_pt.map(|c| (c, name_h, area_h, box_w, box_h, top_dy, bot_dy));
                    break;
                }
            } else {
                let r = box_at(authored_mm[0], authored_mm[1]);
                if !obs.hits_hard(r.pad(pad_mm), Some(&sp.entity), true) {
                    chosen_in = Some((authored_mm, name_h, area_h, box_w, box_h, top_dy, bot_dy));
                    break;
                }
            }
        }

        if let Some((c, name_h, area_h, box_w, box_h, top_dy, bot_dy)) = chosen_in {
            if let Some(Item { shape: Shape::Text { at, height_mm, .. }, .. }) = drawing.items.get_mut(sp.name_idx) {
                *at = from_mm([c[0], c[1] + top_dy]);
                *height_mm = name_h;
            }
            if let Some(ai) = sp.area_idx {
                if let Some(Item { shape: Shape::Text { at, height_mm, .. }, .. }) = drawing.items.get_mut(ai) {
                    *at = from_mm([c[0], c[1] + bot_dy]);
                    *height_mm = area_h;
                }
            }
            obs.placed_boxes.push((sp.entity.clone(), RectMm::centered(c[0], c[1], box_w, box_h)));
            continue;
        }

        // Tight room fallback: use compact label with short elbow leader anchored inside the room,
        // staying strictly inside outer dimension chains whenever possible.
        let name_h = 2.0_f64;
        let area_h = 1.6_f64;
        let gap_mm = 2.1_f64;
        let w_name = text_advance_ratio(&sp.label_text).max(0.5) * name_h;
        let w_area = sp.area_text.as_deref().map(|t| text_advance_ratio(t) * area_h).unwrap_or(0.0);
        let box_w = w_name.max(w_area) + 0.8;
        let (box_h, top_dy, bot_dy) = if sp.area_text.is_some() {
            (gap_mm + 0.5 * name_h + 0.5 * area_h + 0.4, 0.5 * gap_mm, -0.5 * gap_mm)
        } else {
            (name_h + 0.6, 0.0, 0.0)
        };
        let box_at = |cx: f64, cy: f64| RectMm::centered(cx, cy, box_w, box_h);

        let leader_start = if let Some(poly) = poly_mm.as_deref().filter(|p| p.len() >= 3) {
            let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
            for &p in poly {
                x0 = x0.min(p[0]);
                y0 = y0.min(p[1]);
                x1 = x1.max(p[0]);
                y1 = y1.max(p[1]);
            }
            let mut best_a = [0.5 * (x0 + x1), 0.5 * (y0 + y1)];
            if !point_in_poly(poly, best_a) {
                best_a = authored_mm;
            }
            let mut best_c = -1.0;
            for ix in 1..8 {
                for iy in 1..8 {
                    let pt = [x0 + (x1 - x0) * (ix as f64 / 8.0), y0 + (y1 - y0) * (iy as f64 / 8.0)];
                    if !point_in_poly(poly, pt) {
                        continue;
                    }
                    let probe = RectMm::centered(pt[0], pt[1], 1.0, 1.0);
                    let c = obs.min_clearance(probe, Some(&sp.entity), false);
                    if c > best_c {
                        best_c = c;
                        best_a = pt;
                    }
                }
            }
            best_a
        } else {
            authored_mm
        };

        let preferred_angle = if let Some(bb) = bldg_mm {
            let d_l = (leader_start[0] - bb.x0).abs();
            let d_r = (bb.x1 - leader_start[0]).abs();
            let d_b = (leader_start[1] - bb.y0).abs();
            let d_t = (bb.y1 - leader_start[1]).abs();
            let mn = d_l.min(d_r).min(d_b).min(d_t);
            if (mn - d_t).abs() < 1e-6 {
                FRAC_PI_2
            } else if (mn - d_b).abs() < 1e-6 {
                -FRAC_PI_2
            } else if (mn - d_r).abs() < 1e-6 {
                0.0
            } else {
                std::f64::consts::PI
            }
        } else {
            0.0
        };

        let mut best_out: Option<(f64, P2)> = None;
        for &radius in &[3.5, 5.5, 7.5, 10.0, 13.0, 16.5, 20.0, 24.0] {
            for k in 0..24 {
                let ang = preferred_angle + (k as f64 / 24.0) * TAU;
                let c = [leader_start[0] + radius * ang.cos(), leader_start[1] + radius * ang.sin()];
                let r = box_at(c[0], c[1]).pad(0.35);
                if obs.hits_hard(r, Some(&sp.entity), true) {
                    continue;
                }
                let escapes_dims = outer_dim_mm.is_some_and(|od| !within_rect(r, od));
                let grids = obs.grid_crossings(r) as f64;
                let ang_diff = (ang - preferred_angle).sin().abs() + (1.0 - (ang - preferred_angle).cos()) * 0.5;
                let score = radius + if escapes_dims { 200.0 } else { 0.0 } + grids * 6.0 + ang_diff * 2.0;
                if best_out.is_none_or(|(bs, _)| score < bs) {
                    best_out = Some((score, c));
                }
            }
            if best_out.as_ref().is_some_and(|&(bs, _)| bs < 200.0) {
                break;
            }
        }

        // If every collision-free candidate escaped the outer dim chains, anchor compactly right
        // at the room interior center (with white halo) rather than shoving past outer dims.
        let target_mm = match best_out {
            Some((sc, c)) if sc < 200.0 => c,
            _ if outer_dim_mm.is_some() => {
                // Place directly inside the room (with crisp white halo) rather than past outer dim chains.
                if let Some(Item { shape: Shape::Text { at, height_mm, .. }, .. }) = drawing.items.get_mut(sp.name_idx) {
                    *at = from_mm([leader_start[0], leader_start[1] + top_dy]);
                    *height_mm = 1.65;
                }
                if let Some(ai) = sp.area_idx {
                    if let Some(Item { shape: Shape::Text { at, height_mm, .. }, .. }) = drawing.items.get_mut(ai) {
                        *at = from_mm([leader_start[0], leader_start[1] + bot_dy]);
                        *height_mm = 1.3;
                    }
                }
                obs.placed_boxes.push((sp.entity.clone(), box_at(leader_start[0], leader_start[1])));
                continue;
            }
            Some((_, c)) => c,
            None => leader_start,
        };

        let going_right = target_mm[0] >= leader_start[0];
        let (text_anchor, shelf_x) = if going_right {
            (TextAnchor::Left, target_mm[0] - box_w * 0.5 - 0.5)
        } else {
            (TextAnchor::Right, target_mm[0] + box_w * 0.5 + 0.5)
        };
        let text_x = if going_right { target_mm[0] - box_w * 0.5 + 0.4 } else { target_mm[0] + box_w * 0.5 - 0.4 };
        let shelf_end_x = if going_right { shelf_x - 1.8 } else { shelf_x + 1.8 };

        // Emit crisp architectural elbow leader (interior anchor -> angled elbow -> horizontal shelf).
        new_items.push(Item {
            layer: Layer::Annotation,
            entity: sp.entity.clone(),
            shape: Shape::Lines(vec![
                [from_mm(leader_start), from_mm([shelf_end_x, target_mm[1]])],
                [from_mm([shelf_end_x, target_mm[1]]), from_mm([shelf_x, target_mm[1]])],
            ]),
        });
        if let Some(Item { shape: Shape::Text { at, anchor, height_mm, .. }, .. }) = drawing.items.get_mut(sp.name_idx) {
            *at = from_mm([text_x, target_mm[1] + top_dy]);
            *anchor = text_anchor;
            *height_mm = name_h;
        }
        if let Some(ai) = sp.area_idx {
            if let Some(Item { shape: Shape::Text { at, anchor, height_mm, .. }, .. }) = drawing.items.get_mut(ai) {
                *at = from_mm([text_x, target_mm[1] + bot_dy]);
                *anchor = text_anchor;
                *height_mm = area_h;
            }
        }
        obs.placed_boxes.push((sp.entity.clone(), box_at(target_mm[0], target_mm[1])));
    }

    // ------------------------------------------------------------------ 4. Opening tag bubbles (D01 / W01)
    for ot in &hints.opening_tags {
        let r_mm = ot.radius_mm;
        let wall_mid = to_mm(ot.wall_mid_model);
        let wall_ht_mm = ot.wall_half_t * scale;
        let (ux, uy) = (ot.host_dir[0], ot.host_dir[1]);
        let (nx, ny) = (ot.host_normal[0], ot.host_normal[1]);
        let base_perp = wall_ht_mm + r_mm + 1.2;
        let ideal_mm = [
            wall_mid[0] + nx * ot.preferred_sign * base_perp,
            wall_mid[1] + ny * ot.preferred_sign * base_perp,
        ];

        let bubble_box = |c: P2| RectMm::centered(c[0], c[1], 2.0 * r_mm, 2.0 * r_mm);
        let mut best: Option<(f64, P2)> = None;

        // First try ideal position directly.
        let ideal_r = bubble_box(ideal_mm).pad(0.25);
        if !obs.hits_hard(ideal_r, None, true) {
            let grids = obs.grid_crossings(ideal_r) as f64;
            if grids == 0.0 {
                best = Some((0.0, ideal_mm));
            } else {
                best = Some((grids * 5.0, ideal_mm));
            }
        }

        if best.as_ref().is_none_or(|&(c, _)| c > 0.0) {
            let signs = [ot.preferred_sign, -ot.preferred_sign];
            let perp_gaps = [1.2, 2.8, 4.8, 7.0, 10.0, 14.0];
            let along_shifts = [0.0, 2.0, -2.0, 4.0, -4.0, 6.5, -6.5, 9.5, -9.5, 13.0, -13.0];
            for (si, &sgn) in signs.iter().enumerate() {
                for &gap in &perp_gaps {
                    let perp_d = wall_ht_mm + r_mm + gap;
                    for &da in &along_shifts {
                        let c = [wall_mid[0] + ux * da + nx * sgn * perp_d, wall_mid[1] + uy * da + ny * sgn * perp_d];
                        let rb = bubble_box(c).pad(0.25);
                        if obs.hits_hard(rb, None, true) {
                            continue;
                        }
                        let dist = (c[0] - ideal_mm[0]).hypot(c[1] - ideal_mm[1]);
                        let grids = obs.grid_crossings(rb) as f64;
                        let side_pen = if si == 0 { 0.0 } else { 2.5 };
                        let score = dist + grids * 5.0 + side_pen;
                        if best.is_none_or(|(bs, _)| score < bs) {
                            best = Some((score, c));
                        }
                    }
                }
            }
        }

        // Radial fallback if tight corners blocked all perpendicular/axial candidates.
        if best.is_none() {
            for &rad in &[6.0, 10.0, 15.0, 21.0, 28.0] {
                for k in 0..24 {
                    let ang = (k as f64 / 24.0) * TAU;
                    let c = [wall_mid[0] + rad * ang.cos(), wall_mid[1] + rad * ang.sin()];
                    let rb = bubble_box(c).pad(0.25);
                    if !obs.hits_hard(rb, None, true) {
                        let dist = (c[0] - ideal_mm[0]).hypot(c[1] - ideal_mm[1]);
                        let grids = obs.grid_crossings(rb) as f64;
                        let score = dist + grids * 5.0;
                        if best.is_none_or(|(bs, _)| score < bs) {
                            best = Some((score, c));
                        }
                    }
                }
                if best.is_some() {
                    break;
                }
            }
        }

        let chosen_mm = best.map(|(_, c)| c).unwrap_or(ideal_mm);
        let chosen_model = from_mm(chosen_mm);
        let moved_mm = (chosen_mm[0] - ideal_mm[0]).hypot(chosen_mm[1] - ideal_mm[1]);

        if let Some(Item { shape: Shape::Symbol { origin, primitives, .. }, .. }) = drawing.items.get_mut(ot.item_idx) {
            *origin = chosen_model;
            for sp in primitives {
                match sp {
                    SymbolPrim::Circle { center, .. } => *center = chosen_model,
                    SymbolPrim::Text { at, .. } => *at = chosen_model,
                    _ => {}
                }
            }
        }

        // If nudged noticeably away from its opening, add a short thin leader line ending at the bubble perimeter.
        if moved_mm > 5.0 {
            let dir_x = chosen_mm[0] - wall_mid[0];
            let dir_y = chosen_mm[1] - wall_mid[1];
            let dlen = dir_x.hypot(dir_y);
            if dlen > r_mm + 0.5 {
                let stop = [chosen_mm[0] - (dir_x / dlen) * r_mm, chosen_mm[1] - (dir_y / dlen) * r_mm];
                new_items.push(Item {
                    layer: Layer::Annotation,
                    entity: ot.entity.clone(),
                    shape: Shape::Lines(vec![[ot.wall_mid_model, from_mm(stop)]]),
                });
            }
        }

        obs.placed_boxes.push((ot.entity.clone(), bubble_box(chosen_mm)));
    }

    drawing.items.extend(new_items);
}
