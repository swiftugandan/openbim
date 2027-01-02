//! Solids for catalogue-driven elements: `Furniture` (spec/schema.md, spec/catalogs.md). (Roofs
//! live in [`crate::roof_stair`].)
//!
//! * **Parametric templates.** When a `Furniture`'s linked `Product` carries `geometry_template`,
//!   one of the 14 furniture/sanitary/service templates (`sofa`, `armchair`, `table`, `chair`,
//!   `desk`, `bed`, `wardrobe`, `kitchen_unit`, `bathtub`, `wc`, `basin`, `shower`, `radiator`,
//!   `luminaire`) is built inside the effective `[width, depth, height]` envelope as closed
//!   outward-oriented boxes tagged with `PartRole::FixturePart(k)` and distinct role materials.
//! * **Embedded meshes.** When the `Product` carries `geometry_parts`, each part is triangulated
//!   with its own embedded material.
//! * **Fallback.** Otherwise a cuboid of effective `size` `[width, depth, height]` centred on
//!   `(x, y)` in plan, width along `angle`, base at `level.elevation + z_offset`.

use bim_catalog::{parse_parts_json, PartMaterial};
use bim_doc::{Entity, Value};
use bim_geom::Point3;

use crate::build::{elevation, num, num_list, num_or, prop, target, Built, Cx, Quantities};
use crate::extension::box_mesh;
use crate::material::{self, parse_css_color, MaterialDef, PartRole};
use crate::Mesh;

fn role_mat(name: &str, rgb: [f32; 3], roughness: f32, metallic: f32, transmission: f32, hatch: &str) -> MaterialDef {
    let texture = material::TextureKind::infer(name, hatch);
    let texture_scale = if texture != material::TextureKind::None { texture.default_scale() } else { 1.0 };
    MaterialDef {
        id: None,
        name: format!("role:{name}"),
        base_color: [rgb[0], rgb[1], rgb[2], 1.0],
        roughness,
        metallic,
        transmission,
        conductivity: None,
        density: None,
        fc: None,
        bearing_capacity: None,
        join_priority: material::default_join_priority(name, hatch),
        texture,
        texture_scale,
        hatch_pattern: hatch.into(),
        cut_color: [0.0, 0.0, 0.0, 1.0],
    }
}

fn mat_upholstery(primary: &MaterialDef) -> MaterialDef {
    MaterialDef {
        name: "role:upholstery".into(),
        roughness: primary.roughness.max(0.75),
        metallic: 0.0,
        transmission: 0.0,
        hatch_pattern: "solid".into(),
        ..primary.clone()
    }
}

fn mat_cushion(primary: &MaterialDef) -> MaterialDef {
    let c = primary.base_color;
    MaterialDef {
        name: "role:cushion".into(),
        base_color: [
            (c[0] * 1.15 + 0.06).min(1.0),
            (c[1] * 1.15 + 0.06).min(1.0),
            (c[2] * 1.15 + 0.06).min(1.0),
            1.0,
        ],
        roughness: 0.90,
        metallic: 0.0,
        transmission: 0.0,
        hatch_pattern: "solid".into(),
        ..primary.clone()
    }
}

fn mat_timber() -> MaterialDef {
    role_mat("timber", [0.32, 0.19, 0.09], 0.62, 0.0, 0.0, "wood")
}

fn mat_timber_dark() -> MaterialDef {
    role_mat("timber_dark", [0.18, 0.11, 0.05], 0.58, 0.0, 0.0, "wood")
}

fn mat_porcelain() -> MaterialDef {
    role_mat("porcelain", [0.90, 0.90, 0.88], 0.18, 0.0, 0.0, "solid")
}

fn mat_chrome() -> MaterialDef {
    role_mat("chrome", [0.76, 0.78, 0.80], 0.12, 1.0, 0.0, "steel")
}

fn mat_steel_dark() -> MaterialDef {
    role_mat("steel_dark", [0.22, 0.24, 0.26], 0.40, 0.9, 0.0, "steel")
}

fn mat_radiator() -> MaterialDef {
    role_mat("radiator_enamel", [0.88, 0.88, 0.86], 0.30, 0.2, 0.0, "steel")
}

fn mat_glass() -> MaterialDef {
    role_mat("glass", [0.78, 0.90, 0.96], 0.06, 0.0, 0.75, "glass")
}

fn mat_linen() -> MaterialDef {
    role_mat("linen", [0.88, 0.85, 0.80], 0.92, 0.0, 0.0, "solid")
}

fn mat_stone_top() -> MaterialDef {
    role_mat("stone_top", [0.58, 0.57, 0.55], 0.35, 0.0, 0.0, "concrete")
}

fn mat_diffuser() -> MaterialDef {
    role_mat("diffuser", [0.98, 0.95, 0.82], 0.25, 0.0, 0.20, "solid")
}

