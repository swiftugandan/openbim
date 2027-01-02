//! Architectural 2D symbology, `PlanRepr` policy, and automatic annotations (`spec/cli.md`, `spec/schema.md`).
//!
//! Emits format-agnostic [`Item`] primitives on `SYMBOL`, `GRID`, `HIDDEN`, `DIMENSION`, and
//! `ANNOTATION` layers so SVG, DXF, PDF, and Vector IR JSON achieve 100% parity.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{FRAC_PI_2, PI};
use std::sync::Arc;

use bim_doc::{Document, Entity, EntityId, Value};
use bim_geom::Point3;
use bim_schema::{kind_plan_repr, PlanRepr};

use super::auto_dim::extend_grid_for_auto_dims;
use super::ir::{format_area, format_datum_elevation, format_length};
use super::layout::{LayoutHints, OpeningTagHint, SpaceHint, StairLabelHint};
use super::rooms::space_rooms;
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

fn eff_text_prop<'a>(e: &'a Entity, key: &str, get: &impl Fn(EntityId) -> Option<Arc<Entity>>) -> Option<String> {
    text_prop(e, key).map(str::to_owned).or_else(|| {
        ref_prop(e, "product")
            .filter(|&pid| pid != e.id)
            .and_then(get)
            .and_then(|p| text_prop(&p, key).map(str::to_owned))
    })
}

/// Resolve deterministic opening tags (`D01`, `D02`, … for doors; `W01`, `W02`, … for windows).
///
/// Honors any explicit non-empty `Opening.tag` authored directly on the entity (not inherited from
/// `Product`). Remaining openings are sorted deterministically by `(name, id)` and assigned the
/// lowest unused `{prefix}{n:02}` tag (`W` for `kind == "window"`, `D` otherwise). Identical rule to
/// `bim_arch::opening_tags`.
pub fn opening_tags(doc: &Document) -> BTreeMap<EntityId, String> {
    let all: Vec<Arc<Entity>> = doc.entities().filter(|e| e.kind == "Opening").cloned().map(Arc::new).collect();
    opening_tags_from(&all, &|id| doc.get(id).cloned().map(Arc::new))
}

pub(crate) fn opening_tags_from(
    openings_in: &[Arc<Entity>],
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
) -> BTreeMap<EntityId, String> {
    let mut openings: Vec<(String, EntityId, &Arc<Entity>)> = openings_in
        .iter()
        .filter(|e| e.kind == "Opening")
        .map(|e| (entity_name(e), e.id, e))
        .collect();
    openings.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));

    let mut used = BTreeSet::new();
    let mut out = BTreeMap::new();
    for (_, id, e) in &openings {
        if let Some(Value::Text(t)) = e.props.get("tag") {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                used.insert(trimmed.to_string());
                out.insert(*id, trimmed.to_string());
            }
        }
    }

    let mut next_d: usize = 1;
    let mut next_w: usize = 1;
    for (_, id, e) in &openings {
        if out.contains_key(id) {
            continue;
        }
        let kind = eff_text_prop(e, "kind", get).unwrap_or_else(|| "door".into());
        let (prefix, counter) = if kind == "window" { ("W", &mut next_w) } else { ("D", &mut next_d) };
        let tag = loop {
            let candidate = format!("{prefix}{:02}", *counter);
            *counter += 1;
            if used.insert(candidate.clone()) {
                break candidate;
            }
        };
        out.insert(*id, tag);
    }
    out
}

