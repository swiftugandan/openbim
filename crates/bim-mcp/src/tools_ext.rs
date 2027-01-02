//! Extended MCP tools (`validate`, `solve_trade`, `catalog_list`, `catalog_use`, `sketch`,
//! `export_model`, `bcf_issue`, `spatial_query`) — spec/mcp.md.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;

use bim_bcf::xml::{is_blank, sanitize};
use bim_bcf::{datetime, guid, mirror, Camera, ClippingPlane, Projection, Topic, Viewpoint, Visibility};
use bim_cli::ops::{resolve_id, LineOp, LineValue};
use bim_cli::project::Project;
use bim_codes::PackRuleSet;
use bim_doc::{Document, Entity, EntityId, Value as DocValue, PROVENANCE_PROPS};
use bim_model::clash::mesh_distance;
use bim_model::Model;
use bim_plugin::{EngineContext, StandardRuleSet, Violation, WasmRuleSet};
use bim_spatial::{Aabb, Bvh, RStarTree, Triangle};
use serde_json::{json, Map, Value};

use crate::project;
use crate::tools::{encode_base64, expect_object, opt_f64, require_string};

pub(crate) fn tool_validate(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["standard", "phase", "option"])?;
    let standard = opt_str(obj, "standard")?;
    let phase = opt_str(obj, "phase")?;
    let option = opt_str(obj, "option")?;

    let project = project::open(dir)?;
    let (phase_id, option_id) = project::resolve_phase_option(&project.doc, phase, option)?;
    let filtered_doc = if phase_id.is_some() || option_id.is_some() {
        Some(bim_model::phase::filter_document(&project.doc, phase_id, option_id))
    } else {
        None
    };
    let active_doc = filtered_doc.as_ref().unwrap_or(&project.doc);
    let ctx = EngineContext::new(active_doc)
        .with_names(project.names_map().clone())
        .with_kinds(&project.kinds)
        .with_rooms_fn(project::arch_rooms);

    let mut violations: Vec<Violation> = match standard {
        None => Vec::new(),
        Some(pack) => {
            let mut registry = project::registry_for(&project.dir, &project.kinds);
            let id = if registry.rule_set(pack).is_some() {
                pack.to_string()
            } else {
                let path = Path::new(pack);
                if !path.is_file() {
                    return Err(format!(
                        "unknown standard `{pack}`: neither a pack id nor an existing file"
                    ));
                }
                let origin = path.display().to_string();
                let bytes = fs::read(path).map_err(|e| format!("{origin}: {e}"))?;
                let is_json = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                    || bytes
                        .strip_prefix(b"\xef\xbb\xbf")
                        .unwrap_or(&bytes)
                        .iter()
                        .find(|b| !b.is_ascii_whitespace())
                        == Some(&b'{');
                let rule_set: Box<dyn StandardRuleSet> = if is_json {
                    Box::new(PackRuleSet::from_bytes(&bytes, &origin).map_err(|e| e.to_string())?)
                } else {
                    Box::new(WasmRuleSet::from_bytes(&bytes, &origin).map_err(|e| e.to_string())?)
                };
                let rid = rule_set.id().to_string();
                registry.register_rule_set(rule_set);
                rid
            };
            let rule_set = registry
                .rule_set(&id)
                .ok_or_else(|| format!("rule set `{id}` vanished"))?;
            rule_set.try_check(&ctx).map_err(|e| e.to_string())?
        }
    };

    let mut has_top_attach = false;
    for (name, e) in ctx.entities() {
        if e.kind == "Wall" && e.props.contains_key("top_attach") {
            has_top_attach = true;
        }
        if e.kind == "WallType" {
            if let Some(v) = e.props.get("layer_material") {
                let valid = match v {
                    DocValue::List(items) => items.iter().all(|item| match item {
                        DocValue::Ref(id) => active_doc.get(*id).map_or(true, |t| t.kind == "Material"),
                        _ => false,
                    }),
                    _ => false,
                };
                if !valid {
                    violations.push(Violation {
                        rule: "schema.wall_type.layer_material".to_string(),
                        entity: name,
                        message: "WallType.layer_material must be List[Ref Material]".to_string(),
                        measured: 0.0,
                        limit: 0.0,
                    });
                }
            }
        }
    }

    let mut full_model = Model::compile_with_kinds(active_doc, &project.kinds);
    project::mount_doc_links(active_doc, &project.dir, &mut full_model, None)?;
    let model = full_model.filter_phase_option(phase_id, option_id);
    if has_top_attach {
        for d in &model.diagnostics {
            if d.code == "arch.opening.roof_pierce" {
                violations.push(Violation {
                    rule: d.code.clone(),
                    entity: d.entity.clone(),
                    message: d.message.clone(),
                    measured: 0.0,
                    limit: 0.0,
                });
            }
        }
    }

    let dangling: Vec<Value> = project
        .dangling()
        .into_iter()
        .map(|d| {
            json!({
                "source": project.name(d.source),
                "key": d.key,
                "target": project.name(d.target),
            })
        })
        .collect();

    let mut seen_conflicts = BTreeSet::new();
    let mut conflict_entries: Vec<(String, Value)> = Vec::new();
    for (name, e) in ctx.entities().into_iter().filter(|(_, e)| e.kind == "ConflictDiagnostic") {
        seen_conflicts.insert(name.clone());
        let mut c = Map::new();
        c.insert("id".to_string(), Value::String(name.clone()));
        for key in ["entity", "key", "target", "reason"] {
            let value = e.props.get(key).map_or(Value::Null, |v| ctx.value_json(v));
            c.insert(key.to_string(), value);
        }
        conflict_entries.push((name, Value::Object(c)));
    }
    for d in &model.conflicts {
        let id_str = d.id.to_string();
        if !seen_conflicts.insert(id_str.clone()) {
            continue;
        }
        let mut c = Map::new();
        c.insert("id".to_string(), Value::String(id_str.clone()));
        c.insert("entity".to_string(), Value::String(project.name(d.entity)));
        c.insert("key".to_string(), Value::String(d.key.clone()));
        c.insert(
            "target".to_string(),
            d.target.map_or(Value::Null, |t| Value::String(project.name(t))),
        );
        c.insert("reason".to_string(), Value::String(d.reason.clone()));
        conflict_entries.push((id_str, Value::Object(c)));
    }
    conflict_entries.sort_by(|a, b| a.0.cmp(&b.0));

    Ok(json!({
        "violations": violations.iter().map(project::violation_json).collect::<Vec<_>>(),
        "dangling": dangling,
        "conflicts": conflict_entries.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
        "geometry_diagnostics": project::diagnostics_json(&model.diagnostics),
    }))
}