struct Builder {
    mesh: Mesh,
    materials: Vec<MaterialDef>,
    part_idx: u16,
}

impl Builder {
    fn new() -> Self {
        Self { mesh: Mesh::default(), materials: Vec::new(), part_idx: 0 }
    }

    fn intern(&mut self, def: MaterialDef) -> u32 {
        self.materials.iter().position(|d| *d == def).unwrap_or_else(|| {
            self.materials.push(def);
            self.materials.len() - 1
        }) as u32
    }

    /// Adds an axis-aligned box spanning `[x0, x1] x [y0, y1] x [z0, z1]`.
    fn add_box(&mut self, x0: f64, x1: f64, y0: f64, y1: f64, z0: f64, z1: f64, mat: MaterialDef) {
        if !(x1 > x0 + 1e-6 && y1 > y0 + 1e-6 && z1 > z0 + 1e-6) {
            return;
        }
        let cx = 0.5 * (x0 + x1);
        let cy = 0.5 * (y0 + y1);
        let cz = 0.5 * (z0 + z1);
        if let Some(mut m) = box_mesh([cx, cy, cz], [x1 - x0, y1 - y0, z1 - z0]) {
            let id = self.intern(mat);
            m.set_single_part(PartRole::FixturePart(self.part_idx), id);
            self.part_idx = self.part_idx.saturating_add(1);
            self.mesh.append(&m);
        }
    }

    fn add_mesh(&mut self, mut m: Mesh, mat: MaterialDef) {
        if m.triangles.is_empty() {
            return;
        }
        let id = self.intern(mat);
        m.set_single_part(PartRole::FixturePart(self.part_idx), id);
        self.part_idx = self.part_idx.saturating_add(1);
        self.mesh.append(&m);
    }
}

fn transform(mesh: &mut Mesh, x: f64, y: f64, z0: f64, angle: f64) -> bool {
    let (ca, sa) = (angle.cos(), angle.sin());
    for p in &mut mesh.positions {
        let wx = x + p.x * ca - p.y * sa;
        let wy = y + p.x * sa + p.y * ca;
        let wz = z0 + p.z;
        if !(wx.is_finite() && wy.is_finite() && wz.is_finite()) {
            return false;
        }
        *p = Point3::new(wx, wy, wz);
    }
    true
}

/// Builds a closed outward-oriented cuboid solid of a `Furniture` entity (fallback).
#[allow(dead_code)]
pub(crate) fn furniture(cx: &Cx, e: &Entity) -> Option<Mesh> {
    let z_level = elevation(cx, e, "level")?;
    let z0 = z_level + num_or(cx, e, "z_offset", 0.0)?;
    let (x, y, angle) = (num(cx, e, "x")?, num(cx, e, "y")?, num(cx, e, "angle")?);
    let size_val = prop(cx, e, "size")?;
    let size = num_list(Some(&size_val))?;
    let [w, d, h] = <[f64; 3]>::try_from(size).ok()?;
    let mut m = box_mesh([0.0, 0.0, h / 2.0], [w, d, h])?;
    if !transform(&mut m, x, y, z0, angle) {
        return None;
    }
    Some(m)
}

/// Builds a `Furniture` entity: embedded `parts[]` if present, else parametric template if
/// `geometry_template` is set on its `Product`, else the fallback cuboid of effective `size`.
pub(crate) fn furniture_built(cx: &Cx, e: &Entity) -> Option<Built> {
    let z_level = elevation(cx, e, "level")?;
    let z0 = z_level + num_or(cx, e, "z_offset", 0.0)?;
    let (x, y, angle) = (num(cx, e, "x")?, num(cx, e, "y")?, num(cx, e, "angle")?);
    let primary = material::element_material(cx, e);

    let product = target(cx, e, "product", "Product");
    if let Some(ref p) = product {
        if let Some(Value::Text(parts_json)) = p.props.get("geometry_parts") {
            if let Ok(mut b) = build_embedded_parts(parts_json, &primary) {
                if !b.mesh.triangles.is_empty() && transform(&mut b.mesh, x, y, z0, angle) {
                    return Some(Built::with_materials(e, Quantities::None, b.mesh, b.materials));
                }
            }
        }
        if let Some(Value::Text(tpl)) = p.props.get("geometry_template") {
            let size_val = prop(cx, e, "size")?;
            let size = num_list(Some(&size_val))?;
            let [w, d, h] = <[f64; 3]>::try_from(size).ok()?;
            if [w, d, h].iter().all(|&s| s.is_finite() && s > 0.0) {
                if let Some(mut b) = build_template(tpl, w, d, h, &primary) {
                    if !b.mesh.triangles.is_empty() && transform(&mut b.mesh, x, y, z0, angle) {
                        return Some(Built::with_materials(e, Quantities::None, b.mesh, b.materials));
                    }
                }
            }
        }
    }

    let size_val = prop(cx, e, "size")?;
    let size = num_list(Some(&size_val))?;
    let [w, d, h] = <[f64; 3]>::try_from(size).ok()?;
    let mut m = box_mesh([0.0, 0.0, h / 2.0], [w, d, h])?;
    if !transform(&mut m, x, y, z0, angle) {
        return None;
    }
    Some(Built::new(e, Quantities::None, m))
}