fn level_elevation(e: &Entity, key: &str, get: &impl Fn(EntityId) -> Option<Arc<Entity>>) -> Option<f64> {
    let lid = ref_prop(e, key)?;
    let lvl = get(lid)?;
    if lvl.kind != "Level" {
        return None;
    }
    num_prop(&lvl, "elevation")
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

/// Resolves `Site.display_units` (`"mm"` | `"m"` | `"ft-in"`, default `"mm"`).
pub(crate) fn display_units_from(sites: &[Arc<Entity>]) -> String {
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
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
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

fn furniture_has_symbol(e: &Entity, get: &impl Fn(EntityId) -> Option<Arc<Entity>>) -> bool {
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

/// Emits all plan-view architectural symbology and annotations (doors, windows, `D01`/`W01` opening
/// tags, stairs, stairwell void crosses, catalogue `plan_symbol`s, automatic `Space` room name +
/// net area tags, `Grid` lines/bubbles, `SectionMarker`s, and `Scene` section callouts) in
/// deterministic entity order, along with [`LayoutHints`] whose indices are offset by `base_idx`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_plan_items(
    view: &ViewSpec,
    ents: &[Arc<Entity>],
    display_units: &str,
    opening_tags: &BTreeMap<EntityId, String>,
    auto_grid_extent: Option<(P2, P2)>,
    base_idx: usize,
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
) -> (Vec<Item>, LayoutHints) {
    let ViewKind::Plan { level: plan_level, z: cut_z, level_z } = view.kind else {
        return (Vec::new(), LayoutHints::default());
    };
    let scale = view.paper_scale();
    let mut out = Vec::new();
    let mut hints = LayoutHints::default();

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

    // 2. Doors, windows (+ D01/W01 tag bubbles), catalogue furniture symbols, and stairs (UP / DN).
    for e in ents {
        if !view.allows_kind(&e.kind) {
            continue;
        }
        match e.kind.as_str() {
            "Opening" => emit_opening_plan(view, e, opening_tags, base_idx, get, &mut out, &mut hints),
            "Furniture" => emit_furniture_plan(view, e, get, &mut out),
            "StairFlight" => emit_stair_flight_plan(
                view,
                plan_level,
                level_z,
                cut_z,
                e,
                &stair_total_risers,
                base_idx,
                get,
                &mut out,
                &mut hints,
            ),
            "Stair" => {
                if !stair_total_risers.contains_key(&e.id) {
                    emit_standalone_stair_plan(view, plan_level, level_z, cut_z, e, base_idx, get, &mut out, &mut hints);
                }
            }
            _ => {}
        }
    }

    // 2b. Stairwell / SlabOpening void crosses on this level.
    if view.allows_kind("SlabOpening") {
        emit_slab_openings_plan(plan_level, ents, get, &mut out);
    }

    // 3. Automatic Space room name + net area tags (subtracting SlabOpenings on plan_level).
    if view.allows_kind("Space") {
        emit_space_tags(plan_level, ents, display_units, scale, base_idx, get, &mut out, &mut hints);
    }

    // 4. Grid lines & bubbles on GRID layer (light drafting grey, honoring Grid.bubbles).
    if view.allows_kind("Grid") {
        emit_plan_grids(ents, scale, auto_grid_extent, &mut out);
    }

    // 5. SectionMarker cut lines, directional view arrows, and callout bubbles (A / A201).
    if view.allows_kind("SectionMarker") {
        emit_section_markers(ents, scale, &mut out);
    }

    // 5b. DetailMarker crop boxes and callout bubbles (D1 / A301).
    if view.allows_kind("DetailMarker") && view.crop.is_none() {
        emit_detail_markers(view, ents, scale, &mut out);
    }

    // 6. Legacy section callout markers from Scene entities defining a section line.
    if view.allows_kind("Scene") {
        emit_section_callouts(ents, scale, &mut out);
    }

    (out, hints)
}

#[allow(clippy::too_many_arguments)]
fn emit_opening_plan(
    view: &ViewSpec,
    e: &Entity,
    opening_tags: &BTreeMap<EntityId, String>,
    base_idx: usize,
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
    out: &mut Vec<Item>,
    hints: &mut LayoutHints,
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
    let is_window = eff_text_prop(e, "kind", get).as_deref() == Some("window");
    let mut prims: Vec<SymbolPrim> = Vec::new();
    let mut preferred_sign = -1.0f64;
    let mut extra_perp = 0.0f64;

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
            extra_perp = sill_proj;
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
            entity: ent_name.clone(),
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
                preferred_sign = 1.0;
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
                preferred_sign = 1.0;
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
                preferred_sign = 1.0;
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
            entity: ent_name.clone(),
            shape: Shape::Symbol { symbol_type: "door".into(), origin, rotation: theta, primitives: prims },
        });
    }

    // Crisp D01 / W01 opening tag bubble on ANNOTATION layer (positioned by layout.rs).
    if let Some(tag) = opening_tags.get(&e.id) {
        let sc = view.paper_scale().max(1e-6);
        let r_mm = (tag.chars().count() as f64 * 0.68 + 0.55).max(2.5);
        let r_m = r_mm / sc;
        let wall_half_t = wall_t * 0.5 + extra_perp;
        let bubble_c = xform(offset + width * 0.5, preferred_sign * (wall_half_t + r_m + 1.2 / sc));
        let item_idx = base_idx + out.len();
        out.push(Item {
            layer: Layer::Annotation,
            entity: ent_name.clone(),
            shape: Shape::Symbol {
                symbol_type: "opening_tag".into(),
                origin: bubble_c,
                rotation: 0.0,
                primitives: vec![
                    SymbolPrim::Circle { center: bubble_c, radius: r_m, fill: Some("#ffffff".into()) },
                    SymbolPrim::Text {
                        at: bubble_c,
                        text: tag.clone(),
                        height_mm: 1.9,
                        anchor: TextAnchor::Center,
                        rotation: 0.0,
                    },
                ],
            },
        });
        hints.opening_tags.push(OpeningTagHint {
            entity: ent_name,
            item_idx,
            wall_mid_model: origin,
            host_dir: [ux, uy],
            host_normal: [lx, ly],
            preferred_sign,
            wall_half_t,
            radius_mm: r_mm,
        });
    }
}

