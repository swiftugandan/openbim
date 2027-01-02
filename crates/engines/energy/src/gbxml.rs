//! Valid gbXML (v7.03 / 6.01 compatible) analytical thermal model export over [`EnergyModel`].
//!
//! Consumes the exact zones, envelope surfaces, openings, thermal layers, U-values, SHGC, solar
//! absorptance, and site location computed by [`crate::build_energy_model`].

use std::collections::BTreeMap;
use std::fmt::Write as _;

use bim_doc::{Document, Entity, Value};

use crate::{EnergyModel, ThermalLayer, ThermalOpening, ThermalSurface};

/// Serializes an [`EnergyModel`] (and its originating [`Document`] for exact world coordinates)
/// as a well-formed gbXML v7.03 document (`http://www.gbxml.org/schema`).
pub fn to_gbxml(model: &EnergyModel, doc: &Document, building_name: &str) -> String {
    let mut xml = String::with_capacity(4096);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(
        "<gbXML xmlns=\"http://www.gbxml.org/schema\" temperatureUnit=\"C\" lengthUnit=\"Meters\" \
         areaUnit=\"SquareMeters\" volumeUnit=\"CubicMeters\" useSIUnitsForResults=\"true\" \
         version=\"7.03\">\n",
    );

    let site_elevation = doc
        .entities()
        .find(|e| e.kind == "Site")
        .and_then(|e| get_num(e, "ground_elevation"))
        .unwrap_or(0.0);

    let level_elev_by_name: BTreeMap<String, f64> = doc
        .entities()
        .filter(|e| e.kind == "Level")
        .filter_map(|e| Some((bim_model::entity_name(e), get_num(e, "elevation").unwrap_or(0.0))))
        .collect();

    let by_name: BTreeMap<String, &Entity> = doc
        .entities()
        .map(|e| (bim_model::entity_name(e), e))
        .collect();

    // Map room id -> (space xml id, zone xml id).
    let mut space_ids: BTreeMap<&str, (String, String)> = BTreeMap::new();
    for (i, z) in model.zones.iter().enumerate() {
        space_ids.insert(
            z.room.as_str(),
            (format!("space-{}", i + 1), format!("zone-{}", i + 1)),
        );
    }

    // Collect deduplicated Materials, Layers, Constructions, and WindowTypes.
    let mut materials: Vec<MatRec> = Vec::new();
    let mut mat_index: BTreeMap<String, String> = BTreeMap::new();
    let mut layers: Vec<LayerRec> = Vec::new();
    let mut constructions: Vec<ConstrRec> = Vec::new();
    let mut constr_index: BTreeMap<String, String> = BTreeMap::new();
    let mut window_types: Vec<WinTypeRec> = Vec::new();
    let mut wtype_index: BTreeMap<String, String> = BTreeMap::new();

    let mut register_material = |layer: &ThermalLayer| -> String {
        let key = format!(
            "{}|{:.6}|{:.6}|{:.6}",
            layer.material,
            layer.thickness_m,
            layer.conductivity.unwrap_or(-1.0),
            layer.density.unwrap_or(-1.0)
        );
        if let Some(id) = mat_index.get(&key) {
            return id.clone();
        }
        let id = format!("mat-{}", materials.len() + 1);
        let r_val = layer
            .conductivity
            .filter(|&k| k > 0.0 && k.is_finite())
            .map(|k| layer.thickness_m / k);
        materials.push(MatRec {
            id: id.clone(),
            name: layer.material.clone(),
            thickness_m: layer.thickness_m.max(0.0),
            conductivity: layer.conductivity,
            density: layer.density,
            r_value: r_val,
        });
        mat_index.insert(key, id.clone());
        id
    };

    let mut surf_constr_ids: Vec<String> = Vec::with_capacity(model.surfaces.len());
    for surf in &model.surfaces {
        let layer_sig: Vec<String> = surf
            .layers
            .iter()
            .map(|l| format!("{}:{:.6}:{:.6}", l.material, l.thickness_m, l.conductivity.unwrap_or(-1.0)))
            .collect();
        let key = format!("{}|{:.6}|{:.6}|{}", surf.kind, surf.u_value, surf.solar_absorptance, layer_sig.join(";"));
        let cid = if let Some(existing) = constr_index.get(&key) {
            existing.clone()
        } else {
            let cid = format!("constr-{}", constructions.len() + 1);
            let layer_id = if !surf.layers.is_empty() {
                let lid = format!("layer-{}", layers.len() + 1);
                let mat_ids: Vec<String> = surf.layers.iter().map(&mut register_material).collect();
                layers.push(LayerRec { id: lid.clone(), material_ids: mat_ids });
                Some(lid)
            } else {
                None
            };
            constructions.push(ConstrRec {
                id: cid.clone(),
                name: format!("{} ({})", surf.kind, surf.id),
                u_value: surf.u_value.max(0.0),
                solar_absorptance: surf.is_exterior.then_some(surf.solar_absorptance.clamp(0.0, 1.0)),
                layer_id,
            });
            constr_index.insert(key, cid.clone());
            cid
        };
        surf_constr_ids.push(cid);
    }

    let mut op_type_ids: Vec<String> = Vec::with_capacity(model.openings.len());
    for op in &model.openings {
        if op.kind == "window" {
            let key = format!("win|{:.6}|{:.6}", op.u_value, op.shgc);
            let wid = if let Some(existing) = wtype_index.get(&key) {
                existing.clone()
            } else {
                let wid = format!("wt-{}", window_types.len() + 1);
                window_types.push(WinTypeRec {
                    id: wid.clone(),
                    name: format!("Window U={:.2} SHGC={:.2}", op.u_value, op.shgc),
                    u_value: op.u_value.max(0.0),
                    shgc: op.shgc.clamp(0.0, 1.0),
                });
                wtype_index.insert(key, wid.clone());
                wid
            };
            op_type_ids.push(wid);
        } else {
            let key = format!("door|{:.6}|{:.6}", op.u_value, op.shgc);
            let cid = if let Some(existing) = constr_index.get(&key) {
                existing.clone()
            } else {
                let cid = format!("constr-{}", constructions.len() + 1);
                constructions.push(ConstrRec {
                    id: cid.clone(),
                    name: format!("Door U={:.2}", op.u_value),
                    u_value: op.u_value.max(0.0),
                    solar_absorptance: None,
                    layer_id: None,
                });
                constr_index.insert(key, cid.clone());
                cid
            };
            op_type_ids.push(cid);
        }
    }

    // Group openings by host wall name.
    let mut openings_by_wall: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (idx, op) in model.openings.iter().enumerate() {
        openings_by_wall.entry(op.host_wall.as_str()).or_default().push(idx);
    }

    // <Campus>
    xml.push_str("  <Campus id=\"campus-1\">\n");
    xml.push_str("    <Location>\n");
    let _ = writeln!(xml, "      <Name>{}</Name>", esc(&model.site.name));
    let _ = writeln!(xml, "      <Latitude>{}</Latitude>", fmt_num(model.site.latitude_deg));
    let _ = writeln!(xml, "      <Longitude>{}</Longitude>", fmt_num(model.site.longitude_deg));
    let _ = writeln!(xml, "      <Elevation>{}</Elevation>", fmt_num(site_elevation));
    xml.push_str("    </Location>\n");

    let _ = writeln!(xml, "    <Building id=\"building-1\" buildingType=\"Office\">");
    let _ = writeln!(xml, "      <Name>{}</Name>", esc(building_name));
    let _ = writeln!(xml, "      <Area>{}</Area>", fmt_num(model.total_floor_area_m2));

    // <Space> elements matching energy/arch room net areas & volumes.
    for (i, z) in model.zones.iter().enumerate() {
        let space_id = format!("space-{}", i + 1);
        let zone_id = format!("zone-{}", i + 1);
        let display = z.space_name.as_deref().unwrap_or(&z.room);
        let elev = level_elev_by_name.get(&z.level).copied().unwrap_or(0.0);
        let _ = writeln!(xml, "      <Space id=\"{space_id}\" zoneIdRef=\"{zone_id}\">");
        let _ = writeln!(xml, "        <Name>{}</Name>", esc(display));
        let _ = writeln!(xml, "        <Area>{}</Area>", fmt_num(z.floor_area_m2));
        let _ = writeln!(xml, "        <Volume>{}</Volume>", fmt_num(z.volume_m3));
        if z.boundary.len() >= 3 {
            let pts: Vec<[f64; 3]> = z.boundary.iter().map(|p| [p[0], p[1], elev]).collect();
            write_planar_geometry(&mut xml, "        ", &pts);
        }
        xml.push_str("      </Space>\n");
    }
    xml.push_str("    </Building>\n");

    // <Surface> elements (walls, roofs, ground slabs) with nested <Opening> elements.
    for (si, surf) in model.surfaces.iter().enumerate() {
        let sid = format!("surf-{}-{}", si + 1, slug(&surf.id));
        let stype = surface_type(&surf.kind);
        let exposed = if surf.is_exterior && stype != "SlabOnGrade" { "true" } else { "false" };
        let cid = &surf_constr_ids[si];
        let _ = writeln!(
            xml,
            "    <Surface id=\"{sid}\" surfaceType=\"{stype}\" constructionIdRef=\"{cid}\" exposedToSun=\"{exposed}\">"
        );
        let _ = writeln!(xml, "      <Name>{}</Name>", esc(&surf.id));
        if let Some(room) = surf.zone_room.as_deref() {
            if let Some((sp_id, _)) = space_ids.get(room) {
                let _ = writeln!(xml, "      <AdjacentSpaceId spaceIdRef=\"{sp_id}\"/>");
            }
        }
        let host_ops: Vec<&ThermalOpening> = openings_by_wall
            .get(surf.id.as_str())
            .into_iter()
            .flatten()
            .map(|&oi| &model.openings[oi])
            .collect();
        let (width, height, quad) = surface_geometry(surf, &by_name, doc, &host_ops);
        let az_deg = surf.azimuth_true_rad.to_degrees().rem_euclid(360.0);
        let tilt_deg = surf.tilt_rad.to_degrees().clamp(0.0, 180.0);
        write_rect_geometry(&mut xml, "      ", az_deg, tilt_deg, width, height, quad[0]);
        write_planar_geometry(&mut xml, "      ", &quad);

        if let Some(op_idxs) = openings_by_wall.get(surf.id.as_str()) {
            for &oi in op_idxs {
                let op = &model.openings[oi];
                let oid = format!("op-{}-{}", oi + 1, slug(&op.id));
                let ref_id = &op_type_ids[oi];
                if op.kind == "window" {
                    let _ = writeln!(
                        xml,
                        "      <Opening id=\"{oid}\" openingType=\"FixedWindow\" windowTypeIdRef=\"{ref_id}\">"
                    );
                } else {
                    let _ = writeln!(
                        xml,
                        "      <Opening id=\"{oid}\" openingType=\"NonSlidingDoor\" constructionIdRef=\"{ref_id}\">"
                    );
                }
                let _ = writeln!(xml, "        <Name>{}</Name>", esc(&op.id));
                let op_quad = opening_geometry(op, &quad, width, height, by_name.get(&op.id).copied());
                let op_az_deg = op.azimuth_true_rad.to_degrees().rem_euclid(360.0);
                write_rect_geometry(&mut xml, "        ", op_az_deg, 90.0, op.width_m, op.height_m, op_quad[0]);
                write_planar_geometry(&mut xml, "        ", &op_quad);
                xml.push_str("      </Opening>\n");
            }
        }
        xml.push_str("    </Surface>\n");
    }

    xml.push_str("  </Campus>\n");

    // <Construction>
    for c in &constructions {
        let _ = writeln!(xml, "  <Construction id=\"{}\">", c.id);
        let _ = writeln!(xml, "    <Name>{}</Name>", esc(&c.name));
        let _ = writeln!(xml, "    <U-value unit=\"WPerSquareMeterK\">{}</U-value>", fmt_num(c.u_value));
        if let Some(abs) = c.solar_absorptance {
            let _ = writeln!(xml, "    <Absorptance unit=\"Fraction\" type=\"ExtSolar\">{}</Absorptance>", fmt_num(abs));
        }
        if let Some(lid) = &c.layer_id {
            let _ = writeln!(xml, "    <LayerId layerIdRef=\"{lid}\"/>");
        }
        xml.push_str("  </Construction>\n");
    }

    // <Layer>
    for l in &layers {
        let _ = writeln!(xml, "  <Layer id=\"{}\">", l.id);
        for mid in &l.material_ids {
            let _ = writeln!(xml, "    <MaterialId materialIdRef=\"{mid}\"/>");
        }
        xml.push_str("  </Layer>\n");
    }

    // <Material>
    for m in &materials {
        let _ = writeln!(xml, "  <Material id=\"{}\">", m.id);
        let _ = writeln!(xml, "    <Name>{}</Name>", esc(&m.name));
        let _ = writeln!(xml, "    <Thickness unit=\"Meters\">{}</Thickness>", fmt_num(m.thickness_m));
        if let Some(r) = m.r_value {
            let _ = writeln!(xml, "    <R-value unit=\"SquareMeterKPerW\">{}</R-value>", fmt_num(r));
        }
        if let Some(k) = m.conductivity {
            let _ = writeln!(xml, "    <Conductivity unit=\"WPerMeterK\">{}</Conductivity>", fmt_num(k));
        }
        if let Some(d) = m.density {
            let _ = writeln!(xml, "    <Density unit=\"KgPerCubicM\">{}</Density>", fmt_num(d));
        }
        xml.push_str("  </Material>\n");
    }

    // <WindowType>
    for wt in &window_types {
        let _ = writeln!(xml, "  <WindowType id=\"{}\">", wt.id);
        let _ = writeln!(xml, "    <Name>{}</Name>", esc(&wt.name));
        let _ = writeln!(xml, "    <U-value unit=\"WPerSquareMeterK\">{}</U-value>", fmt_num(wt.u_value));
        let _ = writeln!(
            xml,
            "    <SolarHeatGainCoeff unit=\"Fraction\" solarIncidentAngle=\"0\">{}</SolarHeatGainCoeff>",
            fmt_num(wt.shgc)
        );
        let _ = writeln!(
            xml,
            "    <Transmittance unit=\"Fraction\" type=\"Solar\">{}</Transmittance>",
            fmt_num(wt.shgc)
        );
        xml.push_str("  </WindowType>\n");
    }

    // <Zone>
    for (i, z) in model.zones.iter().enumerate() {
        let zone_id = format!("zone-{}", i + 1);
        let display = z.space_name.as_deref().unwrap_or(&z.room);
        let _ = writeln!(xml, "  <Zone id=\"{zone_id}\">");
        let _ = writeln!(xml, "    <Name>{}</Name>", esc(display));
        let _ = writeln!(xml, "    <DesignHeatT unit=\"C\">{}</DesignHeatT>", fmt_num(model.site.t_indoor_heat_c));
        let _ = writeln!(xml, "    <DesignCoolT unit=\"C\">{}</DesignCoolT>", fmt_num(model.site.t_indoor_cool_c));
        xml.push_str("  </Zone>\n");
    }

    xml.push_str("</gbXML>\n");
    xml
}