pub(crate) fn tool_solve_trade(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["trade"])?;
    let trade = require_string(obj, "trade")?;
    let project = project::open(dir)?;
    let registry = project::registry_for(&project.dir, &project.kinds);
    let engine = registry
        .engine(trade)
        .ok_or_else(|| format!("unknown trade `{trade}`"))?;
    let ctx = project.engine_context();
    engine.solve(&ctx).map_err(|e| e.to_string())
}

pub(crate) fn tool_catalog_list(dir: &Path, args: &Value) -> Result<Value, String> {
    expect_object(args, &[])?;
    let _ = project::open(dir)?;
    let catalogs = bim_catalog::load_all(dir).map_err(|e| e.to_string())?;
    let list: Vec<Value> = catalogs
        .iter()
        .map(|cat| {
            let products: Vec<Value> = cat
                .products
                .iter()
                .map(|prod| {
                    let mut p = Map::new();
                    p.insert("sku".to_string(), Value::String(prod.sku.clone()));
                    p.insert("category".to_string(), Value::String(prod.category.clone()));
                    p.insert("name".to_string(), Value::String(prod.name.clone()));
                    if let Some(t) = &prod.geometry_template {
                        p.insert("geometry_template".to_string(), Value::String(t.clone()));
                    }
                    Value::Object(p)
                })
                .collect();
            json!({
                "catalog": cat.catalog,
                "version": cat.version,
                "manufacturer": cat.manufacturer,
                "products": products,
            })
        })
        .collect();
    Ok(json!({ "catalogs": list }))
}

pub(crate) fn tool_catalog_use(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["ref"])?;
    let pid = require_string(obj, "ref")?;
    let project = project::open(dir)?;
    let catalogs = bim_catalog::load_all(dir).map_err(|e| e.to_string())?;
    let Some((cat, prod)) = bim_catalog::find(&catalogs, pid) else {
        return Err(format!("unknown product `{pid}`"));
    };

    let mut desired = prod.entity_props(cat);
    let mut ops = Vec::new();
    let mat_seed = format!("{pid}:mat");
    let mat_id = resolve_id(&mat_seed);
    let ref_name = |t: EntityId| if t == mat_id { mat_seed.clone() } else { t.to_string() };
    let material_out = if let Some(mat_props) = prod.material_props() {
        ops.extend(upsert_entity_ops(&project.doc, &mat_seed, "Material", &mat_props, &ref_name)?);
        desired.insert("material".to_string(), DocValue::Ref(mat_id));
        Value::String(mat_seed.clone())
    } else {
        Value::Null
    };
    ops.extend(upsert_entity_ops(&project.doc, pid, "Product", &desired, &ref_name)?);

    if !ops.is_empty() {
        let mut scratch = project.doc.clone();
        for op in &ops {
            op.apply_to(&mut scratch).map_err(|e| op.describe_error(&e))?;
        }
        project.apply_ops(&ops, &scratch).map_err(|e| e.to_string())?;
    }
    Ok(json!({ "id": pid, "material": material_out }))
}

