//! MCP tool definitions and handlers (spec/mcp.md).
//!
//! Every valid call returns both `structuredContent` and a JSON text entry in `content`.
//! Malformed arguments, unknown ids/views, query parse/stratification errors, and engine errors
//! return a tool result with `isError: true` rather than a JSON-RPC error.

use std::panic::{self, AssertUnwindSafe};
use std::path::Path;

use bim_model::clash::{clash, DEFAULT_CLEARANCE};
use bim_model::Model;
use bim_query::{DocumentEdb, Mode, Val};
use serde_json::{json, Map, Value};

use crate::project;
use crate::rpc::RpcError;
use crate::tx::{self, TxStore};

/// Returns the `tools/list` payload with JSON Schema `inputSchema` definitions.
pub fn list_tools() -> Value {
    json!({
        "tools": [
            {
                "name": "query",
                "description": "Evaluate a stratified Datalog program over the project's semantic graph.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "program": {
                            "type": "string",
                            "description": "Datalog program rules and facts."
                        },
                        "query": {
                            "type": "string",
                            "description": "Query atom, e.g. path(X, Y)."
                        }
                    },
                    "required": ["program", "query"],
                    "additionalProperties": false
                }
            },
            {
                "name": "get_entity",
                "description": "Return a live entity by id/name in the same JSON shape as `bim show --json`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": "Entity id or name."
                        }
                    },
                    "required": ["id"],
                    "additionalProperties": false
                }
            },
            {
                "name": "propose_transaction",
                "description": "Validate JSON ops without modifying the project and return solver, per-trade metric, clash, violation, and conflict diffs.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "ops": {
                            "type": "array",
                            "items": { "type": "object" },
                            "description": "List of JSON ops in the spec/cli.md format."
                        }
                    },
                    "required": ["ops"],
                    "additionalProperties": false
                }
            },
            {
                "name": "commit_transaction",
                "description": "Atomically apply a previously proposed transaction if the document has not changed since proposal.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "tx": {
                            "type": "string",
                            "description": "Transaction id returned by `propose_transaction`."
                        }
                    },
                    "required": ["tx"],
                    "additionalProperties": false
                }
            },
            {
                "name": "render_view",
                "description": "Render a 2D drawing view as SVG or a 3D PBR view as PNG.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "view": {
                            "type": "string",
                            "description": "View string: plan:<level>@<h>, section:<x0>,<y0>,<x1>,<y1>, elevation:<n|s|e|w>, or iso."
                        },
                        "format": {
                            "type": "string",
                            "enum": ["svg", "png"],
                            "description": "Output format (\"svg\" or \"png\")."
                        },
                        "depth": { "type": "number" },
                        "hidden": { "type": "boolean" },
                        "auto_dims": { "type": "boolean" },
                        "discipline": { "type": "string" },
                        "eye": { "type": "string" },
                        "target": { "type": "string" },
                        "size": { "type": "string" },
                        "fov": { "type": "number" },
                        "ortho": { "type": "number" },
                        "sun": { "type": "string" },
                        "style": { "type": "string", "enum": ["realistic", "clay", "technical"] },
                        "quality": { "type": "string", "enum": ["interactive", "presentation"] },
                        "section_box": { "type": "string" },
                        "hide_kinds": { "type": "string" }
                    },
                    "required": ["view", "format"],
                    "additionalProperties": false
                }
            },
            {
                "name": "compose_sheet",
                "description": "Compose a multi-viewport ISO 19650 sheet (conditional North arrow, ISO 5455 scales, resolved title block, and embedded schedule tables) matching `bim sheet`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "spec": {
                            "type": "object",
                            "description": "Sheet specification object matching `sheet.json` (size, viewports, optional title and tables)."
                        },
                        "format": {
                            "type": "string",
                            "enum": ["svg", "pdf", "dxf"],
                            "description": "Output format (\"svg\", \"pdf\", or \"dxf\")."
                        }
                    },
                    "required": ["spec", "format"],
                    "additionalProperties": false
                }
            },
            {
                "name": "route_mep",
                "description": "Synthesize a trunk-and-branch Segment tree if source/sink Ports lack Segments, and compute collision-free orthogonal 3D waypoints matching `bim route --json`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "system": {
                            "type": "string",
                            "description": "MepSystem entity id or name."
                        },
                        "chase": {
                            "type": "string",
                            "description": "Optional chase XY coordinate `x,y`."
                        },
                        "riser": {
                            "type": "string",
                            "description": "Optional vertical riser XY coordinate `x,y`."
                        },
                        "dry_run": {
                            "type": "boolean",
                            "description": "When true, compute routes without modifying the project."
                        }
                    },
                    "required": ["system"],
                    "additionalProperties": false
                }
            },
            {
                "name": "clash_matrix",
                "description": "Compute hard/soft clashes and the kind-pair clash matrix matching `bim clash --json`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "clearance": {
                            "type": "number",
                            "minimum": 0,
                            "description": "Optional soft-clash clearance threshold in metres (default 0)."
                        },
                        "discipline": {
                            "type": "string",
                            "description": "Optional discipline pair filter `<a>,<b>`."
                        }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "structural_utilization",
                "description": "Return structural member, lintel, wall bearing, and foundation bearing utilization ratios sorted descending.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "geometry_diagnostics",
                "description": "Return materialized GeometryDiagnostic records matching `bim diagnostics --json`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            }
        ]
    })
}

