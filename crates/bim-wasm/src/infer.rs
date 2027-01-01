//! Extraction of the world-space inference scene from `bim_doc::Document` and query parsing
//! for `Model.infer` (spec/web.md, spec/sketch.md).

use std::collections::{HashMap, HashSet};

use bim_doc::{Document, Entity, EntityId, Value};
use bim_sketch::infer::{Camera, InferScene, Inference, Kind, Query, SceneEdge, SceneFace, SceneGuide};
use bim_sketch::Shape;

type Mat4 = [f64; 16];

fn parse_transform(e: &Entity) -> Option<Option<Mat4>> {
    match e.props.get("transform") {
        None => Some(None),
        Some(Value::List(items)) if items.len() == 16 => {
            let mut m = [0.0; 16];
            for (k, item) in items.iter().enumerate() {
                match item {
                    Value::Num(x) if x.is_finite() => m[k] = *x,
                    _ => return None,
                }
            }
            Some(Some(m))
        }
        Some(_) => None,
    }
}

fn mat_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[col * 4 + k]).sum();
        }
    }
    out
}

fn apply_mat(m: &Mat4, p: [f64; 3]) -> [f64; 3] {
    let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
    let w = if w != 0.0 && w.is_finite() { w } else { 1.0 };
    [
        (m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12]) / w,
        (m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13]) / w,
        (m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14]) / w,
    ]
}

fn vec3_prop(v: Option<&Value>) -> Option<[f64; 3]> {
    let Some(Value::List(items)) = v else { return None };
    if items.len() != 3 {
        return None;
    }
    let mut out = [0.0; 3];
    for (k, item) in items.iter().enumerate() {
        match item {
            Value::Num(x) if x.is_finite() => out[k] = *x,
            _ => return None,
        }
    }
    Some(out)
}

fn entity_name(doc: &Document, names: &HashMap<EntityId, String>, id: EntityId) -> String {
    if let Some(Value::Text(name)) = doc.get(id).and_then(|e| e.props.get("_name")) {
        return name.clone();
    }
    names.get(&id).cloned().unwrap_or_else(|| id.to_ulid_string())
}

fn push_shape(
    shape: &Shape,
    mat: Option<&Mat4>,
    entity: &str,
    edges: &mut Vec<SceneEdge>,
    faces: &mut Vec<SceneFace>,
) {
    let pt = |i: usize| -> [f64; 3] {
        let p = shape.vertices[i];
        match mat {
            Some(m) => apply_mat(m, p),
            None => p,
        }
    };
    edges.reserve(shape.edges.len());
    for (idx, &(a, b)) in shape.edges.iter().enumerate() {
        edges.push(SceneEdge {
            entity: entity.to_string(),
            index: idx as u64,
            a: pt(a),
            b: pt(b),
        });
    }
    faces.reserve(shape.faces.len());
    for face in &shape.faces {
        let loops = face
            .loops
            .iter()
            .map(|lp| lp.iter().map(|&i| pt(i)).collect())
            .collect();
        faces.push(SceneFace {
            entity: entity.to_string(),
            id: face.id,
            loops,
        });
    }
}

