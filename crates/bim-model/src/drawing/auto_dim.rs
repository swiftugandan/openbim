//! Automatic architectural dimension chains (`auto_dims=on|off`, `spec/cli.md`).
//!
//! When opted into via `auto_dims=on` (default is `off` on raw `ViewSpec`):
//! - **Plan views:** emits 3-tier exterior dimension chains on all 4 sides (Tier 1: openings/piers,
//!   Tier 2: internal wall bays/rooms, Tier 3: overall building envelope), offset strictly outside
//!   the maximum exterior projections (chimneys, porch footings, slabs, eaves/roof overhangs).
//! - **Elevation / Section views:** emits vertical storey/sill/head/eave/ridge dimension chains
//!   offset strictly outside the maximum exterior horizontal projections.
//!
//! Synthesized auto-dimensions carry empty `entity` so SVG/DXF omit `data-entity`/XDATA per
//! `spec/cli.md`.

use std::sync::Arc;

use bim_doc::{Entity, EntityId, Value};
use bim_geom::Point3;

use super::ir::format_length;
use super::{Drawing, Item, Layer, Shape, ViewKind, ViewSpec, P2};

/// Paper-mm offset from the outermost exterior projection to Tier 1 dimension line.
/// Sized to leave clean breathing room for exterior `D01`/`W01` opening tag bubbles.
pub(crate) const TIER1_MM: f64 = 9.5;
/// Paper-mm spacing between consecutive exterior horizontal dimension tiers.
pub(crate) const TIER_STEP_MM: f64 = 7.0;
/// Paper-mm spacing between consecutive vertical dimension tiers (ISO 129-1 rotated 90° CCW labels).
pub(crate) const VERT_TIER_STEP_MM: f64 = 8.0;
/// Paper-mm offset of Tier 3 dimension line from outermost exterior projection.
pub(crate) const TIER3_MM: f64 = TIER1_MM + 2.0 * TIER_STEP_MM;
/// Extra paper-mm margin outside Tier 3 for framing grid bubbles when `auto_dims=on`.
pub(crate) const GRID_CLEAR_MM: f64 = TIER3_MM + 4.5;

