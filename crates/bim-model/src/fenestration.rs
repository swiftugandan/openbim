//! Fenestration: `Opening` (doors and windows) and `CurtainWall` (spec/schema.md, "Openings").
//!
//! Every `Opening` subtracts its full-thickness box from its host wall (the wall builder reads the
//! [`crate::query::OpeningParams`] slot; this module never touches the wall) and compiles its own
//! multi-material element in the host wall's local frame `(s along the centreline from (x1,y1),
//! l to its left, z)`, lying inside the void:
//!
//! * `window`: a perimeter frame (`frame_width` × `frame_depth`, defaults 0.05 × min(0.10, wall
//!   thickness)) with `mullions_x` vertical and `mullions_y` horizontal mullions evenly spaced
//!   ([`PartRole::Frame`]) and a centred glazing pane per bay, 0.01 thick ([`PartRole::Glazing`]);
//! * `door` (any other `kind`): jambs and head ([`PartRole::Frame`]) and a centred leaf, 0.04 thick,
//!   between the jambs from the sill up to the head ([`PartRole::Leaf`]).
//!
//! Every part is a closed outward-oriented solid; parts touch but do not overlap. Materials:
//! glazing `glass_material` → the product's optical props → the product's `material` → built-in
//! glazing; frame `frame_material` → product `material` → built-in frame; leaf `leaf_material` →
//! product `material` / opaque optical props → built-in leaf. The glazing part comes first.
//!
//! T9.2 extends this module (threshold, swing/`open_angle`, handles, sill projection, curtain wall
//! per-part materials) behind the same [`build`] entry point.

use bim_doc::{Entity, Value};

use crate::build::{num, num_or, target, Built, Cx, Quantities};
use crate::material::{self, builtin, MaterialDef, PartRole};
use crate::mesh::{box_union, Aabb, Mesh};
use crate::query::{OpeningParams, WallInput};

/// Builds an `Opening` or a `CurtainWall` (the fenestration rows of the kind-dispatch table).
pub(crate) fn build(cx: &Cx, e: &Entity) -> Option<Built> {
    match e.kind.as_str() {
        "Opening" => opening(cx, e),
        "CurtainWall" => crate::arch::curtain_wall(cx, e).map(|(geom, mesh)| Built::new(e, Quantities::CurtainWall(geom), mesh)),
        _ => None,
    }
}

/// `n` evenly spaced interior positions in `(a, b)`.
fn even(a: f64, b: f64, n: usize) -> Vec<f64> {
    (1..=n).map(|k| a + (b - a) * k as f64 / (n + 1) as f64).collect()
}

/// A whole count prop (absent → 0), capped.
fn count(cx: &Cx, e: &Entity, key: &str) -> usize {
    match num_or(cx, e, key, 0.0) {
        Some(x) if x >= 0.0 => (x.floor() as usize).min(64),
        _ => 0,
    }
}

fn product_material(cx: &Cx, e: &Entity, fallback: &MaterialDef) -> Option<MaterialDef> {
    let p = target(cx, e, "product", "Product")?;
    material::material_entity(cx, p.props.get("material")).map(|m| MaterialDef::from_entity(&m, fallback))
}

fn product_optics(cx: &Cx, e: &Entity, fallback: &MaterialDef) -> Option<MaterialDef> {
    let p = target(cx, e, "product", "Product")?;
    MaterialDef::from_product_optics(&p, fallback)
}

/// Resolves one opening part's material (see the module docs).
fn part_material(cx: &Cx, e: &Entity, role: PartRole) -> MaterialDef {
    let fallback = builtin("Opening", role, None);
    let key = match role {
        PartRole::Glazing => "glass_material",
        PartRole::Leaf => "leaf_material",
        _ => "frame_material",
    };
    if let Some(m) = material::material_entity(cx, e.props.get(key)) {
        return MaterialDef::from_entity(&m, &fallback);
    }
    let found = match role {
        PartRole::Glazing => product_optics(cx, e, &fallback).or_else(|| product_material(cx, e, &fallback)),
        PartRole::Leaf => product_material(cx, e, &fallback)
            .or_else(|| product_optics(cx, e, &fallback).map(|m| MaterialDef { transmission: 0.0, ..m })),
        _ => product_material(cx, e, &fallback),
    };
    found.unwrap_or(fallback)
}