struct MatRec {
    id: String,
    name: String,
    thickness_m: f64,
    conductivity: Option<f64>,
    density: Option<f64>,
    r_value: Option<f64>,
}

struct LayerRec {
    id: String,
    material_ids: Vec<String>,
}

struct ConstrRec {
    id: String,
    name: String,
    u_value: f64,
    solar_absorptance: Option<f64>,
    layer_id: Option<String>,
}

struct WinTypeRec {
    id: String,
    name: String,
    u_value: f64,
    shgc: f64,
}

fn surface_type(kind: &str) -> &'static str {
    match kind {
        "ExteriorWall" => "ExteriorWall",
        "InteriorWall" => "InteriorWall",
        "Roof" => "Roof",
        "SlabOnGrade" => "SlabOnGrade",
        "InteriorFloor" => "InteriorFloor",
        "Ceiling" => "Ceiling",
        _ => "ExteriorWall",
    }
}

fn surface_geometry(
    surf: &ThermalSurface,
    by_name: &BTreeMap<String, &Entity>,
    doc: &Document,
    openings: &[&ThermalOpening],
) -> (f64, f64, [[f64; 3]; 4]) {
    if let Some(ent) = by_name.get(&surf.id).copied() {
        if ent.kind == "Wall" {
            if let (Some(x1), Some(y1), Some(x2), Some(y2), Some(h)) = (
                get_num(ent, "x1"),
                get_num(ent, "y1"),
                get_num(ent, "x2"),
                get_num(ent, "y2"),
                get_num(ent, "height"),
            ) {
                let z0 = level_elev(doc, ent, "level") + get_num(ent, "base_offset").unwrap_or(0.0);
                let len = (x2 - x1).hypot(y2 - y1);
                if len > 1e-6 && h > 1e-6 {
                    let quad = [
                        [x1, y1, z0],
                        [x2, y2, z0],
                        [x2, y2, z0 + h],
                        [x1, y1, z0 + h],
                    ];
                    return (len, h, quad);
                }
            }
        }
    }
    let area = surf.gross_area_m2.max(surf.net_area_m2).max(1e-4);
    let min_w = openings.iter().map(|o| o.width_m).fold(0.0_f64, f64::max);
    let w = area.sqrt().max(min_w).max(1e-3);
    let h = area / w;
    let quad = if (surf.tilt_rad - std::f64::consts::PI).abs() < 0.25 || surf.tilt_rad.abs() < 0.25 {
        [[0.0, 0.0, 0.0], [w, 0.0, 0.0], [w, h, 0.0], [0.0, h, 0.0]]
    } else {
        let ux = surf.azimuth_true_rad.cos();
        let uy = -surf.azimuth_true_rad.sin();
        let nx = surf.azimuth_true_rad.sin();
        let ny = surf.azimuth_true_rad.cos();
        let z0 = 0.0;
        let tilt_sin = surf.tilt_rad.sin();
        let tilt_cos = surf.tilt_rad.cos();
        let dx_h = -nx * h * tilt_cos;
        let dy_h = -ny * h * tilt_cos;
        let dz_h = h * tilt_sin;
        [
            [0.0, 0.0, z0],
            [ux * w, uy * w, z0],
            [ux * w + dx_h, uy * w + dy_h, z0 + dz_h],
            [dx_h, dy_h, z0 + dz_h],
        ]
    };
    (w, h, quad)
}