fn num_prop(e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn ref_prop(e: &Entity, key: &str) -> Option<EntityId> {
    match e.props.get(key) {
        Some(Value::Ref(id)) => Some(*id),
        _ => None,
    }
}

fn level_elev(e: &Entity, key: &str, get: &impl Fn(EntityId) -> Option<Arc<Entity>>) -> Option<f64> {
    let lid = ref_prop(e, key)?;
    let lvl = get(lid)?;
    (lvl.kind == "Level").then(|| num_prop(&lvl, "elevation"))?
}

fn wall_thickness(wall: &Entity, get: &impl Fn(EntityId) -> Option<Arc<Entity>>) -> f64 {
    let Some(tid) = ref_prop(wall, "type") else { return 0.2 };
    let Some(wt) = get(tid).filter(|t| t.kind == "WallType") else { return 0.2 };
    let Some(Value::List(ts)) = wt.props.get("layer_thickness") else { return 0.2 };
    let sum: f64 = ts
        .iter()
        .filter_map(|v| match v {
            Value::Num(x) if x.is_finite() && *x > 0.0 => Some(*x),
            _ => None,
        })
        .sum();
    if sum > 1e-6 { sum } else { 0.2 }
}

fn parse_boundary(e: &Entity) -> Option<Vec<P2>> {
    let Value::List(items) = e.props.get("boundary")? else { return None };
    let flat: Vec<f64> = items
        .iter()
        .map(|v| match v {
            Value::Num(x) if x.is_finite() => Some(*x),
            _ => None,
        })
        .collect::<Option<_>>()?;
    if flat.len() < 6 || flat.len() % 2 != 0 {
        return None;
    }
    Some(flat.chunks(2).map(|c| [c[0], c[1]]).collect())
}

fn eff_num(e: &Entity, key: &str, get: &impl Fn(EntityId) -> Option<Arc<Entity>>) -> Option<f64> {
    num_prop(e, key).or_else(|| ref_prop(e, "product").and_then(|pid| get(pid)).and_then(|p| num_prop(&p, key)))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ExtEnvelope {
    /// Building shell outer-face extent (used as measurement bounds for Tier 3 overall dims).
    pub wall_lo: P2,
    pub wall_hi: P2,
    /// Maximum exterior projection extent including chimneys, footings, slabs, roof eaves/overhangs.
    pub proj_lo: P2,
    pub proj_hi: P2,
}

fn grow_pt(lo: &mut P2, hi: &mut P2, p: P2) {
    if p[0].is_finite() && p[1].is_finite() {
        lo[0] = lo[0].min(p[0]);
        lo[1] = lo[1].min(p[1]);
        hi[0] = hi[0].max(p[0]);
        hi[1] = hi[1].max(p[1]);
    }
}

/// Computes the wall-shell and maximum-exterior-projection envelopes in plan `(x, y)` metres.
pub(crate) fn plan_envelope(
    plan_level: EntityId,
    level_z: f64,
    cut_z: f64,
    ents: &[Arc<Entity>],
    drawing: &Drawing,
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
) -> Option<ExtEnvelope> {
    let (mut wall_lo, mut wall_hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let mut wall_ids: std::collections::BTreeSet<EntityId> = std::collections::BTreeSet::new();
    let mut col_ids: std::collections::BTreeSet<EntityId> = std::collections::BTreeSet::new();

    for e in ents {
        if e.kind == "Wall" && ref_prop(e, "level") == Some(plan_level) {
            let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                (num_prop(e, "x1"), num_prop(e, "y1"), num_prop(e, "x2"), num_prop(e, "y2"))
            else {
                continue;
            };
            let len = (x2 - x1).hypot(y2 - y1);
            if len <= 1e-6 {
                continue;
            }
            let ht = wall_thickness(e, get) * 0.5;
            let (lx, ly) = (-(y2 - y1) / len * ht, (x2 - x1) / len * ht);
            for p in [[x1 + lx, y1 + ly], [x1 - lx, y1 - ly], [x2 + lx, y2 + ly], [x2 - lx, y2 - ly]] {
                grow_pt(&mut wall_lo, &mut wall_hi, p);
            }
            wall_ids.insert(e.id);
        } else if e.kind == "Column" && ref_prop(e, "base") == Some(plan_level) {
            col_ids.insert(e.id);
        }
    }

    if !wall_lo[0].is_finite() {
        return None;
    }

    let mut proj_lo = wall_lo;
    let mut proj_hi = wall_hi;

    // Grow projection envelope from all non-annotation/non-grid/non-site drawing geometry.
    for it in &drawing.items {
        if matches!(it.layer, Layer::Cut | Layer::Projection) {
            match &it.shape {
                Shape::Region(rings) => rings.iter().flatten().for_each(|&p| grow_pt(&mut proj_lo, &mut proj_hi, p)),
                Shape::Lines(segs) => segs.iter().flatten().for_each(|&p| grow_pt(&mut proj_lo, &mut proj_hi, p)),
                _ => {}
            }
        }
    }

    // Check Slabs, Chimneys, Foundations, Columns, RoofPlanes, and outward Openings.
    for e in ents {
        match e.kind.as_str() {
            "Slab" if ref_prop(e, "level") == Some(plan_level) => {
                if let Some(pts) = parse_boundary(e) {
                    pts.into_iter().for_each(|p| grow_pt(&mut proj_lo, &mut proj_hi, p));
                }
            }
            "Column" if col_ids.contains(&e.id) => {
                if let (Some(x), Some(y)) = (num_prop(e, "x"), num_prop(e, "y")) {
                    let hb = num_prop(e, "section_b").unwrap_or(0.3) * 0.5;
                    let hh = num_prop(e, "section_h").unwrap_or(0.3) * 0.5;
                    grow_pt(&mut proj_lo, &mut proj_hi, [x - hb, y - hh]);
                    grow_pt(&mut proj_lo, &mut proj_hi, [x + hb, y + hh]);
                }
            }
            "Chimney" => {
                let z0 = level_elev(e, "level", get).unwrap_or(level_z);
                let z1 = level_elev(e, "top", get).unwrap_or_else(|| z0 + num_prop(e, "height").unwrap_or(6.0));
                if z0 <= cut_z + 0.5 && z1 >= level_z - 0.1 {
                    if let (Some(x), Some(y)) = (num_prop(e, "x"), num_prop(e, "y")) {
                        let ov = num_prop(e, "coping_overhang").unwrap_or(0.05).max(0.0);
                        let hw = num_prop(e, "width").unwrap_or(0.8) * 0.5 + ov;
                        let hd = num_prop(e, "depth").unwrap_or(0.6) * 0.5 + ov;
                        grow_pt(&mut proj_lo, &mut proj_hi, [x - hw, y - hd]);
                        grow_pt(&mut proj_lo, &mut proj_hi, [x + hw, y + hd]);
                    }
                }
            }
            "Foundation" => {
                let Some(hid) = ref_prop(e, "host") else { continue };
                let Some(host) = get(hid) else { continue };
                let fw = num_prop(e, "width").unwrap_or(0.6).max(0.0) * 0.5;
                if host.kind == "Wall" && wall_ids.contains(&hid) {
                    if let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                        (num_prop(&host, "x1"), num_prop(&host, "y1"), num_prop(&host, "x2"), num_prop(&host, "y2"))
                    {
                        let len = (x2 - x1).hypot(y2 - y1);
                        if len > 1e-6 {
                            let (ux, uy) = ((x2 - x1) / len, (y2 - y1) / len);
                            let (lx, ly) = (-uy * fw, ux * fw);
                            for p in [[x1 + lx, y1 + ly], [x1 - lx, y1 - ly], [x2 + lx, y2 + ly], [x2 - lx, y2 - ly]] {
                                grow_pt(&mut proj_lo, &mut proj_hi, p);
                            }
                        }
                    }
                } else if host.kind == "Column" && col_ids.contains(&hid) {
                    if let (Some(x), Some(y)) = (num_prop(&host, "x"), num_prop(&host, "y")) {
                        grow_pt(&mut proj_lo, &mut proj_hi, [x - fw, y - fw]);
                        grow_pt(&mut proj_lo, &mut proj_hi, [x + fw, y + fw]);
                    }
                }
            }
            "RoofPlane" => {
                let Some(pts) = parse_boundary(e) else { continue };
                let mut rlo = [f64::INFINITY; 2];
                let mut rhi = [f64::NEG_INFINITY; 2];
                for &p in &pts {
                    grow_pt(&mut rlo, &mut rhi, p);
                }
                let overlaps = rhi[0] >= wall_lo[0] - 2.0
                    && rlo[0] <= wall_hi[0] + 2.0
                    && rhi[1] >= wall_lo[1] - 2.0
                    && rlo[1] <= wall_hi[1] + 2.0;
                if overlaps {
                    let soffit = ref_prop(e, "roof")
                        .and_then(get)
                        .and_then(|rf| num_prop(&rf, "soffit_width"))
                        .unwrap_or(0.0)
                        .max(0.0);
                    grow_pt(&mut proj_lo, &mut proj_hi, [rlo[0] - soffit, rlo[1] - soffit]);
                    grow_pt(&mut proj_lo, &mut proj_hi, [rhi[0] + soffit, rhi[1] + soffit]);
                }
            }
            "Opening" => {
                let Some(hid) = ref_prop(e, "host") else { continue };
                if !wall_ids.contains(&hid) {
                    continue;
                }
                let Some(host) = get(hid) else { continue };
                let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                    (num_prop(&host, "x1"), num_prop(&host, "y1"), num_prop(&host, "x2"), num_prop(&host, "y2"))
                else {
                    continue;
                };
                let len = (x2 - x1).hypot(y2 - y1);
                if len <= 1e-6 {
                    continue;
                }
                let (ux, uy) = ((x2 - x1) / len, (y2 - y1) / len);
                let (lx, ly) = (-uy, ux);
                let ht = wall_thickness(&host, get) * 0.5;
                let sill_proj = eff_num(e, "sill_projection", get).unwrap_or(0.0).max(0.0);
                if sill_proj > 1e-4 {
                    if let (Some(off), Some(w)) = (eff_num(e, "offset", get), eff_num(e, "width", get)) {
                        for s in [off, off + w] {
                            grow_pt(&mut proj_lo, &mut proj_hi, [x1 + ux * s - lx * (ht + sill_proj), y1 + uy * s - ly * (ht + sill_proj)]);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    Some(ExtEnvelope { wall_lo, wall_hi, proj_lo, proj_hi })
}

/// Returns the `(lo, hi)` plan bounding box outside Tier 3 where grid bubbles sit when `auto_dims=on`.
pub(crate) fn plan_grid_extent(env: &ExtEnvelope, scale: f64) -> (P2, P2) {
    let sc = scale.max(1e-6);
    let mx = (TIER1_MM + 2.0 * VERT_TIER_STEP_MM + 4.5) / sc;
    let my = GRID_CLEAR_MM / sc;
    ([env.proj_lo[0] - mx, env.proj_lo[1] - my], [env.proj_hi[0] + mx, env.proj_hi[1] + my])
}

/// Deduplicates and sorts coordinates within `tol`, keeping `lo` and `hi` exact endpoints.
fn dedup_breaks(lo: f64, hi: f64, mut raw: Vec<f64>, tol: f64) -> Vec<f64> {
    if hi <= lo + 0.04 {
        return Vec::new();
    }
    raw.retain(|x| x.is_finite() && *x > lo + tol && *x < hi - tol);
    raw.sort_by(f64::total_cmp);
    let mut out = Vec::with_capacity(raw.len() + 2);
    out.push(lo);
    for x in raw {
        if let Some(&prev) = out.last() {
            if x - prev > tol {
                out.push(x);
            }
        }
    }
    if let Some(&prev) = out.last() {
        if hi - prev <= tol && out.len() > 1 {
            out.pop();
        }
    }
    out.push(hi);
    out
}

fn push_chain(
    out: &mut Vec<Item>,
    breaks: &[f64],
    axis_is_x: bool,
    anchor: f64,
    line_pos: f64,
    display_units: &str,
) {
    for w in breaks.windows(2) {
        let len = w[1] - w[0];
        if len < 0.04 {
            continue;
        }
        let (a, b, offset) = if axis_is_x {
            // Left normal of +x is +y, so offset = line_pos - anchor shifts line to y = line_pos.
            ([w[0], anchor], [w[1], anchor], line_pos - anchor)
        } else {
            // Left normal of +y is -x, so offset = anchor - line_pos shifts line to x = line_pos.
            ([anchor, w[0]], [anchor, w[1]], anchor - line_pos)
        };
        out.push(Item {
            layer: Layer::Dimension,
            entity: String::new(),
            shape: Shape::OffsetDimension {
                a,
                b,
                offset,
                text: format_length(len, display_units),
            },
        });
    }
}

/// Emits 3-tier exterior plan dimension chains on all 4 sides strictly outside `env.proj_lo..env.proj_hi`.
pub(crate) fn emit_plan_auto_dims(
    plan_level: EntityId,
    env: &ExtEnvelope,
    ents: &[Arc<Entity>],
    display_units: &str,
    scale: f64,
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
) -> Vec<Item> {
    let sc = scale.max(1e-6);
    let d1 = TIER1_MM / sc;
    let d2 = (TIER1_MM + TIER_STEP_MM) / sc;
    let d3 = TIER3_MM / sc;
    let dx1 = TIER1_MM / sc;
    let dx2 = (TIER1_MM + VERT_TIER_STEP_MM) / sc;
    let dx3 = (TIER1_MM + 2.0 * VERT_TIER_STEP_MM) / sc;

    struct WallRec {
        id: EntityId,
        x1: f64,
        y1: f64,
        horiz: bool,
        vert: bool,
        mid_x: f64,
        mid_y: f64,
        min_x: f64,
        max_x: f64,
        min_y: f64,
        max_y: f64,
        ux: f64,
        uy: f64,
    }

    let mut walls: Vec<WallRec> = Vec::new();
    for e in ents {
        if e.kind != "Wall" || ref_prop(e, "level") != Some(plan_level) {
            continue;
        }
        let (Some(x1), Some(y1), Some(x2), Some(y2)) =
            (num_prop(e, "x1"), num_prop(e, "y1"), num_prop(e, "x2"), num_prop(e, "y2"))
        else {
            continue;
        };
        let len = (x2 - x1).hypot(y2 - y1);
        if len <= 1e-6 {
            continue;
        }
        let (ux, uy) = ((x2 - x1) / len, (y2 - y1) / len);
        let ht = wall_thickness(e, get) * 0.5;
        let (lx, ly) = (-uy * ht, ux * ht);
        let min_x = (x1 + lx).min(x1 - lx).min(x2 + lx).min(x2 - lx);
        let max_x = (x1 + lx).max(x1 - lx).max(x2 + lx).max(x2 - lx);
        let min_y = (y1 + ly).min(y1 - ly).min(y2 + ly).min(y2 - ly);
        let max_y = (y1 + ly).max(y1 - ly).max(y2 + ly).max(y2 - ly);
        walls.push(WallRec {
            id: e.id,
            x1,
            y1,
            horiz: uy.abs() < 0.2,
            vert: ux.abs() < 0.2,
            mid_x: 0.5 * (x1 + x2),
            mid_y: 0.5 * (y1 + y2),
            min_x,
            max_x,
            min_y,
            max_y,
            ux,
            uy,
        });
    }
    if walls.is_empty() {
        return Vec::new();
    }

    let facade_tol = 0.75;
    let (mut t1_s, mut t1_n, mut t1_w, mut t1_e) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut t2_x, mut t2_y) = (Vec::new(), Vec::new());

    for w in &walls {
        if w.vert {
            t2_x.push(w.mid_x);
        }
        if w.horiz {
            t2_y.push(w.mid_y);
        }
    }

    for e in ents {
        if e.kind != "Opening" {
            continue;
        }
        let Some(hid) = ref_prop(e, "host") else { continue };
        let Some(w) = walls.iter().find(|w| w.id == hid) else { continue };
        let (Some(off), Some(width)) = (eff_num(e, "offset", get), eff_num(e, "width", get)) else {
            continue;
        };
        if width <= 0.04 {
            continue;
        }
        let p0 = [w.x1 + w.ux * off, w.y1 + w.uy * off];
        let p1 = [w.x1 + w.ux * (off + width), w.y1 + w.uy * (off + width)];
        if w.horiz {
            if (w.min_y - env.wall_lo[1]).abs() <= facade_tol {
                t1_s.extend([p0[0], p1[0]]);
            }
            if (env.wall_hi[1] - w.max_y).abs() <= facade_tol {
                t1_n.extend([p0[0], p1[0]]);
            }
        }
        if w.vert {
            if (w.min_x - env.wall_lo[0]).abs() <= facade_tol {
                t1_w.extend([p0[1], p1[1]]);
            }
            if (env.wall_hi[0] - w.max_x).abs() <= facade_tol {
                t1_e.extend([p0[1], p1[1]]);
            }
        }
    }

    // If a facade has no openings, fall back to wall-bay breaks on Tier 1 only when bays differ from Tier 3;
    // otherwise include building corners so Tier 1 stays clean and non-empty.
    let tol_t1 = (2.8 / sc).max(0.25);
    let tol_t2 = (3.2 / sc).max(0.30);
    let bay_x = dedup_breaks(env.wall_lo[0], env.wall_hi[0], t2_x, tol_t2);
    let bay_y = dedup_breaks(env.wall_lo[1], env.wall_hi[1], t2_y, tol_t2);

    let open_s = dedup_breaks(env.wall_lo[0], env.wall_hi[0], if t1_s.is_empty() { bay_x.clone() } else { t1_s }, tol_t1);
    let open_n = dedup_breaks(env.wall_lo[0], env.wall_hi[0], if t1_n.is_empty() { bay_x.clone() } else { t1_n }, tol_t1);
    let open_w = dedup_breaks(env.wall_lo[1], env.wall_hi[1], if t1_w.is_empty() { bay_y.clone() } else { t1_w }, tol_t1);
    let open_e = dedup_breaks(env.wall_lo[1], env.wall_hi[1], if t1_e.is_empty() { bay_y.clone() } else { t1_e }, tol_t1);

    let all_x = [env.wall_lo[0], env.wall_hi[0]];
    let all_y = [env.wall_lo[1], env.wall_hi[1]];

    let mut out = Vec::new();
    // Anchor witnesses strictly at proj envelope edge so witness lines clear chimneys/footings/eaves cleanly.
    // South (-y)
    push_chain(&mut out, &open_s, true, env.proj_lo[1], env.proj_lo[1] - d1, display_units);
    push_chain(&mut out, &bay_x, true, env.proj_lo[1], env.proj_lo[1] - d2, display_units);
    push_chain(&mut out, &all_x, true, env.proj_lo[1], env.proj_lo[1] - d3, display_units);
    // North (+y)
    push_chain(&mut out, &open_n, true, env.proj_hi[1], env.proj_hi[1] + d1, display_units);
    push_chain(&mut out, &bay_x, true, env.proj_hi[1], env.proj_hi[1] + d2, display_units);
    push_chain(&mut out, &all_x, true, env.proj_hi[1], env.proj_hi[1] + d3, display_units);
    // West (-x)
    push_chain(&mut out, &open_w, false, env.proj_lo[0], env.proj_lo[0] - dx1, display_units);
    push_chain(&mut out, &bay_y, false, env.proj_lo[0], env.proj_lo[0] - dx2, display_units);
    push_chain(&mut out, &all_y, false, env.proj_lo[0], env.proj_lo[0] - dx3, display_units);
    // East (+x)
    push_chain(&mut out, &open_e, false, env.proj_hi[0], env.proj_hi[0] + dx1, display_units);
    push_chain(&mut out, &bay_y, false, env.proj_hi[0], env.proj_hi[0] + dx2, display_units);
    push_chain(&mut out, &all_y, false, env.proj_hi[0], env.proj_hi[0] + dx3, display_units);

    out
}

/// Emits vertical storey / opening sill & head / eave / ridge / overall dimension chains strictly
/// to the left of the maximum exterior horizontal projections on Elevation/Section views.
pub(crate) fn emit_vertical_auto_dims(
    view: &ViewSpec,
    all_ents: &[Arc<Entity>],
    u_bounds: (f64, f64),
    z_bounds: (f64, f64),
    display_units: &str,
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
) -> Vec<Item> {
    if matches!(view.kind, ViewKind::Plan { .. }) {
        return Vec::new();
    }
    let sc = view.paper_scale().max(1e-6);
    let mut proj_u_min = u_bounds.0;
    let mut proj_u_max = u_bounds.1;
    let mut z_min_bldg = z_bounds.0;
    let mut z_max_bldg = z_bounds.1;

    let mut level_zs: Vec<f64> = Vec::new();
    let mut sill_head_zs: Vec<f64> = Vec::new();
    let mut eave_ridge_zs: Vec<f64> = Vec::new();

    for e in all_ents {
        match e.kind.as_str() {
            "Level" => {
                if let Some(z) = num_prop(e, "elevation") {
                    level_zs.push(z);
                }
            }
            "Chimney" => {
                if let (Some(x), Some(y)) = (num_prop(e, "x"), num_prop(e, "y")) {
                    let ov = num_prop(e, "coping_overhang").unwrap_or(0.05).max(0.0);
                    let hw = num_prop(e, "width").unwrap_or(0.8) * 0.5 + ov;
                    let hd = num_prop(e, "depth").unwrap_or(0.6) * 0.5 + ov;
                    for cx in [x - hw, x + hw] {
                        for cy in [y - hd, y + hd] {
                            let u = view.project(Point3::new(cx, cy, 0.0))[0];
                            proj_u_min = proj_u_min.min(u);
                            proj_u_max = proj_u_max.max(u);
                        }
                    }
                    let z0 = level_elev(e, "level", get).unwrap_or(0.0);
                    let z1 = level_elev(e, "top", get).unwrap_or_else(|| z0 + num_prop(e, "height").unwrap_or(6.0));
                    z_max_bldg = z_max_bldg.max(z1);
                }
            }
            "RoofPlane" => {
                let Some(pts) = parse_boundary(e) else { continue };
                let roof = ref_prop(e, "roof").and_then(get);
                let base_lvl = roof.as_ref().and_then(|rf| level_elev(rf, "level", get)).unwrap_or(0.0);
                let soffit = roof.as_ref().and_then(|rf| num_prop(rf, "soffit_width")).unwrap_or(0.0).max(0.0);
                let base_off = num_prop(e, "base").unwrap_or(0.0);
                let slope = num_prop(e, "slope").unwrap_or(0.0).max(0.0);
                let angle = num_prop(e, "angle").unwrap_or(0.0);
                let thick = num_prop(e, "thickness").unwrap_or(0.25).max(0.0);
                let (ca, sa) = (angle.cos(), angle.sin());
                let p0 = pts[0];
                let (mut r_lo, mut r_hi) = (f64::INFINITY, f64::NEG_INFINITY);
                for &p in &pts {
                    let run = (p[0] - p0[0]) * ca + (p[1] - p0[1]) * sa;
                    let z_under = base_lvl + base_off + slope * run;
                    r_lo = r_lo.min(z_under);
                    r_hi = r_hi.max(z_under + thick);
                    let u = view.project(Point3::new(p[0], p[1], z_under))[0];
                    proj_u_min = proj_u_min.min(u - soffit);
                    proj_u_max = proj_u_max.max(u + soffit);
                }
                if r_lo.is_finite() {
                    eave_ridge_zs.push(r_lo);
                }
                if r_hi.is_finite() {
                    eave_ridge_zs.push(r_hi);
                    z_max_bldg = z_max_bldg.max(r_hi);
                }
            }
            "Opening" => {
                let Some(hid) = ref_prop(e, "host") else { continue };
                let Some(host) = get(hid).filter(|h| h.kind == "Wall") else { continue };
                let z0 = level_elev(&host, "level", get).unwrap_or(0.0) + num_prop(&host, "base_offset").unwrap_or(0.0);
                let (Some(sill), Some(h)) = (eff_num(e, "sill", get), eff_num(e, "height", get)) else {
                    continue;
                };
                if h <= 0.04 {
                    continue;
                }
                sill_head_zs.push(z0 + sill);
                sill_head_zs.push(z0 + sill + h);
            }
            _ => {}
        }
    }

    let _ = proj_u_max;
    if !level_zs.is_empty() {
        let min_lvl = level_zs.iter().copied().fold(f64::INFINITY, f64::min);
        z_min_bldg = z_min_bldg.max(min_lvl.min(z_bounds.0));
        if z_bounds.0 >= min_lvl - 0.5 {
            z_min_bldg = z_bounds.0.min(min_lvl);
        }
    }
    if z_max_bldg <= z_min_bldg + 0.05 {
        return Vec::new();
    }

    let dedup_prioritized = |lo: f64, hi: f64, primary: &[f64], secondary: &[f64], tol: f64| -> Vec<f64> {
        if hi <= lo + 0.04 {
            return Vec::new();
        }
        let mut kept: Vec<f64> = vec![lo, hi];
        for list in [primary, secondary] {
            for &x in list {
                if x.is_finite() && x > lo + tol && x < hi - tol && kept.iter().all(|&k| (x - k).abs() >= tol) {
                    kept.push(x);
                }
            }
        }
        kept.sort_by(f64::total_cmp);
        kept
    };
    let tol_t1 = (5.5 / sc).max(0.55);
    let tol_t2 = (5.5 / sc).max(0.55);
    let mut t2_sec = eave_ridge_zs.clone();
    t2_sec.extend_from_slice(&sill_head_zs);

    let t1 = dedup_prioritized(z_min_bldg, z_max_bldg, &level_zs, &[], tol_t1);
    let t2 = dedup_prioritized(z_min_bldg, z_max_bldg, &sill_head_zs, &t2_sec, tol_t2);
    let t3 = [z_min_bldg, z_max_bldg];

    let mut out = Vec::new();
    let d1 = TIER1_MM / sc;
    let d2 = (TIER1_MM + VERT_TIER_STEP_MM) / sc;
    let d3 = (TIER1_MM + 2.0 * VERT_TIER_STEP_MM) / sc;

    let mut emitted_spans: Vec<(f64, f64)> = Vec::new();
    let mut push_unique_chain = |breaks: &[f64], line_pos: f64| {
        for w in breaks.windows(2) {
            let (lo, hi) = (w[0], w[1]);
            let len = hi - lo;
            if len < 0.04 {
                continue;
            }
            if emitted_spans.iter().any(|&(ea, eb)| (lo - ea).abs() < 0.02 && (hi - eb).abs() < 0.02) {
                continue;
            }
            emitted_spans.push((lo, hi));
            // Left normal of +y is -x, so offset = anchor - line_pos shifts line to x = line_pos.
            out.push(Item {
                layer: Layer::Dimension,
                entity: String::new(),
                shape: Shape::OffsetDimension {
                    a: [proj_u_min, lo],
                    b: [proj_u_min, hi],
                    offset: proj_u_min - line_pos,
                    text: format_length(len, display_units),
                },
            });
        }
    };

    // Strictly to the left of proj_u_min so Level datums on the right stay completely clear.
    // Tier 1: storey/floor chain; Tier 2: sill/head/eave/ridge chain; Tier 3: overall height.
    push_unique_chain(&t1, proj_u_min - d1);
    push_unique_chain(&t2, proj_u_min - d2);
    push_unique_chain(&t3, proj_u_min - d3);

    out
}

/// Extends a grid line's endpoints so its bubbles sit outside `env_lo..env_hi` when `auto_dims=on`.
pub(crate) fn extend_grid_for_auto_dims(a: P2, b: P2, env_lo: P2, env_hi: P2, bubble_r: f64) -> (P2, P2) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len = dx.hypot(dy);
    if len <= 1e-6 {
        return (a, b);
    }
    let (ux, uy) = (dx / len, dy / len);
    let (mut p0, mut p1) = (a, b);
    let pad = bubble_r;
    if ux.abs() >= uy.abs() {
        // Mostly horizontal grid running along x.
        let target_lo = env_lo[0] - pad;
        let target_hi = env_hi[0] + pad;
        if ux > 0.0 {
            if p0[0] > target_lo {
                let s = (target_lo - p0[0]) / ux;
                p0 = [p0[0] + ux * s, p0[1] + uy * s];
            }
            if p1[0] < target_hi {
                let s = (target_hi - p1[0]) / ux;
                p1 = [p1[0] + ux * s, p1[1] + uy * s];
            }
        } else {
            if p0[0] < target_hi {
                let s = (target_hi - p0[0]) / ux;
                p0 = [p0[0] + ux * s, p0[1] + uy * s];
            }
            if p1[0] > target_lo {
                let s = (target_lo - p1[0]) / ux;
                p1 = [p1[0] + ux * s, p1[1] + uy * s];
            }
        }
    } else {
        // Mostly vertical grid running along y.
        let target_lo = env_lo[1] - pad;
        let target_hi = env_hi[1] + pad;
        if uy > 0.0 {
            if p0[1] > target_lo {
                let s = (target_lo - p0[1]) / uy;
                p0 = [p0[0] + ux * s, p0[1] + uy * s];
            }
            if p1[1] < target_hi {
                let s = (target_hi - p1[1]) / uy;
                p1 = [p1[0] + ux * s, p1[1] + uy * s];
            }
        } else {
            if p0[1] < target_hi {
                let s = (target_hi - p0[1]) / uy;
                p0 = [p0[0] + ux * s, p0[1] + uy * s];
            }
            if p1[1] > target_lo {
                let s = (target_lo - p1[1]) / uy;
                p1 = [p1[0] + ux * s, p1[1] + uy * s];
            }
        }
    }
    (p0, p1)
}
