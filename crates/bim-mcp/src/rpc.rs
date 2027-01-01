//! Minimal JSON-RPC 2.0 framing helpers for newline-delimited stdio MCP messages.

use serde_json::{json, Value};

/// Standard JSON-RPC 2.0 and MCP error codes.
pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
pub const RESOURCE_NOT_FOUND: i64 = -32002;

/// A JSON-RPC error returned by method dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(METHOD_NOT_FOUND, format!("method not found: `{method}`"))
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }

    pub fn resource_not_found(message: impl Into<String>) -> Self {
        Self::new(RESOURCE_NOT_FOUND, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(INTERNAL_ERROR, message)
    }
}

/// A parsed incoming JSON-RPC 2.0 message.
#[derive(Debug, Clone, PartialEq)]
pub enum IncomingMessage {
    Request { id: Value, method: String, params: Value },
    Notification { method: String, params: Value },
}

/// Parses one JSON-RPC 2.0 line into a request or notification.
///
/// On failure, returns the ready-to-emit JSON-RPC error response object.
pub fn parse_line(line: &str) -> Result<IncomingMessage, Value> {
    let value: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return Err(err_response(Value::Null, PARSE_ERROR, format!("parse error: {e}"))),
    };
    let Some(obj) = value.as_object() else {
        return Err(err_response(Value::Null, INVALID_REQUEST, "JSON-RPC message must be an object"));
    };

    let has_id = obj.contains_key("id");
    let id = match obj.get("id") {
        None => None,
        Some(v @ (Value::String(_) | Value::Number(_) | Value::Null)) => Some(v.clone()),
        Some(_) => return Err(err_response(Value::Null, INVALID_REQUEST, "`id` must be a string, number, or null")),
    };
    let reply_id = id.clone().unwrap_or(Value::Null);

    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(err_response(reply_id, INVALID_REQUEST, "`jsonrpc` must be \"2.0\""));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Err(err_response(reply_id, INVALID_REQUEST, "`method` must be a string"));
    };
    let params = match obj.get("params") {
        None | Some(Value::Null) => json!({}),
        Some(v @ Value::Object(_)) => v.clone(),
        Some(_) => return Err(err_response(reply_id, INVALID_PARAMS, "`params` must be an object")),
    };

    if has_id {
        Ok(IncomingMessage::Request { id: reply_id, method: method.to_string(), params })
    } else {
        Ok(IncomingMessage::Notification { method: method.to_string(), params })
    }
}

/// Builds a JSON-RPC 2.0 success response.
pub fn ok_response(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

/// Builds a JSON-RPC 2.0 error response.
pub fn err_response(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        },
    })
}
