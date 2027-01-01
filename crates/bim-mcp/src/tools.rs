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
                "description": "Render a 2D drawing view (plan, section, or elevation) as SVG.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "view": {
                            "type": "string",
                            "description": "View string: plan:<level>@<h>, section:<x0>,<y0>,<x1>,<y1>, or elevation:<n|s|e|w>."
                        },
                        "format": {
                            "type": "string",
                            "enum": ["svg"],
                            "description": "Drawing format (only \"svg\" is supported)."
                        }
                    },
                    "required": ["view", "format"],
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
                        }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "structural_utilization",
                "description": "Return structural member utilization ratios sorted descending.",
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
        "clash_matrix" => run_guarded(|| tool_clash_matrix(dir, args)),
        "structural_utilization" => run_guarded(|| tool_structural_utilization(dir, args)),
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
    let obj = expect_object(args, &["view", "format"])?;
    let view = require_string(obj, "view")?;
    let format = require_string(obj, "format")?;
    if format != "svg" {
        return Err(format!("unsupported format `{format}` (expected \"svg\")"));
    }
    let project = project::open(dir)?;
    let svg = project::render_svg(&project, view)?;
    Ok(json!({ "svg": svg }))
}

fn tool_clash_matrix(dir: &Path, args: &Value) -> Result<Value, String> {
    let obj = expect_object(args, &["clearance"])?;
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
    members.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let json_members: Vec<Value> = members
        .into_iter()
        .map(|(id, utilization)| {
            let mut obj = Map::new();
            obj.insert("id".to_string(), Value::String(id));
            obj.insert("utilization".to_string(), project::json_num(utilization));
            Value::Object(obj)
        })
        .collect();
    Ok(json!({ "members": json_members }))
}
