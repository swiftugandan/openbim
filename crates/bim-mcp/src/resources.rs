//! MCP resource listing, template listing, and read handlers (spec/mcp.md).

use std::panic::{self, AssertUnwindSafe};
use std::path::Path;

use bim_model::clash::{clash, DEFAULT_CLEARANCE};
use bim_model::Model;
use serde_json::{json, Value};

use crate::project;
use crate::rpc::RpcError;

const HASH_URI: &str = "bim://doc/hash";
const ENTITIES_URI: &str = "bim://doc/entities";
const DIAGNOSTICS_URI: &str = "bim://doc/diagnostics";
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
        CLASH_URI => {
            let project = project::open(dir).map_err(RpcError::internal)?;
            let model = Model::compile(&project.doc);
            let report = clash(&project.doc, &model, DEFAULT_CLEARANCE);
            let text = serde_json::to_string(&project::clash_report_json(&report))
                .map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(resource_content(uri, "application/json", text))
        }
        DIAGNOSTICS_URI => {
            let project = project::open(dir).map_err(RpcError::internal)?;
            let model = Model::compile_with_kinds(&project.doc, &project.kinds);
            let diagnostics: Vec<Value> = model
                .diagnostics
                .iter()
                .map(|d| {
                    json!({
                        "entity": d.entity,
                        "code": d.code,
                        "prop": d.prop,
                        "message": d.message,
                    })
                })
                .collect();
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
