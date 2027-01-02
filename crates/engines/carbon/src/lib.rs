//! `bim-carbon`: A1–A3 cradle-to-gate embodied carbon takeoff engine ([`CarbonEngine`], trade `carbon`).
//!
//! Computes `mass_kg = volume_m3 × Material.density` and `kgco2e = mass_kg × Material.embodied_carbon`
//! across compiled building elements (multi-layer walls, slabs, roofs, columns, beams, foundations,
//! chimneys, openings, stairs, ramps, curtain walls, and MEP segments).
//!
//! Output JSON matches `spec/cli.md`:
//! `{"total_kgco2e","kgco2e_per_m2","by_discipline":{…},"by_material":[{"material","mass_kg","kgco2e"}]}`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use bim_arch::ArchEngine;
use bim_doc::{Entity, EntityId, Value};
use bim_model::{Model, PartRole};
use bim_plugin::{EngineContext, EngineError, Metric, TradeEngine};
use serde_json::{json, Map, Value as Json};

/// The `carbon` trade engine.
#[derive(Debug, Clone, Copy, Default)]
pub struct CarbonEngine;

impl CarbonEngine {
    pub fn new() -> Self {
        CarbonEngine
    }
}

impl TradeEngine for CarbonEngine {
    fn name(&self) -> &str {
        "carbon"
    }

    fn solve(&self, ctx: &EngineContext<'_>) -> Result<Json, EngineError> {
        Ok(solve_carbon(ctx))
    }

    fn metrics(&self, result: &Json) -> Vec<Metric> {
        let kgco2e_per_m2 = result
            .get("kgco2e_per_m2")
            .and_then(Json::as_f64)
            .filter(|x| x.is_finite())
            .unwrap_or(0.0);
        vec![Metric { key: "kgco2e_per_m2".to_string(), value: kgco2e_per_m2 }]
    }
}

#[derive(Default)]
struct MatAgg {
    mass_kg: f64,
    kgco2e: f64,
}

