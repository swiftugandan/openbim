use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use bim_mcp::Server;
use serde_json::{json, Value};

struct TempProject(PathBuf);

impl TempProject {
    fn new(oplog: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("bim-mcp-tx-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("doc.oplog"), oplog).unwrap();
        Self(dir)
    }

    fn set_oplog(&self, oplog: &str) {
        fs::write(self.0.join("doc.oplog"), oplog).unwrap();
    }

    fn oplog(&self) -> String {
        fs::read_to_string(self.0.join("doc.oplog")).unwrap()
    }

    fn add_extension_package(&self) {
        let pkg_dir = self.0.join("plugins").join("sensor");
        fs::create_dir_all(&pkg_dir).unwrap();
        fs::write(
            pkg_dir.join("trade.json"),
            r#"{"package":"sensor","version":"1.0.0","abi":"openbim:trade@1.0.0","kinds":{"sensor:Node":{"props":{"gain":"num","label":"text"}}}}"#,
        )
        .unwrap();
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn call_tool(server: &mut Server, name: &str, args: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": args }
    });
    let resp = server
        .handle_line(&serde_json::to_string(&req).unwrap())
        .expect("expected response");
    assert!(resp.get("error").is_none(), "unexpected JSON-RPC error: {resp}");
    resp["result"].clone()
}

fn hash(server: &mut Server) -> String {
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "resources/read",
        "params": { "uri": "bim://doc/hash" }
    });
    let resp = server
        .handle_line(&serde_json::to_string(&req).unwrap())
        .expect("expected response");
    resp["result"]["contents"][0]["text"]
        .as_str()
        .unwrap()
        .to_string()
}

const BASE_OPLOG: &str = concat!(
    "create L1 Level\n",
    "set L1 elevation num 0\n",
    "create M1 Material\n",
    "set M1 name text concrete\n",
    "create WT WallType\n",
    r#"{"op":"set","id":"WT","key":"layer_thickness","value":[0.2]}"#,
    "\n",
    r#"{"op":"set","id":"WT","key":"layer_material","value":[{"ref":"M1"}]}"#,
    "\n",
    r#"{"op":"set","id":"WT","key":"layer_role","value":["core"]}"#,
    "\n",
    "create W1 Wall\n",
    "set W1 level ref L1\n",
    "set W1 type ref WT\n",
    "set W1 x1 num 0\n",
    "set W1 y1 num 0\n",
    "set W1 x2 num 4\n",
    "set W1 y2 num 0\n",
    "set W1 height num 3\n",
    "create D1 Opening\n",
    "set D1 host ref W1\n",
    "set D1 kind text door\n",
    "set D1 offset num 1\n",
    "set D1 sill num 0\n",
    "set D1 width num 0.9\n",
    "set D1 height num 2.1\n",
);

#[test]
fn tools_list_declares_transaction_schemas() {
    let proj = TempProject::new(BASE_OPLOG);
    let mut server = Server::new(proj.0.clone());
    let resp = server
        .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
        .unwrap();
    let tools = resp["result"]["tools"].as_array().unwrap();
    let propose = tools.iter().find(|t| t["name"] == "propose_transaction").unwrap();
    assert_eq!(propose["inputSchema"]["required"], json!(["ops"]));
    assert_eq!(propose["inputSchema"]["properties"]["ops"]["type"], "array");
    let commit = tools.iter().find(|t| t["name"] == "commit_transaction").unwrap();
    assert_eq!(commit["inputSchema"]["required"], json!(["tx"]));
    assert_eq!(commit["inputSchema"]["properties"]["tx"]["type"], "string");
}