fn opening_geometry(
    op: &ThermalOpening,
    host_quad: &[[f64; 3]; 4],
    host_w: f64,
    host_h: f64,
    ent: Option<&Entity>,
) -> [[f64; 3]; 4] {
    let p0 = host_quad[0];
    let p1 = host_quad[1];
    let p3 = host_quad[3];
    let u = [
        (p1[0] - p0[0]) / host_w.max(1e-6),
        (p1[1] - p0[1]) / host_w.max(1e-6),
        (p1[2] - p0[2]) / host_w.max(1e-6),
    ];
    let v = [
        (p3[0] - p0[0]) / host_h.max(1e-6),
        (p3[1] - p0[1]) / host_h.max(1e-6),
        (p3[2] - p0[2]) / host_h.max(1e-6),
    ];
    let offset = ent.and_then(|e| get_num(e, "offset")).unwrap_or(0.0);
    let sill = op.sill_m;
    let pt = |s: f64, t: f64| {
        [
            p0[0] + u[0] * s + v[0] * t,
            p0[1] + u[1] * s + v[1] * t,
            p0[2] + u[2] * s + v[2] * t,
        ]
    };
    [
        pt(offset, sill),
        pt(offset + op.width_m, sill),
        pt(offset + op.width_m, sill + op.height_m),
        pt(offset, sill + op.height_m),
    ]
}