fn material_from_part(pm: &PartMaterial, fallback: &MaterialDef, role: &str) -> MaterialDef {
    let texture = material::TextureKind::infer(role, &fallback.hatch_pattern);
    let texture = if texture != material::TextureKind::None { texture } else { fallback.texture };
    let texture_scale = if texture != material::TextureKind::None { texture.default_scale() } else { fallback.texture_scale };
    MaterialDef {
        id: None,
        name: format!("part:{role}"),
        base_color: pm.colour.as_deref().and_then(parse_css_color).unwrap_or(fallback.base_color),
        roughness: pm.roughness.unwrap_or(fallback.roughness),
        metallic: pm.metallic.unwrap_or(fallback.metallic),
        transmission: pm.transmission.unwrap_or(fallback.transmission),
        conductivity: fallback.conductivity,
        density: fallback.density,
        fc: fallback.fc,
        bearing_capacity: fallback.bearing_capacity,
        join_priority: fallback.join_priority,
        texture,
        texture_scale,
        hatch_pattern: fallback.hatch_pattern.clone(),
        cut_color: fallback.cut_color,
    }
}

fn build_embedded_parts(parts_json: &str, fallback: &MaterialDef) -> Result<Builder, String> {
    let parts = parse_parts_json(parts_json)?;
    let mut b = Builder::new();
    for part in parts {
        let positions: Vec<Point3> = part.vertices.iter().map(|&[px, py, pz]| Point3::new(px, py, pz)).collect();
        let mut triangles = Vec::new();
        for face in &part.faces {
            if face.len() >= 3 {
                let i0 = face[0] as u32;
                for k in 1..(face.len() - 1) {
                    triangles.push([i0, face[k] as u32, face[k + 1] as u32]);
                }
            }
        }
        let mat = material_from_part(&part.material, fallback, &part.role);
        b.add_mesh(Mesh::new(positions, triangles), mat);
    }
    Ok(b)
}

