//! Shared, zero-serde, `wasm32`-clean authoring lint rules and clash-delta warnings
//! consumed identically by `bim apply --dry-run`, `bim-mcp` `propose_transaction`, and `bim-wasm`.

use std::collections::{BTreeSet, HashMap, HashSet};

use bim_doc::{Document, EntityId, Value};

use crate::clash::ClashReport;

/// Minimum recommended clear door width (m) before emitting `hint.opening.narrow_door`.
pub const MIN_CLEAR_DOOR_WIDTH: f64 = 0.85;

/// One advisory authoring warning emitted by preflight / lint checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoringWarning {
    pub entity: String,
    pub code: String,
    pub message: String,
}

fn finite_num(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Num(x)) if x.is_finite() && x.abs() <= 1e100 => Some(*x),
        _ => None,
    }
}

fn dedup_boundary_vertices(boundary: &Value) -> Option<Vec<[f64; 2]>> {
    let Value::List(items) = boundary else {
        return None;
    };
    if items.len() < 6 || items.len() % 2 != 0 {
        return None;
    }
    let mut flat = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Value::Num(x) if x.is_finite() => flat.push(*x),
            _ => return None,
        }
    }
    let mut pts: Vec<[f64; 2]> = Vec::with_capacity(flat.len() / 2);
    for chunk in flat.chunks_exact(2) {
        let p = [chunk[0], chunk[1]];
        if pts
            .last()
            .is_some_and(|prev| (prev[0] - p[0]).hypot(prev[1] - p[1]) <= 1e-12)
        {
            continue;
        }
        pts.push(p);
    }
    if pts.len() >= 2 {
        let first = pts[0];
        let last = pts[pts.len() - 1];
        if (first[0] - last[0]).hypot(first[1] - last[1]) <= 1e-12 {
            pts.pop();
        }
    }
    (pts.len() >= 3).then_some(pts)
}