fn write_rect_geometry(
    xml: &mut String,
    indent: &str,
    az_deg: f64,
    tilt_deg: f64,
    width: f64,
    height: f64,
    origin: [f64; 3],
) {
    let _ = writeln!(xml, "{indent}<RectangularGeometry>");
    let _ = writeln!(xml, "{indent}  <Azimuth>{}</Azimuth>", fmt_num(az_deg));
    let _ = writeln!(xml, "{indent}  <Tilt>{}</Tilt>", fmt_num(tilt_deg));
    let _ = writeln!(xml, "{indent}  <Width>{}</Width>", fmt_num(width));
    let _ = writeln!(xml, "{indent}  <Height>{}</Height>", fmt_num(height));
    write_point(xml, indent, "  ", origin);
    let _ = writeln!(xml, "{indent}</RectangularGeometry>");
}

fn write_planar_geometry(xml: &mut String, indent: &str, pts: &[[f64; 3]]) {
    let _ = writeln!(xml, "{indent}<PlanarGeometry>");
    let _ = writeln!(xml, "{indent}  <PolyLoop>");
    for &p in pts {
        write_point(xml, indent, "    ", p);
    }
    let _ = writeln!(xml, "{indent}  </PolyLoop>");
    let _ = writeln!(xml, "{indent}</PlanarGeometry>");
}