/// Dispatches all 14 furniture/sanitary/service parametric templates inside
/// `[-w/2, +w/2] × [-d/2, +d/2] × [0, h]`.
fn build_template(tpl: &str, w: f64, d: f64, h: f64, primary: &MaterialDef) -> Option<Builder> {
    let mut b = Builder::new();
    let (hw, hd) = (w * 0.5, d * 0.5);
    match tpl {
        "sofa" => {
            let up = mat_upholstery(primary);
            let cu = mat_cushion(primary);
            let leg = mat_timber();
            let leg_h = (h * 0.14).min(0.14);
            let leg_w = (w * 0.04).min(0.06).max(0.02);
            let leg_d = (d * 0.06).min(0.06).max(0.02);
            let arm_w = (w * 0.10).min(0.20);
            let back_d = (d * 0.22).min(0.24);
            let base_top = (h * 0.36).max(leg_h + 0.04);
            let seat_top = (h * 0.52).max(base_top + 0.04);
            let arm_top = (h * 0.72).max(seat_top + 0.04);
            // 4 legs
            for sx in [-1.0, 1.0] {
                for sy in [-1.0, 1.0] {
                    let lx0 = sx * (hw - leg_w * 0.5) - leg_w * 0.5;
                    let ly0 = sy * (hd - leg_d * 0.5) - leg_d * 0.5;
                    b.add_box(lx0, lx0 + leg_w, ly0, ly0 + leg_d, 0.0, leg_h, leg.clone());
                }
            }
            // Lower base plinth
            b.add_box(-hw, hw, -hd, hd, leg_h, base_top, up.clone());
            // Backrest
            b.add_box(-hw, hw, hd - back_d, hd, base_top, h, up.clone());
            // Left & right armrests
            b.add_box(-hw, -hw + arm_w, -hd, hd - back_d, base_top, arm_top, up.clone());
            b.add_box(hw - arm_w, hw, -hd, hd - back_d, base_top, arm_top, up);
            // Seat cushions
            let inner_w = w - 2.0 * arm_w;
            let n = if w >= 1.8 { 3 } else { 2 };
            let gap = 0.015f64.min(inner_w * 0.02);
            let cw = (inner_w - gap * (n as f64 + 1.0)) / n as f64;
            for i in 0..n {
                let cx0 = -hw + arm_w + gap + i as f64 * (cw + gap);
                b.add_box(cx0, cx0 + cw, -hd + 0.02, hd - back_d, base_top, seat_top, cu.clone());
            }
        }
        "armchair" => {
            let up = mat_upholstery(primary);
            let cu = mat_cushion(primary);
            let leg = mat_timber();
            let leg_h = (h * 0.16).min(0.16);
            let lw = (w * 0.07).min(0.05);
            let ld = (d * 0.07).min(0.05);
            let arm_w = (w * 0.16).min(0.16);
            let back_d = (d * 0.24).min(0.24);
            let base_top = (h * 0.36).max(leg_h + 0.04);
            let seat_top = (h * 0.54).max(base_top + 0.04);
            let arm_top = (h * 0.72).max(seat_top + 0.04);
            for sx in [-1.0, 1.0] {
                for sy in [-1.0, 1.0] {
                    let x0 = sx * (hw - lw * 0.5) - lw * 0.5;
                    let y0 = sy * (hd - ld * 0.5) - ld * 0.5;
                    b.add_box(x0, x0 + lw, y0, y0 + ld, 0.0, leg_h, leg.clone());
                }
            }
            b.add_box(-hw, hw, -hd, hd, leg_h, base_top, up.clone());
            b.add_box(-hw, hw, hd - back_d, hd, base_top, h, up.clone());
            b.add_box(-hw, -hw + arm_w, -hd, hd - back_d, base_top, arm_top, up.clone());
            b.add_box(hw - arm_w, hw, -hd, hd - back_d, base_top, arm_top, up);
            b.add_box(-hw + arm_w + 0.01, hw - arm_w - 0.01, -hd + 0.02, hd - back_d, base_top, seat_top, cu);
        }
        "table" => {
            let top = if primary.name.starts_with("builtin:") { mat_timber() } else { primary.clone() };
            let leg = mat_timber_dark();
            let top_t = (h * 0.06).clamp(0.025, 0.06);
            let apron_h = (h * 0.08).clamp(0.03, 0.08);
            let lw = (w * 0.05).clamp(0.03, 0.08);
            let ld = (d * 0.06).clamp(0.03, 0.08);
            let inset = (lw * 0.5).min(w * 0.1);
            b.add_box(-hw, hw, -hd, hd, h - top_t, h, top);
            let leg_z1 = h - top_t;
            for sx in [-1.0, 1.0] {
                for sy in [-1.0, 1.0] {
                    let x0 = sx * (hw - inset - lw * 0.5) - lw * 0.5;
                    let y0 = sy * (hd - inset - ld * 0.5) - ld * 0.5;
                    b.add_box(x0, x0 + lw, y0, y0 + ld, 0.0, leg_z1, leg.clone());
                }
            }
            // Apron rails connecting legs just under top
            let rx0 = -hw + inset + lw;
            let rx1 = hw - inset - lw;
            let ry0 = -hd + inset + ld;
            let ry1 = hd - inset - ld;
            b.add_box(rx0, rx1, -hd + inset, -hd + inset + ld * 0.6, leg_z1 - apron_h, leg_z1, leg.clone());
            b.add_box(rx0, rx1, hd - inset - ld * 0.6, hd - inset, leg_z1 - apron_h, leg_z1, leg.clone());
            b.add_box(-hw + inset, -hw + inset + lw * 0.6, ry0, ry1, leg_z1 - apron_h, leg_z1, leg.clone());
            b.add_box(hw - inset - lw * 0.6, hw - inset, ry0, ry1, leg_z1 - apron_h, leg_z1, leg);
        }
        "chair" => {
            let frame = mat_timber();
            let seat = mat_upholstery(primary);
            let seat_z = h * 0.48;
            let pad_t = (h * 0.055).clamp(0.025, 0.06);
            let lw = (w * 0.08).clamp(0.02, 0.045);
            let ld = (d * 0.08).clamp(0.02, 0.045);
            // Front legs up to seat base
            b.add_box(-hw, -hw + lw, -hd, -hd + ld, 0.0, seat_z - pad_t, frame.clone());
            b.add_box(hw - lw, hw, -hd, -hd + ld, 0.0, seat_z - pad_t, frame.clone());
            // Rear legs full height to backrest top
            b.add_box(-hw, -hw + lw, hd - ld, hd, 0.0, h, frame.clone());
            b.add_box(hw - lw, hw, hd - ld, hd, 0.0, h, frame.clone());
            // Seat pad
            b.add_box(-hw, hw, -hd, hd - ld, seat_z - pad_t, seat_z, seat.clone());
            // Backrest panel
            b.add_box(-hw + lw, hw - lw, hd - ld, hd, h * 0.62, h - 0.02, seat);
            // Top rail
            b.add_box(-hw + lw, hw - lw, hd - ld, hd, h - 0.02, h, frame);
        }
        "desk" => {
            let top = mat_timber();
            let frame = mat_steel_dark();
            let top_t = (h * 0.055).clamp(0.025, 0.05);
            let leg_t = (w * 0.035).clamp(0.025, 0.05);
            b.add_box(-hw, hw, -hd, hd, h - top_t, h, top);
            // Left and right steel panel legs
            b.add_box(-hw + 0.02, -hw + 0.02 + leg_t, -hd + 0.02, hd - 0.02, 0.0, h - top_t, frame.clone());
            b.add_box(hw - 0.02 - leg_t, hw - 0.02, -hd + 0.02, hd - 0.02, 0.0, h - top_t, frame.clone());
            // Modesty panel
            let mp_t = (d * 0.04).clamp(0.015, 0.03);
            b.add_box(-hw + 0.02 + leg_t, hw - 0.02 - leg_t, hd - 0.06 - mp_t, hd - 0.06, h * 0.35, h - top_t, frame);
        }
        "bed" => {
            let frame = mat_timber();
            let matt = mat_linen();
            let pillow = mat_cushion(primary);
            let leg_h = (h * 0.18).min(0.12);
            let frame_t = (w * 0.04).clamp(0.03, 0.06);
            let base_top = (h * 0.42).max(leg_h + 0.05);
            let matt_top = (h * 0.88).max(base_top + 0.08);
            // 4 legs
            for sx in [-1.0, 1.0] {
                for sy in [-1.0, 1.0] {
                    let x0 = sx * (hw - frame_t * 0.5) - frame_t * 0.5;
                    let y0 = sy * (hd - frame_t * 0.5) - frame_t * 0.5;
                    b.add_box(x0, x0 + frame_t, y0, y0 + frame_t, 0.0, leg_h, frame.clone());
                }
            }
            // Platform frame
            b.add_box(-hw, hw, -hd, hd - frame_t, leg_h, base_top, frame.clone());
            // Headboard at +y full height
            b.add_box(-hw, hw, hd - frame_t, hd, leg_h, h, frame);
            // Mattress
            b.add_box(-hw + 0.02, hw - 0.02, -hd + 0.02, hd - frame_t, base_top, matt_top, matt);
            // Two pillows
            let pw = (w - 0.16) * 0.45;
            let pd = (d * 0.22).min(0.45);
            let py1 = hd - frame_t - 0.04;
            let py0 = py1 - pd;
            b.add_box(-pw - 0.02, -0.02, py0, py1, matt_top, h, pillow.clone());
            b.add_box(0.02, pw + 0.02, py0, py1, matt_top, h, pillow);
        }
        "wardrobe" => {
            let body = mat_timber();
            let door = mat_upholstery(primary);
            let handle = mat_chrome();
            let plinth_h = (h * 0.04).clamp(0.04, 0.10);
            let door_d = (d * 0.05).clamp(0.018, 0.035);
            // Plinth
            b.add_box(-hw, hw, -hd + door_d, hd, 0.0, plinth_h, body.clone());
            // Carcass
            b.add_box(-hw, hw, -hd + door_d, hd, plinth_h, h, body);
            // Two doors on front (-y)
            let gap = 0.004;
            let dw = (w - 3.0 * gap) * 0.5;
            b.add_box(-hw + gap, -hw + gap + dw, -hd + 0.015, -hd + door_d, plinth_h, h, door.clone());
            b.add_box(gap * 0.5, gap * 0.5 + dw, -hd + 0.015, -hd + door_d, plinth_h, h, door);
            // Chrome vertical handles
            let hz0 = h * 0.44;
            let hz1 = h * 0.56;
            b.add_box(-0.045, -0.025, -hd, -hd + 0.015, hz0, hz1, handle.clone());
            b.add_box(0.025, 0.045, -hd, -hd + 0.015, hz0, hz1, handle);
        }
        "kitchen_unit" => {
            let cab = mat_upholstery(primary);
            let top = mat_stone_top();
            let handle = mat_chrome();
            let plinth_h = (h * 0.11).clamp(0.05, 0.12);
            let top_t = (h * 0.05).clamp(0.025, 0.05);
            let door_d = 0.02f64.min(d * 0.06);
            b.add_box(-hw, hw, -hd + 0.05, hd, 0.0, plinth_h, mat_timber_dark());
            b.add_box(-hw, hw, -hd + door_d, hd, plinth_h, h - top_t, cab);
            b.add_box(-hw, hw, -hd, hd, h - top_t, h, top);
            b.add_box(-w * 0.25, w * 0.25, -hd, -hd + door_d, h - top_t - 0.12, h - top_t - 0.09, handle);
        }
        "bathtub" => {
            let porc = mat_porcelain();
            let chrome = mat_chrome();
            let rim_h = (h * 0.88).max(h - 0.08);
            let wall_t = (d.min(w) * 0.10).clamp(0.04, 0.09);
            let floor_t = (rim_h * 0.22).max(0.04);
            // Bottom slab
            b.add_box(-hw, hw, -hd, hd, 0.0, floor_t, porc.clone());
            // Four perimeter walls
            b.add_box(-hw, hw, -hd, -hd + wall_t, floor_t, rim_h, porc.clone());
            b.add_box(-hw, hw, hd - wall_t, hd, floor_t, rim_h, porc.clone());
            b.add_box(-hw, -hw + wall_t, -hd + wall_t, hd - wall_t, floor_t, rim_h, porc.clone());
            b.add_box(hw - wall_t, hw, -hd + wall_t, hd - wall_t, floor_t, rim_h, porc);
            // Chrome tap spout on +x rim
            b.add_box(hw - wall_t * 0.8, hw - wall_t * 0.2, -0.025, 0.025, rim_h, h, chrome);
        }
        "wc" => {
            let porc = mat_porcelain();
            let chrome = mat_chrome();
            let bowl_h = h * 0.52;
            let cistern_d = (d * 0.28).min(0.22);
            let bowl_w = w * 0.86;
            // Cistern at +y
            b.add_box(-hw, hw, hd - cistern_d, hd, bowl_h * 0.85, h - 0.02, porc.clone());
            // Pedestal
            b.add_box(-bowl_w * 0.35, bowl_w * 0.35, -hd * 0.6, hd - cistern_d, 0.0, bowl_h * 0.72, porc.clone());
            // Bowl
            b.add_box(-bowl_w * 0.5, bowl_w * 0.5, -hd, hd - cistern_d, bowl_h * 0.72, bowl_h, porc);
            // Chrome flush button on cistern top
            b.add_box(-0.03, 0.03, hd - cistern_d * 0.6, hd - cistern_d * 0.4, h - 0.02, h, chrome);
        }
        "basin" => {
            let porc = mat_porcelain();
            let chrome = mat_chrome();
            let bowl_z0 = h * 0.68;
            let bowl_z1 = h * 0.86;
            let ped_w = (w * 0.36).min(0.20);
            let ped_d = (d * 0.36).min(0.18);
            // Pedestal
            b.add_box(-ped_w * 0.5, ped_w * 0.5, -ped_d * 0.5, ped_d * 0.5, 0.0, bowl_z0, porc.clone());
            // Basin bowl
            b.add_box(-hw, hw, -hd, hd, bowl_z0, bowl_z1, porc);
            // Chrome tap at +y rear rim
            let tap_w = 0.04f64.min(w * 0.1);
            b.add_box(-tap_w * 0.5, tap_w * 0.5, hd - 0.08, hd - 0.02, bowl_z1, h, chrome);
        }
        "shower" => {
            let tray = mat_porcelain();
            let chrome = mat_chrome();
            let glass = mat_glass();
            let tray_h = (h * 0.05).clamp(0.05, 0.12);
            let gt = 0.015;
            let post_w = 0.035;
            // Tray
            b.add_box(-hw, hw, -hd, hd, 0.0, tray_h, tray);
            // Corner posts
            b.add_box(-hw, -hw + post_w, -hd, -hd + post_w, tray_h, h, chrome.clone());
            b.add_box(hw - post_w, hw, -hd, -hd + post_w, tray_h, h, chrome.clone());
            b.add_box(hw - post_w, hw, hd - post_w, hd, tray_h, h, chrome.clone());
            // Glass panels (front -y and right +x)
            b.add_box(-hw + post_w, hw - post_w, -hd + 0.01, -hd + 0.01 + gt, tray_h, h, glass.clone());
            b.add_box(hw - 0.01 - gt, hw - 0.01, -hd + post_w, hd - post_w, tray_h, h, glass);
            // Shower riser bar on back (+y)
            b.add_box(-0.015, 0.015, hd - 0.05, hd - 0.02, tray_h + 0.2, h - 0.06, chrome.clone());
            // Shower head
            b.add_box(-0.08, 0.08, hd - 0.25, hd - 0.02, h - 0.06, h - 0.02, chrome);
        }
        "radiator" => {
            let body = mat_radiator();
            let chrome = mat_chrome();
            let pd = d * 0.42;
            let valve_w = (w * 0.04).clamp(0.02, 0.04);
            let x0 = -hw + valve_w;
            let x1 = hw - valve_w;
            // Front & back steel panels
            b.add_box(x0, x1, -hd, -hd + pd, h * 0.08, h, body.clone());
            b.add_box(x0, x1, hd - pd, hd, h * 0.08, h, body);
            // Lower pipe feet / valves reaching z = 0 and +/-hw
            b.add_box(-hw, x0, -0.02, 0.02, 0.0, h * 0.25, chrome.clone());
            b.add_box(x1, hw, -0.02, 0.02, 0.0, h * 0.25, chrome);
        }
        "luminaire" => {
            let housing = mat_chrome();
            let diff = mat_diffuser();
            let can_w = w * 0.45;
            let can_d = d * 0.45;
            let diff_h = h * 0.45;
            let stem_h = h * 0.30;
            // Lower diffuser shade
            b.add_box(-hw, hw, -hd, hd, 0.0, diff_h, diff);
            // Middle stem
            b.add_box(-can_w * 0.3, can_w * 0.3, -can_d * 0.3, can_d * 0.3, diff_h, diff_h + stem_h, housing.clone());
            // Upper ceiling canopy
            b.add_box(-can_w * 0.5, can_w * 0.5, -can_d * 0.5, can_d * 0.5, diff_h + stem_h, h, housing);
        }
        _ => return None,
    }
    Some(b)
}