/// The opening's own multi-part element. Reads the opening's params and record, its product, its
/// host wall's inputs (not the host's solid) and its part materials.
fn opening(cx: &Cx, e: &Entity) -> Option<Built> {
    let p = cx.db.get::<OpeningParams>(&e.id).as_ref().clone()?;
    let host = cx.get(p.host).filter(|h| h.kind == "Wall")?;
    let w = cx.db.get::<WallInput>(&host.id).as_ref().clone()?;
    let slot = p.slot(&w);
    let (s0, s1, z0, z1) = (slot.s0, slot.s1, slot.z0, slot.z1);
    let (width, height) = (s1 - s0, z1 - z0);
    let fw = num(cx, e, "frame_width").filter(|&x| x > 0.0).unwrap_or(0.05).min(width / 4.0).min(height / 4.0);
    let fd = num(cx, e, "frame_depth").filter(|&x| x > 0.0).unwrap_or(0.10).min(w.t);
    let is_window = matches!(e.props.get("kind"), Some(Value::Text(k)) if k == "window");

    let mut frame: Vec<Aabb> = vec![
        Aabb { lo: [s0, -fd / 2.0, z0], hi: [s0 + fw, fd / 2.0, z1] },
        Aabb { lo: [s1 - fw, -fd / 2.0, z0], hi: [s1, fd / 2.0, z1] },
        Aabb { lo: [s0 + fw, -fd / 2.0, z1 - fw], hi: [s1 - fw, fd / 2.0, z1] },
    ];
    let mut infill: Vec<Aabb> = Vec::new();
    let infill_role;
    if is_window {
        frame.push(Aabb { lo: [s0 + fw, -fd / 2.0, z0], hi: [s1 - fw, fd / 2.0, z0 + fw] });
        let (ia, ib, ic, id) = (s0 + fw, s1 - fw, z0 + fw, z1 - fw);
        let mw = fw * 0.8;
        let xs = even(ia, ib, count(cx, e, "mullions_x"));
        let ys = even(ic, id, count(cx, e, "mullions_y"));
        for &x in &xs {
            frame.push(Aabb { lo: [x - mw / 2.0, -fd / 2.0, ic], hi: [x + mw / 2.0, fd / 2.0, id] });
        }
        for &y in &ys {
            frame.push(Aabb { lo: [ia, -fd / 2.0, y - mw / 2.0], hi: [ib, fd / 2.0, y + mw / 2.0] });
        }
        // Panes between mullion faces.
        let mut us = vec![ia];
        for &x in &xs {
            us.push(x - mw / 2.0);
            us.push(x + mw / 2.0);
        }
        us.push(ib);
        let mut vs = vec![ic];
        for &y in &ys {
            vs.push(y - mw / 2.0);
            vs.push(y + mw / 2.0);
        }
        vs.push(id);
        let gt = 0.01f64.min(fd / 2.0);
        for a in us.chunks(2) {
            for c in vs.chunks(2) {
                if a[1] - a[0] > 1e-6 && c[1] - c[0] > 1e-6 {
                    infill.push(Aabb { lo: [a[0], -gt / 2.0, c[0]], hi: [a[1], gt / 2.0, c[1]] });
                }
            }
        }
        infill_role = PartRole::Glazing;
    } else {
        let lt = 0.04f64.min(fd);
        if s1 - s0 - 2.0 * fw > 1e-6 && z1 - fw - z0 > 1e-6 {
            infill.push(Aabb { lo: [s0 + fw, -lt / 2.0, z0], hi: [s1 - fw, lt / 2.0, z1 - fw] });
        }
        infill_role = PartRole::Leaf;
    }

    let mut local = Mesh::default();
    let mut materials: Vec<MaterialDef> = Vec::new();
    // Infill first: glazing is the element's first (transmissive) part.
    for (role, boxes) in [(infill_role, &infill), (PartRole::Frame, &frame)] {
        if boxes.is_empty() {
            continue;
        }
        let mut part = Mesh::default();
        if role == PartRole::Glazing {
            // Panes are disjoint: each is its own closed box.
            for b in boxes.iter() {
                part.append(&box_union(std::slice::from_ref(b)).1);
            }
        } else {
            part = box_union(boxes).1;
        }
        if part.triangles.is_empty() {
            continue;
        }
        let def = part_material(cx, e, role);
        let id = materials.iter().position(|d| *d == def).unwrap_or_else(|| {
            materials.push(def);
            materials.len() - 1
        }) as u32;
        part.set_single_part(role, id);
        local.append(&part);
    }
    if local.triangles.is_empty() {
        return None;
    }
    let mesh = crate::build::place_wall_mesh(&w, local);
    Some(Built::with_materials(e, Quantities::None, mesh, materials))
}
