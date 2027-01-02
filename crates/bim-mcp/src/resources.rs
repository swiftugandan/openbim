//! MCP resource listing, template listing, and read handlers (spec/mcp.md).

use std::panic::{self, AssertUnwindSafe};
use std::path::Path;

use bim_model::clash::{clash, DEFAULT_CLEARANCE};
use serde_json::{json, Value};

use crate::project;
use crate::rpc::RpcError;

const HASH_URI: &str = "bim://doc/hash";
const ENTITIES_URI: &str = "bim://doc/entities";
const DIAGNOSTICS_URI: &str = "bim://doc/diagnostics";
const SCHEMA_URI: &str = "bim://doc/schema";
const CLASH_URI: &str = "bim://clash/matrix";
const VIEW_TEMPLATE: &str = "bim://view/{view}.svg";

/// Returns the `resources/list` payload.
pub fn list_resources() -> Value {
    json!({
        "resources": [
            {
                "uri": HASH_URI,
                "name": "Document Hash",
                "description": "Content hash of the live document (16 lowercase hex digits).",
                "mimeType": "text/plain"
            },
            {
                "uri": ENTITIES_URI,
                "name": "Document Entities",
                "description": "JSON list of live entities ({id, kind}) sorted by id.",
                "mimeType": "application/json"
            },
            {
                "uri": SCHEMA_URI,
                "name": "Project Schema & Conventions",
                "description": "Live schema v4 kinds, typed props, loaded extension kinds, 21 Datalog relations, and authoring conventions.",
                "mimeType": "application/json"
            },
            {
                "uri": CLASH_URI,
                "name": "Clash Matrix",
                "description": "Hard/soft clash report and kind-pair matrix matching `bim clash --json`.",
                "mimeType": "application/json"
            },
            {
                "uri": DIAGNOSTICS_URI,
                "name": "Geometry Diagnostics",
                "description": "Materialized GeometryDiagnostic records matching `bim diagnostics --json`.",
                "mimeType": "application/json"
            }
        ]
    })
}

/// Returns the `resources/templates/list` payload.
pub fn list_templates() -> Value {
    json!({
        "resourceTemplates": [
            {
                "uriTemplate": VIEW_TEMPLATE,
                "name": "Drawing View (SVG)",
                "description": "SVG drawing of a view (plan:<level>@<h>, section:<x0>,<y0>,<x1>,<y1>, or elevation:<n|s|e|w>).",
                "mimeType": "image/svg+xml"
            }
        ]
    })
}

/// Reads an MCP resource URI fresh from `<dir>`.
pub fn read_resource(dir: &Path, uri: &str) -> Result<Value, RpcError> {
    match panic::catch_unwind(AssertUnwindSafe(|| read_inner(dir, uri))) {
        Ok(res) => res,
        Err(payload) => {
            let what = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".to_string());
            Err(RpcError::internal(format!("internal error: {what}")))
        }
    }
}

fn read_inner(dir: &Path, uri: &str) -> Result<Value, RpcError> {
    match uri {
        HASH_URI => {
            let project = project::open(dir).map_err(RpcError::internal)?;
            let hash = format!("{:016x}", project.doc.content_hash());
            Ok(resource_content(uri, "text/plain", hash))
        }
        ENTITIES_URI => {
            let project = project::open(dir).map_err(RpcError::internal)?;
            let list = Value::Array(project::entities_list(&project));
            let text = serde_json::to_string(&list).map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(resource_content(uri, "application/json", text))
        }
        SCHEMA_URI => {
            let project = project::open(dir).map_err(RpcError::internal)?;
            let payload = build_schema_json(&project.kinds);
            let text = serde_json::to_string(&payload).map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(resource_content(uri, "application/json", text))
        }
        CLASH_URI => {
            let project = project::open(dir).map_err(RpcError::internal)?;
            let model = project::compile_with_links(&project).map_err(RpcError::internal)?;
            let report = clash(&project.doc, &model, DEFAULT_CLEARANCE);
            let text = serde_json::to_string(&project::clash_report_json(&report))
                .map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(resource_content(uri, "application/json", text))
        }
        DIAGNOSTICS_URI => {
            let project = project::open(dir).map_err(RpcError::internal)?;
            let model = project::compile_with_links(&project).map_err(RpcError::internal)?;
            let diagnostics = project::diagnostics_json(&model.diagnostics);
            let text = serde_json::to_string(&json!({ "diagnostics": diagnostics }))
                .map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(resource_content(uri, "application/json", text))
        }
        _ => {
            if let Some(view) = uri.strip_prefix("bim://view/").and_then(|s| s.strip_suffix(".svg")) {
                let project = project::open(dir).map_err(RpcError::internal)?;
                let svg = project::render_svg(&project, view).map_err(RpcError::resource_not_found)?;
                return Ok(resource_content(uri, "image/svg+xml", svg));
            }
            Err(RpcError::resource_not_found(format!("resource not found: `{uri}`")))
        }
    }
}