#[cfg(test)]
mod tests {
    use bim_doc::{EntityId, Op, Value};

    use crate::{Model, Session};

    fn id(s: &str) -> EntityId {
        EntityId::derive(s)
    }
    fn n(x: f64) -> Value {
        Value::Num(x)
    }
    fn r(s: &str) -> Value {
        Value::Ref(id(s))
    }
    fn set(seed: &str, key: &str, value: Value) -> Op {
        Op::Set { id: id(seed), key: key.into(), value }
    }
    fn create(ops: &mut Vec<Op>, seed: &str, kind: &str, props: &[(&str, Value)]) {
        ops.push(Op::Create { id: id(seed), kind: kind.into() });
        ops.push(set(seed, "_name", Value::Text(seed.into())));
        for (k, v) in props {
            ops.push(set(seed, k, v.clone()));
        }
    }

    #[test]
    fn roof_solid_is_closed_and_matches_closed_form() {
        let mut ops = Vec::new();
        create(&mut ops, "L1", "Level", &[("elevation", n(3.0))]);
        let pts = [10.0, 0.0, 16.0, 0.0, 17.0, 3.0, 13.0, 5.0, 10.0, 3.0];
        let slope = 0.35_f64;
        let thick = 0.22_f64;
        create(
            &mut ops,
            "R1",
            "Roof",
            &[
                ("level", r("L1")),
                ("boundary", Value::List(pts.iter().map(|&v| n(v)).collect())),
                ("slope", n(slope)),
                ("angle", n(0.6)),
                ("thickness", n(thick)),
                ("eave_elevation", n(0.4)),
            ],
        );
        let mut s = Session::new();
        s.apply(ops);
        let m = s.mesh("R1").unwrap();
        assert!(m.is_closed());
        assert!(m.to_solid().is_closed_manifold());
        let model = s.model();
        assert_eq!(model.roofs.len(), 1);
        let rg = &model.roofs[0];
        let plan_area = rg.volume / thick;
        assert!((m.volume() - rg.volume).abs() < 1e-9);
        assert!((rg.area - plan_area * (1.0 + slope * slope).sqrt()).abs() < 1e-9);
        let (lo, _) = m.bounds().unwrap();
        assert!((lo.z - 3.4).abs() < 1e-9, "first vertex sits at level + eave_elevation = 3.4, got {}", lo.z);
    }