/// Dispatches a `tools/call` request for `name` with `args`.
///
/// Only an unknown tool name returns `Err(RpcError::invalid_params(_))`; all argument validation
/// and execution failures return `Ok(tool_err(_))` with `isError: true`.
pub fn call_tool(dir: &Path, tx_store: &mut TxStore, name: &str, args: &Value) -> Result<Value, RpcError> {
    let result = match name {
        "query" => run_guarded(|| tool_query(dir, args)),
        "get_entity" => run_guarded(|| tool_get_entity(dir, args)),
        "propose_transaction" => run_guarded(|| tool_propose_transaction(dir, tx_store, args)),
        "commit_transaction" => run_guarded(|| tool_commit_transaction(dir, tx_store, args)),
        "render_view" => run_guarded(|| tool_render_view(dir, args)),
        "compose_sheet" => run_guarded(|| tool_compose_sheet(dir, args)),
        "route_mep" => run_guarded(|| tool_route_mep(dir, args)),
        "clash_matrix" => run_guarded(|| tool_clash_matrix(dir, args)),
        "structural_utilization" => run_guarded(|| tool_structural_utilization(dir, args)),
        "geometry_diagnostics" => run_guarded(|| tool_geometry_diagnostics(dir, args)),
        _ => return Err(RpcError::invalid_params(format!("unknown tool `{name}`"))),
    };
    Ok(match result {
        Ok(structured) => tool_ok(structured),
        Err(message) => tool_err(message),
    })
}

fn run_guarded(f: impl FnOnce() -> Result<Value, String>) -> Result<Value, String> {
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(res) => res,
        Err(payload) => {
            let what = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".to_string());
            Err(format!("internal error: {what}"))
        }
    }
}

/// Wraps a successful structured result with both `structuredContent` and a JSON text entry.
pub fn tool_ok(structured: Value) -> Value {
    let text = serde_json::to_string(&structured).unwrap_or_else(|_| "{}".to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": structured,
    })
}

/// Wraps a tool error message as an MCP result with `isError: true`.
pub fn tool_err(message: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": message.into() }],
        "isError": true,
    })
}

fn expect_object<'a>(args: &'a Value, allowed: &[&str]) -> Result<&'a Map<String, Value>, String> {
    let obj = args.as_object().ok_or_else(|| "tool arguments must be a JSON object".to_string())?;
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unexpected argument `{key}`"));
        }
    }
    Ok(obj)
}

fn require_string<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    match obj.get(key) {
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(_) => Err(format!("argument `{key}` must be a string")),
        None => Err(format!("missing required argument `{key}`")),
    }
}

fn tool_query(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["program", "query"])?;
    let program = require_string(obj, "program")?;
    let query = require_string(obj, "query")?;

    let parsed_program = bim_query::parse_program(program).map_err(|e| e.to_string())?;
    let parsed_atom = bim_query::parse_atom(query).map_err(|e| e.to_string())?;
    let checked = bim_query::check(&parsed_program, &parsed_atom).map_err(|e| e.to_string())?;

    let project = project::open(dir)?;
    let ctx = project.engine_context();
    let edb = DocumentEdb::new(&ctx);
    let rows = bim_query::run(&checked, &edb, Mode::SemiNaive).map_err(|e| e.to_string())?;

    let json_rows: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            Value::Array(
                row.into_iter()
                    .map(|val| match val {
                        Val::Bool(b) => Value::Bool(b),
                        Val::Num(x) => project::json_num(x),
                        Val::Str(s) => Value::String(s.to_string()),
                    })
                    .collect(),
            )
        })
        .collect();
    Ok(json!({ "rows": json_rows }))
}