fn solve_carbon(ctx: &EngineContext<'_>) -> Json {
    let model = ctx.model();
    let ents = ctx.entities();
    let names: BTreeMap<EntityId, &str> = ents.iter().map(|(n, e)| (e.id, n.as_str())).collect();
    let by_id: BTreeMap<EntityId, &Entity> = ents.iter().map(|(_, e)| (e.id, *e)).collect();

    // Map Material entity id -> (display key = _name, density, embodied_carbon)
    let mut mat_by_id: BTreeMap<EntityId, (String, f64, f64)> = BTreeMap::new();
    let mut mat_id_by_name: BTreeMap<String, EntityId> = BTreeMap::new();
    for (name, e) in &ents {
        if e.kind == "Material" {
            let density = get_num(e, "density").filter(|&x| x >= 0.0).unwrap_or(0.0);
            let ec = get_num(e, "embodied_carbon").filter(|&x| x >= 0.0).unwrap_or(0.0);
            if let Some(Value::Text(mname)) = e.props.get("name") {
                mat_id_by_name.insert(mname.clone(), e.id);
            }
            mat_id_by_name.insert(name.clone(), e.id);
            mat_by_id.insert(e.id, (name.clone(), density, ec));
        }
    }

    let mat_for_def = |mat_id: u32| -> Option<EntityId> {
        let def = model.materials.get(mat_id as usize)?;
        def.id.or_else(|| mat_id_by_name.get(&def.name).copied())
    };

    let ref_mat = |e: &Entity, key: &str| -> Option<EntityId> {
        match e.props.get(key) {
            Some(Value::Ref(id)) if mat_by_id.contains_key(id) => Some(*id),
            _ => None,
        }
    };

    let mut by_discipline: BTreeMap<String, f64> = BTreeMap::new();
    let mut by_material: BTreeMap<String, MatAgg> = BTreeMap::new();
    let mut total_kgco2e = 0.0;

    let mut add_vol = |discipline: &str, mat_eid: Option<EntityId>, fallback_label: Option<&str>, volume_m3: f64| {
        if !(volume_m3 > 0.0 && volume_m3.is_finite()) {
            return;
        }
        let (key, density, ec) = if let Some(id) = mat_eid {
            if let Some((n, d, c)) = mat_by_id.get(&id) {
                (n.clone(), *d, *c)
            } else {
                let n = names.get(&id).copied().unwrap_or("default").to_string();
                (n, 0.0, 0.0)
            }
        } else if let Some(lbl) = fallback_label {
            if let Some(&id) = mat_id_by_name.get(lbl) {
                if let Some((n, d, c)) = mat_by_id.get(&id) {
                    (n.clone(), *d, *c)
                } else {
                    (lbl.to_string(), 0.0, 0.0)
                }
            } else {
                return;
            }
        } else {
            return;
        };
        let mass = volume_m3 * density;
        let co2 = mass * ec;
        if mass > 0.0 || co2 > 0.0 {
            let agg = by_material.entry(key).or_default();
            agg.mass_kg += mass;
            agg.kgco2e += co2;
        }
        if co2 > 0.0 {
            *by_discipline.entry(discipline.to_string()).or_insert(0.0) += co2;
            total_kgco2e += co2;
        }
    };

    // 1. Multi-layer walls (arch).
    for w in &model.walls {
        for layer in &w.layers {
            add_vol("arch", layer.material_id, Some(layer.material.as_str()), layer.volume);
        }
    }

    // 2. Slabs (arch).
    for s in &model.slabs {
        let mat = by_id
            .get(&s.id)
            .and_then(|e| ref_mat(e, "material"))
            .or_else(|| model.element(s.id).and_then(|el| el.mesh.parts.first().and_then(|p| mat_for_def(p.material_id))));
        add_vol("arch", mat, None, s.volume);
    }

    // 3. Compiled element solids (roofs, columns, beams, foundations, chimneys, openings, stairs, ramps, curtain walls, segments).
    for el in &model.elements {
        match el.kind.as_str() {
            "Roof" | "RoofPlane" => {
                let roof_ent = by_id.get(&el.id).copied();
                let fallback_mat = roof_ent.and_then(|e| ref_mat(e, "material")).or_else(|| {
                    roof_ent.and_then(|e| match e.props.get("roof") {
                        Some(Value::Ref(rid)) => by_id.get(rid).and_then(|r| ref_mat(r, "material")),
                        _ => None,
                    })
                });
                for (k, part) in el.mesh.parts.iter().enumerate() {
                    if let Some(pm) = el.mesh.part_mesh(k) {
                        let mat = mat_for_def(part.material_id).or(fallback_mat);
                        add_vol("arch", mat, None, pm.volume().abs());
                    }
                }
            }
            "Column" | "Beam" | "Foundation" => {
                let fallback = by_id.get(&el.id).and_then(|e| ref_mat(e, "material"));
                for (k, part) in el.mesh.parts.iter().enumerate() {
                    if let Some(pm) = el.mesh.part_mesh(k) {
                        let mat = mat_for_def(part.material_id).or(fallback);
                        add_vol("struct", mat, None, pm.volume().abs());
                    }
                }
            }
            "Chimney" | "Stair" | "StairFlight" | "StairLanding" | "Ramp" | "Railing" => {
                let fallback = by_id.get(&el.id).and_then(|e| ref_mat(e, "material"));
                for (k, part) in el.mesh.parts.iter().enumerate() {
                    if let Some(pm) = el.mesh.part_mesh(k) {
                        let mat = mat_for_def(part.material_id).or(fallback);
                        add_vol("arch", mat, None, pm.volume().abs());
                    }
                }
            }
            "Opening" => {
                for (k, part) in el.mesh.parts.iter().enumerate() {
                    if let Some(pm) = el.mesh.part_mesh(k) {
                        let mat = mat_for_def(part.material_id).or_else(|| {
                            by_id.get(&el.id).and_then(|e| match part.role {
                                PartRole::Glazing => ref_mat(e, "glass_material"),
                                PartRole::Frame | PartRole::Mullion => ref_mat(e, "frame_material"),
                                PartRole::Leaf => ref_mat(e, "leaf_material"),
                                PartRole::Threshold => ref_mat(e, "sill_material"),
                                _ => ref_mat(e, "frame_material"),
                            })
                        });
                        add_vol("arch", mat, None, pm.volume().abs());
                    }
                }
            }
            "CurtainWall" => {
                let ent = by_id.get(&el.id).copied();
                for (k, part) in el.mesh.parts.iter().enumerate() {
                    if let Some(pm) = el.mesh.part_mesh(k) {
                        let mat = mat_for_def(part.material_id).or_else(|| {
                            ent.and_then(|e| match part.role {
                                PartRole::Glazing => ref_mat(e, "glass_material"),
                                _ => ref_mat(e, "mullion_material"),
                            })
                        });
                        add_vol("arch", mat, None, pm.volume().abs());
                    }
                }
            }
            "Segment" => {
                let fallback = by_id.get(&el.id).and_then(|e| ref_mat(e, "material"));
                for (k, part) in el.mesh.parts.iter().enumerate() {
                    if let Some(pm) = el.mesh.part_mesh(k) {
                        let mat = mat_for_def(part.material_id).or(fallback);
                        add_vol("mep", mat, None, pm.volume().abs());
                    }
                }
            }
            _ => {}
        }
    }

    // Floor area denominator: sum of room areas from bim-arch, falling back to slab areas when wall-less.
    let room_area: f64 = ArchEngine::new()
        .solve(ctx)
        .ok()
        .and_then(|v| v.get("rooms").and_then(Json::as_array).cloned())
        .map(|rs| rs.iter().filter_map(|r| r.get("area").and_then(Json::as_f64)).sum())
        .unwrap_or(0.0);
    let slab_area: f64 = model.slabs.iter().map(|s| s.area).sum();
    let floor_area = if room_area > 0.0 { room_area } else { slab_area };
    let kgco2e_per_m2 = if floor_area > 0.0 { total_kgco2e / floor_area } else { 0.0 };

    let mut disc_obj = Map::new();
    for (d, val) in by_discipline {
        disc_obj.insert(d, num(val));
    }

    let mat_arr: Vec<Json> = by_material
        .into_iter()
        .map(|(material, agg)| {
            json!({
                "material": material,
                "mass_kg": num(agg.mass_kg),
                "kgco2e": num(agg.kgco2e),
            })
        })
        .collect();

    let _ = model as &Model;
    json!({
        "total_kgco2e": num(total_kgco2e),
        "kgco2e_per_m2": num(kgco2e_per_m2),
        "by_discipline": Json::Object(disc_obj),
        "by_material": mat_arr,
    })
}

