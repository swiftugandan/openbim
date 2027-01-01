use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use bim_mcp::rpc;
use bim_mcp::Server;
use serde_json::{json, Value};

struct TempProject(PathBuf);

impl TempProject {
    fn new(oplog: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("bim-mcp-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("doc.oplog"), oplog).unwrap();
        Self(dir)
    }

    fn set_oplog(&self, oplog: &str) {
        fs::write(self.0.join("doc.oplog"), oplog).unwrap();
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn send(server: &mut Server, msg: Value) -> Value {
    let line = serde_json::to_string(&msg).unwrap();
    server.handle_line(&line).expect("expected JSON-RPC response")
}

#[test]
fn initialize_ping_notifications_and_errors() {
    let proj = TempProject::new("create L1 Level\nset L1 elevation num 0\n");
    let mut server = Server::new(proj.0.clone());

    let init = send(
        &mut server,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1.0" }
            }
        }),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert!(init["result"]["capabilities"]["resources"].is_object());

    assert!(server
        .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .is_none());

    let ping = send(&mut server, json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }));
    assert_eq!(ping["result"], json!({}));

    let bad_json = server.handle_line("{not json").unwrap();
    assert_eq!(bad_json["error"]["code"], rpc::PARSE_ERROR);

    let unknown_method = send(&mut server, json!({ "jsonrpc": "2.0", "id": 3, "method": "no/such" }));
    assert_eq!(unknown_method["error"]["code"], rpc::METHOD_NOT_FOUND);

    let unknown_tool = send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "missing", "arguments": {} } }),
    );
    assert_eq!(unknown_tool["error"]["code"], rpc::INVALID_PARAMS);

    // serve() round-trip with blank line and notification skipped
    let input = concat!(
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":9,"method":"ping"}"#,
        "\n",
    );
    let mut output = Vec::new();
    server.serve(Cursor::new(input.as_bytes()), &mut output).unwrap();
    let lines: Vec<&str> = std::str::from_utf8(&output).unwrap().lines().collect();
    assert_eq!(lines.len(), 1);
    let parsed: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(parsed["id"], 9);
}

#[test]
fn rereads_project_dir_and_rejects_malformed_tool_args() {
    let proj = TempProject::new("create L1 Level\nset L1 elevation num 0\n");
    let mut server = Server::new(proj.0.clone());

    let hash_before = send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/read", "params": { "uri": "bim://doc/hash" } }),
    );
    let h1 = hash_before["result"]["contents"][0]["text"].as_str().unwrap().to_string();
    assert_eq!(h1.len(), 16);

    // External edit on disk must take effect immediately on the next call.
    proj.set_oplog("create L1 Level\nset L1 elevation num 3.5\n");
    let hash_after = send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": { "uri": "bim://doc/hash" } }),
    );
    let h2 = hash_after["result"]["contents"][0]["text"].as_str().unwrap().to_string();
    assert_ne!(h1, h2);

    let ent = send(
        &mut server,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "get_entity", "arguments": { "id": "L1" } }
        }),
    );
    assert_eq!(ent["result"]["structuredContent"]["props"]["elevation"], 3.5);
    assert!(ent["result"]["content"][0]["text"].is_string());

    for (name, args) in [
        ("query", json!({ "program": "p(\"a\")." })),
        ("get_entity", json!({ "id": "MISSING" })),
        ("get_entity", json!("not-an-object")),
        ("render_view", json!({ "view": "plan:L1@1.2", "format": "pdf" })),
        ("clash_matrix", json!({ "clearance": -0.5 })),
        ("clash_matrix", json!({ "clearance": "0.5" })),
        ("structural_utilization", json!({ "extra": 1 })),
    ] {
        let resp = send(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": { "name": name, "arguments": args }
            }),
        );
        assert!(resp.get("error").is_none(), "{name}({args}) returned JSON-RPC error: {resp}");
        assert_eq!(resp["result"]["isError"], true, "{name}({args}) should set isError: true");
    }

    let missing_res = send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 11, "method": "resources/read", "params": { "uri": "bim://nope" } }),
    );
    assert_eq!(missing_res["error"]["code"], rpc::RESOURCE_NOT_FOUND);

    let bad_view_res = send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 12, "method": "resources/read", "params": { "uri": "bim://view/bogus.svg" } }),
    );
    assert_eq!(bad_view_res["error"]["code"], rpc::RESOURCE_NOT_FOUND);
}
