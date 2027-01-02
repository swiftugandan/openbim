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
        let dir = std::env::temp_dir().join(format!("bim-mcp-18-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("doc.oplog"), oplog).unwrap();
        Self(dir)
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

fn read_resource(server: &mut Server, uri: &str) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "resources/read",
        "params": { "uri": uri }
    });
    server
        .handle_line(&serde_json::to_string(&req).unwrap())
        .expect("expected response")
}

#[test]
fn tools_list_exposes_all_18_tools_and_diagnostics_resource() {
    let proj = TempProject::new("create L0 Level\nset L0 elevation num 0\n");
    let mut server = Server::new(proj.0.clone());

    let list_tools = server
        .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
        .unwrap();
    let tools = list_tools["result"]["tools"].as_array().unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(names.len(), 18);
    assert_eq!(
        names,
        vec![
            "bcf_issue",
            "catalog_list",
            "catalog_use",
            "clash_matrix",
            "commit_transaction",
            "compose_sheet",
            "export_model",
            "geometry_diagnostics",
            "get_entity",
            "propose_transaction",
            "query",
            "render_view",
            "route_mep",
            "sketch",
            "solve_trade",
            "spatial_query",
            "structural_utilization",
            "validate",
        ]
    );

    let list_res = server
        .handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"resources/list"}"#)
        .unwrap();
    let uris: Vec<&str> = list_res["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    assert!(uris.contains(&"bim://doc/diagnostics"));
}