fn tool_get_entity(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["id"])?;
    let id = require_string(obj, "id")?;
    let project = project::open(dir)?;
    project::entity_json(&project, id)
}

fn tool_propose_transaction(dir: &Path, tx_store: &mut TxStore, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["ops"])?;
    let ops = obj
        .get("ops")
        .ok_or_else(|| "missing required argument `ops`".to_string())?;
    tx::propose(dir, tx_store, ops)
}

fn tool_commit_transaction(dir: &Path, tx_store: &mut TxStore, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["tx"])?;
    let tx_id = require_string(obj, "tx")?;
    tx::commit(dir, tx_store, tx_id)
}

fn tool_render_view(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(
        args,
        &[
            "view",
            "format",
            "depth",
            "hidden",
            "auto_dims",
            "discipline",
            "eye",
            "target",
            "size",
            "fov",
            "ortho",
            "sun",
            "style",
            "quality",
            "section_box",
            "hide_kinds",
        ],
    )?;
    let view = require_string(obj, "view")?;
    let format = require_string(obj, "format")?;
    let auto_dims = match obj.get("auto_dims") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("argument `auto_dims` must be a boolean".to_string()),
    };
    let project = project::open(dir)?;

    match format {
        "svg" => {
            let eff_view = match auto_dims {
                Some(b) => format!("{view};auto_dims={}", if b { "on" } else { "off" }),
                None => view.to_string(),
            };
            let svg = project::render_svg(&project, &eff_view)?;
            Ok(json!({ "svg": svg }))
        }
        "png" => {
            let (width, height) = match obj.get("size") {
                None => (512, 512),
                Some(Value::String(s)) => parse_size_str(s)?,
                Some(_) => return Err("argument `size` must be a `WxH` string".to_string()),
            };
            let eye = match obj.get("eye") {
                None => None,
                Some(Value::String(s)) => Some(parse_f64_tuple_str::<3>(s, "eye")?),
                Some(_) => return Err("argument `eye` must be an `x,y,z` string".to_string()),
            };
            let target = match obj.get("target") {
                None => None,
                Some(Value::String(s)) => Some(parse_f64_tuple_str::<3>(s, "target")?),
                Some(_) => return Err("argument `target` must be an `x,y,z` string".to_string()),
            };
            let fov = opt_f64(obj, "fov")?;
            if let Some(deg) = fov {
                if !(deg > 0.0 && deg < 180.0) {
                    return Err("argument `fov` must be in (0, 180)".to_string());
                }
            }
            let ortho_height = opt_f64(obj, "ortho")?;
            if let Some(h) = ortho_height {
                if h <= 0.0 {
                    return Err("argument `ortho` must be positive".to_string());
                }
            }
            let sun = match obj.get("sun") {
                None => [35.0, 45.0],
                Some(Value::String(s)) => parse_f64_tuple_str::<2>(s, "sun")?,
                Some(_) => return Err("argument `sun` must be an `az,el` string".to_string()),
            };
            let style = match obj.get("style") {
                None => "realistic".to_string(),
                Some(Value::String(s)) => s.clone(),
                Some(_) => return Err("argument `style` must be a string".to_string()),
            };
            let quality = match obj.get("quality") {
                None => "presentation".to_string(),
                Some(Value::String(s)) => s.clone(),
                Some(_) => return Err("argument `quality` must be a string".to_string()),
            };
            let section_box = match obj.get("section_box") {
                None => None,
                Some(Value::String(s)) => {
                    let b = parse_f64_tuple_str::<6>(s, "section_box")?;
                    if !(b[0] < b[3] && b[1] < b[4] && b[2] < b[5]) {
                        return Err("`section_box` requires x0 < x1, y0 < y1, and z0 < z1".to_string());
                    }
                    Some(b)
                }
                Some(_) => return Err("argument `section_box` must be an `x0,y0,z0,x1,y1,z1` string".to_string()),
            };
            let disciplines = match obj.get("discipline") {
                None => None,
                Some(Value::String(s)) => {
                    let mut set = std::collections::BTreeSet::new();
                    for part in s.split(',') {
                        let item = part.trim();
                        let Some(d) = bim_schema::Discipline::parse(item) else {
                            return Err(format!("unknown discipline `{item}`"));
                        };
                        set.insert(d.name().to_string());
                    }
                    Some(set)
                }
                Some(_) => return Err("argument `discipline` must be a string".to_string()),
            };
            let hide_kinds = match obj.get("hide_kinds") {
                None => std::collections::BTreeSet::new(),
                Some(Value::String(s)) => s
                    .split(',')
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect(),
                Some(_) => return Err("argument `hide_kinds` must be a string".to_string()),
            };
            let params = bim_cli::render::PngRenderParams {
                view: view.to_string(),
                eye,
                target,
                width,
                height,
                fov,
                ortho_height,
                sun,
                style,
                quality,
                section_box,
                disciplines,
                hide_kinds,
                ssao: true,
            };
            let (png_bytes, w, h) = bim_cli::render::render_png(&project, params)?;
            let b64 = encode_base64(&png_bytes);
            Ok(json!({ "png_base64": b64, "width": w, "height": h }))
        }
        other => Err(format!("unsupported format `{other}` (expected \"svg\" or \"png\")")),
    }
}