fn upsert_entity_ops(
    doc: &Document,
    seed: &str,
    kind: &str,
    desired: &BTreeMap<String, DocValue>,
    ref_name: &dyn Fn(EntityId) -> String,
) -> Result<Vec<LineOp>, String> {
    let id = resolve_id(seed);
    match doc.get(id) {
        None => {
            let mut out = Vec::with_capacity(1 + desired.len());
            out.push(LineOp::Create { seed: seed.to_string(), kind: kind.to_string() });
            for (key, value) in desired {
                out.push(LineOp::Set {
                    seed: seed.to_string(),
                    key: key.clone(),
                    value: LineValue::from_value(value, ref_name),
                });
            }
            Ok(out)
        }
        Some(existing) if existing.kind != kind => Err(format!(
            "entity `{seed}` already exists as a {}",
            existing.kind
        )),
        Some(existing) => {
            let has_removed = existing.props.keys().any(|k| {
                !PROVENANCE_PROPS.contains(&k.as_str())
                    && k != bim_cli::ops::NAME_PROP
                    && k != bim_cli::ops::SCHEMA_PROP
                    && !desired.contains_key(k)
            });
            let reserved_mismatch = existing.props.get(bim_cli::ops::NAME_PROP)
                != Some(&DocValue::Text(seed.to_string()))
                || existing.props.get(bim_cli::ops::SCHEMA_PROP)
                    != Some(&DocValue::Num(f64::from(Document::SCHEMA_VERSION)));
            if has_removed || reserved_mismatch {
                let mut out = Vec::with_capacity(2 + desired.len());
                out.push(LineOp::Delete { seed: seed.to_string() });
                out.push(LineOp::Create { seed: seed.to_string(), kind: kind.to_string() });
                for (key, value) in desired {
                    out.push(LineOp::Set {
                        seed: seed.to_string(),
                        key: key.clone(),
                        value: LineValue::from_value(value, ref_name),
                    });
                }
                Ok(out)
            } else {
                let mut out = Vec::new();
                for (key, value) in desired {
                    if existing.props.get(key) != Some(value) {
                        out.push(LineOp::Set {
                            seed: seed.to_string(),
                            key: key.clone(),
                            value: LineValue::from_value(value, ref_name),
                        });
                    }
                }
                Ok(out)
            }
        }
    }
}

pub(crate) fn tool_sketch(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["commands"])?;
    let commands = obj
        .get("commands")
        .ok_or_else(|| "missing required argument `commands`".to_string())?;
    if !commands.is_array() {
        return Err("argument `commands` must be an array".to_string());
    }
    let wrapped = json!({
        "schema": Document::SCHEMA_VERSION,
        "commands": commands,
    });
    let text = serde_json::to_string(&wrapped).map_err(|e| e.to_string())?;
    let project = project::open(dir)?;
    let outcome = bim_sketch::apply(&project.doc, &text).map_err(|e| e.to_string())?;
    let name_of = |id: EntityId| -> String {
        outcome
            .names
            .get(&id)
            .cloned()
            .unwrap_or_else(|| project.name(id))
    };
    let ops = LineOp::from_doc_ops(&outcome.ops, &name_of);
    let mut scratch = project.doc.clone();
    for op in &ops {
        op.apply_to(&mut scratch).map_err(|e| op.describe_error(&e))?;
    }
    project.apply_ops(&ops, &scratch).map_err(|e| e.to_string())?;

    let mut shapes: Vec<String> = outcome
        .names
        .iter()
        .filter(|(id, _)| scratch.get(**id).is_some_and(|e| e.kind == "Shape"))
        .map(|(_, name)| name.clone())
        .collect();
    shapes.sort();
    shapes.dedup();

    Ok(json!({
        "hash": format!("{:016x}", scratch.content_hash()),
        "shapes": shapes,
    }))
}

pub(crate) fn tool_export_model(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["format"])?;
    let format = require_string(obj, "format")?;
    let project = project::open(dir)?;
    match format {
        "ifc" => {
            let text = bim_ifc::export::export_ifc4_with_kinds_string(
                &project.doc,
                &project.kinds,
                "model.ifc",
            );
            if text.is_empty() {
                return Err("the model has values IFC cannot represent".to_string());
            }
            Ok(json!({ "ifc": text }))
        }
        "ifcjson" => {
            let text = bim_ifc::ifcjson::export_ifcjson_string(&project.doc)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "ifcjson": text }))
        }
        "gltf" => {
            let model = project::compile_with_links(&project)?;
            let text = bim_model::gltf::model_to_gltf_with_doc(&project.doc, &model);
            Ok(json!({ "gltf": text }))
        }
        "glb" => {
            let model = project::compile_with_links(&project)?;
            let bytes = bim_model::gltf::model_to_glb_with_doc(&project.doc, &model);
            Ok(json!({ "data_base64": encode_base64(&bytes) }))
        }
        "gbxml" => {
            let ctx = project.engine_context();
            let energy_model = bim_energy::build_energy_model(&ctx);
            let bld_name = dir
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Building");
            let text = bim_energy::gbxml::to_gbxml(&energy_model, &project.doc, bld_name);
            Ok(json!({ "gbxml": text }))
        }
        other => Err(format!(
            "unsupported export format `{other}` (expected \"ifc\", \"ifcjson\", \"gltf\", \"glb\", or \"gbxml\")"
        )),
    }
}

