//! Stateful stdio MCP server loop dispatching JSON-RPC 2.0 requests.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::rpc::{self, IncomingMessage, RpcError};
use crate::tx::TxStore;
use crate::{resources, tools, PROTOCOL_VERSION, SERVER_NAME, SERVER_VERSION};

/// MCP server bound to a project directory.
///
/// The directory is re-read on every request; only uncommitted transaction proposals live here.
pub struct Server {
    dir: PathBuf,
    tx: TxStore,
}

impl Server {
    /// Creates a new server serving the project at `dir`.
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, tx: TxStore::new() }
    }

    /// Reads newline-delimited JSON-RPC messages from `reader` and writes responses to `writer`.
    pub fn serve<R: BufRead, W: Write>(&mut self, mut reader: R, mut writer: W) -> io::Result<()> {
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(response) = self.handle_line(trimmed) {
                let encoded = serde_json::to_string(&response)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                writer.write_all(encoded.as_bytes())?;
                writer.write_all(b"\n")?;
                writer.flush()?;
            }
        }
        Ok(())
    }

    /// Handles a single trimmed JSON-RPC line, returning `None` for notifications.
    pub fn handle_line(&mut self, line: &str) -> Option<Value> {
        let message = match rpc::parse_line(line) {
            Ok(msg) => msg,
            Err(err_resp) => return Some(err_resp),
        };
        match message {
            IncomingMessage::Notification { .. } => None,
            IncomingMessage::Request { id, method, params } => {
                let resp = match self.dispatch(&method, &params) {
                    Ok(result) => rpc::ok_response(id, result),
                    Err(err) => rpc::err_response(id, err.code, err.message),
                };
                Some(resp)
            }
        }
    }

    fn dispatch(&mut self, method: &str, params: &Value) -> Result<Value, RpcError> {
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {},
                    "resources": {}
                },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "version": SERVER_VERSION
                },
                "instructions": "Read `bim://doc/schema` for all core/extension kinds, typed props, Datalog relations, and geometry conventions before authoring. Author changes with `propose_transaction` -> `commit_transaction` and check `warnings`, `diagnostics`, and `clashes` before committing. Call `query` with `{\"program\": \"<rules or empty>\", \"query\": \"<atom>\"}`. Order `WallType` layers interior→exterior (left-to-right of wall direction for CCW perimeter walls). Anchor `RoofPlane` `eave_elevation`/`ridge_elevation` on `anchor_edge` (default edge 0)."
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(tools::list_tools()),
            "tools/call" => {
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid_params("`tools/call` requires string `name`"))?;
                let empty = json!({});
                let args = match params.get("arguments") {
                    None | Some(Value::Null) => &empty,
                    Some(v) => v,
                };
                tools::call_tool(&self.dir, &mut self.tx, name, args)
            }
            "resources/list" => Ok(resources::list_resources()),
            "resources/templates/list" => Ok(resources::list_templates()),
            "resources/read" => {
                let uri = params
                    .get("uri")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid_params("`resources/read` requires string `uri`"))?;
                resources::read_resource(&self.dir, uri)
            }
            _ => Err(RpcError::method_not_found(method)),
        }
    }
}