    #[test]
    fn product_updates_recompute_opening_host_wall_and_furniture_incrementally() {
        let mut ops = Vec::new();
        create(&mut ops, "L0", "Level", &[("elevation", n(0.0))]);
        create(
            &mut ops,
            "WT",
            "WallType",
            &[
                ("layer_thickness", Value::List(vec![n(0.2)])),
                ("layer_material", Value::List(vec![r("MBLOCK")])),
            ],
        );
        create(&mut ops, "MBLOCK", "Material", &[("name", Value::Text("block".into()))]);
        create(&mut ops, "D1", "Product", &[("category", Value::Text("door".into())), ("width", n(0.9)), ("height", n(2.0))]);
        create(
            &mut ops,
            "SOFA",
            "Product",
            &[("category", Value::Text("furniture".into())), ("size", Value::List(vec![n(2.0), n(0.9), n(0.8)]))],
        );
        create(
            &mut ops,
            "W1",
            "Wall",
            &[("level", r("L0")), ("type", r("WT")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(6.0)), ("y2", n(0.0)), ("height", n(3.0))],
        );
        create(&mut ops, "O1", "Opening", &[("host", r("W1")), ("offset", n(1.0)), ("sill", n(0.0)), ("product", r("D1"))]);
        create(
            &mut ops,
            "F1",
            "Furniture",
            &[("level", r("L0")), ("x", n(5.0)), ("y", n(5.0)), ("angle", n(0.0)), ("product", r("SOFA"))],
        );
        create(
            &mut ops,
            "F2",
            "Furniture",
            &[
                ("level", r("L0")),
                ("x", n(10.0)),
                ("y", n(5.0)),
                ("angle", n(0.0)),
                ("product", r("SOFA")),
                ("size", Value::List(vec![n(1.0), n(0.5), n(0.4)])),
            ],
        );
        let mut s = Session::new();
        s.apply(ops);
        assert!((s.solid("W1").unwrap().volume() - 0.2 * (18.0 - 0.9 * 2.0)).abs() < 1e-9);
        assert!((s.solid("F1").unwrap().volume() - 2.0 * 0.9 * 0.8).abs() < 1e-9);
        assert!((s.solid("F2").unwrap().volume() - 1.0 * 0.5 * 0.4).abs() < 1e-9);

        let stats = s.apply(vec![set("D1", "width", n(1.1))]);
        assert_eq!(stats.solids, vec!["O1".to_string(), "W1".to_string()]);
        assert!((s.solid("W1").unwrap().volume() - 0.2 * (18.0 - 1.1 * 2.0)).abs() < 1e-9);

        let stats = s.apply(vec![set("SOFA", "size", Value::List(vec![n(2.2), n(1.0), n(0.9)]))]);
        assert!(stats.solids.contains(&"F1".to_string()));
        assert!(!stats.solids.contains(&"W1".to_string()));
        assert!((s.solid("F1").unwrap().volume() - 2.2 * 1.0 * 0.9).abs() < 1e-9);
        assert!((s.solid("F2").unwrap().volume() - 1.0 * 0.5 * 0.4).abs() < 1e-9);

        let fresh = Model::compile(s.document());
        assert_eq!(s.model(), fresh);
    }

