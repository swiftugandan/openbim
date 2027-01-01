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
    box_union(std::slice::from_ref(&b)).1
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

/// Builds a door `Opening` in the host wall's local `(s, l, z)` frame.
fn build_door(cx: &Cx, e: &Entity, wall_t: f64, s0: f64, s1: f64, z0: f64, z1: f64, fw: f64, fd: f64) -> (Mesh, Vec<MaterialDef>) {
    let height = z1 - z0;
    let frame_boxes = vec![
        Aabb { lo: [s0, -fd / 2.0, z0], hi: [s0 + fw, fd / 2.0, z1] },
        Aabb { lo: [s1 - fw, -fd / 2.0, z0], hi: [s1, fd / 2.0, z1] },
        Aabb { lo: [s0 + fw, -fd / 2.0, z1 - fw], hi: [s1 - fw, fd / 2.0, z1] },
    ];
    let frame_mesh = box_union(&frame_boxes).1;

    let clear_s0 = s0 + fw;
    let clear_s1 = s1 - fw;
    let clear_z1 = z1 - fw;
    let clear_w = clear_s1 - clear_s0;
    let th = 0.02f64.min(height / 8.0).min((clear_z1 - z0) / 4.0);
    let threshold_mesh = if th > 1e-6 && clear_w > 1e-6 {
        single_box(Aabb { lo: [clear_s0, -fd / 2.0, z0], hi: [clear_s1, fd / 2.0, z0 + th] })
    } else {
        Mesh::default()
    };

    let leaf_z0 = z0 + th.max(0.0);
    let lt = 0.04f64.min(fd);
    let swing = text_prop(cx, e, "swing").unwrap_or_else(|| "left_in".into());
    let open_angle = num_or(cx, e, "open_angle", 0.0).unwrap_or(0.0).clamp(0.0, std::f64::consts::PI);

    let mut leaf_mesh = Mesh::default();
    let mut handle_mesh = Mesh::default();
    if clear_w > 1e-6 && clear_z1 - leaf_z0 > 1e-6 {
        let mut add_leaf = |ls0: f64, ls1: f64, hinge_s: f64, hinge_l: f64, signed_angle: f64, latch_at_hi: bool| {
            let lb = single_box(Aabb { lo: [ls0, -lt / 2.0, leaf_z0], hi: [ls1, lt / 2.0, clear_z1] });
            leaf_mesh.append(&rotate_about_hinge(lb, hinge_s, hinge_l, signed_angle));
            for hb in door_handles(ls0, ls1, lt, leaf_z0, clear_z1, wall_t, latch_at_hi) {
                handle_mesh.append(&rotate_about_hinge(single_box(hb), hinge_s, hinge_l, signed_angle));
            }
        };
        match swing.as_str() {
            "left_out" => add_leaf(clear_s0, clear_s1, clear_s0, -lt / 2.0, -open_angle, true),
            "right_in" => add_leaf(clear_s0, clear_s1, clear_s1, lt / 2.0, -open_angle, false),
            "right_out" => add_leaf(clear_s0, clear_s1, clear_s1, -lt / 2.0, open_angle, false),
            "double" => {
                let mid = 0.5 * (clear_s0 + clear_s1);
                let gap = 0.004f64.min(clear_w * 0.02);
                add_leaf(clear_s0, mid - gap / 2.0, clear_s0, lt / 2.0, open_angle, true);
                add_leaf(mid + gap / 2.0, clear_s1, clear_s1, lt / 2.0, -open_angle, false);
            }
            "sliding" | "fixed" => add_leaf(clear_s0, clear_s1, clear_s0, lt / 2.0, 0.0, true),
            _ => add_leaf(clear_s0, clear_s1, clear_s0, lt / 2.0, open_angle, true), // left_in (default)
        }
    }

    let mut local = Mesh::default();
    let mut materials = Vec::new();
    push_part(&mut local, &mut materials, frame_mesh, PartRole::Frame, part_material(cx, e, PartRole::Frame));
    push_part(&mut local, &mut materials, threshold_mesh, PartRole::Threshold, part_material(cx, e, PartRole::Threshold));
    push_part(&mut local, &mut materials, leaf_mesh, PartRole::Leaf, part_material(cx, e, PartRole::Leaf));
    push_part(&mut local, &mut materials, handle_mesh, PartRole::Handle, part_material(cx, e, PartRole::Handle));
    (local, materials)
}