fn write_point(xml: &mut String, indent: &str, extra: &str, p: [f64; 3]) {
    let _ = writeln!(xml, "{indent}{extra}<CartesianPoint>");
    let _ = writeln!(xml, "{indent}{extra}  <Coordinate>{}</Coordinate>", fmt_num(p[0]));
    let _ = writeln!(xml, "{indent}{extra}  <Coordinate>{}</Coordinate>", fmt_num(p[1]));
    let _ = writeln!(xml, "{indent}{extra}  <Coordinate>{}</Coordinate>", fmt_num(p[2]));
    let _ = writeln!(xml, "{indent}{extra}</CartesianPoint>");
}

fn get_num(e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn level_elev(doc: &Document, e: &Entity, key: &str) -> f64 {
    match e.props.get(key) {
        Some(Value::Ref(id)) => doc.get(*id).and_then(|l| get_num(l, "elevation")).unwrap_or(0.0),
        _ => 0.0,
    }
}

fn fmt_num(x: f64) -> String {
    if !x.is_finite() {
        return "0".to_string();
    }
    let clean = if x.abs() < 1e-12 { 0.0 } else { x };
    let s = format!("{clean:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".to_string()
    } else {
        s.to_string()
    }
}

fn slug(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if out.is_empty() {
        "e".to_string()
    } else {
        out
    }
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && c != '\n' && c != '\r' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_energy_model;
    use bim_doc::{EntityId, Op};
    use bim_plugin::EngineContext;

    fn n(x: f64) -> Value {
        Value::Num(x)
    }
    fn t(s: &str) -> Value {
        Value::Text(s.into())
    }
    fn r(s: &str) -> Value {
        Value::Ref(EntityId::derive(s))
    }
    fn list(xs: &[f64]) -> Value {
        Value::List(xs.iter().map(|&x| Value::Num(x)).collect())
    }

    #[test]
    fn emits_valid_gbxml_with_zones_surfaces_openings_and_constructions() {
        let mut doc = Document::new();
        let ents = vec![
            ("SITE", "Site", vec![("name", t("HQ")), ("latitude", n(51.5)), ("longitude", n(-0.12)), ("ground_elevation", n(12.5))]),
            ("L0", "Level", vec![("elevation", n(0.0)), ("name", t("Ground"))]),
            ("L1", "Level", vec![("elevation", n(3.0)), ("name", t("First"))]),
            ("MB", "Material", vec![("name", t("Brick")), ("conductivity", n(0.77)), ("density", n(1800.0)), ("solar_absorptance", n(0.65))]),
            ("MG", "Material", vec![("name", t("LowE Glass")), ("shgc", n(0.42))]),
            ("WT", "WallType", vec![("layer_thickness", list(&[0.2])), ("layer_material", Value::List(vec![r("MB")])), ("layer_role", Value::List(vec![t("core")]))]),
            ("W1", "Wall", vec![("level", r("L0")), ("type", r("WT")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(5.0)), ("y2", n(0.0)), ("height", n(3.0))]),
            ("W2", "Wall", vec![("level", r("L0")), ("type", r("WT")), ("x1", n(5.0)), ("y1", n(0.0)), ("x2", n(5.0)), ("y2", n(4.0)), ("height", n(3.0))]),
            ("W3", "Wall", vec![("level", r("L0")), ("type", r("WT")), ("x1", n(5.0)), ("y1", n(4.0)), ("x2", n(0.0)), ("y2", n(4.0)), ("height", n(3.0))]),
            ("W4", "Wall", vec![("level", r("L0")), ("type", r("WT")), ("x1", n(0.0)), ("y1", n(4.0)), ("x2", n(0.0)), ("y2", n(0.0)), ("height", n(3.0))]),
            ("WIN1", "Opening", vec![("host", r("W1")), ("kind", t("window")), ("offset", n(1.0)), ("sill", n(0.9)), ("width", n(1.5)), ("height", n(1.2)), ("glass_material", r("MG"))]),
            ("S0", "Slab", vec![("level", r("L0")), ("boundary", list(&[0.0, 0.0, 5.0, 0.0, 5.0, 4.0, 0.0, 4.0])), ("thickness", n(0.2)), ("material", r("MB"))]),
            ("SP1", "Space", vec![("level", r("L0")), ("x", n(2.5)), ("y", n(2.0)), ("name", t("Office"))]),
        ];
        for (name, kind, props) in ents {
            let id = EntityId::derive(name);
            doc.apply(Op::Create { id, kind: kind.into() }).unwrap();
            doc.apply(Op::Set { id, key: "_name".into(), value: t(name) }).unwrap();
            for (k, v) in props {
                doc.apply(Op::Set { id, key: k.into(), value: v }).unwrap();
            }
        }
        let ctx = EngineContext::new(&doc);
        let em = build_energy_model(&ctx);
        let xml = to_gbxml(&em, &doc, "HQ");
        assert!(xml.contains("xmlns=\"http://www.gbxml.org/schema\""), "{xml}");
        assert!(xml.contains("<Latitude>51.5</Latitude>"), "{xml}");
        assert!(xml.contains("<Longitude>-0.12</Longitude>"), "{xml}");
        assert!(xml.contains("<Elevation>12.5</Elevation>"), "{xml}");
        assert!(xml.contains("<Space id=\"space-1\""), "{xml}");
        assert!(xml.contains("openingType=\"FixedWindow\""), "{xml}");
        assert!(xml.contains("<SolarHeatGainCoeff unit=\"Fraction\" solarIncidentAngle=\"0\">0.42</SolarHeatGainCoeff>"), "{xml}");
        assert!(xml.contains("<Construction id=\"constr-1\">"), "{xml}");
        assert!(xml.contains("<Layer id=\"layer-1\">"), "{xml}");
        assert!(xml.contains("<Material id=\"mat-1\">"), "{xml}");
    }
}