    #[test]
    fn all_14_furniture_templates_are_closed_bounded_and_multi_material() {
        let cases: &[(&str, [f64; 3], usize)] = &[
            ("sofa", [2.2, 0.92, 0.85], 2),
            ("armchair", [0.85, 0.9, 0.85], 2),
            ("table", [1.6, 0.9, 0.75], 1),
            ("chair", [0.45, 0.5, 0.9], 2),
            ("desk", [1.4, 0.7, 0.75], 2),
            ("bed", [1.6, 2.0, 0.5], 2),
            ("wardrobe", [1.0, 0.6, 2.1], 2),
            ("kitchen_unit", [0.6, 0.6, 0.9], 2),
            ("bathtub", [1.7, 0.75, 0.55], 2),
            ("wc", [0.4, 0.7, 0.78], 2),
            ("basin", [0.55, 0.45, 0.85], 2),
            ("shower", [0.9, 0.9, 2.0], 2),
            ("radiator", [1.0, 0.1, 0.6], 1),
            ("luminaire", [0.4, 0.4, 0.2], 2),
        ];
        let mut ops = Vec::new();
        create(&mut ops, "L0", "Level", &[("elevation", n(0.0))]);
        for (i, (tpl, size, _)) in cases.iter().enumerate() {
            let pseed = format!("P_{tpl}");
            let fseed = format!("F_{tpl}");
            create(
                &mut ops,
                &pseed,
                "Product",
                &[
                    ("category", Value::Text("furniture".into())),
                    ("size", Value::List(size.iter().map(|&v| n(v)).collect())),
                    ("colour", Value::Text("#4a647c".into())),
                    ("geometry_template", Value::Text((*tpl).into())),
                ],
            );
            create(
                &mut ops,
                &fseed,
                "Furniture",
                &[
                    ("level", r("L0")),
                    ("x", n(i as f64 * 4.0)),
                    ("y", n(0.0)),
                    ("angle", n(0.0)),
                    ("product", r(&pseed)),
                ],
            );
        }
        let mut s = Session::new();
        s.apply(ops);
        let model = s.model();
        for (i, (tpl, [w, d, h], min_mats)) in cases.iter().enumerate() {
            let fseed = format!("F_{tpl}");
            let el = model.element(id(&fseed)).unwrap_or_else(|| panic!("missing {tpl}"));
            assert!(el.mesh.is_closed(), "{tpl} mesh not closed");
            assert!(el.mesh.to_solid().is_closed_manifold(), "{tpl} not closed manifold");
            let (lo, hi) = el.mesh.bounds().unwrap();
            let x = i as f64 * 4.0;
            assert!(lo.x >= x - w * 0.5 - 1e-9 && hi.x <= x + w * 0.5 + 1e-9, "{tpl} x bounds");
            assert!(lo.y >= -d * 0.5 - 1e-9 && hi.y <= d * 0.5 + 1e-9, "{tpl} y bounds");
            assert!(lo.z >= -1e-9 && hi.z <= *h + 1e-9, "{tpl} z bounds");
            assert!(hi.x - lo.x >= 0.5 * w, "{tpl} fills x");
            assert!(hi.y - lo.y >= 0.5 * d, "{tpl} fills y");
            assert!(hi.z - lo.z >= 0.5 * h, "{tpl} fills z");
            assert!(el.mesh.parts.len() >= 2, "{tpl} should be multi-part");
            let distinct: std::collections::HashSet<u32> = el.mesh.parts.iter().map(|p| p.material_id).collect();
            assert!(distinct.len() >= *min_mats, "{tpl} needs >= {min_mats} materials, got {}", distinct.len());
        }
    }
}