fn build_schema_json(kinds: &bim_schema::KindRegistry) -> Value {
    use bim_schema::{FieldType, CORE_SPECS};
    use serde_json::Map;

    let core_kinds: Vec<Value> = CORE_SPECS
        .iter()
        .map(|spec| {
            let props: Vec<Value> = spec
                .props
                .iter()
                .map(|p| {
                    let mut m = Map::new();
                    m.insert("name".to_string(), json!(p.name));
                    m.insert("required".to_string(), json!(p.required));
                    m.insert("type".to_string(), json!(p.field.prop_type().name()));
                    match p.field {
                        FieldType::Num { min, max, min_exclusive, integer } => {
                            if let Some(v) = min {
                                m.insert("min".to_string(), json!(v));
                            }
                            if let Some(v) = max {
                                m.insert("max".to_string(), json!(v));
                            }
                            if min_exclusive {
                                m.insert("min_exclusive".to_string(), json!(true));
                            }
                            if integer {
                                m.insert("integer".to_string(), json!(true));
                            }
                        }
                        FieldType::NumEnum { allowed } => {
                            m.insert("enum".to_string(), json!(allowed));
                        }
                        FieldType::Text { allowed, non_empty } => {
                            if let Some(opts) = allowed {
                                m.insert("enum".to_string(), json!(opts));
                            }
                            if non_empty {
                                m.insert("non_empty".to_string(), json!(true));
                            }
                        }
                        FieldType::Ref { targets } | FieldType::ListRef { targets } => {
                            if !targets.is_empty() {
                                m.insert("targets".to_string(), json!(targets));
                            }
                        }
                        FieldType::ListNum { min_len, max_len, modulo, min, max, integer } => {
                            if let Some(v) = min_len {
                                m.insert("min_len".to_string(), json!(v));
                            }
                            if let Some(v) = max_len {
                                m.insert("max_len".to_string(), json!(v));
                            }
                            if let Some(v) = modulo {
                                m.insert("modulo".to_string(), json!(v));
                            }
                            if let Some(v) = min {
                                m.insert("min".to_string(), json!(v));
                            }
                            if let Some(v) = max {
                                m.insert("max".to_string(), json!(v));
                            }
                            if integer {
                                m.insert("integer".to_string(), json!(true));
                            }
                        }
                        FieldType::ListText { allowed } => {
                            if let Some(opts) = allowed {
                                m.insert("enum".to_string(), json!(opts));
                            }
                        }
                        FieldType::Color => {
                            m.insert("format".to_string(), json!("css_string_or_linear_rgb_list"));
                        }
                        FieldType::ShapeFaces => {
                            m.insert("format".to_string(), json!("list_of_faces_of_loops_of_vertex_indices"));
                        }
                        FieldType::Bool | FieldType::AnyList => {}
                    }
                    Value::Object(m)
                })
                .collect();
            json!({
                "name": spec.name,
                "physical": spec.physical,
                "closed": spec.closed,
                "kernel_only": spec.kernel_only,
                "props": props,
            })
        })
        .collect();

    let extension_kinds: Vec<Value> = kinds
        .kinds()
        .into_iter()
        .filter_map(|name| {
            let def = kinds.kind(&name)?;
            let package = def.package.as_ref()?;
            let props: Vec<Value> = def
                .props
                .iter()
                .map(|(k, t)| json!({ "name": k, "type": t.name() }))
                .collect();
            Some(json!({
                "name": def.name,
                "package": package,
                "props": props,
            }))
        })
        .collect();

    let datalog_relations = json!([
        "entity(Id, Kind)",
        "prop(Id, Key, Value)",
        "ref(Id, Key, Target)",
        "room(Room, Level)",
        "adjacent(RoomA, RoomB)",
        "bounds(Wall, Room)",
        "material(Id, Mat)",
        "grid(Label, Axis)",
        "foundation(Fnd, Host)",
        "bears_on(Upper, Lower)",
        "feeds(A, B)",
        "opening_tag(Opening, Tag)",
        "chimney(Id)",
        "section_marker(Id, Label)",
        "diagnostic(Entity, Code)",
        "penetrates(Penetrator, Host)",
        "phase(Entity, Created, Demolished)",
        "linked_entity(Link, Entity, Kind)",
        "assembly(Instance, Definition)",
        "panel_feeds(Panel, Circuit)",
        "schedule_task(Entity, Task)"
    ]);

    json!({
        "schema_version": bim_doc::Document::SCHEMA_VERSION,
        "conventions": {
            "wall_type_layers": "Layers run left-to-right across wall direction (x1,y1 -> x2,y2). For counter-clockwise exterior perimeter walls, layer 0 is interior (e.g. finish_int/core) and the last layer is exterior (cladding).",
            "roof_plane_elevation": "anchor_edge defaults to 0 (boundary vertices 0 -> 1). eave_elevation anchors at the lower projected endpoint of anchor_edge; ridge_elevation anchors at the higher endpoint. Start boundary along the eave edge (or set anchor_edge explicitly) so slopes rise inward toward the ridge.",
            "beam_z_offset": "Beam top sits at level.elevation - z_offset (positive z_offset shifts the beam downward).",
            "assembly_instance_level": "AssemblyInstance applies level.elevation once to member geometry; define member elevations relative to the instance level.",
            "shape_faces": "Shape.faces is a nested list of faces, where each face is a list of vertex-index loops (outer loop first, then optional holes): [[[v0, v1, v2, ...]]]. face_materials maps 1:1 to faces.",
            "datalog_query": "Call the `query` tool with {\"program\": \"<rules or empty>\", \"query\": \"<atom>\"} — e.g. {\"program\": \"\", \"query\": \"entity(E, \\\"Wall\\\")\"}."
        },
        "datalog_relations": datalog_relations,
        "core_kinds": core_kinds,
        "extension_kinds": extension_kinds,
    })
}

fn resource_content(uri: &str, mime_type: &str, text: String) -> Value {
    json!({
        "contents": [
            {
                "uri": uri,
                "mimeType": mime_type,
                "text": text,
            }
        ]
    })
}