pub(crate) fn tool_bcf_issue(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["action", "id", "title", "status", "entities", "viewpoint"])?;
    let action = require_string(obj, "action")?;
    let project = project::open(dir)?;

    match action {
        "list" => {
            let mut items: Vec<(String, Value)> = project
                .doc
                .entities()
                .filter(|e| e.kind == mirror::ISSUE)
                .map(|e| {
                    let id = project.name(e.id);
                    let title = match e.props.get("title") {
                        Some(DocValue::Text(s)) => s.clone(),
                        _ => String::new(),
                    };
                    let status = match e.props.get("status") {
                        Some(DocValue::Text(s)) => s.clone(),
                        _ => String::new(),
                    };
                    let entities: Vec<Value> = match e.props.get("entities") {
                        Some(DocValue::List(list)) => list
                            .iter()
                            .filter_map(|v| match v {
                                DocValue::Ref(eid) => Some(Value::String(project.name(*eid))),
                                _ => None,
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    let mut entry = Map::new();
                    entry.insert("id".to_string(), Value::String(id.clone()));
                    entry.insert("title".to_string(), Value::String(title));
                    entry.insert("status".to_string(), Value::String(status));
                    entry.insert("entities".to_string(), Value::Array(entities));
                    for opt_key in ["bcf_type", "bcf_date", "bcf_author", "bcf_description"] {
                        if let Some(DocValue::Text(s)) = e.props.get(opt_key) {
                            if !s.is_empty() {
                                entry.insert(opt_key.to_string(), Value::String(s.clone()));
                            }
                        }
                    }
                    (id, Value::Object(entry))
                })
                .collect();
            items.sort_by(|a, b| a.0.cmp(&b.0));
            Ok(json!({ "issues": items.into_iter().map(|(_, v)| v).collect::<Vec<_>>() }))
        }
        "create" => {
            let title = require_string(obj, "title")?;
            validate_bcf_title(title)?;
            let status = opt_str(obj, "status")?.unwrap_or("Open");
            if is_blank(status) {
                return Err("argument `status` must not be blank".to_string());
            }
            let entity_names = parse_string_list_opt(obj, "entities")?;
            let mut ids = Vec::new();
            let mut seen_ids = HashSet::new();
            for name in &entity_names {
                let id = resolve_id(name);
                if project.doc.get(id).is_none() {
                    return Err(format!("entity `{name}` not found"));
                }
                if seen_ids.insert(id) {
                    ids.push(id);
                }
            }
            let vp_spec = obj.get("viewpoint").map(parse_viewpoint_value).transpose()?;
            let (camera_opt, clipping_planes, visibility) = resolve_viewpoint(&project, vp_spec, &mut ids, &mut seen_ids)?;

            let topic_guid = (0..8)
                .map(|_| guid::new_guid())
                .find(|candidate| project.doc.get(EntityId::derive(candidate)).is_none())
                .ok_or_else(|| "could not draw an unused topic Guid".to_string())?;
            let camera = camera_opt.unwrap_or_else(|| frame_camera(&project, &ids));
            let topic = Topic {
                guid: topic_guid.clone(),
                title: title.to_string(),
                topic_type: "Issue".to_string(),
                status: status.to_string(),
                creation_date: datetime::now_utc(),
                creation_author: "bim-mcp".to_string(),
                description: None,
                labels: Vec::new(),
                comments: Vec::new(),
                viewpoints: vec![Viewpoint {
                    guid: guid::new_guid(),
                    components: ids.iter().map(|&id| mirror::component_guid(id)).collect(),
                    camera: Some(camera),
                    clipping_planes,
                    visibility,
                    snapshot: None,
                    snapshot_name: None,
                }],
            };
            let props = mirror::issue_props(&topic, &[ids.clone()]);
            project.kinds.check_create(mirror::ISSUE, &[]).map_err(|e| e.to_string())?;
            let ops = issue_ops(&project, &topic.guid, props, None);
            let mut after = project.doc.clone();
            for op in &ops {
                op.apply_to(&mut after).map_err(|e| op.describe_error(&e))?;
            }
            project.apply_ops(&ops, &after).map_err(|e| e.to_string())?;

            let out_entities: Vec<String> = ids.iter().map(|&id| project.name(id)).collect();
            Ok(json!({
                "id": topic_guid,
                "title": title,
                "status": status,
                "entities": out_entities,
            }))
        }
        "update" => {
            let id_str = require_string(obj, "id")?;
            let ent_id = resolve_id(id_str);
            let existing = project
                .doc
                .get(ent_id)
                .ok_or_else(|| format!("issue `{id_str}` not found"))?
                .clone();
            if existing.kind != mirror::ISSUE {
                return Err(format!("entity `{id_str}` is a {}, not an Issue", existing.kind));
            }
            let now = datetime::now_utc();
            let live = |id: EntityId| project.doc.get(id).is_some();
            let mut topic = mirror::topic_from_issue(&existing, &project.name(ent_id), &live, &now);

            if let Some(new_title) = opt_str(obj, "title")? {
                validate_bcf_title(new_title)?;
                topic.title = new_title.to_string();
            }
            if let Some(new_status) = opt_str(obj, "status")? {
                if is_blank(new_status) {
                    return Err("argument `status` must not be blank".to_string());
                }
                topic.status = new_status.to_string();
            }

            let mut ids: Vec<EntityId> = if obj.contains_key("entities") {
                let names = parse_string_list_opt(obj, "entities")?;
                let mut v = Vec::new();
                let mut seen = HashSet::new();
                for name in &names {
                    let eid = resolve_id(name);
                    if project.doc.get(eid).is_none() {
                        return Err(format!("entity `{name}` not found"));
                    }
                    if seen.insert(eid) {
                        v.push(eid);
                    }
                }
                v
            } else {
                match existing.props.get("entities") {
                    Some(DocValue::List(list)) => list
                        .iter()
                        .filter_map(|v| match v {
                            DocValue::Ref(eid) if live(*eid) => Some(*eid),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                }
            };
            let mut seen_ids: HashSet<EntityId> = ids.iter().copied().collect();

            if let Some(vp_val) = obj.get("viewpoint") {
                let vp_spec = parse_viewpoint_value(vp_val)?;
                let (cam, planes, vis) = resolve_viewpoint(&project, Some(vp_spec), &mut ids, &mut seen_ids)?;
                let camera = cam.unwrap_or_else(|| frame_camera(&project, &ids));
                topic.viewpoints = vec![Viewpoint {
                    guid: guid::new_guid(),
                    components: ids.iter().map(|&id| mirror::component_guid(id)).collect(),
                    camera: Some(camera),
                    clipping_planes: planes,
                    visibility: vis,
                    snapshot: None,
                    snapshot_name: None,
                }];
            } else if obj.contains_key("entities") {
                if let Some(vp) = topic.viewpoints.first_mut() {
                    vp.components = ids.iter().map(|&id| mirror::component_guid(id)).collect();
                } else {
                    topic.viewpoints.push(Viewpoint {
                        guid: guid::new_guid(),
                        components: ids.iter().map(|&id| mirror::component_guid(id)).collect(),
                        camera: Some(frame_camera(&project, &ids)),
                        clipping_planes: Vec::new(),
                        visibility: None,
                        snapshot: None,
                        snapshot_name: None,
                    });
                }
            }

            let props = mirror::issue_props(&topic, &[ids.clone()]);
            let seed = project.name(ent_id);
            let ops = issue_ops(&project, &seed, props, Some(&existing));
            if !ops.is_empty() {
                let mut after = project.doc.clone();
                for op in &ops {
                    op.apply_to(&mut after).map_err(|e| op.describe_error(&e))?;
                }
                project.apply_ops(&ops, &after).map_err(|e| e.to_string())?;
            }
            let out_entities: Vec<String> = ids.iter().map(|&id| project.name(id)).collect();
            Ok(json!({
                "id": seed,
                "title": topic.title,
                "status": topic.status,
                "entities": out_entities,
            }))
        }
        other => Err(format!("unknown bcf_issue action `{other}` (expected \"list\", \"create\", or \"update\")")),
    }
}

pub(crate) fn tool_spatial_query(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(
        args,
        &["kind", "origin", "direction", "min", "max", "point", "k", "radius", "entity"],
    )?;
    let kind = require_string(obj, "kind")?;
    let project = project::open(dir)?;
    let model = project::compile_with_links(&project)?;

    let mut entries: Vec<(Aabb, usize)> = Vec::new();
    for (idx, el) in model.elements.iter().enumerate() {
        if el.mesh.triangles.is_empty() || el.mesh.positions.is_empty() {
            continue;
        }
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for p in &el.mesh.positions {
            lo[0] = lo[0].min(p.x);
            lo[1] = lo[1].min(p.y);
            lo[2] = lo[2].min(p.z);
            hi[0] = hi[0].max(p.x);
            hi[1] = hi[1].max(p.y);
            hi[2] = hi[2].max(p.z);
        }
        if lo[0].is_finite() {
            entries.push((Aabb::new(lo, hi), idx));
        }
    }
    let aabb_by_idx: BTreeMap<usize, Aabb> = entries.iter().map(|&(b, idx)| (idx, b)).collect();
    let tree = RStarTree::bulk_load(entries);

    match kind {
        "within" => {
            let min = require_vec3(obj, "min")?;
            let max = require_vec3(obj, "max")?;
            if !(min[0] <= max[0] && min[1] <= max[1] && min[2] <= max[2]) {
                return Err("`min` must be <= `max` on all axes".to_string());
            }
            let qbox = Aabb::new(min, max);
            let center = qbox.center();
            let mut hits: Vec<(f64, String)> = tree
                .query_intersects(&qbox)
                .into_iter()
                .map(|&idx| {
                    let b = aabb_by_idx[&idx];
                    (b.distance_to_point(center), model.elements[idx].name.clone())
                })
                .collect();
            hits.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            Ok(json!({
                "hits": hits.into_iter().map(|(distance, entity)| json!({
                    "entity": entity,
                    "distance": project::json_num(distance),
                })).collect::<Vec<_>>()
            }))
        }
        "nearest" => {
            let point = require_vec3(obj, "point")?;
            let k = match obj.get("k") {
                None => 5usize,
                Some(Value::Number(n)) => n
                    .as_u64()
                    .filter(|&v| v >= 1)
                    .map(|v| v as usize)
                    .ok_or_else(|| "argument `k` must be a positive integer".to_string())?,
                Some(_) => return Err("argument `k` must be a positive integer".to_string()),
            };
            let mut hits: Vec<(f64, String)> = tree
                .nearest(point, k)
                .into_iter()
                .map(|&idx| {
                    let b = aabb_by_idx[&idx];
                    (b.distance_to_point(point), model.elements[idx].name.clone())
                })
                .collect();
            hits.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            Ok(json!({
                "hits": hits.into_iter().map(|(distance, entity)| json!({
                    "entity": entity,
                    "distance": project::json_num(distance),
                })).collect::<Vec<_>>()
            }))
        }
        "raycast" => {
            let origin = require_vec3(obj, "origin")?;
            let raw_dir = require_vec3(obj, "direction")?;
            let dir = norm3(raw_dir).ok_or_else(|| "argument `direction` must be non-zero".to_string())?;
            let mut hits: Vec<(f64, String, [f64; 3])> = Vec::new();
            for (&idx, b) in &aabb_by_idx {
                if !ray_intersects_aabb(origin, dir, b) {
                    continue;
                }
                let el = &model.elements[idx];
                let tris: Vec<Triangle> = el
                    .mesh
                    .triangles
                    .iter()
                    .map(|&[i, j, k]| {
                        let a = el.mesh.positions[i as usize];
                        let bb = el.mesh.positions[j as usize];
                        let c = el.mesh.positions[k as usize];
                        [[a.x, a.y, a.z], [bb.x, bb.y, bb.z], [c.x, c.y, c.z]]
                    })
                    .collect();
                let bvh = Bvh::build(&tris);
                if let Some((_, t)) = bvh.raycast(origin, dir) {
                    if t >= 0.0 && t.is_finite() {
                        let pt = [
                            origin[0] + dir[0] * t,
                            origin[1] + dir[1] * t,
                            origin[2] + dir[2] * t,
                        ];
                        hits.push((t, el.name.clone(), pt));
                    }
                }
            }
            hits.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            Ok(json!({
                "hits": hits.into_iter().map(|(distance, entity, pt)| json!({
                    "entity": entity,
                    "distance": project::json_num(distance),
                    "point": [project::json_num(pt[0]), project::json_num(pt[1]), project::json_num(pt[2])],
                })).collect::<Vec<_>>()
            }))
        }
        "clearance" => {
            let radius = opt_f64(obj, "radius")?
                .ok_or_else(|| "missing required argument `radius` for clearance query".to_string())?;
            if radius < 0.0 {
                return Err("argument `radius` must be non-negative".to_string());
            }
            let entity_name = opt_str(obj, "entity")?;
            let point_opt = obj.get("point").map(|v| parse_vec3_value(v, "point")).transpose()?;
            let mut hits: Vec<(f64, String)> = match (entity_name, point_opt) {
                (Some(ename), None) => {
                    let src_idx = model
                        .elements
                        .iter()
                        .position(|e| e.name == ename)
                        .ok_or_else(|| format!("entity `{ename}` has no compiled geometry"))?;
                    let src_box = *aabb_by_idx
                        .get(&src_idx)
                        .ok_or_else(|| format!("entity `{ename}` has no compiled triangles"))?;
                    let expanded = Aabb::new(
                        [src_box.min[0] - radius, src_box.min[1] - radius, src_box.min[2] - radius],
                        [src_box.max[0] + radius, src_box.max[1] + radius, src_box.max[2] + radius],
                    );
                    let src_el = &model.elements[src_idx];
                    let search = radius.max(1e-9);
                    let mut out = Vec::new();
                    for &idx in tree.query_intersects(&expanded) {
                        if idx == src_idx {
                            continue;
                        }
                        let dst_el = &model.elements[idx];
                        if let Some(d) = mesh_distance(&src_el.mesh, &dst_el.mesh, search) {
                            if d <= radius + 1e-12 {
                                out.push((d, dst_el.name.clone()));
                            }
                        }
                    }
                    out
                }
                (None, Some(point)) => {
                    let expanded = Aabb::new(
                        [point[0] - radius, point[1] - radius, point[2] - radius],
                        [point[0] + radius, point[1] + radius, point[2] + radius],
                    );
                    let mut out = Vec::new();
                    for &idx in tree.query_intersects(&expanded) {
                        let d = aabb_by_idx[&idx].distance_to_point(point);
                        if d <= radius + 1e-12 {
                            out.push((d, model.elements[idx].name.clone()));
                        }
                    }
                    out
                }
                (Some(_), Some(_)) => {
                    return Err("clearance query accepts either `entity` or `point`, not both".to_string());
                }
                (None, None) => {
                    return Err("clearance query requires either `entity` or `point`".to_string());
                }
            };
            hits.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            Ok(json!({
                "hits": hits.into_iter().map(|(distance, entity)| json!({
                    "entity": entity,
                    "distance": project::json_num(distance),
                })).collect::<Vec<_>>()
            }))
        }
        other => Err(format!(
            "unknown spatial_query kind `{other}` (expected \"within\", \"nearest\", \"raycast\", or \"clearance\")"
        )),
    }
}

// ------------------------------------------------------------------ shared argument helpers

fn opt_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match obj.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(format!("argument `{key}` must be a string")),
    }
}

fn parse_string_list_opt(obj: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    match obj.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("argument `{key}` entries must be strings"))
            })
            .collect(),
        Some(_) => Err(format!("argument `{key}` must be an array of strings")),
    }
}