/// Builds the spatial inference index over all placed `Shape`s, `ComponentInstance`s, and `Guide`s
/// with `level_elevation = 0.0`. Per-query `level_elevation` overrides are applied after the BVH query
/// so changing the active level never invalidates the cached BVH.
pub(crate) fn build_scene(doc: &Document, names: &HashMap<EntityId, String>) -> InferScene {
    let mut def_shapes = HashSet::new();
    for e in doc.entities() {
        if e.kind == "ComponentDefinition" {
            if let Some(Value::Ref(sid)) = e.props.get("shape") {
                def_shapes.insert(*sid);
            }
        }
    }

    let mut edges = Vec::new();
    let mut faces = Vec::new();
    let mut guides = Vec::new();

    for e in doc.entities() {
        match e.kind.as_str() {
            "Shape" => {
                if def_shapes.contains(&e.id) {
                    continue;
                }
                let (Ok(shape), Some(mat)) = (Shape::from_entity(e), parse_transform(e)) else {
                    continue;
                };
                let name = entity_name(doc, names, e.id);
                push_shape(&shape, mat.as_ref(), &name, &mut edges, &mut faces);
            }
            "ComponentInstance" => {
                let Some(Value::Ref(def_id)) = e.props.get("definition") else { continue };
                let Some(def) = doc.get(*def_id).filter(|d| d.kind == "ComponentDefinition") else {
                    continue;
                };
                let Some(Value::Ref(sid)) = def.props.get("shape") else { continue };
                let Some(se) = doc.get(*sid).filter(|s| s.kind == "Shape") else { continue };
                let (Ok(shape), Some(ms), Some(mi)) = (Shape::from_entity(se), parse_transform(se), parse_transform(e)) else {
                    continue;
                };
                let combined = match (mi, ms) {
                    (Some(a), Some(b)) => Some(mat_mul(&a, &b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                let name = entity_name(doc, names, e.id);
                push_shape(&shape, combined.as_ref(), &name, &mut edges, &mut faces);
            }
            "Guide" => {
                let Some(point) = vec3_prop(e.props.get("point")) else { continue };
                let direction = match e.props.get("direction") {
                    None => None,
                    Some(v) => {
                        let Some(d) = vec3_prop(Some(v)) else { continue };
                        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                        if !(len > 0.0 && len.is_finite()) {
                            continue;
                        }
                        Some(d)
                    }
                };
                guides.push(SceneGuide {
                    entity: entity_name(doc, names, e.id),
                    point,
                    direction,
                });
            }
            _ => {}
        }
    }

    InferScene::from_parts(edges, faces, guides, 0.0)
}

fn json_num(v: &serde_json::Value, at: &str) -> Result<f64, String> {
    v.as_f64()
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("{at}: expected a finite number"))
}

fn json_vec3(v: &serde_json::Value, at: &str) -> Result<[f64; 3], String> {
    let arr = v.as_array().ok_or_else(|| format!("{at}: expected 3 numbers"))?;
    if arr.len() != 3 {
        return Err(format!("{at}: expected 3 numbers"));
    }
    Ok([
        json_num(&arr[0], at)?,
        json_num(&arr[1], at)?,
        json_num(&arr[2], at)?,
    ])
}

/// Parses the `Model.infer` JSON query (T2.12 fields plus optional `level_elevation`, default `0`).
pub(crate) fn parse_query(query: &str) -> Result<(Query, f64), String> {
    let root: serde_json::Value =
        serde_json::from_str(query).map_err(|e| format!("query: invalid JSON: {e}"))?;
    let obj = root.as_object().ok_or("query: expected an object")?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "camera" | "cursor" | "from" | "reference_edge" | "level_elevation") {
            return Err(format!("query: unknown key `{key}`"));
        }
    }

    let cam_obj = obj
        .get("camera")
        .ok_or("query: missing `camera`")?
        .as_object()
        .ok_or("query.camera: expected an object")?;
    for key in cam_obj.keys() {
        if !matches!(key.as_str(), "eye" | "target" | "fov" | "width" | "height") {
            return Err(format!("query.camera: unknown key `{key}`"));
        }
    }
    let camera = Camera {
        eye: json_vec3(cam_obj.get("eye").ok_or("query.camera: missing `eye`")?, "query.camera.eye")?,
        target: json_vec3(cam_obj.get("target").ok_or("query.camera: missing `target`")?, "query.camera.target")?,
        fov: json_num(cam_obj.get("fov").ok_or("query.camera: missing `fov`")?, "query.camera.fov")?,
        width: json_num(cam_obj.get("width").ok_or("query.camera: missing `width`")?, "query.camera.width")?,
        height: json_num(cam_obj.get("height").ok_or("query.camera: missing `height`")?, "query.camera.height")?,
    };

    let cur_arr = obj
        .get("cursor")
        .ok_or("query: missing `cursor`")?
        .as_array()
        .ok_or("query.cursor: expected 2 numbers")?;
    if cur_arr.len() != 2 {
        return Err("query.cursor: expected 2 numbers".to_string());
    }
    let cursor = [
        json_num(&cur_arr[0], "query.cursor")?,
        json_num(&cur_arr[1], "query.cursor")?,
    ];

    let from = match obj.get("from") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => Some(json_vec3(v, "query.from")?),
    };

    let reference_edge = match obj.get("reference_edge") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => {
            let arr = v.as_array().ok_or("query.reference_edge: expected 2 points")?;
            if arr.len() != 2 {
                return Err("query.reference_edge: expected 2 points".to_string());
            }
            Some([
                json_vec3(&arr[0], "query.reference_edge")?,
                json_vec3(&arr[1], "query.reference_edge")?,
            ])
        }
    };

    let level_elevation = match obj.get("level_elevation") {
        None | Some(serde_json::Value::Null) => 0.0,
        Some(v) => json_num(v, "query.level_elevation")?,
    };

    Ok((Query { camera, cursor, from, reference_edge }, level_elevation))
}