/// Builds a window `Opening` in the host wall's local `(s, l, z)` frame.
fn build_window(cx: &Cx, e: &Entity, wall_t: f64, s0: f64, s1: f64, z0: f64, z1: f64, fw: f64, fd: f64) -> (Mesh, Vec<MaterialDef>) {
    let height = z1 - z0;
    let mut outer_frame = vec![
        Aabb { lo: [s0, -fd / 2.0, z0], hi: [s0 + fw, fd / 2.0, z1] },
        Aabb { lo: [s1 - fw, -fd / 2.0, z0], hi: [s1, fd / 2.0, z1] },
        Aabb { lo: [s0 + fw, -fd / 2.0, z1 - fw], hi: [s1 - fw, fd / 2.0, z1] },
        Aabb { lo: [s0 + fw, -fd / 2.0, z0], hi: [s1 - fw, fd / 2.0, z0 + fw] },
    ];
    let sill_proj = num_or(cx, e, "sill_projection", 0.0).unwrap_or(0.0).max(0.0);
    if sill_proj > 1e-6 {
        let sill_h = fw.min(height / 4.0);
        // Extends outward from the exterior (-l) face of the wall only, touching the bottom rail.
        outer_frame.push(Aabb {
            lo: [s0 + fw, -wall_t / 2.0 - sill_proj, z0],
            hi: [s1 - fw, -fd / 2.0, z0 + sill_h],
        });
    }
    let mut frame_mesh = box_union(&outer_frame).1;

    let (ia, ib, ic, id) = (s0 + fw, s1 - fw, z0 + fw, z1 - fw);
    let mw = fw * 0.8;
    let xs = even(ia, ib, count(cx, e, "mullions_x"));
    let ys = even(ic, id, count(cx, e, "mullions_y"));

    // Bay intervals between mullion faces.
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

    // Separate non-overlapping mullion solids: full-height verticals, segmented horizontals.
    // Keep mullions slim (<= 80 mm deep) when frame_depth spans a deep masonry reveal.
    let md = fd.min(0.08);
    for &x in &xs {
        if mw > 1e-6 && id - ic > 1e-6 {
            frame_mesh.append(&single_box(Aabb { lo: [x - mw / 2.0, -md / 2.0, ic], hi: [x + mw / 2.0, md / 2.0, id] }));
        }
    }
    for &y in &ys {
        if mw > 1e-6 {
            for a in us.chunks(2) {
                if a[1] - a[0] > 1e-6 {
                    frame_mesh.append(&single_box(Aabb { lo: [a[0], -md / 2.0, y - mw / 2.0], hi: [a[1], md / 2.0, y + mw / 2.0] }));
                }
            }
        }
    }

    let gt = 0.01f64.min(fd / 2.0);
    let mut glazing_mesh = Mesh::default();
    for a in us.chunks(2) {
        for c in vs.chunks(2) {
            if a[1] - a[0] > 1e-6 && c[1] - c[0] > 1e-6 {
                glazing_mesh.append(&single_box(Aabb { lo: [a[0], -gt / 2.0, c[0]], hi: [a[1], gt / 2.0, c[1]] }));
            }
        }
    }

    let mut local = Mesh::default();
    let mut materials = Vec::new();
    // Glazing first: glazing is the element's first (transmissive) part.
    push_part(&mut local, &mut materials, glazing_mesh, PartRole::Glazing, part_material(cx, e, PartRole::Glazing));
    push_part(&mut local, &mut materials, frame_mesh, PartRole::Frame, part_material(cx, e, PartRole::Frame));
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
        build_window(cx, e, w.t, s0, s1, z0, z1, fw, fd)
    } else {
        build_door(cx, e, w.t, s0, s1, z0, z1, fw, fd)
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