fn require_vec3(obj: &Map<String, Value>, key: &str) -> Result<[f64; 3], String> {
    let val = obj.get(key).ok_or_else(|| format!("missing required argument `{key}`"))?;
    parse_vec3_value(val, key)
}

fn parse_vec3_value(val: &Value, key: &str) -> Result<[f64; 3], String> {
    let arr = val
        .as_array()
        .ok_or_else(|| format!("argument `{key}` must be [x,y,z]"))?;
    if arr.len() != 3 {
        return Err(format!("argument `{key}` must have 3 numbers"));
    }
    let mut out = [0.0; 3];
    for (i, item) in arr.iter().enumerate() {
        out[i] = item
            .as_f64()
            .filter(|x| x.is_finite())
            .ok_or_else(|| format!("argument `{key}[{i}]` must be a finite number"))?;
    }
    Ok(out)
}

fn norm3(v: [f64; 3]) -> Option<[f64; 3]> {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (len.is_finite() && len > 1e-12).then_some([v[0] / len, v[1] / len, v[2] / len])
}

fn ray_intersects_aabb(origin: [f64; 3], dir: [f64; 3], b: &Aabb) -> bool {
    let mut tmin = 0.0f64;
    let mut tmax = f64::INFINITY;
    for i in 0..3 {
        if dir[i].abs() < 1e-12 {
            if origin[i] < b.min[i] || origin[i] > b.max[i] {
                return false;
            }
        } else {
            let inv = 1.0 / dir[i];
            let mut t1 = (b.min[i] - origin[i]) * inv;
            let mut t2 = (b.max[i] - origin[i]) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmin > tmax {
                return false;
            }
        }
    }
    true
}