#[test]
fn propose_does_not_mutate_and_commit_enforces_staleness_and_single_use() {
    let proj = TempProject::new(BASE_OPLOG);
    let mut server = Server::new(proj.0.clone());
    let h0 = hash(&mut server);
    let log0 = proj.oplog();

    let rep_a = call_tool(
        &mut server,
        "propose_transaction",
        json!({ "ops": [{ "op": "set", "id": "D1", "key": "width", "value": 0.8 }] }),
    );
    assert!(rep_a["isError"].is_null(), "{rep_a}");
    let sc_a = &rep_a["structuredContent"];
    assert_eq!(sc_a["valid"], true);
    assert!(sc_a["tx"].as_str().is_some());
    assert_eq!(sc_a["solver"]["status"], "WellConstrained");
    assert_eq!(sc_a["solver"]["dof"], 0);
    assert_eq!(sc_a["clashes"], json!({ "before": 0, "after": 0 }));
    assert_eq!(sc_a["violations"]["before"], 0);
    assert_eq!(sc_a["violations"]["after"], 2);
    assert_eq!(sc_a["violations"]["new"].as_array().unwrap().len(), 2);
    assert_eq!(sc_a["trades"]["arch"]["total_area"], json!({ "before": 0.0, "after": 0.0 }));
    let su = &sc_a["trades"]["struct"]["max_utilization"];
    assert!(su["before"].as_f64().unwrap() > 0.0 && su["after"].as_f64().unwrap() > 0.0, "{su}");
    assert!(su["after"].as_f64().unwrap() < su["before"].as_f64().unwrap(), "{su}");
    assert_eq!(sc_a["trades"]["mep"]["max_dp"], json!({ "before": 0.0, "after": 0.0 }));
    assert_eq!(sc_a["conflicts"], json!([]));
    assert!(rep_a["content"][0]["text"].is_string());

    // Document unchanged after propose.
    assert_eq!(hash(&mut server), h0);
    assert_eq!(proj.oplog(), log0);

    let rep_b = call_tool(
        &mut server,
        "propose_transaction",
        json!({ "ops": [{ "op": "set", "id": "W1", "key": "height", "value": 2.7 }] }),
    );
    let tx_a = sc_a["tx"].as_str().unwrap();
    let tx_b = rep_b["structuredContent"]["tx"].as_str().unwrap();
    assert_ne!(tx_a, tx_b);

    let com_b = call_tool(&mut server, "commit_transaction", json!({ "tx": tx_b }));
    assert!(com_b["isError"].is_null(), "{com_b}");
    let h_b = com_b["structuredContent"]["hash"].as_str().unwrap().to_string();
    assert_eq!(h_b.len(), 16);
    assert_ne!(h_b, h0);
    assert_eq!(hash(&mut server), h_b);
    assert!(proj.0.join("bim.sqlite").is_file());

    // Stale commit (tx_a) and double commit (tx_b) and unknown tx all fail without mutating.
    for tx in [tx_a, tx_b, "tx-999"] {
        let err = call_tool(&mut server, "commit_transaction", json!({ "tx": tx }));
        assert_eq!(err["isError"], true, "expected error for {tx}: {err}");
        assert_eq!(hash(&mut server), h_b);
    }

    // External edit invalidates a fresh proposal.
    let rep_c = call_tool(
        &mut server,
        "propose_transaction",
        json!({ "ops": [{ "op": "set", "id": "W1", "key": "height", "value": 2.5 }] }),
    );
    let tx_c = rep_c["structuredContent"]["tx"].as_str().unwrap();
    let modified = format!("{}set W1 height num 2.6\n", proj.oplog());
    proj.set_oplog(&modified);
    let h_ext = hash(&mut server);
    let err_c = call_tool(&mut server, "commit_transaction", json!({ "tx": tx_c }));
    assert_eq!(err_c["isError"], true);
    assert_eq!(hash(&mut server), h_ext);
}