#[test]
fn new_tools_diagnostics_delta_and_error_shapes() {
    let oplog = concat!(
        "create L0 Level\nset L0 elevation num 0\n",
        "create L1 Level\nset L1 elevation num 3\n",
        "create P_EXIST Phase\nset P_EXIST name text Existing\nset P_EXIST order num 0\n",
        "create P_NEW Phase\nset P_NEW name text New\nset P_NEW order num 1\n",
        "create OPT_A DesignOption\nset OPT_A name text OptA\nset OPT_A set text Scheme\n",
        r#"{"op":"set","id":"OPT_A","key":"is_primary","value":true}"#, "\n",
        "create OPT_B DesignOption\nset OPT_B name text OptB\nset OPT_B set text Scheme\n",
        r#"{"op":"set","id":"OPT_B","key":"is_primary","value":false}"#, "\n",
        "create T1 ScheduleTask\nset T1 wbs text 1.1\nset T1 name text Core\nset T1 start_day num 0\nset T1 duration_days num 5\n",
        "create MC Material\nset MC name text concrete\nset MC density num 2400\nset MC E num 30000000000\nset MC G num 12500000000\nset MC fy num 400000000\nset MC fc num 30000000\n",
        "create WT WallType\n",
        r#"{"op":"set","id":"WT","key":"layer_thickness","value":[0.2]}"#, "\n",
        r#"{"op":"set","id":"WT","key":"layer_material","value":[{"ref":"MC"}]}"#, "\n",
        r#"{"op":"set","id":"WT","key":"layer_role","value":["core"]}"#, "\n",
        "create W1 Wall\nset W1 level ref L0\nset W1 type ref WT\nset W1 x1 num 0\nset W1 y1 num 0\nset W1 x2 num 6\nset W1 y2 num 0\nset W1 height num 3\nset W1 phase_created ref P_EXIST\nset W1 wbs_task ref T1\n",
        "create W2 Wall\nset W2 level ref L0\nset W2 type ref WT\nset W2 x1 num 6\nset W2 y1 num 0\nset W2 x2 num 6\nset W2 y2 num 6\nset W2 height num 3\nset W2 phase_created ref P_EXIST\nset W2 phase_demolished ref P_NEW\n",
        "create W3 Wall\nset W3 level ref L0\nset W3 type ref WT\nset W3 x1 num 6\nset W3 y1 num 6\nset W3 x2 num 0\nset W3 y2 num 6\nset W3 height num 3\nset W3 design_option ref OPT_A\n",
        "create W4 Wall\nset W4 level ref L0\nset W4 type ref WT\nset W4 x1 num 0\nset W4 y1 num 6\nset W4 x2 num 0\nset W4 y2 num 0\nset W4 height num 3\nset W4 design_option ref OPT_B\n",
        "create D1 Opening\nset D1 host ref W1\nset D1 kind text door\nset D1 offset num 1\nset D1 sill num 0\nset D1 width num 0.8\nset D1 height num 2.1\n",
        "create C1 Column\nset C1 x num 0\nset C1 y num 0\nset C1 base ref L0\nset C1 top ref L1\nset C1 section_b num 0.3\nset C1 section_h num 0.3\nset C1 material ref MC\n",
        "create C2 Column\nset C2 x num 6\nset C2 y num 0\nset C2 base ref L0\nset C2 top ref L1\nset C2 section_b num 0.3\nset C2 section_h num 0.3\nset C2 material ref MC\n",
        "create C3 Column\nset C3 x num 6\nset C3 y num 6\nset C3 base ref L0\nset C3 top ref L1\nset C3 section_b num 0.3\nset C3 section_h num 0.3\nset C3 material ref MC\n",
        "create C4 Column\nset C4 x num 0\nset C4 y num 6\nset C4 base ref L0\nset C4 top ref L1\nset C4 section_b num 0.3\nset C4 section_h num 0.3\nset C4 material ref MC\n",
        "create S1 Slab\nset S1 level ref L1\nset S1 thickness num 0.2\nset S1 material ref MC\n",
        r#"{"op":"set","id":"S1","key":"boundary","value":[0,0,6,0,6,6,0,6]}"#, "\n",
        "create AL1 AreaLoad\nset AL1 host ref S1\nset AL1 pressure num 5000\nset AL1 case text live\n",
        "create CH1 Chimney\nset CH1 level ref L0\nset CH1 x num 3\nset CH1 y num 3\nset CH1 width num 0.6\nset CH1 depth num 0.6\nset CH1 height num 5\nset CH1 material ref MC\n",
        "create W_BAD Wall\nset W_BAD level ref GONE\nset W_BAD type ref WT\nset W_BAD x1 num 0\nset W_BAD y1 num 9\nset W_BAD x2 num 3\nset W_BAD y2 num 9\nset W_BAD height num 3\n",
    );
    let proj = TempProject::new(oplog);
    let cat_dir = proj.0.join("catalogs").join("demo");
    fs::create_dir_all(&cat_dir).unwrap();
    fs::write(
        cat_dir.join("catalog.json"),
        r##"{"catalog":"demo","version":"1.0.0","manufacturer":"Demo","products":[{"sku":"ITEM1","category":"furniture","name":"Table","props":{"size":[1.2,0.8,0.75],"colour":"#885522","roughness":0.5}}]}"##,
    )
    .unwrap();

    let mut server = Server::new(proj.0.clone());

    // bim://doc/diagnostics
    let diag_res = read_resource(&mut server, "bim://doc/diagnostics");
    let diag_text = diag_res["result"]["contents"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("diag_res failed: {diag_res}"));
    let diag_json: Value = serde_json::from_str(diag_text).unwrap();
    assert!(diag_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["entity"] == "W_BAD" && d["code"] == "geom.dangling_ref"));

    // propose_transaction diagnostics delta
    let prop = call_tool(
        &mut server,
        "propose_transaction",
        json!({
            "ops": [{
                "op": "create", "id": "W_BAD2", "kind": "Wall",
                "props": { "level": { "ref": "MISSING" }, "type": { "ref": "WT" }, "x1": 0, "y1": 12, "x2": 2, "y2": 12, "height": 3 }
            }]
        }),
    );
    assert_eq!(prop["structuredContent"]["valid"], true, "prop failed: {prop}");
    let d_sc = &prop["structuredContent"]["diagnostics"];
    assert_eq!(d_sc["after"].as_u64().unwrap(), d_sc["before"].as_u64().unwrap() + 1, "d_sc={d_sc}");
    assert!(d_sc["new"].as_array().unwrap().iter().any(|d| d["entity"] == "W_BAD2"), "d_sc={d_sc}");

    // solve_trade across all 6 built-in engines
    for trade in ["arch", "struct", "mep", "energy", "carbon", "cost_schedule"] {
        let res = call_tool(&mut server, "solve_trade", json!({ "trade": trade }));
        assert!(res["isError"].is_null(), "{trade}: {res}");
        assert!(res["structuredContent"].is_object());
    }
    assert_eq!(call_tool(&mut server, "solve_trade", json!({ "trade": "nope" }))["isError"], true);

    // structural_utilization includes slabs and punching_shear
    let su = call_tool(&mut server, "structural_utilization", json!({}));
    assert!(!su["structuredContent"]["slabs"].as_array().unwrap().is_empty());
    assert!(!su["structuredContent"]["punching_shear"].as_array().unwrap().is_empty());

    // validate
    let val = call_tool(&mut server, "validate", json!({ "standard": "ibc" }));
    assert!(val["structuredContent"]["violations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["rule"] == "IBC-1010.1.1" && v["entity"] == "D1"));
    assert_eq!(call_tool(&mut server, "validate", json!({ "standard": "missing" }))["isError"], true);

    // export_model incl. gbxml
    for (fmt, key, needle) in [
        ("ifc", "ifc", "IFC4X3_ADD2"),
        ("ifcjson", "ifcjson", "ifcJSON"),
        ("gltf", "gltf", "\"version\""),
        ("glb", "data_base64", ""),
        ("gbxml", "gbxml", "<gbXML"),
    ] {
        let res = call_tool(&mut server, "export_model", json!({ "format": fmt }));
        assert!(res["isError"].is_null(), "{fmt}: {res}");
        let val = res["structuredContent"][key].as_str().unwrap();
        assert!(!val.is_empty() && val.contains(needle), "{fmt}: {val}");
    }

    // catalog_list & catalog_use
    let cats = call_tool(&mut server, "catalog_list", json!({}));
    assert!(cats["isError"].is_null(), "catalog_list failed: {cats}");
    assert_eq!(cats["structuredContent"]["catalogs"].as_array().unwrap().len(), 1);
    let used = call_tool(&mut server, "catalog_use", json!({ "ref": "demo:ITEM1" }));
    assert_eq!(used["structuredContent"]["id"], "demo:ITEM1");
    assert_eq!(used["structuredContent"]["material"], "demo:ITEM1:mat");
    assert_eq!(call_tool(&mut server, "catalog_use", json!({ "ref": "demo:NOPE" }))["isError"], true);

    // sketch
    let sk = call_tool(
        &mut server,
        "sketch",
        json!({ "commands": [{ "op": "rect", "shape": "SK1", "corner": [10, 0, 0], "u": [2, 0, 0], "v": [0, 2, 0] }] }),
    );
    assert!(sk["isError"].is_null(), "{sk}");
    assert!(sk["structuredContent"]["shapes"].as_array().unwrap().contains(&json!("SK1")));
    assert_eq!(call_tool(&mut server, "sketch", json!({ "commands": [{ "op": "bad", "shape": "SK1" }] }))["isError"], true);

    // bcf_issue create -> list -> update
    let created = call_tool(&mut server, "bcf_issue", json!({ "action": "create", "title": "Crack", "entities": ["W1"] }));
    let issue_id = created["structuredContent"]["id"].as_str().unwrap().to_string();
    let listed = call_tool(&mut server, "bcf_issue", json!({ "action": "list" }));
    assert!(listed["structuredContent"]["issues"].as_array().unwrap().iter().any(|i| i["id"] == issue_id));
    let updated = call_tool(&mut server, "bcf_issue", json!({ "action": "update", "id": issue_id, "status": "Closed" }));
    assert_eq!(updated["structuredContent"]["status"], "Closed");
    assert_eq!(call_tool(&mut server, "bcf_issue", json!({ "action": "update", "id": "NOPE" }))["isError"], true);

    // spatial_query: within, nearest, raycast, clearance
    assert!(call_tool(&mut server, "spatial_query", json!({ "kind": "within", "min": [2.5, 2.5, 0], "max": [3.5, 3.5, 5] }))["structuredContent"]["hits"]
        .as_array()
        .unwrap()
        .iter()
        .any(|h| h["entity"] == "CH1"));
    assert_eq!(
        call_tool(&mut server, "spatial_query", json!({ "kind": "nearest", "point": [3, 3, 2], "k": 1 }))["structuredContent"]["hits"][0]["entity"],
        "CH1"
    );
    assert!(!call_tool(&mut server, "spatial_query", json!({ "kind": "raycast", "origin": [3, -2, 2], "direction": [0, 1, 0] }))["structuredContent"]["hits"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!call_tool(&mut server, "spatial_query", json!({ "kind": "clearance", "entity": "C1", "radius": 1.0 }))["structuredContent"]["hits"]
        .as_array()
        .unwrap()
        .is_empty());

    // render_view detail:, phase, option, datetime+sun rejection
    let det = call_tool(&mut server, "render_view", json!({ "view": "detail:plan:L0@1.2@0,-0.5,4,1;scale=20", "format": "svg" }));
    assert!(det["structuredContent"]["svg"].as_str().unwrap().contains("id=\"detail-crop\""));
    let p_ex = call_tool(&mut server, "render_view", json!({ "view": "plan:L0@1.2", "format": "svg", "phase": "P_EXIST" }));
    let p_nw = call_tool(&mut server, "render_view", json!({ "view": "plan:L0@1.2", "format": "svg", "phase": "P_NEW" }));
    assert_ne!(p_ex["structuredContent"]["svg"], p_nw["structuredContent"]["svg"]);
    let o_a = call_tool(&mut server, "render_view", json!({ "view": "plan:L0@1.2", "format": "svg", "option": "OPT_A" }));
    let o_b = call_tool(&mut server, "render_view", json!({ "view": "plan:L0@1.2", "format": "svg", "option": "OPT_B" }));
    assert_ne!(o_a["structuredContent"]["svg"], o_b["structuredContent"]["svg"]);
    assert_eq!(
        call_tool(&mut server, "render_view", json!({ "view": "iso", "format": "png", "sun": "35,45", "datetime": "2026-06-21T12:00:00Z" }))["isError"],
        true
    );

    // compose_sheet multi-sheet
    let multi = call_tool(
        &mut server,
        "compose_sheet",
        json!({
            "format": "svg",
            "spec": {
                "sheets": [
                    { "size": "A3", "viewports": [{ "view": "plan:L0@1.2", "scale": 100, "x": 15, "y": 120, "w": 180, "h": 140 }], "title": { "number": "A-01" } },
                    { "size": "A3", "viewports": [{ "view": "elevation:s", "scale": "auto", "x": 15, "y": 120, "w": 180, "h": 140 }], "title": { "number": "A-02", "scale": "AUTO" } }
                ]
            }
        }),
    );
    assert!(multi["structuredContent"]["svg"].as_str().unwrap().contains("data-sheet-count=\"2\""));
}
