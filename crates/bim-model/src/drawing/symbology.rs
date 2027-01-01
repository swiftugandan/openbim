//! Architectural 2D symbology, `PlanRepr` policy, and automatic annotations (`spec/cli.md`, `spec/schema.md`).
//!
//! Emits format-agnostic [`Item`] primitives on `SYMBOL`, `GRID`, `HIDDEN`, `DIMENSION`, and
//! `ANNOTATION` layers so SVG, DXF, PDF, and Vector IR JSON achieve 100% parity.

use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::rc::Rc;

use bim_doc::{Entity, EntityId, Value};
use bim_geom::Point3;
use bim_schema::{kind_plan_repr, PlanRepr};

use super::ir::{format_area, format_elevation, format_length};
use super::rooms::space_net_areas;
use super::{Item, Layer, Shape, SymbolPrim, TextAnchor, ViewKind, ViewSpec, P2};
use crate::entity_name;

fn num_prop(e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn text_prop<'a>(e: &'a Entity, key: &str) -> Option<&'a str> {
    match e.props.get(key) {
        Some(Value::Text(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn ref_prop(e: &Entity, key: &str) -> Option<EntityId> {
    match e.props.get(key) {
        Some(Value::Ref(id)) => Some(*id),
        _ => None,
    }
}

fn level_elevation(e: &Entity, key: &str, get: &impl Fn(EntityId) -> Option<Rc<Entity>>) -> Option<f64> {
    let lid = ref_prop(e, key)?;
    let lvl = get(lid)?;
    if lvl.kind != "Level" {
        return None;
    }
    num_prop(&lvl, "elevation")
}

fn wall_thickness(wall: &Entity, get: &impl Fn(EntityId) -> Option<Rc<Entity>>) -> f64 {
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

/// Resolves `Site.display_units` (`"mm"` | `"m"` | `"ft-in"`, default `"mm"`).
pub(crate) fn display_units_from(sites: &[Rc<Entity>]) -> String {
    for s in sites {
        if s.kind == "Site" {
            if let Some(u) = text_prop(s, "display_units") {
                match u {
                    "mm" | "m" | "ft-in" => return u.to_string(),
                    _ => {}
                }
            }
        }
    }
    "mm".into()
}

/// Effective [`PlanRepr`] for an element in a 2D plan view (`spec/schema.md`).
///
/// - Doors (`Opening` with `kind != "window"`) use [`PlanRepr::Symbolic2D`] so 3D door leaves
///   are suppressed under crisp 2D frame + leaf + 90° swing arc symbology.
/// - Windows (`Opening` with `kind == "window"`) use [`PlanRepr::Hybrid`].
/// - `Furniture` with a catalogue `plan_symbol` or template symbol uses [`PlanRepr::Symbolic2D`]
///   (3D geometry suppressed in plan and replaced by crisp 2D symbol); otherwise [`PlanRepr::Cut3D`].
/// - Every other kind follows [`bim_schema::kind_plan_repr`].
pub(crate) fn effective_plan_repr(
    kind: &str,
    entity: Option<&Entity>,
    get: &impl Fn(EntityId) -> Option<Rc<Entity>>,
) -> PlanRepr {
    match kind {
        "Opening" => {
            if entity.is_some_and(|e| text_prop(e, "kind") == Some("window")) {
                PlanRepr::Hybrid
            } else {
                PlanRepr::Symbolic2D
            }
        }
        "Furniture" => {
            if let Some(e) = entity {
                if furniture_has_symbol(e, get) {
                    return PlanRepr::Symbolic2D;
                }
            }
            PlanRepr::Cut3D
        }
        _ => kind_plan_repr(kind),
    }
}

fn furniture_has_symbol(e: &Entity, get: &impl Fn(EntityId) -> Option<Rc<Entity>>) -> bool {
    let Some(pid) = ref_prop(e, "product") else { return false };
    let Some(prod) = get(pid) else { return false };
    if text_prop(&prod, "plan_symbol").is_some() {
        return true;
    }
    if let Some(tpl) = text_prop(&prod, "geometry_template") {
        return tpl != "luminaire";
    }
    false
}

/// Emits all plan-view architectural symbology and annotations (doors, windows, stairs,
/// catalogue `plan_symbol`s, automatic `Space` room name + net area tags, `Grid` lines/bubbles,
/// and section callouts) in deterministic entity order.
pub(crate) fn collect_plan_items(
    view: &ViewSpec,
    ents: &[Rc<Entity>],
    display_units: &str,
    get: &impl Fn(EntityId) -> Option<Rc<Entity>>,
) -> Vec<Item> {
    let ViewKind::Plan { level: plan_level, z: cut_z, .. } = view.kind else {
        return Vec::new();
    };
    let scale = view.paper_scale();
    let mut out = Vec::new();

    // 1. Pre-compute StairFlight riser counts per parent Stair for auto riser heights.
    let mut stair_total_risers: BTreeMap<EntityId, u64> = BTreeMap::new();
    for e in ents {
        if e.kind == "StairFlight" {
            if let (Some(sid), Some(rc)) = (ref_prop(e, "stair"), num_prop(e, "riser_count")) {
                if rc >= 1.0 && rc.fract() == 0.0 {
                    *stair_total_risers.entry(sid).or_default() += rc as u64;
                }
            }
        }
    }

    // 2. Doors, windows, catalogue furniture symbols, and stairs.
    for e in ents {
        if !view.allows_kind(&e.kind) {
            continue;
        }
        match e.kind.as_str() {
            "Opening" => emit_opening_plan(view, e, get, &mut out),
            "Furniture" => emit_furniture_plan(view, e, get, &mut out),
            "StairFlight" => emit_stair_flight_plan(view, cut_z, e, &stair_total_risers, get, &mut out),
            "Stair" => {
                if !stair_total_risers.contains_key(&e.id) {
                    emit_standalone_stair_plan(view, cut_z, e, get, &mut out);
                }
            }
            _ => {}
        }
    }

    // 3. Automatic Space room name + net area tags (subtracting SlabOpenings on plan_level).
    if view.allows_kind("Space") {
        emit_space_tags(plan_level, ents, display_units, scale, get, &mut out);
    }

    // 4. Grid lines & bubbles on GRID layer.
    if view.allows_kind("Grid") {
        emit_plan_grids(ents, scale, &mut out);
    }

    // 5. Section callout markers from Scene entities defining a section line.
    if view.allows_kind("Scene") {
        emit_section_callouts(ents, scale, &mut out);
    }

    out
}

fn emit_opening_plan(
    view: &ViewSpec,
    e: &Entity,
    get: &impl Fn(EntityId) -> Option<Rc<Entity>>,
    out: &mut Vec<Item>,
) {
    let Some(host_id) = ref_prop(e, "host") else { return };
    let Some(host) = get(host_id).filter(|h| h.kind == "Wall") else { return };
    if let Some(le) = level_elevation(&host, "level", get) {
        let z0 = le + num_prop(&host, "base_offset").unwrap_or(0.0);
        let wh = num_prop(&host, "height").unwrap_or(3.0);
        if !view.in_plan_range("Wall", z0, z0 + wh) {
            return;
        }
    }
    let (Some(x1), Some(y1), Some(x2), Some(y2)) =
        (num_prop(&host, "x1"), num_prop(&host, "y1"), num_prop(&host, "x2"), num_prop(&host, "y2"))
    else {
        return;
    };
    let len = (x2 - x1).hypot(y2 - y1);
    if !(len > 1e-9) {
        return;
    }
    let (ux, uy) = ((x2 - x1) / len, (y2 - y1) / len);
    let (lx, ly) = (-uy, ux);
    let theta = uy.atan2(ux);
    let eff_num = |key: &str| -> Option<f64> {
        num_prop(e, key).or_else(|| ref_prop(e, "product").and_then(|pid| get(pid)).and_then(|p| num_prop(&p, key)))
    };
    let (Some(offset), Some(width)) = (eff_num("offset"), eff_num("width")) else { return };
    if !(width > 1e-6) {
        return;
    }
    let wall_t = wall_thickness(&host, get);
    let fw = eff_num("frame_width").unwrap_or(0.05).clamp(0.01, width * 0.25);
    let fd = eff_num("frame_depth").unwrap_or(0.10f64.min(wall_t)).clamp(0.02, wall_t);
    let xform = |s: f64, l: f64| -> P2 { [x1 + ux * s + lx * l, y1 + uy * s + ly * l] };
    let rect_prims = |s0: f64, s1: f64, l0: f64, l1: f64, prims: &mut Vec<SymbolPrim>| {
        let (p0, p1, p2, p3) = (xform(s0, l0), xform(s1, l0), xform(s1, l1), xform(s0, l1));
        prims.push(SymbolPrim::Line([p0, p1]));
        prims.push(SymbolPrim::Line([p1, p2]));
        prims.push(SymbolPrim::Line([p2, p3]));
        prims.push(SymbolPrim::Line([p3, p0]));
    };

    let ent_name = entity_name(e);
    let origin = xform(offset + width * 0.5, 0.0);
    let is_window = text_prop(e, "kind") == Some("window");
    let mut prims: Vec<SymbolPrim> = Vec::new();

    if is_window {
        let s0 = offset;
        let s1 = offset + width;
        let cs0 = s0 + fw;
        let cs1 = (s1 - fw).max(cs0);
        let ht = wall_t * 0.5;
        let hd = fd * 0.5;
        // Jamb frames at both ends.
        rect_prims(s0, cs0, -hd, hd, &mut prims);
        rect_prims(cs1, s1, -hd, hd, &mut prims);
        // Sill/head lines aligned with wall faces + optional exterior sill projection.
        prims.push(SymbolPrim::Line([xform(s0, -ht), xform(s1, -ht)]));
        prims.push(SymbolPrim::Line([xform(s0, ht), xform(s1, ht)]));
        let sill_proj = eff_num("sill_projection").unwrap_or(0.0).max(0.0);
        if sill_proj > 1e-4 {
            let sp = -ht - sill_proj;
            prims.push(SymbolPrim::Line([xform(s0, sp), xform(s1, sp)]));
            prims.push(SymbolPrim::Line([xform(s0, -ht), xform(s0, sp)]));
            prims.push(SymbolPrim::Line([xform(s1, -ht), xform(s1, sp)]));
        }
        // Double glazing lines.
        let gl = 0.01f64.min(hd * 0.4);
        prims.push(SymbolPrim::Line([xform(cs0, -gl), xform(cs1, -gl)]));
        prims.push(SymbolPrim::Line([xform(cs0, gl), xform(cs1, gl)]));
        // Vertical mullions (mullions_x).
        let mx = eff_num("mullions_x").unwrap_or(0.0).max(0.0).floor().min(32.0) as usize;
        let mw = (fw * 0.5).min(0.03);
        let cw = cs1 - cs0;
        if mx > 0 && cw > 1e-4 {
            for k in 1..=mx {
                let sm = cs0 + cw * (k as f64) / ((mx + 1) as f64);
                rect_prims(sm - mw * 0.5, sm + mw * 0.5, -hd, hd, &mut prims);
            }
        }
        out.push(Item {
            layer: Layer::Symbol,
            entity: ent_name,
            shape: Shape::Symbol { symbol_type: "window".into(), origin, rotation: theta, primitives: prims },
        });
    } else {
        // Door: PlanRepr::Symbolic2D (3D leaf suppressed, replaced by jamb frames + leaf + 90° swing arc).
        let s0 = offset;
        let s1 = offset + width;
        let cs0 = s0 + fw;
        let cs1 = (s1 - fw).max(cs0 + 0.05);
        let cw = cs1 - cs0;
        let hd = fd * 0.5;
        let lt = 0.04f64.min(hd);

        // Jamb frame boxes.
        rect_prims(s0, cs0, -hd, hd, &mut prims);
        rect_prims(cs1, s1, -hd, hd, &mut prims);

        let swing = text_prop(e, "swing").unwrap_or("left_in");
        match swing {
            "left_out" => {
                let hinge = xform(cs0, -hd);
                rect_prims(cs0, cs0 + lt, -hd - cw, -hd, &mut prims);
                prims.push(SymbolPrim::Arc {
                    center: hinge,
                    radius: cw,
                    start_angle: theta - FRAC_PI_2,
                    end_angle: theta,
                    dashed: false,
                });
            }
            "right_in" => {
                let hinge = xform(cs1, hd);
                rect_prims(cs1 - lt, cs1, hd, hd + cw, &mut prims);
                prims.push(SymbolPrim::Arc {
                    center: hinge,
                    radius: cw,
                    start_angle: theta + FRAC_PI_2,
                    end_angle: theta + PI,
                    dashed: false,
                });
            }
            "right_out" => {
                let hinge = xform(cs1, -hd);
                rect_prims(cs1 - lt, cs1, -hd - cw, -hd, &mut prims);
                prims.push(SymbolPrim::Arc {
                    center: hinge,
                    radius: cw,
                    start_angle: theta + PI,
                    end_angle: theta + 3.0 * FRAC_PI_2,
                    dashed: false,
                });
            }
            "double" => {
                let hw = cw * 0.5;
                let h_l = xform(cs0, hd);
                let h_r = xform(cs1, hd);
                rect_prims(cs0, cs0 + lt, hd, hd + hw, &mut prims);
                rect_prims(cs1 - lt, cs1, hd, hd + hw, &mut prims);
                prims.push(SymbolPrim::Arc {
                    center: h_l,
                    radius: hw,
                    start_angle: theta,
                    end_angle: theta + FRAC_PI_2,
                    dashed: false,
                });
                prims.push(SymbolPrim::Arc {
                    center: h_r,
                    radius: hw,
                    start_angle: theta + FRAC_PI_2,
                    end_angle: theta + PI,
                    dashed: false,
                });
            }
            "sliding" => {
                let mid = (cs0 + cs1) * 0.5;
                rect_prims(cs0, mid + 0.02, -lt * 0.75, 0.0, &mut prims);
                rect_prims(mid - 0.02, cs1, 0.0, lt * 0.75, &mut prims);
                // Sliding direction arrow along +u.
                let a0 = xform(cs0 + cw * 0.2, -hd - 0.08);
                let a1 = xform(cs0 + cw * 0.8, -hd - 0.08);
                let ah1 = xform(cs0 + cw * 0.72, -hd - 0.04);
                let ah2 = xform(cs0 + cw * 0.72, -hd - 0.12);
                prims.push(SymbolPrim::Line([a0, a1]));
                prims.push(SymbolPrim::Line([a1, ah1]));
                prims.push(SymbolPrim::Line([a1, ah2]));
            }
            "fixed" => {
                rect_prims(cs0, cs1, -lt * 0.5, lt * 0.5, &mut prims);
            }
            _ => {
                // left_in (default)
                let hinge = xform(cs0, hd);
                rect_prims(cs0, cs0 + lt, hd, hd + cw, &mut prims);
                prims.push(SymbolPrim::Arc {
                    center: hinge,
                    radius: cw,
                    start_angle: theta,
                    end_angle: theta + FRAC_PI_2,
                    dashed: false,
                });
            }
        }
        out.push(Item {
            layer: Layer::Symbol,
            entity: ent_name,
            shape: Shape::Symbol { symbol_type: "door".into(), origin, rotation: theta, primitives: prims },
        });
    }
}

fn emit_furniture_plan(
    view: &ViewSpec,
    e: &Entity,
    get: &impl Fn(EntityId) -> Option<Rc<Entity>>,
    out: &mut Vec<Item>,
) {
    let eff_prop = |key: &str| -> Option<Value> {
        e.props.get(key).cloned().or_else(|| ref_prop(e, "product").and_then(|pid| get(pid)).and_then(|p| p.props.get(key).cloned()))
    };
    let eff_num = |key: &str| -> Option<f64> {
        match eff_prop(key)? {
            Value::Num(x) if x.is_finite() => Some(x),
            _ => None,
        }
    };
    if let Some(le) = level_elevation(e, "level", get) {
        let z0 = le + eff_num("z_offset").unwrap_or(0.0);
        let h = match eff_prop("size") {
            Some(Value::List(items)) if items.len() == 3 => match &items[2] {
                Value::Num(v) if v.is_finite() && *v > 0.0 => *v,
                _ => 0.8,
            },
            _ => 0.8,
        };
        if !view.in_plan_range("Furniture", z0, z0 + h) {
            return;
        }
    }
    let (Some(x), Some(y), Some(angle)) = (eff_num("x"), eff_num("y"), eff_num("angle")) else {
        return;
    };
    let prod = ref_prop(e, "product").and_then(|pid| get(pid));
    let (ca, sa) = (angle.cos(), angle.sin());
    let xform = |lx: f64, ly: f64| -> P2 { [x + lx * ca - ly * sa, y + lx * sa + ly * ca] };
    let mut prims: Vec<SymbolPrim> = Vec::new();

    if let Some(sym_json) = prod.as_ref().and_then(|p| text_prop(p, "plan_symbol")) {
        if let Ok(syms) = bim_catalog::parse_plan_symbols_json(sym_json) {
            for sym in syms {
                match sym {
                    bim_catalog::PlanSymbol::Line { x1, y1, x2, y2 } => {
                        prims.push(SymbolPrim::Line([xform(x1, y1), xform(x2, y2)]));
                    }
                    bim_catalog::PlanSymbol::Rect { x: rx, y: ry, width, height } => {
                        let (p0, p1, p2, p3) = (
                            xform(rx, ry),
                            xform(rx + width, ry),
                            xform(rx + width, ry + height),
                            xform(rx, ry + height),
                        );
                        prims.push(SymbolPrim::Line([p0, p1]));
                        prims.push(SymbolPrim::Line([p1, p2]));
                        prims.push(SymbolPrim::Line([p2, p3]));
                        prims.push(SymbolPrim::Line([p3, p0]));
                    }
                    bim_catalog::PlanSymbol::Circle { cx, cy, r } => {
                        prims.push(SymbolPrim::Circle { center: xform(cx, cy), radius: r.abs(), fill: None });
                    }
                    bim_catalog::PlanSymbol::Arc { cx, cy, r, start, end } => {
                        prims.push(SymbolPrim::Arc {
                            center: xform(cx, cy),
                            radius: r.abs(),
                            start_angle: start + angle,
                            end_angle: end + angle,
                            dashed: false,
                        });
                    }
                }
            }
        }
    } else if let Some(tpl) = prod.as_ref().and_then(|p| text_prop(p, "geometry_template")) {
        if tpl != "luminaire" {
            if let Some(Value::List(items)) = eff_prop("size") {
                if items.len() == 3 {
                    if let (Value::Num(w), Value::Num(d)) = (&items[0], &items[1]) {
                        if w.is_finite() && *w > 0.0 && d.is_finite() && *d > 0.0 {
                            let mut segs = Vec::new();
                            super::template_symbol(tpl, *w, *d, xform, &mut segs);
                            for seg in segs {
                                prims.push(SymbolPrim::Line(seg));
                            }
                        }
                    }
                }
            }
        }
    }

    if !prims.is_empty() {
        out.push(Item {
            layer: Layer::Symbol,
            entity: entity_name(e),
            shape: Shape::Symbol {
                symbol_type: "fixture".into(),
                origin: [x, y],
                rotation: angle,
                primitives: prims,
            },
        });
    }
}

fn emit_stair_flight_plan(
    view: &ViewSpec,
    cut_z: f64,
    e: &Entity,
    stair_total_risers: &BTreeMap<EntityId, u64>,
    get: &impl Fn(EntityId) -> Option<Rc<Entity>>,
    out: &mut Vec<Item>,
) {
    let Some(sid) = ref_prop(e, "stair") else { return };
    let Some(stair) = get(sid).filter(|s| s.kind == "Stair") else { return };
    let (Some(zb), Some(zt)) = (level_elevation(&stair, "base", get), level_elevation(&stair, "top", get)) else {
        return;
    };
    let (Some(x), Some(y), Some(angle)) = (num_prop(e, "x"), num_prop(e, "y"), num_prop(e, "angle")) else {
        return;
    };
    let (Some(width), Some(tread), Some(rc)) = (num_prop(e, "width"), num_prop(e, "tread"), num_prop(e, "riser_count")) else {
        return;
    };
    if !(width > 1e-4 && tread > 1e-4 && rc >= 1.0 && rc.fract() == 0.0) {
        return;
    }
    let risers = rc as usize;
    let z0 = num_prop(e, "z").unwrap_or(zb);
    let total_r = stair_total_risers.get(&sid).copied().unwrap_or(risers as u64).max(1);
    let rh = num_prop(e, "riser_height")
        .filter(|v| *v > 0.0)
        .unwrap_or_else(|| ((zt - zb) / total_r as f64).max(0.05));
    emit_stair_geometry(view, cut_z, &entity_name(e), x, y, z0, angle, width, risers, tread, rh, out);
}

fn emit_standalone_stair_plan(
    view: &ViewSpec,
    cut_z: f64,
    e: &Entity,
    get: &impl Fn(EntityId) -> Option<Rc<Entity>>,
    out: &mut Vec<Item>,
) {
    let (Some(zb), Some(zt)) = (level_elevation(e, "base", get), level_elevation(e, "top", get)) else {
        return;
    };
    let (Some(x), Some(y), Some(angle)) = (num_prop(e, "x"), num_prop(e, "y"), num_prop(e, "angle")) else {
        return;
    };
    let (Some(width), Some(tread), Some(rc)) = (num_prop(e, "width"), num_prop(e, "tread"), num_prop(e, "riser_count")) else {
        return;
    };
    if !(width > 1e-4 && tread > 1e-4 && rc >= 1.0 && rc.fract() == 0.0 && zt > zb) {
        return;
    }
    let risers = rc as usize;
    let rh = (zt - zb) / risers as f64;
    emit_stair_geometry(view, cut_z, &entity_name(e), x, y, zb, angle, width, risers, tread, rh, out);
}

#[allow(clippy::too_many_arguments)]
fn emit_stair_geometry(
    view: &ViewSpec,
    cut_z: f64,
    ent_name: &str,
    x: f64,
    y: f64,
    z0: f64,
    angle: f64,
    width: f64,
    risers: usize,
    tread: f64,
    rh: f64,
    out: &mut Vec<Item>,
) {
    let z_top = z0 + risers as f64 * rh;
    if !view.in_plan_range("StairFlight", z0, z_top) {
        return;
    }
    let (ca, sa) = (angle.cos(), angle.sin());
    let (lx, ly) = (-sa, ca);
    let hw = width * 0.5;
    let run_len = risers as f64 * tread;
    let xform = |s: f64, l: f64| -> P2 { [x + s * ca + l * lx, y + s * sa + l * ly] };

    // Determine diagonal break line position along the run at cut_z.
    let crosses_cut = z0 < cut_z && z_top > cut_z;
    let s_cut_mid = if crosses_cut {
        (((cut_z - z0) / rh) * tread).clamp(tread * 0.5, run_len - tread * 0.5)
    } else {
        run_len
    };
    // Diagonal slope across the stair width: Δs = ±0.25 * width from left to right.
    let diag_half = if crosses_cut { (width * 0.22).min(run_len * 0.2) } else { 0.0 };
    let s_break_at = |l: f64| s_cut_mid + diag_half * (l / hw);

    let mut sym_prims: Vec<SymbolPrim> = Vec::new();
    let mut overhead_segs: Vec<[P2; 2]> = Vec::new();

    if crosses_cut {
        // Side stringers: solid below break, dashed above break.
        let s_r = s_break_at(-hw).clamp(0.0, run_len);
        let s_l = s_break_at(hw).clamp(0.0, run_len);
        sym_prims.push(SymbolPrim::Line([xform(0.0, -hw), xform(s_r, -hw)]));
        sym_prims.push(SymbolPrim::Line([xform(0.0, hw), xform(s_l, hw)]));
        if s_r < run_len - 1e-6 {
            overhead_segs.push([xform(s_r, -hw), xform(run_len, -hw)]);
        }
        if s_l < run_len - 1e-6 {
            overhead_segs.push([xform(s_l, hw), xform(run_len, hw)]);
        }
        // Diagonal break line (slightly overhanging stringers by 0.08 m).
        let ext = 0.08;
        let p_b0 = xform(s_break_at(-hw - ext), -hw - ext);
        let p_b1 = xform(s_break_at(hw + ext), hw + ext);
        sym_prims.push(SymbolPrim::Line([p_b0, p_b1]));
    } else {
        sym_prims.push(SymbolPrim::Line([xform(0.0, -hw), xform(run_len, -hw)]));
        sym_prims.push(SymbolPrim::Line([xform(0.0, hw), xform(run_len, hw)]));
    }

    // Tread nosing lines (solid below diagonal break, dashed overhead above break).
    for k in 0..=risers {
        let sk = k as f64 * tread;
        if !crosses_cut {
            sym_prims.push(SymbolPrim::Line([xform(sk, -hw), xform(sk, hw)]));
        } else {
            let s_min_b = s_break_at(-hw);
            let s_max_b = s_break_at(hw);
            if sk <= s_min_b + 1e-6 {
                sym_prims.push(SymbolPrim::Line([xform(sk, -hw), xform(sk, hw)]));
            } else if sk >= s_max_b - 1e-6 {
                overhead_segs.push([xform(sk, -hw), xform(sk, hw)]);
            } else {
                // Tread crosses the diagonal break line: split into lower solid and upper dashed.
                let l_split = ((sk - s_cut_mid) / diag_half).clamp(-1.0, 1.0) * hw;
                if l_split > -hw + 1e-6 {
                    overhead_segs.push([xform(sk, -hw), xform(sk, l_split)]);
                }
                if l_split < hw - 1e-6 {
                    sym_prims.push(SymbolPrim::Line([xform(sk, l_split), xform(sk, hw)]));
                }
            }
        }
    }

    // Centerline UP direction arrow (from bottom nosing to break/top).
    let arrow_end = s_cut_mid.min(run_len).max(tread);
    let arrow_start = (tread * 0.35).min(arrow_end * 0.25);
    let head_len = (tread * 0.45).min(width * 0.22);
    let head_w = (width * 0.14).min(0.14);
    sym_prims.push(SymbolPrim::Line([xform(arrow_start, 0.0), xform(arrow_end, 0.0)]));
    sym_prims.push(SymbolPrim::Line([xform(arrow_end, 0.0), xform(arrow_end - head_len, head_w)]));
    sym_prims.push(SymbolPrim::Line([xform(arrow_end, 0.0), xform(arrow_end - head_len, -head_w)]));

    out.push(Item {
        layer: Layer::Symbol,
        entity: ent_name.to_string(),
        shape: Shape::Symbol {
            symbol_type: "stair".into(),
            origin: [x, y],
            rotation: angle,
            primitives: sym_prims,
        },
    });

    if !overhead_segs.is_empty() {
        out.push(Item {
            layer: Layer::Hidden,
            entity: ent_name.to_string(),
            shape: Shape::Lines(overhead_segs),
        });
    }

    // "UP" label near the start of the run centerline.
    let label_s = (arrow_start + (arrow_end - arrow_start) * 0.4).min(arrow_end - head_len * 0.5).max(0.1);
    out.push(Item {
        layer: Layer::Annotation,
        entity: ent_name.to_string(),
        shape: Shape::Text {
            at: xform(label_s, 0.0),
            text: "UP".into(),
            height_mm: 2.2,
            anchor: TextAnchor::Center,
            rotation: 0.0,
        },
    });
}

fn emit_space_tags(
    plan_level: EntityId,
    ents: &[Rc<Entity>],
    display_units: &str,
    scale: f64,
    get: &impl Fn(EntityId) -> Option<Rc<Entity>>,
    out: &mut Vec<Item>,
) {
    // Collect spaces on this level.
    let mut spaces: Vec<(String, String, P2)> = Vec::new();
    for e in ents {
        if e.kind != "Space" || ref_prop(e, "level") != Some(plan_level) {
            continue;
        }
        let (Some(x), Some(y)) = (num_prop(e, "x"), num_prop(e, "y")) else { continue };
        let label = text_prop(e, "name").map(str::to_owned).unwrap_or_else(|| entity_name(e));
        spaces.push((entity_name(e), label, [x, y]));
    }
    if spaces.is_empty() {
        return;
    }

    // Collect walls on this level (centreline + half thickness) and SlabOpenings on Slabs of this level.
    let mut walls: Vec<(P2, P2, f64)> = Vec::new();
    let mut slab_levels: BTreeMap<EntityId, EntityId> = BTreeMap::new();
    for e in ents {
        match e.kind.as_str() {
            "Wall" if ref_prop(e, "level") == Some(plan_level) => {
                if let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                    (num_prop(e, "x1"), num_prop(e, "y1"), num_prop(e, "x2"), num_prop(e, "y2"))
                {
                    walls.push(([x1, y1], [x2, y2], wall_thickness(e, get) * 0.5));
                }
            }
            "Slab" => {
                if let Some(lid) = ref_prop(e, "level") {
                    slab_levels.insert(e.id, lid);
                }
            }
            _ => {}
        }
    }
    let mut slab_openings: Vec<Vec<P2>> = Vec::new();
    for e in ents {
        if e.kind == "SlabOpening" {
            if let Some(hid) = ref_prop(e, "host") {
                let host_lvl = slab_levels.get(&hid).copied().or_else(|| get(hid).and_then(|s| ref_prop(&s, "level")));
                if host_lvl == Some(plan_level) {
                    if let Some(b) = parse_boundary(e) {
                        slab_openings.push(b);
                    }
                }
            }
        }
    }

    let pts: Vec<P2> = spaces.iter().map(|(_, _, p)| *p).collect();
    let areas = space_net_areas(&walls, &slab_openings, &pts);
    let line_gap = (2.8 / scale.max(1e-6)).max(0.18);

    for ((ent_id, label, pt), net_area) in spaces.into_iter().zip(areas) {
        out.push(Item {
            layer: Layer::Annotation,
            entity: ent_id.clone(),
            shape: Shape::Text {
                at: [pt[0], pt[1] + line_gap * 0.5],
                text: label,
                height_mm: 2.8,
                anchor: TextAnchor::Center,
                rotation: 0.0,
            },
        });
        if let Some(a) = net_area {
            out.push(Item {
                layer: Layer::Annotation,
                entity: ent_id,
                shape: Shape::Text {
                    at: [pt[0], pt[1] - line_gap * 0.6],
                    text: format_area(a, display_units),
                    height_mm: 2.2,
                    anchor: TextAnchor::Center,
                    rotation: 0.0,
                },
            });
        }
    }
}

fn emit_plan_grids(ents: &[Rc<Entity>], scale: f64, out: &mut Vec<Item>) {
    let bubble_r = 3.5 / scale.max(1e-6); // 3.5 mm paper radius
    for e in ents {
        if e.kind != "Grid" {
            continue;
        }
        let (Some(x1), Some(y1), Some(x2), Some(y2)) =
            (num_prop(e, "x1"), num_prop(e, "y1"), num_prop(e, "x2"), num_prop(e, "y2"))
        else {
            continue;
        };
        let len = (x2 - x1).hypot(y2 - y1);
        if !(len > 1e-6) {
            continue;
        }
        let (ux, uy) = ((x2 - x1) / len, (y2 - y1) / len);
        let ent = entity_name(e);
        let label = text_prop(e, "label").map(str::to_owned).unwrap_or_else(|| ent.clone());
        let bubble_c = [x2 + ux * bubble_r, y2 + uy * bubble_r];

        out.push(Item {
            layer: Layer::Grid,
            entity: ent.clone(),
            shape: Shape::Lines(vec![[[x1, y1], [x2, y2]]]),
        });
        out.push(Item {
            layer: Layer::Grid,
            entity: ent.clone(),
            shape: Shape::Circle { center: bubble_c, radius: bubble_r, fill: None },
        });
        out.push(Item {
            layer: Layer::Grid,
            entity: ent,
            shape: Shape::Text {
                at: bubble_c,
                text: label,
                height_mm: 2.8,
                anchor: TextAnchor::Center,
                rotation: 0.0,
            },
        });
    }
}

fn emit_section_callouts(ents: &[Rc<Entity>], scale: f64, out: &mut Vec<Item>) {
    let bubble_r = 3.2 / scale.max(1e-6);
    for e in ents {
        if e.kind != "Scene" {
            continue;
        }
        let line_pts = text_prop(e, "view").and_then(|v| {
            let rest = v.strip_prefix("section:")?;
            let head = rest.split(';').next().unwrap_or(rest);
            let parts: Vec<f64> = head.split(',').take(4).map(|s| s.parse::<f64>().ok()).collect::<Option<_>>()?;
            (parts.len() == 4 && parts.iter().all(|x| x.is_finite())).then_some(([parts[0], parts[1]], [parts[2], parts[3]]))
        });
        let Some((p0, p1)) = line_pts else { continue };
        let len = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
        if !(len > 1e-6) {
            continue;
        }
        let (ux, uy) = ((p1[0] - p0[0]) / len, (p1[1] - p0[1]) / len);
        let (lx, ly) = (-uy, ux); // Section view looks to the left of p0 -> p1.
        let ent = entity_name(e);
        let label = text_prop(e, "name").map(str::to_owned).unwrap_or_else(|| ent.clone());
        let mut prims: Vec<SymbolPrim> = Vec::new();
        prims.push(SymbolPrim::Line([p0, p1]));
        for (end, sign) in [(p0, -1.0), (p1, 1.0)] {
            let bc = [end[0] + ux * sign * bubble_r, end[1] + uy * sign * bubble_r];
            prims.push(SymbolPrim::Circle { center: bc, radius: bubble_r, fill: None });
            // View direction arrow triangle pointing along left normal.
            let tip = [bc[0] + lx * (bubble_r * 1.6), bc[1] + ly * (bubble_r * 1.6)];
            let b_l = [bc[0] - ux * (bubble_r * 0.6) + lx * bubble_r, bc[1] - uy * (bubble_r * 0.6) + ly * bubble_r];
            let b_r = [bc[0] + ux * (bubble_r * 0.6) + lx * bubble_r, bc[1] + uy * (bubble_r * 0.6) + ly * bubble_r];
            prims.push(SymbolPrim::Polygon { pts: vec![tip, b_l, b_r], filled: true });
            prims.push(SymbolPrim::Text {
                at: bc,
                text: label.clone(),
                height_mm: 2.5,
                anchor: TextAnchor::Center,
                rotation: 0.0,
            });
        }
        out.push(Item {
            layer: Layer::Annotation,
            entity: ent,
            shape: Shape::Symbol {
                symbol_type: "section_callout".into(),
                origin: [(p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5],
                rotation: uy.atan2(ux),
                primitives: prims,
            },
        });
    }
}

/// Emits elevation & section annotations: `Level` datum markers (`+0.00`, `+3.00`, …) on
/// `Layer::Annotation` and perpendicular vertical `Grid` lines/bubbles on `Layer::Grid`.
pub(crate) fn collect_vertical_annotations(
    view: &ViewSpec,
    ents: &[Rc<Entity>],
    geom_u_bounds: Option<(f64, f64)>,
    geom_z_bounds: Option<(f64, f64)>,
    display_units: &str,
) -> Vec<Item> {
    if matches!(view.kind, ViewKind::Plan { .. }) {
        return Vec::new();
    }
    let scale = view.paper_scale();
    let (u_min, u_max) = geom_u_bounds.unwrap_or((0.0, 4.0));
    let mut out = Vec::new();

    // 1. Level datum markers on ANNOTATION layer.
    if view.allows_kind("Level") {
        let mut levels: Vec<(f64, String)> = ents
            .iter()
            .filter(|e| e.kind == "Level")
            .filter_map(|e| Some((num_prop(e, "elevation")?, entity_name(e))))
            .collect();
        levels.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let arm_start = u_max + (3.0 / scale.max(1e-6)).max(0.25);
        let arm_end = arm_start + (16.0 / scale.max(1e-6)).max(1.4);
        let mark_u = arm_start + (3.5 / scale.max(1e-6)).max(0.3);
        let tri_h = (2.2 / scale.max(1e-6)).max(0.18);
        let text_dy = (1.8 / scale.max(1e-6)).max(0.16);
        let text_u = mark_u + (3.0 / scale.max(1e-6)).max(0.25);
        for (z, name) in levels {
            let elev_txt = format_elevation(z, display_units);
            let label = format!("{name} {elev_txt}");
            let prims = vec![
                SymbolPrim::Line([[arm_start, z], [arm_end, z]]),
                SymbolPrim::Line([[mark_u - tri_h * 0.7, z + tri_h], [mark_u + tri_h * 0.7, z + tri_h]]),
                SymbolPrim::Line([[mark_u - tri_h * 0.7, z + tri_h], [mark_u, z]]),
                SymbolPrim::Line([[mark_u + tri_h * 0.7, z + tri_h], [mark_u, z]]),
                SymbolPrim::Text {
                    at: [text_u, z + text_dy],
                    text: label,
                    height_mm: 2.4,
                    anchor: TextAnchor::Left,
                    rotation: 0.0,
                },
            ];
            out.push(Item {
                layer: Layer::Annotation,
                entity: String::new(),
                shape: Shape::Symbol {
                    symbol_type: "level_datum".into(),
                    origin: [mark_u, z],
                    rotation: 0.0,
                    primitives: prims,
                },
            });
        }
    }

    // 2. Vertical Grid lines & bubbles for grids perpendicular to the view plane.
    if view.allows_kind("Grid") {
        let [f, r, _] = super::frame(&view.ortho());
        let (z_min, z_max) = geom_z_bounds.unwrap_or((0.0, 3.0));
        let bubble_r = 3.5 / scale.max(1e-6);
        let z_lo = z_min - 0.5;
        let z_hi = z_max + 0.9;
        let _ = u_min;
        for e in ents {
            if e.kind != "Grid" {
                continue;
            }
            let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                (num_prop(e, "x1"), num_prop(e, "y1"), num_prop(e, "x2"), num_prop(e, "y2"))
            else {
                continue;
            };
            let len = (x2 - x1).hypot(y2 - y1);
            if !(len > 1e-6) {
                continue;
            }
            let (gx, gy) = ((x2 - x1) / len, (y2 - y1) / len);
            // Project grid only if roughly parallel to viewing direction `f` (perpendicular to view plane `r`).
            let along_f = (gx * f.x + gy * f.y).abs();
            let along_r = (gx * r.x + gy * r.y).abs();
            if along_f < 0.7 || along_r > 0.7 {
                continue;
            }
            let mid = Point3::new(0.5 * (x1 + x2), 0.5 * (y1 + y2), 0.0);
            let u = view.project(mid)[0];
            let ent = entity_name(e);
            let label = text_prop(e, "label").map(str::to_owned).unwrap_or_else(|| ent.clone());
            let bc = [u, z_hi + bubble_r];
            out.push(Item {
                layer: Layer::Grid,
                entity: ent.clone(),
                shape: Shape::Lines(vec![[[u, z_lo], [u, z_hi]]]),
            });
            out.push(Item {
                layer: Layer::Grid,
                entity: ent.clone(),
                shape: Shape::Circle { center: bc, radius: bubble_r, fill: None },
            });
            out.push(Item {
                layer: Layer::Grid,
                entity: ent,
                shape: Shape::Text {
                    at: bc,
                    text: label,
                    height_mm: 2.8,
                    anchor: TextAnchor::Center,
                    rotation: 0.0,
                },
            });
        }
    }

    out
}

/// Builds `DIMENSION` items supporting witness-line `offset`, continuous `chain` dimensions, and
/// `Site.display_units` formatting.
pub(crate) fn dimension_items_with_units(
    view: &ViewSpec,
    dims: impl Iterator<Item = EntityId>,
    display_units: &str,
    get: impl Fn(EntityId) -> Option<Rc<Entity>>,
) -> Vec<Item> {
    let resolve_point = |id: EntityId| -> Option<Point3> {
        let t = get(id)?;
        let n = |k: &str, default: Option<f64>| match t.props.get(k) {
            Some(Value::Num(x)) if x.is_finite() => Some(*x),
            None => default,
            _ => None,
        };
        Some(Point3::new(n("x", None)?, n("y", None)?, n("z", Some(0.0))?))
    };

    let mut out = Vec::new();
    for id in dims {
        let Some(e) = get(id) else { continue };
        if e.kind != "Dimension" || !matches!(e.props.get("view"), Some(Value::Text(t)) if *t == view.text) {
            continue;
        }
        let ent = entity_name(&e);
        let offset = num_prop(&e, "offset").unwrap_or(0.0);

        // Chain dimension: continuous segments along sorted points in `chain`.
        if let Some(Value::List(chain_refs)) = e.props.get("chain") {
            let mut pts: Vec<Point3> = chain_refs
                .iter()
                .filter_map(|v| match v {
                    Value::Ref(pid) => resolve_point(*pid),
                    _ => None,
                })
                .collect();
            if pts.len() >= 2 {
                // Sort along the projected chord from first to last chain point.
                let p0 = view.project(pts[0]);
                let p1 = view.project(*pts.last().unwrap());
                let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
                let len = dx.hypot(dy);
                if len > 1e-9 {
                    let (ux, uy) = (dx / len, dy / len);
                    pts.sort_by(|a, b| {
                        let pa = view.project(*a);
                        let pb = view.project(*b);
                        let ta = (pa[0] - p0[0]) * ux + (pa[1] - p0[1]) * uy;
                        let tb = (pb[0] - p0[0]) * ux + (pb[1] - p0[1]) * uy;
                        ta.total_cmp(&tb)
                    });
                }
                for w in pts.windows(2) {
                    let d = (w[1] - w[0]).norm();
                    let text = format_length(d, display_units);
                    let pa = view.project(w[0]);
                    let pb = view.project(w[1]);
                    let shape = if offset.abs() > 1e-9 {
                        Shape::OffsetDimension { a: pa, b: pb, offset, text }
                    } else {
                        Shape::Dimension { a: pa, b: pb, text }
                    };
                    out.push(Item { layer: Layer::Dimension, entity: ent.clone(), shape });
                }
                continue;
            }
        }

        let (Some(a), Some(b)) =
            (ref_prop(&e, "a").and_then(resolve_point), ref_prop(&e, "b").and_then(resolve_point))
        else {
            continue;
        };
        let d = (b - a).norm();
        let text = format_length(d, display_units);
        let pa = view.project(a);
        let pb = view.project(b);
        let shape = if offset.abs() > 1e-9 {
            Shape::OffsetDimension { a: pa, b: pb, offset, text }
        } else {
            Shape::Dimension { a: pa, b: pb, text }
        };
        out.push(Item { layer: Layer::Dimension, entity: ent, shape });
    }
    out
}

/// Silence unused import warning when TAU is referenced elsewhere.
#[allow(dead_code)]
const _TAU_REF: f64 = TAU;