// ------------------------------------------------------------------ BCF helpers

struct ParsedViewpointSpec {
    camera: Option<Camera>,
    clipping_planes: Vec<ClippingPlane>,
    selection: Vec<String>,
    visibility: Option<(bool, Vec<String>)>,
}

fn validate_bcf_title(title: &str) -> Result<(), String> {
    if is_blank(title) {
        return Err("the title must not be blank".to_string());
    }
    if sanitize(title) != title {
        return Err("the title contains characters that XML cannot represent".to_string());
    }
    Ok(())
}

fn parse_viewpoint_value(root: &Value) -> Result<ParsedViewpointSpec, String> {
    let obj = root
        .as_object()
        .ok_or_else(|| "argument `viewpoint` must be an object".to_string())?;
    let aspect_ratio = match obj.get("aspect_ratio") {
        Some(v) => v
            .as_f64()
            .filter(|x| x.is_finite() && *x > 0.0)
            .ok_or_else(|| "viewpoint `aspect_ratio` must be positive".to_string())?,
        None => 16.0 / 9.0,
    };

    let camera = if obj.contains_key("eye") || obj.contains_key("view_point") {
        let eye = match obj.get("eye").or_else(|| obj.get("view_point")) {
            Some(v) => parse_vec3_value(v, "viewpoint.eye")?,
            None => return Err("viewpoint camera needs `eye`".to_string()),
        };
        let direction = if let Some(tgt_v) = obj.get("target") {
            let tgt = parse_vec3_value(tgt_v, "viewpoint.target")?;
            norm3([tgt[0] - eye[0], tgt[1] - eye[1], tgt[2] - eye[2]])
                .ok_or_else(|| "viewpoint `eye` and `target` must be distinct".to_string())?
        } else if let Some(dir_v) = obj.get("direction") {
            let d = parse_vec3_value(dir_v, "viewpoint.direction")?;
            norm3(d).ok_or_else(|| "viewpoint `direction` must be non-zero".to_string())?
        } else {
            return Err("viewpoint camera needs `target` or `direction`".to_string());
        };
        let up = if let Some(up_v) = obj.get("up") {
            let u = parse_vec3_value(up_v, "viewpoint.up")?;
            let u = norm3(u).ok_or_else(|| "viewpoint `up` must be non-zero".to_string())?;
            let dot = u[0] * direction[0] + u[1] * direction[1] + u[2] * direction[2];
            norm3([u[0] - dot * direction[0], u[1] - dot * direction[1], u[2] - dot * direction[2]])
                .ok_or_else(|| "viewpoint `up` must not be parallel to view direction".to_string())?
        } else {
            let ref_up = if direction[2].abs() > 0.99 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
            let dot = ref_up[0] * direction[0] + ref_up[1] * direction[1] + ref_up[2] * direction[2];
            norm3([
                ref_up[0] - dot * direction[0],
                ref_up[1] - dot * direction[1],
                ref_up[2] - dot * direction[2],
            ])
            .unwrap_or([0.0, 0.0, 1.0])
        };
        let fov_opt = obj.get("fov").or_else(|| obj.get("field_of_view"));
        let ortho_opt = obj.get("ortho").or_else(|| obj.get("view_to_world_scale"));
        if fov_opt.is_some() && ortho_opt.is_some() {
            return Err("viewpoint cannot specify both `fov` and `ortho`".to_string());
        }
        let projection = if let Some(ov) = ortho_opt {
            let scale = ov
                .as_f64()
                .filter(|x| x.is_finite() && *x > 0.0)
                .ok_or_else(|| "viewpoint `ortho` must be positive".to_string())?;
            Projection::Orthogonal { view_to_world_scale: scale }
        } else {
            let fov = match fov_opt {
                Some(fv) => fv
                    .as_f64()
                    .filter(|x| x.is_finite() && *x > 0.0 && *x < 180.0)
                    .ok_or_else(|| "viewpoint `fov` must be in (0, 180)".to_string())?,
                None => 60.0,
            };
            Projection::Perspective { field_of_view: fov }
        };
        let cam = Camera { projection, view_point: eye, direction, up, aspect_ratio };
        if !cam.is_valid() {
            return Err("viewpoint camera is invalid".to_string());
        }
        Some(cam)
    } else {
        None
    };

    let mut clipping_planes = Vec::new();
    if let Some(sb_v) = obj.get("section_box") {
        let arr = sb_v
            .as_array()
            .ok_or_else(|| "viewpoint `section_box` must be [x0,y0,z0,x1,y1,z1]".to_string())?;
        if arr.len() != 6 {
            return Err("viewpoint `section_box` must have 6 numbers".to_string());
        }
        let mut b = [0.0; 6];
        for (i, item) in arr.iter().enumerate() {
            b[i] = item
                .as_f64()
                .filter(|x| x.is_finite())
                .ok_or_else(|| format!("viewpoint `section_box[{i}]` must be finite"))?;
        }
        if !(b[0] < b[3] && b[1] < b[4] && b[2] < b[5]) {
            return Err("viewpoint `section_box` must satisfy min < max on all axes".to_string());
        }
        clipping_planes.extend(ClippingPlane::from_section_box(b));
    }
    if let Some(cp_v) = obj.get("clipping_planes") {
        let arr = cp_v
            .as_array()
            .ok_or_else(|| "viewpoint `clipping_planes` must be an array".to_string())?;
        for (i, item) in arr.iter().enumerate() {
            let po = item
                .as_object()
                .ok_or_else(|| format!("viewpoint `clipping_planes[{i}]` must be an object"))?;
            let loc = parse_vec3_value(
                po.get("location")
                    .ok_or_else(|| format!("viewpoint `clipping_planes[{i}]` missing `location`"))?,
                "clipping_planes.location",
            )?;
            let dir = parse_vec3_value(
                po.get("direction")
                    .ok_or_else(|| format!("viewpoint `clipping_planes[{i}]` missing `direction`"))?,
                "clipping_planes.direction",
            )?;
            let plane = ClippingPlane { location: loc, direction: dir };
            if !plane.is_valid() {
                return Err(format!("viewpoint `clipping_planes[{i}]` direction must be non-zero"));
            }
            clipping_planes.push(plane);
        }
    }

    let selection = parse_string_list_opt(obj, "selection")?;
    let visibility = match obj.get("visibility") {
        Some(v) => {
            let vo = v
                .as_object()
                .ok_or_else(|| "viewpoint `visibility` must be an object".to_string())?;
            let default_visibility = vo
                .get("default_visibility")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let exceptions = parse_string_list_opt(vo, "exceptions")?;
            Some((default_visibility, exceptions))
        }
        None => None,
    };
    Ok(ParsedViewpointSpec { camera, clipping_planes, selection, visibility })
}

