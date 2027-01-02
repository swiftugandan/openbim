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
        let dir = std::env::temp_dir().join(format!("bim-mcp-ergo-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("doc.oplog"), oplog).unwrap();
        Self(dir)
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

fn send(server: &mut Server, msg: Value) -> Value {
    let line = serde_json::to_string(&msg).unwrap();
    server.handle_line(&line).expect("expected response")
}

fn call_tool(server: &mut Server, name: &str, args: Value) -> Value {
    let resp = send(
        server,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        }),
    );
    assert!(resp.get("error").is_none(), "unexpected JSON-RPC error: {resp}");
    resp["result"].clone()
}

#[test]
fn initialize_instructions_and_schema_resource_expose_full_contract() {
    let proj = TempProject::new("create L0 Level\nset L0 elevation num 0\n");
    proj.add_extension_package();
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
    let instructions = init["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("bim://doc/schema"), "instructions={instructions}");

    let list_res = send(&mut server, json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/list" }));
    let uris: Vec<&str> = list_res["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    assert!(uris.contains(&"bim://doc/schema"), "uris={uris:?}");

    let schema_res = send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/read", "params": { "uri": "bim://doc/schema" } }),
    );
    let text = schema_res["result"]["contents"][0]["text"].as_str().unwrap();
    let schema: Value = serde_json::from_str(text).unwrap();
    assert_eq!(schema["schema_version"], 4);
    assert_eq!(schema["core_kinds"].as_array().unwrap().len(), 55);
    assert_eq!(schema["datalog_relations"].as_array().unwrap().len(), 21);
    assert!(schema["extension_kinds"]
        .as_array()
        .unwrap()
        .iter()
        .any(|k| k["name"] == "sensor:Node"));
    for key in [
        "wall_type_layers",
        "roof_plane_elevation",
        "beam_z_offset",
        "assembly_instance_level",
        "shape_faces",
        "datalog_query",
    ] {
        assert!(schema["conventions"][key].is_string(), "missing convention `{key}`");
    }
}

#[test]
fn unexpected_tool_arg_and_undeclared_prop_return_actionable_hints() {
    let proj = TempProject::new("create L0 Level\nset L0 elevation num 0\n");
    let mut server = Server::new(proj.0.clone());

    let bad_query = call_tool(&mut server, "query", json!({ "datalog": "?- entity(E, \"Wall\")." }));
    assert_eq!(bad_query["isError"], true);
    let err_text = bad_query["content"][0]["text"].as_str().unwrap();
    assert!(
        err_text.contains("(expected one of: program, query)"),
        "err_text={err_text}"
    );

    let bad_extra = call_tool(&mut server, "structural_utilization", json!({ "foo": 1 }));
    assert_eq!(bad_extra["isError"], true);
    assert!(
        bad_extra["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("this tool takes no arguments")
    );

    let bad_prop = call_tool(
        &mut server,
        "propose_transaction",
        json!({
            "ops": [
                { "op": "create", "id": "W1", "kind": "Wall", "props": { "bogus_prop": 1 } }
            ]
        }),
    );
    assert_eq!(bad_prop["structuredContent"]["valid"], false);
    let reason = bad_prop["structuredContent"]["reasons"][0].as_str().unwrap();
    assert!(reason.contains("valid props for `Wall`"), "reason={reason}");
    assert!(reason.contains("height"), "reason={reason}");
    assert!(reason.contains("bim://doc/schema"), "reason={reason}");

    let bad_kind = call_tool(
        &mut server,
        "propose_transaction",
        json!({ "ops": [{ "op": "create", "id": "X1", "kind": "NoSuchKind", "props": {} }] }),
    );
    assert_eq!(bad_kind["structuredContent"]["valid"], false);
    assert!(bad_kind["structuredContent"]["reasons"][0]
        .as_str()
        .unwrap()
        .contains("bim://doc/schema"));
}

#[test]
fn propose_transaction_emits_wall_type_roof_plane_and_clash_warnings() {
    let oplog = concat!(
        "create L0 Level\nset L0 elevation num 0\n",
        "create L1 Level\nset L1 elevation num 3\n",
        "create M_BRICK Material\nset M_BRICK name text brick\n",
        "create M_INSUL Material\nset M_INSUL name text mineral_wool\n",
        "create M_BLOCK Material\nset M_BLOCK name text blockwork\n",
        "create M_CONC Material\nset M_CONC name text concrete\nset M_CONC density num 2400\nset M_CONC E num 30000000000\nset M_CONC G num 12500000000\nset M_CONC fy num 400000000\nset M_CONC fc num 30000000\n",
        "create ROOF_0 Roof\nset ROOF_0 level ref L0\n",
    );
    let proj = TempProject::new(oplog);
    let mut server = Server::new(proj.0.clone());

    // 1. Reversed WallType layer order triggers hint.wall_type.cladding_first
    let wt_bad = call_tool(
        &mut server,
        "propose_transaction",
        json!({
            "ops": [{
                "op": "create", "id": "WT_BAD", "kind": "WallType",
                "props": {
                    "layer_thickness": [0.1, 0.1, 0.1],
                    "layer_material": [{ "ref": "M_BRICK" }, { "ref": "M_INSUL" }, { "ref": "M_BLOCK" }],
                    "layer_role": ["cladding", "insulation", "core"],
                }
            }]
        }),
    );
    assert_eq!(wt_bad["structuredContent"]["valid"], true);
    let w_codes: Vec<&str> = wt_bad["structuredContent"]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["code"].as_str().unwrap())
        .collect();
    assert!(w_codes.contains(&"hint.wall_type.cladding_first"), "warnings={:?}", wt_bad["structuredContent"]["warnings"]);

    let wt_ok = call_tool(
        &mut server,
        "propose_transaction",
        json!({
            "ops": [{
                "op": "create", "id": "WT_OK", "kind": "WallType",
                "props": {
                    "layer_thickness": [0.1, 0.1, 0.1],
                    "layer_material": [{ "ref": "M_BLOCK" }, { "ref": "M_INSUL" }, { "ref": "M_BRICK" }],
                    "layer_role": ["core", "insulation", "cladding"],
                }
            }]
        }),
    );
    assert!(wt_ok["structuredContent"]["warnings"].as_array().unwrap().is_empty());

    // 2. North RoofPlane anchored at ridge edge triggers hint.roof_plane.eave_not_lowest_edge -> edge 2
    let rp_bad = call_tool(
        &mut server,
        "propose_transaction",
        json!({
            "ops": [{
                "op": "create", "id": "RP_NORTH", "kind": "RoofPlane",
                "props": {
                    "roof": { "ref": "ROOF_0" },
                    "boundary": [-0.35, 2.25, 6.35, 2.25, 6.35, 4.85, -0.35, 4.85],
                    "slope": 0.5,
                    "angle": -std::f64::consts::FRAC_PI_2,
                    "thickness": 0.16,
                    "eave_elevation": 2.8,
                }
            }]
        }),
    );
    let rp_warnings = rp_bad["structuredContent"]["warnings"].as_array().unwrap();
    let eave_warn = rp_warnings
        .iter()
        .find(|w| w["code"] == "hint.roof_plane.eave_not_lowest_edge")
        .unwrap_or_else(|| panic!("expected eave warning, got {rp_warnings:?}"));
    assert!(eave_warn["message"].as_str().unwrap().contains("anchor_edge: 2"), "eave_warn={eave_warn}");

    // Fixed by starting boundary on north eave (y=4.85) or setting anchor_edge: 2
    for props in [
        json!({
            "roof": { "ref": "ROOF_0" },
            "boundary": [-0.35, 4.85, 6.35, 4.85, 6.35, 2.25, -0.35, 2.25],
            "slope": 0.5,
            "angle": -std::f64::consts::FRAC_PI_2,
            "thickness": 0.16,
            "eave_elevation": 2.8,
        }),
        json!({
            "roof": { "ref": "ROOF_0" },
            "boundary": [-0.35, 2.25, 6.35, 2.25, 6.35, 4.85, -0.35, 4.85],
            "slope": 0.5,
            "angle": -std::f64::consts::FRAC_PI_2,
            "thickness": 0.16,
            "eave_elevation": 2.8,
            "anchor_edge": 2,
        }),
    ] {
        let rp_ok = call_tool(
            &mut server,
            "propose_transaction",
            json!({ "ops": [{ "op": "create", "id": "RP_OK", "kind": "RoofPlane", "props": props }] }),
        );
        assert!(
            rp_ok["structuredContent"]["warnings"].as_array().unwrap().is_empty(),
            "unexpected warnings: {}",
            rp_ok["structuredContent"]["warnings"]
        );
    }

    // 3. Introducing colliding columns emits hint.clash.new_hard
    let clash_tx = call_tool(
        &mut server,
        "propose_transaction",
        json!({
            "ops": [
                { "op": "create", "id": "C1", "kind": "Column", "props": { "x": 0, "y": 0, "base": { "ref": "L0" }, "top": { "ref": "L1" }, "section_b": 0.5, "section_h": 0.5, "material": { "ref": "M_CONC" } } },
                { "op": "create", "id": "C2", "kind": "Column", "props": { "x": 0.2, "y": 0, "base": { "ref": "L0" }, "top": { "ref": "L1" }, "section_b": 0.5, "section_h": 0.5, "material": { "ref": "M_CONC" } } }
            ]
        }),
    );
    let clash_warnings = clash_tx["structuredContent"]["warnings"].as_array().unwrap();
    assert!(
        clash_warnings.iter().any(|w| w["code"] == "hint.clash.new_hard"),
        "expected clash warning, got {clash_warnings:?}"
    );
}

#[test]
fn cli_and_mcp_schema_match_and_multi_error_avoids_cascading_misses() {
    let proj = TempProject::new("create L0 Level\nset L0 elevation num 0\n");
    proj.add_extension_package();
    let mut server = Server::new(proj.0.clone());

    // 1. CLI `bim schema <dir> --json` matches MCP `bim://doc/schema` identically.
    let (mut cli_out, mut cli_err) = (Vec::new(), Vec::new());
    let code = bim_cli::run(
        &[
            "schema".into(),
            proj.0.as_os_str().to_os_string(),
            "--json".into(),
        ],
        &mut cli_out,
        &mut cli_err,
    );
    assert_eq!(code, 0, "stderr={}", String::from_utf8_lossy(&cli_err));
    let cli_schema: Value = serde_json::from_slice(&cli_out).unwrap();
    let mcp_res = send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/read", "params": { "uri": "bim://doc/schema" } }),
    );
    let mcp_schema: Value =
        serde_json::from_str(mcp_res["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(cli_schema, mcp_schema);

    // 2. Progressive disclosure: `bim://doc/schema/DetailMarker` and `bim schema --kind DetailMarker --json`.
    let tmpl_res = send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/templates/list" }),
    );
    assert!(tmpl_res["result"]["resourceTemplates"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["uriTemplate"] == "bim://doc/schema/{kind}"));
    let dm_res = send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/read", "params": { "uri": "bim://doc/schema/DetailMarker" } }),
    );
    let dm_json: Value =
        serde_json::from_str(dm_res["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(dm_json["name"], "DetailMarker");
    assert!(dm_json["props"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["name"] == "sheet_ref"));

    // 3. Multi-error validation catches both DetailMarker typo (with Levenshtein hint) and missing Foundation thickness,
    //    without cascading "entity not found" for a valid create whose inline prop failed.
    let multi = call_tool(
        &mut server,
        "propose_transaction",
        json!({
            "ops": [
                { "op": "create", "id": "DET_1", "kind": "DetailMarker", "props": { "label": "1", "sheet": "A101", "view": "plan:L0@1.2", "x": 0, "y": 0, "w": 2, "h": 2 } },
                { "op": "create", "id": "BAD_ENT", "kind": "NoSuchKind", "props": { "foo": 1 } },
                { "op": "create", "id": "W1", "kind": "Wall", "props": { "level": { "ref": "L0" }, "hieght": 3.0 } }
            ]
        }),
    );
    assert_eq!(multi["structuredContent"]["valid"], false);
    let reasons: Vec<&str> = multi["structuredContent"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect();
    assert!(reasons.len() >= 3, "expected all 3 errors in one pass, got {reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("did you mean `sheet_ref`?")), "reasons={reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("did you mean `height`?")), "reasons={reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("NoSuchKind")), "reasons={reasons:?}");
    assert!(!reasons.iter().any(|r| r.contains("entity `BAD_ENT` not found")), "cascading error leaked: {reasons:?}");
    assert!(!reasons.iter().any(|r| r.contains("entity `W1` not found")), "cascading error leaked: {reasons:?}");
}

#[test]
fn cli_dry_run_and_mcp_propose_emit_identical_warnings_without_mutating() {
    let oplog = concat!(
        "create L0 Level\nset L0 elevation num 0\n",
        "create M_BRICK Material\nset M_BRICK name text brick\n",
        "create M_BLOCK Material\nset M_BLOCK name text blockwork\n",
        "create ROOF_0 Roof\nset ROOF_0 level ref L0\n",
    );
    let proj = TempProject::new(oplog);
    let before_oplog = fs::read_to_string(proj.0.join("doc.oplog")).unwrap();
    let ops_body = json!([
        {
            "op": "create", "id": "WT_OK", "kind": "WallType",
            "props": {
                "layer_thickness": [0.2],
                "layer_material": [{ "ref": "M_BLOCK" }],
                "layer_role": ["core"]
            }
        },
        {
            "op": "create", "id": "W_HOST", "kind": "Wall",
            "props": {
                "x1": 0, "y1": 0, "x2": 6, "y2": 0, "height": 3,
                "level": { "ref": "L0" }, "type": { "ref": "WT_OK" }
            }
        },
        {
            "op": "create", "id": "WT_BAD", "kind": "WallType",
            "props": {
                "layer_thickness": [0.1, 0.1],
                "layer_material": [{ "ref": "M_BRICK" }, { "ref": "M_BLOCK" }],
                "layer_role": ["cladding", "core"]
            }
        },
        {
            "op": "create", "id": "RP_BAD", "kind": "RoofPlane",
            "props": {
                "roof": { "ref": "ROOF_0" },
                "boundary": [0, 4, 6, 4, 6, 0, 0, 0],
                "eave_elevation": 3.0,
                "slope": 0.5,
                "angle": std::f64::consts::FRAC_PI_2,
                "thickness": 0.2
            }
        },
        {
            "op": "create", "id": "D_NARROW", "kind": "Opening",
            "props": {
                "host": { "ref": "W_HOST" },
                "kind": "door",
                "offset": 1.0,
                "width": 0.72,
                "sill": 0.0,
                "height": 2.1
            }
        }
    ]);

    let mut server = Server::new(proj.0.clone());
    let mcp_res = call_tool(&mut server, "propose_transaction", json!({ "ops": ops_body }));
    assert_eq!(mcp_res["structuredContent"]["valid"], true, "{mcp_res}");
    let mcp_warnings: Vec<(String, String)> = mcp_res["structuredContent"]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["entity"].as_str().unwrap().to_string(), w["code"].as_str().unwrap().to_string()))
        .collect();

    let ops_path = proj.0.join("preflight.json");
    fs::write(
        &ops_path,
        serde_json::to_string(&json!({ "schema": 4, "ops": ops_body })).unwrap(),
    )
    .unwrap();
    let (mut cli_out, mut cli_err) = (Vec::new(), Vec::new());
    let code = bim_cli::run(
        &[
            "apply".into(),
            proj.0.as_os_str().to_os_string(),
            ops_path.as_os_str().to_os_string(),
            "--dry-run".into(),
            "--with-trades".into(),
            "--json".into(),
        ],
        &mut cli_out,
        &mut cli_err,
    );
    assert_eq!(code, 0, "stderr={} out={}", String::from_utf8_lossy(&cli_err), String::from_utf8_lossy(&cli_out));
    let cli_json: Value = serde_json::from_slice(&cli_out).unwrap();
    assert_eq!(cli_json["valid"], true);
    assert_eq!(cli_json["dry_run"], true);
    assert!(cli_json.get("trades").is_some());
    assert!(cli_json.get("violations").is_some());
    let cli_warnings: Vec<(String, String)> = cli_json["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["entity"].as_str().unwrap().to_string(), w["code"].as_str().unwrap().to_string()))
        .collect();

    assert_eq!(cli_warnings, mcp_warnings);
    assert!(cli_warnings.contains(&("D_NARROW".into(), "hint.opening.narrow_door".into())));
    assert!(cli_warnings.contains(&("RP_BAD".into(), "hint.roof_plane.eave_not_lowest_edge".into())));
    assert!(cli_warnings.contains(&("WT_BAD".into(), "hint.wall_type.cladding_first".into())));

    // Disk state is completely untouched.
    let after_oplog = fs::read_to_string(proj.0.join("doc.oplog")).unwrap();
    assert_eq!(before_oplog, after_oplog);
}

#[test]
fn clash_matrix_detail_is_opt_in() {
    let oplog = concat!(
        "create L0 Level\nset L0 elevation num 0\n",
        "create L1 Level\nset L1 elevation num 3\n",
        "create C1 Column\nset C1 x num 0\nset C1 y num 0\nset C1 section_b num 0.6\nset C1 section_h num 0.6\nset C1 base ref L0\nset C1 top ref L1\n",
        "create C2 Column\nset C2 x num 0.2\nset C2 y num 0\nset C2 section_b num 0.6\nset C2 section_h num 0.6\nset C2 base ref L0\nset C2 top ref L1\n",
    );
    let proj = TempProject::new(oplog);
    let mut server = Server::new(proj.0.clone());

    let default_res = call_tool(&mut server, "clash_matrix", json!({}));
    let h = &default_res["structuredContent"]["hard"][0];
    assert!(h.get("a").is_some() && h.get("b").is_some() && h.get("volume").is_some());
    assert!(h.get("part_a").is_none() && h.get("centroid").is_none(), "{h}");

    let detail_res = call_tool(&mut server, "clash_matrix", json!({ "detail": true }));
    let hd = &detail_res["structuredContent"]["hard"][0];
    assert!(hd.get("part_a").is_some() && hd.get("part_b").is_some(), "{hd}");
    assert_eq!(hd["centroid"].as_array().unwrap().len(), 3);
    assert_eq!(hd["overlap_bbox"].as_array().unwrap().len(), 2);
}