fn num(x: f64) -> Json {
    serde_json::Number::from_f64(x).map_or(Json::Null, Json::Number)
}

fn get_num(e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::{Document, Op};

    fn create(doc: &mut Document, name: &str, kind: &str, props: Vec<(&str, Value)>) {
        let id = EntityId::derive(name);
        doc.apply(Op::Create { id, kind: kind.into() }).unwrap();
        doc.apply(Op::Set { id, key: "_name".into(), value: Value::Text(name.into()) }).unwrap();
        for (k, v) in props {
            doc.apply(Op::Set { id, key: k.into(), value: v }).unwrap();
        }
    }

    fn r(name: &str) -> Value {
        Value::Ref(EntityId::derive(name))
    }

    fn n(x: f64) -> Value {
        Value::Num(x)
    }

    fn t(s: &str) -> Value {
        Value::Text(s.into())
    }

    #[test]
    fn empty_document_reports_zeros() {
        let doc = Document::new();
        let eng = CarbonEngine::new();
        let out = eng.solve(&EngineContext::new(&doc)).unwrap();
        assert_eq!(out["total_kgco2e"], json!(0.0));
        assert_eq!(out["kgco2e_per_m2"], json!(0.0));
        assert_eq!(out["by_discipline"], json!({}));
        assert_eq!(out["by_material"], json!([]));
        assert_eq!(eng.metrics(&out), vec![Metric { key: "kgco2e_per_m2".into(), value: 0.0 }]);
    }

    #[test]
    fn exact_a1_a3_mass_and_discipline_breakdown() {
        let mut doc = Document::new();
        create(&mut doc, "L0", "Level", vec![("elevation", n(0.0))]);
        create(&mut doc, "L1", "Level", vec![("elevation", n(3.0))]);
        create(&mut doc, "MC", "Material", vec![("name", t("Concrete")), ("density", n(2400.0)), ("embodied_carbon", n(0.15))]);
        create(&mut doc, "MS", "Material", vec![("name", t("Steel")), ("density", n(7850.0)), ("embodied_carbon", n(1.8))]);
        // Slab: 5 x 4 x 0.2 = 4.0 m3 -> mass 9600 kg -> 1440 kgCO2e (arch)
        create(&mut doc, "S1", "Slab", vec![
            ("level", r("L0")),
            ("material", r("MC")),
            ("thickness", n(0.2)),
            ("boundary", Value::List(vec![n(0.0), n(0.0), n(5.0), n(0.0), n(5.0), n(4.0), n(0.0), n(4.0)])),
        ]);
        // Column: 0.2 x 0.2 x 3.0 = 0.12 m3 -> mass 942 kg -> 1695.6 kgCO2e (struct)
        create(&mut doc, "C1", "Column", vec![
            ("x", n(0.0)), ("y", n(0.0)),
            ("base", r("L0")), ("top", r("L1")),
            ("section_b", n(0.2)), ("section_h", n(0.2)),
            ("material", r("MS")),
        ]);
        let eng = CarbonEngine::new();
        let out = eng.solve(&EngineContext::new(&doc)).unwrap();
        let arch = out["by_discipline"]["arch"].as_f64().unwrap();
        let st = out["by_discipline"]["struct"].as_f64().unwrap();
        let tot = out["total_kgco2e"].as_f64().unwrap();
        assert!((arch - 1440.0).abs() < 1e-6, "arch={arch}");
        assert!((st - 1695.6).abs() < 1e-6, "struct={st}");
        assert!((tot - (1440.0 + 1695.6)).abs() < 1e-6, "tot={tot}");
        // Slab area = 20 m2 (fallback since no walls).
        assert!((out["kgco2e_per_m2"].as_f64().unwrap() - tot / 20.0).abs() < 1e-6);
    }
}
