//! Fenestration: `Opening` (doors and windows) and `CurtainWall` (spec/schema.md, "Openings").
//!
//! Every `Opening` subtracts its full-thickness box from its host wall (the wall builder reads the
//! [`crate::query::OpeningParams`] slot; this module never touches the wall) and compiles its own
//! multi-material element in the host wall's local frame `(s along the centreline from (x1,y1),
//! l to its left, z)`:
//!
//! * `window`: perimeter frame (`frame_width` × `frame_depth`, defaults 0.05 × min(0.10, wall
//!   thickness)) plus optional projecting exterior sill (`sill_projection` extending outward on
//!   the `-l` side), `mullions_x` vertical and `mullions_y` horizontal mullions as separate
//!   non-overlapping solids ([`PartRole::Frame`]), and centred glazing panes, 0.01 thick
//!   ([`PartRole::Glazing`]).
//! * `door` (any other `kind`): jambs and head ([`PartRole::Frame`]), bottom threshold
//!   ([`PartRole::Threshold`]), recessed leaf ([`PartRole::Leaf`], 0.04 thick) rotated by
//!   `open_angle` around the hinge edge per `swing` (`left_in`, `right_in`, `left_out`,
//!   `right_out`, `double`, `sliding`, `fixed`), and lever handle hardware on both faces
//!   ([`PartRole::Handle`]).
//! * `CurtainWall`: unioned mullion grid ([`PartRole::Mullion`], `mullion_material`) and disjoint
//!   transmissive glass panels ([`PartRole::Glazing`], `glass_material`) on one combined indexed
//!   mesh with zero overlap.
//!
//! Every part is a closed outward-oriented solid; parts touch but do not overlap. Materials follow
//! spec/schema.md precedence:
//! - glazing: `glass_material` → product optical props → product `material` → built-in glazing;
//! - frame / threshold: `frame_material` → product `material` → built-in frame / threshold;
//! - leaf: `leaf_material` → product `material` → opaque product optical props → built-in leaf;
//! - handle: built-in steel hardware;
//! - curtain wall mullions: `mullion_material` → product `material` → built-in aluminium.
//! The glazing part comes first.

use bim_doc::{Entity, Value};
use bim_geom::Point3;

use crate::build::{elevation, num, num_or, prop, target, Built, Cx, Quantities};
use crate::material::{self, builtin, MaterialDef, PartRole};
use crate::mesh::{box_union, Aabb, Mesh};
use crate::query::{OpeningParams, WallInput};
use crate::{entity_name, CurtainWallGeom};

/// Most panels (bays along the wall × bays up it) of a curtain wall that is built.
const MAX_PANELS: usize = 1 << 16;