fn resolve_viewpoint(
    project: &Project,
    vp_spec: Option<ParsedViewpointSpec>,
    ids: &mut Vec<EntityId>,
    seen_ids: &mut HashSet<EntityId>,
) -> Result<(Option<Camera>, Vec<ClippingPlane>, Option<Visibility>), String> {
    let Some(spec) = vp_spec else {
        return Ok((None, Vec::new(), None));
    };
    for name in &spec.selection {
        let id = resolve_id(name);
        if project.doc.get(id).is_none() {
            return Err(format!("viewpoint selection entity `{name}` not found"));
        }
        if seen_ids.insert(id) {
            ids.push(id);
        }
    }
    let vis = match spec.visibility {
        Some((default_visibility, exc_names)) => {
            let mut exceptions = Vec::new();
            let mut seen_exc = HashSet::new();
            for name in exc_names {
                let id = resolve_id(&name);
                if project.doc.get(id).is_none() {
                    return Err(format!("viewpoint visibility entity `{name}` not found"));
                }
                if seen_exc.insert(id) {
                    exceptions.push(mirror::component_guid(id));
                }
            }
            Some(Visibility { default_visibility, exceptions })
        }
        None => None,
    };
    Ok((spec.camera, spec.clipping_planes, vis))
}

fn frame_camera(project: &Project, ids: &[EntityId]) -> Camera {
    let bounds = panic::catch_unwind(AssertUnwindSafe(|| {
        let model = Model::compile_with_kinds(&project.doc, &project.kinds);
        let mut bounds: Option<([f64; 3], [f64; 3])> = None;
        for &id in ids {
            let Some((lo, hi)) = model.element(id).and_then(|element| element.mesh.bounds()) else {
                continue;
            };
            let (lo, hi) = ([lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z]);
            bounds = Some(match bounds {
                None => (lo, hi),
                Some((min, max)) => (
                    [min[0].min(lo[0]), min[1].min(lo[1]), min[2].min(lo[2])],
                    [max[0].max(hi[0]), max[1].max(hi[1]), max[2].max(hi[2])],
                ),
            });
        }
        bounds
    }));
    match bounds {
        Ok(Some((min, max))) => Camera::fit(min, max),
        _ => Camera::default_view(),
    }
}

fn issue_ops(
    project: &Project,
    seed: &str,
    props: Vec<(String, DocValue)>,
    existing: Option<&Entity>,
) -> Vec<LineOp> {
    let mut ops = Vec::new();
    if existing.is_none() {
        ops.push(LineOp::Create { seed: seed.to_string(), kind: mirror::ISSUE.to_string() });
    }
    for (key, value) in props {
        if existing.and_then(|e| e.props.get(&key)) == Some(&value) {
            continue;
        }
        ops.push(LineOp::Set {
            seed: seed.to_string(),
            key,
            value: line_value(project, &value),
        });
    }
    ops
}

fn line_value(project: &Project, value: &DocValue) -> LineValue {
    match value {
        DocValue::Num(x) => LineValue::Num(*x),
        DocValue::Text(s) => LineValue::Text(s.clone()),
        DocValue::Bool(b) => LineValue::Bool(*b),
        DocValue::Ref(id) => {
            let name = project.name(*id);
            LineValue::Ref(if resolve_id(&name) == *id { name } else { id.to_ulid_string() })
        }
        DocValue::List(items) => LineValue::List(items.iter().map(|i| line_value(project, i)).collect()),
    }
}