#[test]
fn invalid_ops_and_extension_kind_checks_return_valid_false() {
    let proj = TempProject::new(BASE_OPLOG);
    proj.add_extension_package();
    let mut server = Server::new(proj.0.clone());
    let h0 = hash(&mut server);

    let cases = [
        json!([{ "op": "set", "id": "NOPE", "key": "height", "value": 1 }]),
        json!([{ "op": "create", "id": "W1", "kind": "Wall", "props": {} }]),
        json!([{ "op": "delete", "id": "NOPE" }]),
        json!([{ "op": "set", "id": "W1", "key": "_name", "value": "X" }]),
        json!([{ "op": "set", "id": "W1", "key": "height", "value": null }]),
        json!([{ "op": "create", "id": "U1", "kind": "UnknownKind", "props": {} }]),
        json!([{ "op": "create", "id": "S1", "kind": "sensor:Node", "props": { "gain": "loud" } }]),
        json!([{ "op": "create", "id": "S1", "kind": "sensor:Node", "props": { "extra": 1 } }]),
    ];
    for ops in cases {
        let rep = call_tool(&mut server, "propose_transaction", json!({ "ops": ops }));
        assert!(rep["isError"].is_null(), "{ops}: {rep}");
        assert_eq!(rep["structuredContent"]["valid"], false, "{ops}: {rep}");
        let reasons = rep["structuredContent"]["reasons"].as_array().unwrap();
        assert!(!reasons.is_empty(), "{ops}: empty reasons");
        assert!(rep["structuredContent"].get("tx").is_none());
        assert_eq!(hash(&mut server), h0);
    }

    // Valid extension entity succeeds and is not included in `trades` (no engine declared).
    let ok = call_tool(
        &mut server,
        "propose_transaction",
        json!({ "ops": [{ "op": "create", "id": "S1", "kind": "sensor:Node", "props": { "gain": 2.5 } }] }),
    );
    assert_eq!(ok["structuredContent"]["valid"], true, "{ok}");
    assert!(ok["structuredContent"]["trades"].get("sensor").is_none());
    let mut trade_keys: Vec<&str> = ok["structuredContent"]["trades"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    trade_keys.sort();
    assert_eq!(trade_keys, vec!["arch", "carbon", "cost_schedule", "energy", "mep", "struct"]);

    // Malformed tool arguments return isError: true and server stays usable.
    for (name, args) in [
        ("propose_transaction", json!({})),
        ("propose_transaction", json!({ "ops": "not-a-list" })),
        ("propose_transaction", json!({ "ops": [], "extra": true })),
        ("commit_transaction", json!({})),
        ("commit_transaction", json!({ "tx": 42 })),
        ("commit_transaction", json!({ "tx": "tx-1", "extra": true })),
    ] {
        let err = call_tool(&mut server, name, args);
        assert_eq!(err["isError"], true, "{name}: {err}");
    }
    let alive = call_tool(&mut server, "propose_transaction", json!({ "ops": [] }));
    assert_eq!(alive["structuredContent"]["valid"], true);
}

#[test]
fn solver_and_conflict_diagnostics_are_reported() {
    let proj = TempProject::new(concat!(
        "create P1 Point\nset P1 x num 0\nset P1 y num 0\n",
        "create P2 Point\nset P2 x num 1\nset P2 y num 0\n",
        "create C1 Constraint\nset C1 kind text distance\nset C1 a ref P1\nset C1 b ref P2\nset C1 value num 2\n",
        "create CD1 ConflictDiagnostic\nset CD1 entity ref C1\nset CD1 key text a\nset CD1 target ref P1\nset CD1 reason text dangling_ref\n",
    ));
    let mut server = Server::new(proj.0.clone());

    // Kernel-only kinds may never be authored via MCP.
    for kind in ["ConflictDiagnostic", "GeometryDiagnostic"] {
        let rejected = call_tool(
            &mut server,
            "propose_transaction",
            json!({ "ops": [{ "op": "create", "id": "K1", "kind": kind, "props": {} }] }),
        );
        assert_eq!(rejected["structuredContent"]["valid"], false, "{kind}: {rejected}");
    }

    let consistent = call_tool(
        &mut server,
        "propose_transaction",
        json!({ "ops": [] }),
    );
    let sc = &consistent["structuredContent"];
    assert_eq!(sc["valid"], true);
    assert_eq!(sc["solver"]["status"], "UnderConstrained");
    assert_eq!(sc["solver"]["dof"], 3);
    assert_eq!(
        sc["conflicts"],
        json!([{ "id": "CD1", "entity": { "ref": "C1" }, "key": "a", "target": { "ref": "P1" }, "reason": "dangling_ref" }])
    );

    let inconsistent = call_tool(
        &mut server,
        "propose_transaction",
        json!({
            "ops": [
                { "op": "create", "id": "C2", "kind": "Constraint", "props": {
                    "kind": "distance", "a": { "ref": "P1" }, "b": { "ref": "P2" }, "value": 5
                }}
            ]
        }),
    );
    assert_eq!(inconsistent["structuredContent"]["solver"]["status"], "Inconsistent");
}