fn entity_label(id: EntityId, doc: &Document, names: &HashMap<EntityId, String>) -> String {
    names
        .get(&id)
        .cloned()
        .or_else(|| match doc.get(id).and_then(|e| e.props.get("_name")) {
            Some(Value::Text(s)) => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_else(|| id.to_string())
}

/// Checks live entities in `doc` (or only those in `touched` when `Some`) for common authoring
/// pitfalls that are schema-valid but likely unintended. Output ordering is deterministic.
pub fn lint_document(
    doc: &Document,
    names: &HashMap<EntityId, String>,
    touched: Option<&BTreeSet<EntityId>>,
) -> Vec<AuthoringWarning> {
    let ids: Vec<EntityId> = match touched {
        Some(set) => set.iter().copied().collect(),
        None => doc.entities().map(|e| e.id).collect(),
    };

    let mut warnings = Vec::new();
    for id in ids {
        let Some(entity) = doc.get(id) else {
            continue;
        };
        let entity_name = entity_label(id, doc, names);

        match entity.kind.as_str() {
            "WallType" => {
                if let Some(Value::List(items)) = entity.props.get("layer_role") {
                    let roles: Vec<&str> = items
                        .iter()
                        .filter_map(|v| match v {
                            Value::Text(s) => Some(s.as_str()),
                            _ => None,
                        })
                        .collect();
                    if roles.len() >= 2
                        && roles[0] == "cladding"
                        && roles[1..]
                            .iter()
                            .any(|r| *r == "core" || *r == "finish_int")
                    {
                        warnings.push(AuthoringWarning {
                            entity: entity_name.clone(),
                            code: "hint.wall_type.cladding_first".to_string(),
                            message: format!(
                                "WallType `{entity_name}` lists `cladding` as layer 0 before `core`/`finish_int`. Layers run left-to-right along wall direction (x1,y1 -> x2,y2), so for CCW exterior perimeter walls layer 0 faces inward and exterior `cladding` normally belongs last."
                            ),
                        });
                    }
                }
            }
            "RoofPlane" => {
                if entity.props.contains_key("vault_radius") {
                    continue;
                }
                let has_eave = entity.props.contains_key("eave_elevation");
                let has_ridge = entity.props.contains_key("ridge_elevation");
                if has_eave == has_ridge {
                    continue;
                }
                let (Some(slope), Some(angle)) = (
                    finite_num(entity.props.get("slope")),
                    finite_num(entity.props.get("angle")),
                ) else {
                    continue;
                };
                if !(slope > 0.0) {
                    continue;
                }
                let Some(boundary) = entity.props.get("boundary") else {
                    continue;
                };
                let Some(pts) = dedup_boundary_vertices(boundary) else {
                    continue;
                };
                let n = pts.len();
                let anchor_idx = match entity.props.get("anchor_edge") {
                    None => 0usize,
                    Some(Value::Num(x))
                        if x.is_finite()
                            && x.fract() == 0.0
                            && *x >= 0.0
                            && (*x as usize) < n =>
                    {
                        *x as usize
                    }
                    Some(_) => continue,
                };
                let (ca, sa) = (angle.cos(), angle.sin());
                let projs: Vec<f64> = pts.iter().map(|p| p[0] * ca + p[1] * sa).collect();
                let s_min = projs.iter().copied().fold(f64::INFINITY, f64::min);
                let s_max = projs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let pa_proj = projs[anchor_idx];
                let pb_proj = projs[(anchor_idx + 1) % n];

                if has_eave {
                    let anchor_s = pa_proj.min(pb_proj);
                    if anchor_s > s_min + 1e-3 {
                        let best_edge = (0..n)
                            .min_by(|&i, &j| {
                                let mi = projs[i].max(projs[(i + 1) % n]);
                                let mj = projs[j].max(projs[(j + 1) % n]);
                                mi.total_cmp(&mj).then_with(|| i.cmp(&j))
                            })
                            .unwrap_or(0);
                        let drop = slope * (anchor_s - s_min);
                        warnings.push(AuthoringWarning {
                            entity: entity_name.clone(),
                            code: "hint.roof_plane.eave_not_lowest_edge".to_string(),
                            message: format!(
                                "RoofPlane `{entity_name}` sets `eave_elevation` on `anchor_edge` {anchor_idx}, which is not the lowest edge along `angle` — the eave will drop {drop:.3} m below `eave_elevation`. Reorder `boundary` to start on edge {best_edge}, set `anchor_edge: {best_edge}`, or use `ridge_elevation`."
                            ),
                        });
                    }
                } else {
                    let anchor_s = pa_proj.max(pb_proj);
                    if anchor_s < s_max - 1e-3 {
                        let best_edge = (0..n)
                            .max_by(|&i, &j| {
                                let mi = projs[i].min(projs[(i + 1) % n]);
                                let mj = projs[j].min(projs[(j + 1) % n]);
                                mi.total_cmp(&mj).then_with(|| j.cmp(&i))
                            })
                            .unwrap_or(0);
                        warnings.push(AuthoringWarning {
                            entity: entity_name.clone(),
                            code: "hint.roof_plane.ridge_not_highest_edge".to_string(),
                            message: format!(
                                "RoofPlane `{entity_name}` sets `ridge_elevation` on `anchor_edge` {anchor_idx}, which is not the highest edge along `angle`. Reorder `boundary` to start on edge {best_edge}, set `anchor_edge: {best_edge}`, or use `eave_elevation`."
                            ),
                        });
                    }
                }
            }
            "Opening" => {
                let is_door = matches!(entity.props.get("kind"), Some(Value::Text(s)) if s == "door");
                if is_door {
                    if let Some(width) = finite_num(entity.props.get("width")) {
                        if width > 0.0 && width < MIN_CLEAR_DOOR_WIDTH {
                            warnings.push(AuthoringWarning {
                                entity: entity_name.clone(),
                                code: "hint.opening.narrow_door".to_string(),
                                message: format!(
                                    "Opening `{entity_name}` is a door with width {width:.3} m (< {MIN_CLEAR_DOOR_WIDTH:.2} m). IBC/UK/accessibility packs typically require at least 0.85 m clear width."
                                ),
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }

    warnings.sort_by(|a, b| a.entity.cmp(&b.entity).then_with(|| a.code.cmp(&b.code)));
    warnings
}

/// Emits up to 10 `hint.clash.new_hard` warnings for hard clashes present in `after` that were
/// absent in `before`.
pub fn clash_warnings(before: &ClashReport, after: &ClashReport) -> Vec<AuthoringWarning> {
    let old_pairs: HashSet<(&str, &str)> = before
        .hard
        .iter()
        .map(|c| (c.a.as_str(), c.b.as_str()))
        .collect();
    after
        .hard
        .iter()
        .filter(|c| !old_pairs.contains(&(c.a.as_str(), c.b.as_str())))
        .take(10)
        .map(|c| {
            let parts = match (&c.part_a, &c.part_b) {
                (Some(pa), Some(pb)) => format!(" [{pa} vs {pb}]"),
                _ => String::new(),
            };
            let loc = match c.centroid {
                Some([x, y, z]) => format!(" at ({x:.2}, {y:.2}, {z:.2})"),
                None => String::new(),
            };
            AuthoringWarning {
                entity: c.a.clone(),
                code: "hint.clash.new_hard".to_string(),
                message: format!(
                    "New hard clash between `{}` and `{}`{parts}{loc} (overlap {:.4} m³). Inspect with `clash_matrix` or `bim clash --detail --json` before committing.",
                    c.a, c.b, c.volume
                ),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::Op;

    #[test]
    fn lint_flags_cladding_first_inverted_roof_and_narrow_door() {
        let mut doc = Document::new();
        let mut names = HashMap::new();
        let m = EntityId::derive("M1");
        let wt = EntityId::derive("WT1");
        let rp = EntityId::derive("RP1");
        let door = EntityId::derive("D1");
        let door_ok = EntityId::derive("D2");
        names.insert(m, "M1".into());
        names.insert(wt, "WT1".into());
        names.insert(rp, "RP1".into());
        names.insert(door, "D1".into());
        names.insert(door_ok, "D2".into());

        for op in [
            Op::Create { id: m, kind: "Material".into() },
            Op::Create { id: wt, kind: "WallType".into() },
            Op::Set { id: wt, key: "layer_role".into(), value: Value::List(vec![Value::Text("cladding".into()), Value::Text("core".into())]) },
            Op::Create { id: rp, kind: "RoofPlane".into() },
            Op::Set { id: rp, key: "eave_elevation".into(), value: Value::Num(3.0) },
            Op::Set { id: rp, key: "slope".into(), value: Value::Num(0.5) },
            Op::Set { id: rp, key: "angle".into(), value: Value::Num(std::f64::consts::FRAC_PI_2) },
            Op::Set {
                id: rp,
                key: "boundary".into(),
                value: Value::List(
                    [0.0, 4.0, 6.0, 4.0, 6.0, 0.0, 0.0, 0.0]
                        .into_iter()
                        .map(Value::Num)
                        .collect(),
                ),
            },
            Op::Create { id: door, kind: "Opening".into() },
            Op::Set { id: door, key: "kind".into(), value: Value::Text("door".into()) },
            Op::Set { id: door, key: "width".into(), value: Value::Num(0.75) },
            Op::Create { id: door_ok, kind: "Opening".into() },
            Op::Set { id: door_ok, key: "kind".into(), value: Value::Text("door".into()) },
            Op::Set { id: door_ok, key: "width".into(), value: Value::Num(0.90) },
        ] {
            doc.apply(op).unwrap();
        }

        let warnings = lint_document(&doc, &names, None);
        let codes: Vec<(&str, &str)> = warnings
            .iter()
            .map(|w| (w.entity.as_str(), w.code.as_str()))
            .collect();
        assert_eq!(
            codes,
            vec![
                ("D1", "hint.opening.narrow_door"),
                ("RP1", "hint.roof_plane.eave_not_lowest_edge"),
                ("WT1", "hint.wall_type.cladding_first"),
            ]
        );
    }
}