fn emit_furniture_plan(
    view: &ViewSpec,
    e: &Entity,
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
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

#[allow(clippy::too_many_arguments)]
fn emit_stair_flight_plan(
    view: &ViewSpec,
    plan_level: EntityId,
    level_z: f64,
    cut_z: f64,
    e: &Entity,
    stair_total_risers: &BTreeMap<EntityId, u64>,
    base_idx: usize,
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
    out: &mut Vec<Item>,
    hints: &mut LayoutHints,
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
    let is_top_level = ref_prop(&stair, "top") == Some(plan_level);
    emit_stair_geometry(view, level_z, cut_z, is_top_level, &entity_name(e), x, y, z0, angle, width, risers, tread, rh, base_idx, out, hints);
}

#[allow(clippy::too_many_arguments)]
fn emit_standalone_stair_plan(
    view: &ViewSpec,
    plan_level: EntityId,
    level_z: f64,
    cut_z: f64,
    e: &Entity,
    base_idx: usize,
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
    out: &mut Vec<Item>,
    hints: &mut LayoutHints,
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
    let is_top_level = ref_prop(e, "top") == Some(plan_level);
    emit_stair_geometry(view, level_z, cut_z, is_top_level, &entity_name(e), x, y, zb, angle, width, risers, tread, rh, base_idx, out, hints);
}

#[allow(clippy::too_many_arguments)]
fn emit_stair_geometry(
    view: &ViewSpec,
    level_z: f64,
    cut_z: f64,
    is_top_level: bool,
    ent_name: &str,
    x: f64,
    y: f64,
    z0: f64,
    angle: f64,
    width: f64,
    risers: usize,
    tread: f64,
    rh: f64,
    base_idx: usize,
    out: &mut Vec<Item>,
    hints: &mut LayoutHints,
) {
    let z_top = z0 + risers as f64 * rh;
    let descending = z_top > z0 + 1e-4
        && z0 < level_z - 0.05
        && z_top <= level_z + 0.05
        && z_top >= level_z - if is_top_level { 0.35 } else { 0.25 };
    if !descending && !view.in_plan_range("StairFlight", z0, z_top) {
        return;
    }
    let (ca, sa) = (angle.cos(), angle.sin());
    let (lx, ly) = (-sa, ca);
    let hw = width * 0.5;
    let run_len = risers as f64 * tread;
    let xform = |s: f64, l: f64| -> P2 { [x + s * ca + l * lx, y + s * sa + l * ly] };

    if descending {
        let mut sym_prims: Vec<SymbolPrim> = Vec::new();
        // Side stringers and full descending treads drawn solid below the upper-floor cut plane.
        sym_prims.push(SymbolPrim::Line([xform(0.0, -hw), xform(run_len, -hw)]));
        sym_prims.push(SymbolPrim::Line([xform(0.0, hw), xform(run_len, hw)]));
        for k in 0..=risers {
            let sk = k as f64 * tread;
            sym_prims.push(SymbolPrim::Line([xform(sk, -hw), xform(sk, hw)]));
        }
        // Centerline DN arrow pointing downhill from top nosing (s = run_len) toward bottom (s = 0).
        let arrow_start = (run_len - tread * 0.35).max(run_len * 0.75);
        let arrow_end = (tread * 0.45).min(run_len * 0.25);
        let head_len = (tread * 0.45).min(width * 0.22);
        let head_w = (width * 0.14).min(0.14);
        sym_prims.push(SymbolPrim::Line([xform(arrow_start, 0.0), xform(arrow_end, 0.0)]));
        sym_prims.push(SymbolPrim::Line([xform(arrow_end, 0.0), xform(arrow_end + head_len, head_w)]));
        sym_prims.push(SymbolPrim::Line([xform(arrow_end, 0.0), xform(arrow_end + head_len, -head_w)]));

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
        let label_s = (arrow_start - (arrow_start - arrow_end) * 0.3).max(arrow_end + head_len * 0.8).min(run_len - 0.1);
        let anchor_model = xform(label_s, 0.0);
        let item_idx = base_idx + out.len();
        out.push(Item {
            layer: Layer::Annotation,
            entity: ent_name.to_string(),
            shape: Shape::Text {
                at: anchor_model,
                text: "DN".into(),
                height_mm: 2.2,
                anchor: TextAnchor::Center,
                rotation: 0.0,
            },
        });
        hints.stair_labels.push(StairLabelHint {
            entity: ent_name.to_string(),
            item_idx,
            anchor_model,
            run_dir: [ca, sa],
            run_perp: [lx, ly],
            text: "DN".into(),
            height_mm: 2.2,
            half_run: run_len * 0.5,
        });
        return;
    }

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
    let anchor_model = xform(label_s, 0.0);
    let item_idx = base_idx + out.len();
    out.push(Item {
        layer: Layer::Annotation,
        entity: ent_name.to_string(),
        shape: Shape::Text {
            at: anchor_model,
            text: "UP".into(),
            height_mm: 2.2,
            anchor: TextAnchor::Center,
            rotation: 0.0,
        },
    });
    hints.stair_labels.push(StairLabelHint {
        entity: ent_name.to_string(),
        item_idx,
        anchor_model,
        run_dir: [ca, sa],
        run_perp: [lx, ly],
        text: "UP".into(),
        height_mm: 2.2,
        half_run: run_len * 0.5,
    });
}

/// Emits perimeter + diagonal void cross lines across every `SlabOpening` on `plan_level`.
fn emit_slab_openings_plan(
    plan_level: EntityId,
    ents: &[Arc<Entity>],
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
    out: &mut Vec<Item>,
) {
    let mut slab_levels: BTreeMap<EntityId, EntityId> = BTreeMap::new();
    for e in ents {
        if e.kind == "Slab" {
            if let Some(lid) = ref_prop(e, "level") {
                slab_levels.insert(e.id, lid);
            }
        }
    }
    for e in ents {
        if e.kind != "SlabOpening" {
            continue;
        }
        let Some(hid) = ref_prop(e, "host") else { continue };
        let host_lvl = slab_levels.get(&hid).copied().or_else(|| get(hid).and_then(|s| ref_prop(&s, "level")));
        if host_lvl != Some(plan_level) {
            continue;
        }
        let Some(pts) = parse_boundary(e) else { continue };
        let n = pts.len();
        if n < 3 {
            continue;
        }
        let mut prims: Vec<SymbolPrim> = Vec::with_capacity(n + 4);
        let (mut cx, mut cy) = (0.0, 0.0);
        let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for i in 0..n {
            prims.push(SymbolPrim::Line([pts[i], pts[(i + 1) % n]]));
            cx += pts[i][0];
            cy += pts[i][1];
            x0 = x0.min(pts[i][0]);
            y0 = y0.min(pts[i][1]);
            x1 = x1.max(pts[i][0]);
            y1 = y1.max(pts[i][1]);
        }
        if n == 4 {
            prims.push(SymbolPrim::Line([pts[0], pts[2]]));
            prims.push(SymbolPrim::Line([pts[1], pts[3]]));
        } else if x1 > x0 + 1e-6 && y1 > y0 + 1e-6 {
            let rings = [pts];
            let (dx, dy) = (x1 - x0, y1 - y0);
            let len = dx.hypot(dy);
            let t1 = [dx / len, dy / len];
            let n1 = [-t1[1], t1[0]];
            let c1 = x0 * n1[0] + y0 * n1[1];
            for seg in super::clip_line(&rings, n1, t1, c1) {
                prims.push(SymbolPrim::Line(seg));
            }
            let t2 = [dx / len, -dy / len];
            let n2 = [-t2[1], t2[0]];
            let c2 = x0 * n2[0] + y1 * n2[1];
            for seg in super::clip_line(&rings, n2, t2, c2) {
                prims.push(SymbolPrim::Line(seg));
            }
        }
        out.push(Item {
            layer: Layer::Symbol,
            entity: entity_name(e),
            shape: Shape::Symbol {
                symbol_type: "stair_void".into(),
                origin: [cx / n as f64, cy / n as f64],
                rotation: 0.0,
                primitives: prims,
            },
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_space_tags(
    plan_level: EntityId,
    ents: &[Arc<Entity>],
    display_units: &str,
    scale: f64,
    base_idx: usize,
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
    out: &mut Vec<Item>,
    hints: &mut LayoutHints,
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
    let (mut b_lo, mut b_hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for e in ents {
        match e.kind.as_str() {
            "Wall" if ref_prop(e, "level") == Some(plan_level) => {
                if let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                    (num_prop(e, "x1"), num_prop(e, "y1"), num_prop(e, "x2"), num_prop(e, "y2"))
                {
                    let ht = wall_thickness(e, get) * 0.5;
                    walls.push(([x1, y1], [x2, y2], ht));
                    for p in [[x1 - ht, y1 - ht], [x1 + ht, y1 + ht], [x2 - ht, y2 - ht], [x2 + ht, y2 + ht]] {
                        b_lo[0] = b_lo[0].min(p[0]);
                        b_lo[1] = b_lo[1].min(p[1]);
                        b_hi[0] = b_hi[0].max(p[0]);
                        b_hi[1] = b_hi[1].max(p[1]);
                    }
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
    if b_lo[0].is_finite() {
        hints.building_bounds_model = Some([b_lo, b_hi]);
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
    let rooms = space_rooms(&walls, &slab_openings, &pts);
    let line_gap = (2.8 / scale.max(1e-6)).max(0.18);

    for ((ent_id, label, pt), room_info) in spaces.into_iter().zip(rooms) {
        let name_idx = base_idx + out.len();
        out.push(Item {
            layer: Layer::Annotation,
            entity: ent_id.clone(),
            shape: Shape::Text {
                at: [pt[0], pt[1] + line_gap * 0.5],
                text: label.clone(),
                height_mm: 2.8,
                anchor: TextAnchor::Center,
                rotation: 0.0,
            },
        });
        let (room_poly, area_idx, area_text) = if let Some((poly, _gross, net_area)) = room_info {
            let txt = format_area(net_area, display_units);
            let a_idx = base_idx + out.len();
            out.push(Item {
                layer: Layer::Annotation,
                entity: ent_id.clone(),
                shape: Shape::Text {
                    at: [pt[0], pt[1] - line_gap * 0.6],
                    text: txt.clone(),
                    height_mm: 2.2,
                    anchor: TextAnchor::Center,
                    rotation: 0.0,
                },
            });
            (Some(poly), Some(a_idx), Some(txt))
        } else {
            (None, None, None)
        };
        hints.spaces.push(SpaceHint {
            entity: ent_id,
            name_idx,
            area_idx,
            anchor_model: pt,
            line_gap_m: line_gap,
            room_poly,
            label_text: label,
            area_text,
        });
    }
}

fn grid_bubble_flags(e: &Entity) -> (bool, bool) {
    match text_prop(e, "bubbles").map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("start") => (true, false),
        Some("end") => (false, true),
        _ => (true, true), // "both" default per spec/schema.md
    }
}

fn emit_plan_grids(
    ents: &[Arc<Entity>],
    scale: f64,
    auto_grid_extent: Option<(P2, P2)>,
    out: &mut Vec<Item>,
) {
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
        let (p0, p1) = match auto_grid_extent {
            Some((lo, hi)) => extend_grid_for_auto_dims([x1, y1], [x2, y2], lo, hi, bubble_r),
            None => ([x1, y1], [x2, y2]),
        };
        let len = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
        if !(len > 1e-6) {
            continue;
        }
        let (ux, uy) = ((p1[0] - p0[0]) / len, (p1[1] - p0[1]) / len);
        let ent = entity_name(e);
        let label = text_prop(e, "label").map(str::to_owned).unwrap_or_else(|| ent.clone());
        let (show_start, show_end) = grid_bubble_flags(e);

        out.push(Item {
            layer: Layer::Grid,
            entity: ent.clone(),
            shape: Shape::Lines(vec![[p0, p1]]),
        });
        for (enabled, bc) in [
            (show_start, [p0[0] - ux * bubble_r, p0[1] - uy * bubble_r]),
            (show_end, [p1[0] + ux * bubble_r, p1[1] + uy * bubble_r]),
        ] {
            if !enabled {
                continue;
            }
            out.push(Item {
                layer: Layer::Grid,
                entity: ent.clone(),
                shape: Shape::Circle { center: bc, radius: bubble_r, fill: Some("#ffffff".into()) },
            });
            out.push(Item {
                layer: Layer::Grid,
                entity: ent.clone(),
                shape: Shape::Text {
                    at: bc,
                    text: label.clone(),
                    height_mm: 2.8,
                    anchor: TextAnchor::Center,
                    rotation: 0.0,
                },
            });
        }
    }
}

/// Emits ISO cutting-plane `SectionMarker` symbols on plans: dashed/chain cut line, heavy end
/// ticks, directional view arrows (`direction`: `left`/`right`, default `left`), and white-filled
/// callout bubbles (`A / A201` with horizontal divider bar, or `A`).
fn emit_section_markers(ents: &[Arc<Entity>], scale: f64, out: &mut Vec<Item>) {
    let sc = scale.max(1e-6);
    for e in ents {
        if e.kind != "SectionMarker" {
            continue;
        }
        let (Some(x1), Some(y1), Some(x2), Some(y2)) =
            (num_prop(e, "x1"), num_prop(e, "y1"), num_prop(e, "x2"), num_prop(e, "y2"))
        else {
            continue;
        };
        let p0 = [x1, y1];
        let p1 = [x2, y2];
        let len = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
        if !(len > 1e-6) {
            continue;
        }
        let (ux, uy) = ((p1[0] - p0[0]) / len, (p1[1] - p0[1]) / len);
        let dir = text_prop(e, "direction").unwrap_or("left").trim();
        let (nx, ny) = if dir.eq_ignore_ascii_case("right") {
            (uy, -ux)
        } else {
            (-uy, ux)
        };
        let ent = entity_name(e);
        let label = text_prop(e, "label")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| ent.clone());
        let sheet_ref = text_prop(e, "sheet_ref").map(str::trim).filter(|s| !s.is_empty());
        let bubble_r = if sheet_ref.is_some() { 4.5 / sc } else { 3.6 / sc };

        let mut prims: Vec<SymbolPrim> = Vec::new();
        // Chain (long-dash / gap / short-dash / gap) cutting-plane line along p0 -> p1.
        let dash = 5.0 / sc;
        let gap = 1.6 / sc;
        let short = 1.2 / sc;
        let mut s = 0.0;
        let mut is_long = true;
        while s < len - 1e-6 {
            let seg_len = if is_long { dash } else { short };
            let s_end = (s + seg_len).min(len);
            prims.push(SymbolPrim::Line([
                [p0[0] + ux * s, p0[1] + uy * s],
                [p0[0] + ux * s_end, p0[1] + uy * s_end],
            ]));
            s = s_end + gap;
            is_long = !is_long;
        }
        // Short perpendicular end ticks pointing into the view direction.
        let tick = 3.2 / sc;
        for end in [p0, p1] {
            prims.push(SymbolPrim::Line([end, [end[0] + nx * tick, end[1] + ny * tick]]));
        }
        // Callout bubbles and directional arrow pointers at both ends.
        for (end, sign) in [(p0, -1.0), (p1, 1.0)] {
            let bc = [end[0] + ux * sign * bubble_r, end[1] + uy * sign * bubble_r];
            // Arrow triangle emitted before white-filled bubble so it hugs the circle cleanly.
            let tip = [bc[0] + nx * (bubble_r * 1.65), bc[1] + ny * (bubble_r * 1.65)];
            let b_l = [bc[0] - ux * (bubble_r * 0.72) + nx * (bubble_r * 0.72), bc[1] - uy * (bubble_r * 0.72) + ny * (bubble_r * 0.72)];
            let b_r = [bc[0] + ux * (bubble_r * 0.72) + nx * (bubble_r * 0.72), bc[1] + uy * (bubble_r * 0.72) + ny * (bubble_r * 0.72)];
            prims.push(SymbolPrim::Polygon { pts: vec![tip, b_l, b_r], filled: true });
            prims.push(SymbolPrim::Circle { center: bc, radius: bubble_r, fill: Some("#ffffff".into()) });
            if let Some(sr) = sheet_ref {
                prims.push(SymbolPrim::Line([[bc[0] - bubble_r, bc[1]], [bc[0] + bubble_r, bc[1]]]));
                prims.push(SymbolPrim::Text {
                    at: [bc[0], bc[1] + bubble_r * 0.44],
                    text: label.clone(),
                    height_mm: 2.5,
                    anchor: TextAnchor::Center,
                    rotation: 0.0,
                });
                prims.push(SymbolPrim::Text {
                    at: [bc[0], bc[1] - bubble_r * 0.44],
                    text: sr.to_string(),
                    height_mm: 1.85,
                    anchor: TextAnchor::Center,
                    rotation: 0.0,
                });
            } else {
                prims.push(SymbolPrim::Text {
                    at: bc,
                    text: label.clone(),
                    height_mm: 2.7,
                    anchor: TextAnchor::Center,
                    rotation: 0.0,
                });
            }
        }
        out.push(Item {
            layer: Layer::Annotation,
            entity: ent,
            shape: Shape::Symbol {
                symbol_type: "section_marker".into(),
                origin: [(p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5],
                rotation: uy.atan2(ux),
                primitives: prims,
            },
        });
    }
}

/// Emits dashed `DetailMarker` crop boxes + leader + white-filled callout bubbles (`D1 / A301`
/// with horizontal divider bar, matching `SectionMarker`) on parent views.
fn emit_detail_markers(view: &ViewSpec, ents: &[Arc<Entity>], scale: f64, out: &mut Vec<Item>) {
    let sc = scale.max(1e-6);
    for e in ents {
        if e.kind != "DetailMarker" {
            continue;
        }
        let Some(mview) = text_prop(e, "view").map(str::trim) else {
            continue;
        };
        let (base_part, _) = super::split_view_options(mview);
        let base_head = match base_part.split_once(':') {
            Some((k, arg)) => {
                let (head, _) = super::split_comma_options(arg);
                format!("{k}:{head}")
            }
            None => base_part.to_string(),
        };
        if base_head != view.text {
            continue;
        }
        let (Some(x), Some(y), Some(w), Some(h)) =
            (num_prop(e, "x"), num_prop(e, "y"), num_prop(e, "w"), num_prop(e, "h"))
        else {
            continue;
        };
        if !(w > 1e-6 && h > 1e-6) {
            continue;
        }
        let ent = entity_name(e);
        let label = text_prop(e, "label")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| ent.clone());
        let sheet_ref = text_prop(e, "sheet_ref").map(str::trim).filter(|s| !s.is_empty());
        let bubble_r = if sheet_ref.is_some() { 4.5 / sc } else { 3.6 / sc };

        let mut prims: Vec<SymbolPrim> = Vec::new();
        let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        let dash = 2.6 / sc;
        let gap = 1.4 / sc;
        for i in 0..4 {
            let p0 = corners[i];
            let p1 = corners[(i + 1) % 4];
            let len = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
            if len <= 1e-6 {
                continue;
            }
            let (ux, uy) = ((p1[0] - p0[0]) / len, (p1[1] - p0[1]) / len);
            let mut s = 0.0;
            while s < len - 1e-6 {
                let s_end = (s + dash).min(len);
                prims.push(SymbolPrim::Line([
                    [p0[0] + ux * s, p0[1] + uy * s],
                    [p0[0] + ux * s_end, p0[1] + uy * s_end],
                ]));
                s = s_end + gap;
            }
        }
        let stub = 4.5 / sc;
        let anchor = [x + w, y + h];
        let bc = [
            anchor[0] + stub + bubble_r * std::f64::consts::FRAC_1_SQRT_2,
            anchor[1] + stub + bubble_r * std::f64::consts::FRAC_1_SQRT_2,
        ];
        let dir_x = bc[0] - anchor[0];
        let dir_y = bc[1] - anchor[1];
        let dlen = dir_x.hypot(dir_y).max(1e-6);
        let edge_pt = [bc[0] - (dir_x / dlen) * bubble_r, bc[1] - (dir_y / dlen) * bubble_r];
        prims.push(SymbolPrim::Line([anchor, edge_pt]));
        prims.push(SymbolPrim::Circle { center: bc, radius: bubble_r, fill: Some("#ffffff".into()) });
        if let Some(sr) = sheet_ref {
            prims.push(SymbolPrim::Line([[bc[0] - bubble_r, bc[1]], [bc[0] + bubble_r, bc[1]]]));
            prims.push(SymbolPrim::Text {
                at: [bc[0], bc[1] + bubble_r * 0.44],
                text: label,
                height_mm: 2.5,
                anchor: TextAnchor::Center,
                rotation: 0.0,
            });
            prims.push(SymbolPrim::Text {
                at: [bc[0], bc[1] - bubble_r * 0.44],
                text: sr.to_string(),
                height_mm: 1.85,
                anchor: TextAnchor::Center,
                rotation: 0.0,
            });
        } else {
            prims.push(SymbolPrim::Text {
                at: bc,
                text: label,
                height_mm: 2.7,
                anchor: TextAnchor::Center,
                rotation: 0.0,
            });
        }

        out.push(Item {
            layer: Layer::Annotation,
            entity: ent,
            shape: Shape::Symbol {
                symbol_type: "detail_marker".into(),
                origin: [x + w * 0.5, y + h * 0.5],
                rotation: 0.0,
                primitives: prims,
            },
        });
    }
}

fn emit_section_callouts(ents: &[Arc<Entity>], scale: f64, out: &mut Vec<Item>) {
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

/// Emits elevation & section annotations: `Level` datum markers using `Level.name`
/// (`Ground Floor +0.000`, `First Floor +3.000`, …) on `Layer::Annotation` and perpendicular
/// vertical `Grid` lines/bubbles on `Layer::Grid`.
pub(crate) fn collect_vertical_annotations(
    view: &ViewSpec,
    ents: &[Arc<Entity>],
    geom_u_bounds: Option<(f64, f64)>,
    geom_z_bounds: Option<(f64, f64)>,
    display_units: &str,
) -> Vec<Item> {
    if matches!(view.kind, ViewKind::Plan { .. }) {
        return Vec::new();
    }
    let scale = view.paper_scale();
    let sc = scale.max(1e-6);
    let (u_min, u_max) = geom_u_bounds.unwrap_or((0.0, 4.0));
    let mut out = Vec::new();

    // 1. Level datum markers on ANNOTATION layer using Level.name (falling back to _name).
    if view.allows_kind("Level") {
        let mut levels: Vec<(f64, String, String)> = ents
            .iter()
            .filter(|e| e.kind == "Level")
            .filter_map(|e| {
                let z = num_prop(e, "elevation")?;
                let id_name = entity_name(e);
                let display = text_prop(e, "name")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| id_name.clone());
                Some((z, display, id_name))
            })
            .collect();
        levels.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
        let arm_start = u_max + (3.0 / sc).max(0.25);
        let mark_u = arm_start + (3.5 / sc).max(0.3);
        let tri_h = (2.4 / sc).max(0.18);
        let text_dy = (1.8 / sc).max(0.16);
        let text_u = mark_u + (3.0 / sc).max(0.25);
        for (z, display, id_name) in levels {
            let elev_txt = format_datum_elevation(z, display_units);
            let label = format!("{display} {elev_txt}");
            let est_w = (label.chars().count() as f64 * 1.55) / sc;
            let arm_end = (text_u + est_w).max(arm_start + (18.0 / sc).max(1.4));
            let prims = vec![
                SymbolPrim::Line([[arm_start, z], [arm_end, z]]),
                // Classic half-filled ISO level datum triangle sitting on the datum line.
                SymbolPrim::Line([[mark_u - tri_h * 0.7, z + tri_h], [mark_u + tri_h * 0.7, z + tri_h]]),
                SymbolPrim::Line([[mark_u - tri_h * 0.7, z + tri_h], [mark_u, z]]),
                SymbolPrim::Line([[mark_u + tri_h * 0.7, z + tri_h], [mark_u, z]]),
                SymbolPrim::Polygon {
                    pts: vec![[mark_u, z], [mark_u + tri_h * 0.7, z + tri_h], [mark_u, z + tri_h]],
                    filled: true,
                },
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
                entity: id_name,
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
            let (show_start, show_end) = grid_bubble_flags(e);
            out.push(Item {
                layer: Layer::Grid,
                entity: ent.clone(),
                shape: Shape::Lines(vec![[[u, z_lo], [u, z_hi]]]),
            });
            for (enabled, bc) in [
                (show_start, [u, z_lo - bubble_r]),
                (show_end, [u, z_hi + bubble_r]),
            ] {
                if !enabled {
                    continue;
                }
                out.push(Item {
                    layer: Layer::Grid,
                    entity: ent.clone(),
                    shape: Shape::Circle { center: bc, radius: bubble_r, fill: Some("#ffffff".into()) },
                });
                out.push(Item {
                    layer: Layer::Grid,
                    entity: ent.clone(),
                    shape: Shape::Text {
                        at: bc,
                        text: label.clone(),
                        height_mm: 2.8,
                        anchor: TextAnchor::Center,
                        rotation: 0.0,
                    },
                });
            }
        }
    }

    if view.allows_kind("DetailMarker") && view.crop.is_none() {
        emit_detail_markers(view, ents, scale, &mut out);
    }

    out
}

/// Builds `DIMENSION` items supporting witness-line `offset`, continuous `chain` dimensions, and
/// `Site.display_units` formatting.
pub(crate) fn dimension_items_with_units(
    view: &ViewSpec,
    dims: impl Iterator<Item = EntityId>,
    display_units: &str,
    get: impl Fn(EntityId) -> Option<Arc<Entity>>,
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