fn tool_compose_sheet(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["spec", "format"])?;
    let spec_val = obj
        .get("spec")
        .ok_or_else(|| "missing required argument `spec`".to_string())?;
    let format = require_string(obj, "format")?;
    if !matches!(format, "svg" | "pdf" | "dxf") {
        return Err(format!("unsupported format `{format}` (expected \"svg\", \"pdf\", or \"dxf\")"));
    }
    let spec = bim_draw::sheet::parse_sheet_spec_value(spec_val)?;
    let project = project::open(dir)?;
    let model = Model::compile_with_kinds(&project.doc, &project.kinds);
    let composed = bim_draw::sheet::compose_sheet(&project.doc, &model, &spec).map_err(|e| e.to_string())?;
    match format {
        "svg" => Ok(json!({ "svg": bim_draw::sheet::to_svg(&composed) })),
        "dxf" => Ok(json!({ "dxf": bim_draw::sheet::to_dxf(&composed) })),
        "pdf" => {
            let bytes = bim_draw::sheet::to_pdf(&composed);
            Ok(json!({ "pdf_base64": encode_base64(&bytes) }))
        }
        _ => unreachable!(),
    }
}

fn tool_route_mep(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["system", "chase", "riser", "dry_run"])?;
    let system = require_string(obj, "system")?;
    let chase = match obj.get("chase") {
        None => None,
        Some(Value::String(s)) => Some(bim_mep::route::parse_xy(s).map_err(|e| format!("argument `chase`: {e}"))?),
        Some(_) => return Err("argument `chase` must be an `x,y` string".to_string()),
    };
    let riser = match obj.get("riser") {
        None => None,
        Some(Value::String(s)) => Some(bim_mep::route::parse_xy(s).map_err(|e| format!("argument `riser`: {e}"))?),
        Some(_) => return Err("argument `riser` must be an `x,y` string".to_string()),
    };
    let dry_run = match obj.get("dry_run") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("argument `dry_run` must be a boolean".to_string()),
    };
    let project = project::open(dir)?;
    let model = Model::compile_with_kinds(&project.doc, &project.kinds);
    let plan = bim_mep::route::route_document_with_model(
        &project.doc,
        &model,
        system,
        bim_mep::route::RouteOptions { chase, riser, dry_run },
    )
    .map_err(|e| e.to_string())?;
    if !dry_run && !plan.ops.is_empty() {
        let mut scratch = project.doc.clone();
        for op in &plan.ops {
            scratch
                .apply(op.clone())
                .map_err(|e| format!("route op failed: {e}"))?;
        }
        let name_of = |id: bim_doc::EntityId| -> String {
            if let Some(bim_doc::Value::Text(s)) = scratch.get(id).and_then(|e| e.props.get("_name")) {
                return s.clone();
            }
            project.name(id)
        };
        let line_ops = bim_cli::ops::LineOp::from_doc_ops(&plan.ops, &name_of);
        project.apply_ops(&line_ops, &scratch).map_err(|e| e.to_string())?;
    }
    Ok(plan.output.to_json())
}

fn tool_clash_matrix(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["clearance", "discipline"])?;
    let clearance = match obj.get("clearance") {
        None => DEFAULT_CLEARANCE,
        Some(Value::Number(n)) => n
            .as_f64()
            .filter(|x| x.is_finite() && *x >= 0.0)
            .ok_or_else(|| "argument `clearance` must be a non-negative finite number".to_string())?,
        Some(_) => return Err("argument `clearance` must be a non-negative finite number".to_string()),
    };
    let project = project::open(dir)?;
    let model = Model::compile(&project.doc);
    let report = clash(&project.doc, &model, clearance);
    Ok(project::clash_report_json(&report))
}