/// Builds an `Opening` or a `CurtainWall` (the fenestration rows of the kind-dispatch table).
pub(crate) fn build(cx: &Cx, e: &Entity) -> Option<Built> {
    match e.kind.as_str() {
        "Opening" => opening(cx, e),
        "CurtainWall" => curtain_wall(cx, e),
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

fn text_prop(cx: &Cx, e: &Entity, key: &str) -> Option<String> {
    match prop(cx, e, key) {
        Some(Value::Text(s)) => Some(s),
        _ => None,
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
    if role == PartRole::Handle {
        return fallback;
    }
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
        _ => product_material(cx, e, &fallback).filter(|m| m.transmission <= 0.0),
    };
    found.unwrap_or(fallback)
}

fn explicit_or_builtin(cx: &Cx, e: &Entity, key: &str, fallback: MaterialDef) -> MaterialDef {
    material::material_entity(cx, e.props.get(key))
        .map(|m| MaterialDef::from_entity(&m, &fallback))
        .unwrap_or(fallback)
}

/// Optional exterior relief head lintel spanning `[s0 - bearing, s1 + bearing]` (clamped to wall
/// length `[0, w_len]`), `[−wall_t/2 − 0.015, −wall_t/2]`, `[z1, z1 + lintel_height]`.
fn optional_head_lintel(cx: &Cx, e: &Entity, w_len: f64, wall_t: f64, s0: f64, s1: f64, z1: f64) -> Option<(Mesh, MaterialDef)> {
    if !matches!(prop(cx, e, "lintel"), Some(Value::Bool(true))) {
        return None;
    }
    let lh = num_or(cx, e, "lintel_height", 0.215).unwrap_or(0.215);
    if !(lh > 1e-4 && lh.is_finite()) {
        return None;
    }
    let bearing = 0.10;
    let ls0 = (s0 - bearing).max(0.0).min(s0);
    let ls1 = (s1 + bearing).min(w_len).max(s1);
    if ls1 - ls0 <= 1e-4 {
        return None;
    }
    let relief = 0.015;
    let mat = explicit_or_builtin(cx, e, "lintel_material", material::window_lintel_builtin());
    let mesh = single_box(Aabb {
        lo: [ls0, -wall_t / 2.0 - relief, z1],
        hi: [ls1, -wall_t / 2.0, z1 + lh],
    });
    Some((mesh, mat))
}

/// Interns `def` into `materials` and returns its local palette index.
fn intern_local(materials: &mut Vec<MaterialDef>, def: MaterialDef) -> u32 {
    materials.iter().position(|d| *d == def).unwrap_or_else(|| {
        materials.push(def);
        materials.len() - 1
    }) as u32
}

/// Appends `part` to `local` tagged with `role` and its resolved material.
fn push_part(local: &mut Mesh, materials: &mut Vec<MaterialDef>, mut part: Mesh, role: PartRole, def: MaterialDef) {
    if part.triangles.is_empty() {
        return;
    }
    let id = intern_local(materials, def);
    part.set_single_part(role, id);
    local.append(&part);
}

/// Builds a closed outward-oriented mesh for a single axis-aligned box.
fn single_box(b: Aabb) -> Mesh {
    let [x0, y0, z0] = b.lo;
    let [x1, y1, z1] = b.hi;
    if !(x1 > x0 && y1 > y0 && z1 > z0) {
        return Mesh::default();
    }
    let positions = vec![
        Point3::new(x0, y0, z0),
        Point3::new(x1, y0, z0),
        Point3::new(x1, y1, z0),
        Point3::new(x0, y1, z0),
        Point3::new(x0, y0, z1),
        Point3::new(x1, y0, z1),
        Point3::new(x1, y1, z1),
        Point3::new(x0, y1, z1),
    ];
    let triangles = vec![
        [0, 3, 2], [0, 2, 1], // -z
        [4, 5, 6], [4, 6, 7], // +z
        [0, 1, 5], [0, 5, 4], // -y
        [3, 7, 6], [3, 6, 2], // +y
        [0, 4, 7], [0, 7, 3], // -x
        [1, 2, 6], [1, 6, 5], // +x
    ];
    Mesh::new(positions, triangles)
}

/// Builds a closed outward-oriented genus-1 rectangular picture frame spanning
/// `[x0, x1] × [y0, y1] × [z0, z1]` with uniform member width `t` in the `(x, z)` plane.
fn rect_frame_mesh(x0: f64, x1: f64, y0: f64, y1: f64, z0: f64, z1: f64, t: f64) -> Mesh {
    if !(y1 > y0 && x1 > x0 && z1 > z0) {
        return Mesh::default();
    }
    if !(t > 0.0 && x1 - x0 > 2.0 * t && z1 - z0 > 2.0 * t) {
        return single_box(Aabb { lo: [x0, y0, z0], hi: [x1, y1, z1] });
    }
    let outer = [(x0, z0), (x1, z0), (x1, z1), (x0, z1)];
    let inner = [(x0 + t, z0 + t), (x1 - t, z0 + t), (x1 - t, z1 - t), (x0 + t, z1 - t)];
    let mut positions = Vec::with_capacity(16);
    for &(x, z) in &outer { positions.push(Point3::new(x, y0, z)); } // 0..4 front outer
    for &(x, z) in &inner { positions.push(Point3::new(x, y0, z)); } // 4..8 front inner
    for &(x, z) in &outer { positions.push(Point3::new(x, y1, z)); } // 8..12 back outer
    for &(x, z) in &inner { positions.push(Point3::new(x, y1, z)); } // 12..16 back inner
    let mut triangles = Vec::with_capacity(32);
    for k in 0..4u32 {
        let kn = (k + 1) % 4;
        // Front face (-y outward)
        triangles.push([k, kn, 4 + kn]);
        triangles.push([k, 4 + kn, 4 + k]);
        // Back face (+y outward)
        triangles.push([8 + k, 12 + k, 12 + kn]);
        triangles.push([8 + k, 12 + kn, 8 + kn]);
        // Outer rim
        triangles.push([k, 8 + k, 8 + kn]);
        triangles.push([k, 8 + kn, kn]);
        // Inner rim
        triangles.push([4 + k, 4 + kn, 12 + kn]);
        triangles.push([4 + k, 12 + kn, 12 + k]);
    }
    Mesh::new(positions, triangles)
}

/// Builds a closed outward-oriented inverted-U door frame spanning
/// `[x0, x1] × [y0, y1] × [z0, z1]` with jamb and head width `t`.
fn u_frame_mesh(x0: f64, x1: f64, y0: f64, y1: f64, z0: f64, z1: f64, t: f64) -> Mesh {
    if !(y1 > y0 && x1 > x0 && z1 > z0) {
        return Mesh::default();
    }
    if !(t > 0.0 && x1 - x0 > 2.0 * t && z1 - z0 > t) {
        return single_box(Aabb { lo: [x0, y0, z0], hi: [x1, y1, z1] });
    }
    let pts = [
        (x0, z0),
        (x0 + t, z0),
        (x0 + t, z1 - t),
        (x1 - t, z1 - t),
        (x1 - t, z0),
        (x1, z0),
        (x1, z1),
        (x0, z1),
    ];
    let mut positions = Vec::with_capacity(16);
    for &(x, z) in &pts { positions.push(Point3::new(x, y0, z)); } // 0..8 front
    for &(x, z) in &pts { positions.push(Point3::new(x, y1, z)); } // 8..16 back
    let mut triangles = Vec::with_capacity(28);
    // Front face (-y outward)
    triangles.extend_from_slice(&[
        [0, 1, 2], [0, 2, 7],
        [7, 2, 3], [7, 3, 6],
        [6, 3, 4], [6, 4, 5],
    ]);
    // Back face (+y outward, reversed winding)
    triangles.extend_from_slice(&[
        [8, 10, 9], [8, 15, 10],
        [15, 11, 10], [15, 14, 11],
        [14, 12, 11], [14, 13, 12],
    ]);
    // Side rim around all 8 edges
    for k in 0..8u32 {
        let kn = (k + 1) % 8;
        triangles.push([k, 8 + k, 8 + kn]);
        triangles.push([k, 8 + kn, kn]);
    }
    Mesh::new(positions, triangles)
}

/// Rotates a mesh in the local `(s, l)` plane around hinge point `(hs, hl)` by `angle` (rad CCW).
fn rotate_about_hinge(mut mesh: Mesh, hs: f64, hl: f64, angle: f64) -> Mesh {
    if angle.abs() <= 1e-12 {
        return mesh;
    }
    let (s, c) = angle.sin_cos();
    for p in &mut mesh.positions {
        let ds = p.x - hs;
        let dl = p.y - hl;
        p.x = hs + ds * c - dl * s;
        p.y = hl + ds * s + dl * c;
    }
    mesh
}

/// Appends lever handles on both faces of a door leaf spanning `[s0, s1] × [-lt/2, lt/2] × [z0, z1]`,
/// placed near the latch edge (`latch_at_hi` = true puts handles near `s1`, false near `s0`).
fn door_handles(s0: f64, s1: f64, lt: f64, z0: f64, z1: f64, wall_t: f64, latch_at_hi: bool) -> Vec<Aabb> {
    let lw = s1 - s0;
    let lh = z1 - z0;
    if lw < 0.08 || lh < 0.16 {
        return Vec::new();
    }
    let hp = 0.04f64.min((wall_t - lt) * 0.5 - 0.002);
    if hp <= 0.002 {
        return Vec::new();
    }
    let bar_len = 0.10f64.min(lw * 0.25);
    let bar_h = 0.025f64.min(lh * 0.1);
    let inset = 0.04f64.min(lw * 0.1);
    let (hs0, hs1) = if latch_at_hi {
        (s1 - inset - bar_len, s1 - inset)
    } else {
        (s0 + inset, s0 + inset + bar_len)
    };
    let hz = (z0 + 0.98).clamp(z0 + 0.08, z1 - 0.08);
    let hl = lt / 2.0;
    vec![
        // Exterior (-l) lever handle, touching the leaf face at -hl.
        Aabb { lo: [hs0, -hl - hp, hz - bar_h / 2.0], hi: [hs1, -hl, hz + bar_h / 2.0] },
        // Interior (+l) lever handle, touching the leaf face at +hl.
        Aabb { lo: [hs0, hl, hz - bar_h / 2.0], hi: [hs1, hl + hp, hz + bar_h / 2.0] },
    ]
}

/// Builds one door leaf's opaque stiles/rails/muntins and recessed glazing panes per `panel_style`.
#[allow(clippy::too_many_arguments)]
fn build_door_leaf_parts(
    ls0: f64,
    ls1: f64,
    lt: f64,
    z0: f64,
    z1: f64,
    style: &str,
    glazing_ratio: f64,
    mx_opt: Option<usize>,
    my_opt: Option<usize>,
    is_double: bool,
) -> (Mesh, Mesh) {
    let lw = ls1 - ls0;
    let lh = z1 - z0;
    let solid = || (single_box(Aabb { lo: [ls0, -lt / 2.0, z0], hi: [ls1, lt / 2.0, z1] }), Mesh::default());
    if !matches!(style, "half_glazed" | "full_glazed" | "french") || lw < 0.16 || lh < 0.40 {
        return solid();
    }
    let ratio = glazing_ratio.clamp(0.05, 0.92);
    let sw = 0.11_f64.min(lw * 0.22);
    let tr = 0.11_f64.min(lh * 0.12);
    let clear_w = lw - 2.0 * sw;
    if clear_w < 0.04 {
        return solid();
    }
    let br = match style {
        "full_glazed" | "french" => {
            let max_br = (lh - tr - 0.15).max(0.08);
            let target_h = (ratio * lw * lh / clear_w).clamp(0.15, (lh - tr - 0.08).max(0.15));
            (lh - tr - target_h).clamp(0.08, max_br).min(0.28_f64.min(lh * 0.22))
        }
        _ => {
            // half_glazed: keep lower solid rail/panel sized from glazing_ratio.
            let max_br = (lh - tr - 0.15).max(0.10);
            let target_h = (ratio * lw * lh / clear_w).clamp(0.15, (lh - tr - 0.12).max(0.15));
            (lh - tr - target_h).clamp(0.10, max_br)
        }
    };
    let (gs0, gs1) = (ls0 + sw, ls1 - sw);
    let (gz0, gz1) = (z0 + br, z1 - tr);
    if gs1 - gs0 < 0.04 || gz1 - gz0 < 0.10 {
        return solid();
    }

    let hl = lt / 2.0;
    let rail_boxes = vec![
        Aabb { lo: [ls0, -hl, z0], hi: [gs0, hl, z1] },
        Aabb { lo: [gs1, -hl, z0], hi: [ls1, hl, z1] },
        Aabb { lo: [gs0, -hl, z0], hi: [gs1, hl, gz0] },
        Aabb { lo: [gs0, -hl, gz1], hi: [gs1, hl, z1] },
    ];
    let mut leaf = box_union(&rail_boxes).1;

    let (default_mx, default_my) = if style == "french" {
        (if is_double { 0 } else { 1 }, 2)
    } else {
        (0, 0)
    };
    let mx = mx_opt.unwrap_or(default_mx);
    let my = my_opt.unwrap_or(default_my);
    let bw = 0.024_f64.min((gs1 - gs0) * 0.12).min((gz1 - gz0) * 0.08);
    let bd_v = lt * 0.80;
    let bd_h = lt * 0.72;

    let xs = even(gs0, gs1, mx);
    let ys = even(gz0, gz1, my);
    let mut us = vec![gs0];
    for &x in &xs {
        us.push(x - bw / 2.0);
        us.push(x + bw / 2.0);
    }
    us.push(gs1);
    let mut vs = vec![gz0];
    for &y in &ys {
        vs.push(y - bw / 2.0);
        vs.push(y + bw / 2.0);
    }
    vs.push(gz1);

    if bw > 1e-4 {
        for &x in &xs {
            leaf.append(&single_box(Aabb { lo: [x - bw / 2.0, -bd_v / 2.0, gz0], hi: [x + bw / 2.0, bd_v / 2.0, gz1] }));
        }
        for &y in &ys {
            for a in us.chunks(2) {
                if a[1] - a[0] > 1e-5 {
                    leaf.append(&single_box(Aabb { lo: [a[0], -bd_h / 2.0, y - bw / 2.0], hi: [a[1], bd_h / 2.0, y + bw / 2.0] }));
                }
            }
        }
    }

    let gt = 0.01_f64.min(bd_h * 0.5).max(0.002);
    let mut glazing = Mesh::default();
    for a in us.chunks(2) {
        for c in vs.chunks(2) {
            if a[1] - a[0] > 1e-5 && c[1] - c[0] > 1e-5 {
                glazing.append(&single_box(Aabb { lo: [a[0], -gt / 2.0, c[0]], hi: [a[1], gt / 2.0, c[1]] }));
            }
        }
    }
    (leaf, glazing)
}

/// Builds a door `Opening` in the host wall's local `(s, l, z)` frame.
#[allow(clippy::too_many_arguments)]
fn build_door(cx: &Cx, e: &Entity, w_len: f64, wall_t: f64, s0: f64, s1: f64, z0: f64, z1: f64, fw: f64, fd: f64) -> (Mesh, Vec<MaterialDef>) {
    let height = z1 - z0;
    let frame_mesh = u_frame_mesh(s0, s1, -fd / 2.0, fd / 2.0, z0, z1, fw);

    let clear_s0 = s0 + fw;
    let clear_s1 = s1 - fw;
    let clear_z1 = z1 - fw;
    let clear_w = clear_s1 - clear_s0;
    let th = 0.02f64.min(height / 8.0).min((clear_z1 - z0) / 4.0);
    let td_in = 0.001_f64.min(fd * 0.05);
    let threshold_mesh = if th > 1e-6 && clear_w > 1e-6 {
        single_box(Aabb { lo: [clear_s0, -fd / 2.0 + td_in, z0], hi: [clear_s1, fd / 2.0 - td_in, z0 + th] })
    } else {
        Mesh::default()
    };

    let leaf_z0 = z0 + th.max(0.0);
    let lt = 0.04f64.min(fd);
    let swing = text_prop(cx, e, "swing").unwrap_or_else(|| "left_in".into());
    let open_angle = num_or(cx, e, "open_angle", 0.0).unwrap_or(0.0).clamp(0.0, std::f64::consts::PI);
    let panel_style = text_prop(cx, e, "panel_style").unwrap_or_else(|| "solid".into());
    let default_ratio = match panel_style.as_str() {
        "half_glazed" => 0.45,
        "full_glazed" => 0.72,
        "french" => 0.65,
        _ => 0.0,
    };
    let glazing_ratio = num_or(cx, e, "glazing_ratio", default_ratio).unwrap_or(default_ratio);
    let mx_opt = prop(cx, e, "mullions_x").and_then(|v| match v {
        Value::Num(x) if x.is_finite() && x >= 0.0 => Some((x.floor() as usize).min(64)),
        _ => None,
    });
    let my_opt = prop(cx, e, "mullions_y").and_then(|v| match v {
        Value::Num(x) if x.is_finite() && x >= 0.0 => Some((x.floor() as usize).min(64)),
        _ => None,
    });

    let mut leaf_mesh = Mesh::default();
    let mut glazing_mesh = Mesh::default();
    let mut handle_mesh = Mesh::default();
    if clear_w > 1e-6 && clear_z1 - leaf_z0 > 1e-6 {
        let is_double = swing == "double" || (panel_style == "french" && clear_w >= 1.15 && swing != "sliding" && swing != "fixed");
        let mut add_leaf = |ls0: f64, ls1: f64, hinge_s: f64, hinge_l: f64, signed_angle: f64, latch_at_hi: bool| {
            let (lb, gb) = build_door_leaf_parts(ls0, ls1, lt, leaf_z0, clear_z1, panel_style.as_str(), glazing_ratio, mx_opt, my_opt, is_double);
            leaf_mesh.append(&rotate_about_hinge(lb, hinge_s, hinge_l, signed_angle));
            if !gb.triangles.is_empty() {
                glazing_mesh.append(&rotate_about_hinge(gb, hinge_s, hinge_l, signed_angle));
            }
            for hb in door_handles(ls0, ls1, lt, leaf_z0, clear_z1, wall_t, latch_at_hi) {
                handle_mesh.append(&rotate_about_hinge(single_box(hb), hinge_s, hinge_l, signed_angle));
            }
        };
        if is_double {
            let mid = 0.5 * (clear_s0 + clear_s1);
            let gap = 0.004f64.min(clear_w * 0.02);
            let out = swing == "left_out" || swing == "right_out";
            if out {
                add_leaf(clear_s0, mid - gap / 2.0, clear_s0, -lt / 2.0, -open_angle, true);
                add_leaf(mid + gap / 2.0, clear_s1, clear_s1, -lt / 2.0, open_angle, false);
            } else {
                add_leaf(clear_s0, mid - gap / 2.0, clear_s0, lt / 2.0, open_angle, true);
                add_leaf(mid + gap / 2.0, clear_s1, clear_s1, lt / 2.0, -open_angle, false);
            }
        } else {
            match swing.as_str() {
                "left_out" => add_leaf(clear_s0, clear_s1, clear_s0, -lt / 2.0, -open_angle, true),
                "right_in" => add_leaf(clear_s0, clear_s1, clear_s1, lt / 2.0, -open_angle, false),
                "right_out" => add_leaf(clear_s0, clear_s1, clear_s1, -lt / 2.0, open_angle, false),
                "sliding" | "fixed" => add_leaf(clear_s0, clear_s1, clear_s0, lt / 2.0, 0.0, true),
                _ => add_leaf(clear_s0, clear_s1, clear_s0, lt / 2.0, open_angle, true), // left_in (default)
            }
        }
    }

    let mut local = Mesh::default();
    let mut materials = Vec::new();
    // Put glazing first when present (matching windows & curtain walls).
    push_part(&mut local, &mut materials, glazing_mesh, PartRole::Glazing, part_material(cx, e, PartRole::Glazing));
    push_part(&mut local, &mut materials, frame_mesh, PartRole::Frame, part_material(cx, e, PartRole::Frame));
    push_part(&mut local, &mut materials, threshold_mesh, PartRole::Threshold, part_material(cx, e, PartRole::Threshold));
    push_part(&mut local, &mut materials, leaf_mesh, PartRole::Leaf, part_material(cx, e, PartRole::Leaf));
    push_part(&mut local, &mut materials, handle_mesh, PartRole::Handle, part_material(cx, e, PartRole::Handle));
    if let Some((lintel_mesh, lintel_mat)) = optional_head_lintel(cx, e, w_len, wall_t, s0, s1, z1) {
        push_part(&mut local, &mut materials, lintel_mesh, PartRole::Frame, lintel_mat);
    }
    (local, materials)
}

/// Builds a window `Opening` in the host wall's local `(s, l, z)` frame.
#[allow(clippy::too_many_arguments)]
fn build_window(cx: &Cx, e: &Entity, w_len: f64, wall_t: f64, s0: f64, s1: f64, z0: f64, z1: f64, fw: f64, fd: f64) -> (Mesh, Vec<MaterialDef>) {
    let height = z1 - z0;
    let mut frame_mesh = rect_frame_mesh(s0, s1, -fd / 2.0, fd / 2.0, z0, z1, fw);

    let (ia, ib, ic, id) = (s0 + fw, s1 - fw, z0 + fw, z1 - fw);
    let has_sash = !matches!(prop(cx, e, "casement_sash"), Some(Value::Bool(false)));
    let (ga, gb, gc, gd, md_max) = if has_sash && ib - ia > 0.12 && id - ic > 0.12 {
        let sw = (fw * 0.65).clamp(0.02, 0.045).min((ib - ia) * 0.15).min((id - ic) * 0.15);
        let sd = (fd * 0.65).min(0.065);
        frame_mesh.append(&rect_frame_mesh(ia, ib, -sd / 2.0, sd / 2.0, ic, id, sw));
        (ia + sw, ib - sw, ic + sw, id - sw, (sd * 0.85).min(0.08))
    } else {
        (ia, ib, ic, id, fd.min(0.08))
    };

    let mw = (fw * 0.8).min((gb - ga) * 0.15).min((gd - gc) * 0.15);
    let xs = even(ga, gb, count(cx, e, "mullions_x"));
    let ys = even(gc, gd, count(cx, e, "mullions_y"));

    // Bay intervals between mullion faces.
    let mut us = vec![ga];
    for &x in &xs {
        us.push(x - mw / 2.0);
        us.push(x + mw / 2.0);
    }
    us.push(gb);
    let mut vs = vec![gc];
    for &y in &ys {
        vs.push(y - mw / 2.0);
        vs.push(y + mw / 2.0);
    }
    vs.push(gd);

    // Separate non-overlapping slim recessed mullion solids (capped at frame_depth.min(0.08)).
    let md_v = md_max.min(fd.min(0.08));
    let md_h = md_v * 0.92;
    for &x in &xs {
        if mw > 1e-6 && gd - gc > 1e-6 {
            frame_mesh.append(&single_box(Aabb { lo: [x - mw / 2.0, -md_v / 2.0, gc], hi: [x + mw / 2.0, md_v / 2.0, gd] }));
        }
    }
    for &y in &ys {
        if mw > 1e-6 {
            for a in us.chunks(2) {
                if a[1] - a[0] > 1e-6 {
                    frame_mesh.append(&single_box(Aabb { lo: [a[0], -md_h / 2.0, y - mw / 2.0], hi: [a[1], md_h / 2.0, y + mw / 2.0] }));
                }
            }
        }
    }

    let gt = 0.01f64.min(md_h * 0.5).max(0.002);
    let mut glazing_mesh = Mesh::default();
    for a in us.chunks(2) {
        for c in vs.chunks(2) {
            if a[1] - a[0] > 1e-6 && c[1] - c[0] > 1e-6 {
                glazing_mesh.append(&single_box(Aabb { lo: [a[0], -gt / 2.0, c[0]], hi: [a[1], gt / 2.0, c[1]] }));
            }
        }
    }

    let sill_proj = num_or(cx, e, "sill_projection", 0.0).unwrap_or(0.0).max(0.0);
    let sill_mesh = if sill_proj > 1e-6 && ib - ia > 0.006 {
        let sill_h = (fw * 0.85).min(height / 4.0);
        // Exterior-only projecting sill extending outward from -fd/2 to -wall_t/2 - sill_projection.
        single_box(Aabb {
            lo: [ia + 0.002, -wall_t / 2.0 - sill_proj, z0],
            hi: [ib - 0.002, -fd / 2.0, z0 + sill_h],
        })
    } else {
        Mesh::default()
    };

    // Distinct interior window board recessed strictly flush with the interior (+l) wall face.
    let board_mesh = if wall_t / 2.0 - fd / 2.0 > 0.005 && ib - ia > 0.006 {
        let board_h = 0.025_f64.min(fw * 0.85).min(height / 6.0);
        single_box(Aabb {
            lo: [ia + 0.002, fd / 2.0, z0],
            hi: [ib - 0.002, wall_t / 2.0, z0 + board_h],
        })
    } else {
        Mesh::default()
    };

    let sill_mat = explicit_or_builtin(cx, e, "sill_material", material::window_sill_builtin());
    let board_mat = material::window_board_builtin();

    let mut local = Mesh::default();
    let mut materials = Vec::new();
    // Glazing first: glazing is the element's first (transmissive) part.
    push_part(&mut local, &mut materials, glazing_mesh, PartRole::Glazing, part_material(cx, e, PartRole::Glazing));
    push_part(&mut local, &mut materials, frame_mesh, PartRole::Frame, part_material(cx, e, PartRole::Frame));
    push_part(&mut local, &mut materials, sill_mesh, PartRole::Frame, sill_mat);
    push_part(&mut local, &mut materials, board_mesh, PartRole::Frame, board_mat);
    if let Some((lintel_mesh, lintel_mat)) = optional_head_lintel(cx, e, w_len, wall_t, s0, s1, z1) {
        push_part(&mut local, &mut materials, lintel_mesh, PartRole::Frame, lintel_mat);
    }
    (local, materials)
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

    let (local, materials) = if is_window {
        build_window(cx, e, w.len, w.t, s0, s1, z0, z1, fw, fd)
    } else {
        build_door(cx, e, w.len, w.t, s0, s1, z0, z1, fw, fd)
    };
    if local.triangles.is_empty() {
        return None;
    }
    let mesh = crate::build::place_wall_mesh(&w, local);
    Some(Built::with_materials(e, Quantities::None, mesh, materials))
}

/// Number of bays along `total` cut every `spacing`, matching `arch::grid`.
fn bays(total: f64, spacing: f64) -> usize {
    (total / spacing - 1e-9).ceil().max(1.0).min((MAX_PANELS + 1) as f64) as usize
}

/// Places a mesh built in a curtain wall's local `(s, l, z)` frame into world coordinates.
fn place_frame(origin: [f64; 2], u: [f64; 2], z0: f64, mut mesh: Mesh) -> Option<Mesh> {
    let left = [-u[1], u[0]];
    for p in &mut mesh.positions {
        let x = origin[0] + (u[0] * p.x + left[0] * p.y);
        let y = origin[1] + (u[1] * p.x + left[1] * p.y);
        *p = Point3::new(x, y, p.z + z0);
        if !(p.x.is_finite() && p.y.is_finite() && p.z.is_finite()) {
            return None;
        }
    }
    Some(mesh)
}

/// Multi-material `CurtainWall`: unioned mullions (`PartRole::Mullion`) and non-overlapping
/// transmissive glass panels (`PartRole::Glazing`) on one combined indexed mesh.
fn curtain_wall(cx: &Cx, e: &Entity) -> Option<Built> {
    let (x1, y1, x2, y2) = (num(cx, e, "x1")?, num(cx, e, "y1")?, num(cx, e, "x2")?, num(cx, e, "y2")?);
    let (h, u_spacing, v_spacing) = (num(cx, e, "height")?, num(cx, e, "u_spacing")?, num(cx, e, "v_spacing")?);
    let (w, d, pt) = (num(cx, e, "mullion_width")?, num(cx, e, "mullion_depth")?, num(cx, e, "panel_thickness")?);
    let z0 = elevation(cx, e, "level")?;
    let len = (x2 - x1).hypot(y2 - y1);
    if !(len > 1e-9 && len.is_finite()) || ![h, u_spacing, v_spacing, w, d, pt].iter().all(|&x| x > 0.0) {
        return None;
    }
    let (nu, nv) = (bays(len, u_spacing), bays(h, v_spacing));
    if nu as u64 * nv as u64 > MAX_PANELS as u64 {
        return None;
    }
    let (us, vs) = (crate::arch::grid(len, u_spacing), crate::arch::grid(h, v_spacing));

    let mut mullion_boxes = Vec::with_capacity(nu + 1 + nv + 1);
    for &s in &us {
        mullion_boxes.push(Aabb { lo: [s - w / 2.0, -d / 2.0, 0.0], hi: [s + w / 2.0, d / 2.0, h] });
    }
    for &t in &vs {
        mullion_boxes.push(Aabb { lo: [0.0, -d / 2.0, t - w / 2.0], hi: [len, d / 2.0, t + w / 2.0] });
    }
    let mut panel_boxes = Vec::with_capacity(nu * nv);
    for a in us.windows(2) {
        for c in vs.windows(2) {
            // Between the mullion faces; empty (and ignored) in a bay no wider than a mullion.
            if a[1] - a[0] > w && c[1] - c[0] > w {
                panel_boxes.push(Aabb {
                    lo: [a[0] + w / 2.0, -pt / 2.0, c[0] + w / 2.0],
                    hi: [a[1] - w / 2.0, pt / 2.0, c[1] - w / 2.0],
                });
            }
        }
    }

    let (mullion_vol, mullion_mesh) = box_union(&mullion_boxes);
    let (panel_vol, panel_mesh) = if w < 2e-6 {
        box_union(&panel_boxes)
    } else {
        let mut pm = Mesh::default();
        let mut pv = 0.0;
        for b in &panel_boxes {
            let (v, bm) = box_union(std::slice::from_ref(b));
            pv += v;
            pm.append(&bm);
        }
        (pv, pm)
    };

    // Guard against pinched mullion meshes at the box_union snap tolerance (see tests.rs).
    let (volume, local) = if w > 1e-8 && mullion_mesh.triangles.is_empty() && !mullion_boxes.is_empty() {
        (0.0, Mesh::default())
    } else {
        let mut local = Mesh::default();
        let mut materials = Vec::new();
        let glass_def = material::resolve(cx, e, "glass_material", &[], PartRole::Glazing);
        let mullion_def = material::resolve(cx, e, "mullion_material", &[], PartRole::Mullion);
        push_part(&mut local, &mut materials, panel_mesh, PartRole::Glazing, glass_def);
        push_part(&mut local, &mut materials, mullion_mesh, PartRole::Mullion, mullion_def);
        let geom = CurtainWallGeom {
            id: e.id,
            name: entity_name(e),
            panels: nu as u64 * nv as u64,
            mullion_length: (nu + 1) as f64 * h + (nv + 1) as f64 * len,
            volume: mullion_vol + panel_vol,
        };
        let mesh = place_frame([x1, y1], [(x2 - x1) / len, (y2 - y1) / len], z0, local)?;
        return Some(Built::with_materials(e, Quantities::CurtainWall(geom), mesh, materials));
    };

    let geom = CurtainWallGeom {
        id: e.id,
        name: entity_name(e),
        panels: nu as u64 * nv as u64,
        mullion_length: (nu + 1) as f64 * h + (nv + 1) as f64 * len,
        volume,
    };
    Some(Built::new(e, Quantities::CurtainWall(geom), local))
}