/// Recomputes the ground-plane fallback when `level_elevation != 0` and no higher-priority
/// candidate or face was hit.
pub(crate) fn apply_level_elevation(inf: Inference, q: &Query, level_elevation: f64) -> Inference {
    if level_elevation == 0.0 || !matches!(inf.kind, Kind::Ground | Kind::None) {
        return inf;
    }
    let c = &q.camera;
    let dx = c.target[0] - c.eye[0];
    let dy = c.target[1] - c.eye[1];
    let dz = c.target[2] - c.eye[2];
    let dl = (dx * dx + dy * dy + dz * dz).sqrt();
    if !(dl > 0.0 && dl.is_finite()) {
        return inf;
    }
    let f = [dx / dl, dy / dl, dz / dl];
    let up = if (f[0] * f[0] + f[1] * f[1]).sqrt() < 1e-12 {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let rx = f[1] * up[2] - f[2] * up[1];
    let ry = f[2] * up[0] - f[0] * up[2];
    let rz = f[0] * up[1] - f[1] * up[0];
    let rl = (rx * rx + ry * ry + rz * rz).sqrt();
    if !(rl > 0.0 && rl.is_finite()) {
        return inf;
    }
    let r = [rx / rl, ry / rl, rz / rl];
    let u = [
        r[1] * f[2] - r[2] * f[1],
        r[2] * f[0] - r[0] * f[2],
        r[0] * f[1] - r[1] * f[0],
    ];
    let t_fov = (c.fov * 0.5).tan();
    let nx = (2.0 * q.cursor[0] / c.width - 1.0) * t_fov * c.width / c.height;
    let ny = (1.0 - 2.0 * q.cursor[1] / c.height) * t_fov;
    let vx = f[0] + r[0] * nx + u[0] * ny;
    let vy = f[1] + r[1] * nx + u[1] * ny;
    let vz = f[2] + r[2] * nx + u[2] * ny;
    let vl = (vx * vx + vy * vy + vz * vz).sqrt();
    if !(vl > 0.0 && vl.is_finite()) {
        return inf;
    }
    let v = [vx / vl, vy / vl, vz / vl];
    if v[2] != 0.0 {
        let t = (level_elevation - c.eye[2]) / v[2];
        if t > 0.0 && t.is_finite() {
            return Inference {
                point: Some([
                    c.eye[0] + v[0] * t,
                    c.eye[1] + v[1] * t,
                    level_elevation,
                ]),
                kind: Kind::Ground,
                reference: None,
            };
        }
    }
    Inference { point: None, kind: Kind::None, reference: None }
}