fn tool_structural_utilization(dir: &Path, args: &Value) -> Result<Value, String> {
    expect_object(args, &[])?;
    let project = project::open(dir)?;
    let ctx = project.engine_context();
    let registry = project::registry();
    let engine = registry.engine("struct").ok_or_else(|| "engine `struct` is not registered".to_string())?;
    let result = engine.solve(&ctx).map_err(|e| e.to_string())?;

    let raw_members = result
        .get("members")
        .and_then(Value::as_array)
        .ok_or_else(|| "structural engine output is missing `members` array".to_string())?;

    let mut members: Vec<(String, f64)> = Vec::with_capacity(raw_members.len());
    for entry in raw_members {
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "structural member is missing string `id`".to_string())?;
        let util = entry
            .get("utilization")
            .and_then(Value::as_f64)
            .ok_or_else(|| format!("structural member `{id}` is missing numeric `utilization`"))?;
        members.push((id.to_string(), util));
    }
    let sort_pairs = |mut items: Vec<(String, f64)>| -> Vec<(String, f64)> {
        items.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        items
    };
    let to_json_list = |items: Vec<(String, f64)>, id_key: &str| -> Vec<Value> {
        sort_pairs(items)
            .into_iter()
            .map(|(id, utilization)| {
                let mut obj = Map::new();
                obj.insert(id_key.to_string(), Value::String(id));
                obj.insert("utilization".to_string(), project::json_num(utilization));
                Value::Object(obj)
            })
            .collect()
    };
    let extract_optional = |array_key: &str, id_key: &str| -> Vec<(String, f64)> {
        let mut out = Vec::new();
        if let Some(raw) = result.get(array_key).and_then(Value::as_array) {
            for entry in raw {
                if let (Some(id), Some(util)) = (
                    entry.get(id_key).and_then(Value::as_str),
                    entry.get("utilization").and_then(Value::as_f64),
                ) {
                    out.push((id.to_string(), util));
                }
            }
        }
        out
    };

    let json_members = to_json_list(members, "id");
    let json_lintels = to_json_list(extract_optional("lintels", "opening"), "opening");
    let json_walls = to_json_list(extract_optional("walls", "id"), "id");
    let json_foundations = to_json_list(extract_optional("foundations", "id"), "id");

    Ok(json!({
        "members": json_members,
        "lintels": json_lintels,
        "walls": json_walls,
        "foundations": json_foundations,
    }))
}

fn tool_geometry_diagnostics(dir: &Path, args: &Value) -> Result<Value, String> {
    expect_object(args, &[])?;
    let project = project::open(dir)?;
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
    Ok(json!({ "diagnostics": diagnostics }))
}

fn opt_f64(obj: &Map<String, Value>, key: &str) -> Result<Option<f64>, String> {
    match obj.get(key) {
        None => Ok(None),
        Some(Value::Number(n)) => n
            .as_f64()
            .filter(|x| x.is_finite())
            .map(Some)
            .ok_or_else(|| format!("argument `{key}` must be a finite number")),
        Some(_) => Err(format!("argument `{key}` must be a finite number")),
    }
}

fn parse_size_str(s: &str) -> Result<(u32, u32), String> {
    let sep = s.find(['x', 'X']).ok_or_else(|| format!("`size` expects WxH, got `{s}`"))?;
    let w: u32 = s[..sep].parse().map_err(|_| format!("invalid width in `size`: `{s}`"))?;
    let h: u32 = s[sep + 1..].parse().map_err(|_| format!("invalid height in `size`: `{s}`"))?;
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return Err(format!("`size` dimensions must be in 1..=8192, got {w}x{h}"));
    }
    Ok((w, h))
}

fn parse_f64_tuple_str<const N: usize>(s: &str, name: &str) -> Result<[f64; N], String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != N {
        return Err(format!("`{name}` expects {N} comma-separated numbers, got `{s}`"));
    }
    let mut vals = [0.0f64; N];
    for (i, p) in parts.iter().enumerate() {
        let v: f64 = p
            .trim()
            .parse()
            .map_err(|_| format!("`{name}` has invalid number `{p}`"))?;
        if !v.is_finite() {
            return Err(format!("`{name}` values must be finite"));
        }
        vals[i] = v;
    }
    Ok(vals)
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((triple >> 6) & 0x3f) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(triple & 0x3f) as usize] as char } else { '=' });
    }
    out
}
