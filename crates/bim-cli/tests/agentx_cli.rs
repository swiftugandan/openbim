//! Integration tests for AgentX PR 2: declarative CLI help/manifest, `bim inspect`,
//! `bim list --kind --props`, `bim query --atom` / stdin `-`, `bim branch -c`,
//! and opt-in `--json` envelopes for `init`, `apply`, and `sketch`.

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("bim-agentx-cli-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_cli(args: &[&str]) -> (u8, String, String) {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = bim_cli::run(&args, &mut out, &mut err);
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

#[test]
fn help_and_manifest_cover_every_command() {
    for flag in ["--help", "-h", "help"] {
        let (code, out, err) = run_cli(&[flag]);
        assert_eq!(code, 0, "{flag}: {err}");
        assert!(err.is_empty(), "{flag} wrote stderr: {err}");
        assert!(out.contains("bim"), "{flag}: {out}");
    }

    let (code, out, err) = run_cli(&["help", "--json"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.is_empty(), "{err}");
    let manifest: Value = serde_json::from_str(&out).expect("help --json must parse");
    let cmds = manifest["commands"].as_array().expect("commands array");
    assert_eq!(cmds.len(), bim_cli::cli_spec::COMMANDS.len());

    for spec in bim_cli::cli_spec::COMMANDS {
        let (c1, o1, e1) = run_cli(&[spec.name, "--help"]);
        assert_eq!(c1, 0, "{} --help failed: {e1}", spec.name);
        assert!(e1.is_empty(), "{} --help stderr: {e1}", spec.name);
        assert!(o1.contains(spec.name), "{} --help missing name: {o1}", spec.name);

        let (c2, o2, e2) = run_cli(&["help", spec.name]);
        assert_eq!(c2, 0, "help {} failed: {e2}", spec.name);
        assert!(e2.is_empty(), "help {} stderr: {e2}", spec.name);
        if spec.name != "help" {
            assert_eq!(o1, o2, "help text mismatch for {}", spec.name);
        }
    }
}

#[test]
fn init_apply_sketch_json_and_failure_envelope() {
    let tmp = TempDir::new("json");
    let dir = tmp.0.join("proj");
    let ds = dir.to_str().unwrap();

    let (code, out, err) = run_cli(&["init", ds, "--json"]);
    assert_eq!(code, 0, "{err}");
    let init_j: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(init_j["ok"], true);
    assert_eq!(init_j["hash"].as_str().unwrap().len(), 16);

    let ops = tmp.0.join("ops.json");
    fs::write(
        &ops,
        r#"{"schema":4,"ops":[
            {"op":"create","id":"L0","kind":"Level","props":{"elevation":0}},
            {"op":"create","id":"M1","kind":"Material","props":{"name":"Brick"}},
            {"op":"create","id":"WT1","kind":"WallType","props":{"layer_thickness":[0.2],"layer_material":[{"ref":"M1"}],"layer_role":["core"]}},
            {"op":"create","id":"W1","kind":"Wall","props":{"x1":0,"y1":0,"x2":4,"y2":0,"height":3,"level":{"ref":"L0"},"type":{"ref":"WT1"}}},
            {"op":"create","id":"SITE","kind":"Site","props":{"ground_elevation":0,"earth_depth":1,"terrain_vertices":[-50,-50,0,50,-50,0,50,50,0,-50,50,0],"terrain_triangles":[0,1,2,0,2,3]}}
        ]}"#,
    )
    .unwrap();
    let (code, out, err) = run_cli(&["apply", ds, ops.to_str().unwrap(), "--json"]);
    assert_eq!(code, 0, "{err}");
    let apply_j: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(apply_j["ok"], true);
    assert!(apply_j["ops_applied"].as_u64().unwrap() >= 5, "{apply_j}");
    assert_eq!(apply_j["hash"].as_str().unwrap().len(), 16);

    // Invalid apply emits JSON error envelope and exits 2.
    let bad = tmp.0.join("bad.json");
    fs::write(
        &bad,
        r#"{"schema":4,"ops":[{"op":"create","id":"BAD","kind":"Wall","props":{"bogus":1}}]}"#,
    )
    .unwrap();
    let (code, out, _err) = run_cli(&["apply", ds, bad.to_str().unwrap(), "--json"]);
    assert_eq!(code, 2);
    let err_j: Value = serde_json::from_str(&out).expect("failure envelope must be JSON");
    assert_eq!(err_j["ok"], false);
    assert!(!err_j["errors"].as_array().unwrap().is_empty());

    let sk = tmp.0.join("box.json");
    fs::write(
        &sk,
        r#"{"schema":4,"commands":[
            {"op":"rect","shape":"box","corner":[10,0,0],"u":[2,0,0],"v":[0,2,0]},
            {"op":"pushpull","shape":"box","face":1,"distance":2}
        ]}"#,
    )
    .unwrap();
    let (code, out, err) = run_cli(&["sketch", ds, sk.to_str().unwrap(), "--json"]);
    assert_eq!(code, 0, "{err}");
    let sk_j: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(sk_j["ok"], true);
    assert!(sk_j["shapes"].as_array().unwrap().iter().any(|v| v == "box"));
}

#[test]
fn inspect_list_filter_props_query_atom_stdin_and_branch_checkout() {
    let tmp = TempDir::new("workflow");
    let dir = tmp.0.join("proj");
    let ds = dir.to_str().unwrap();

    assert_eq!(run_cli(&["init", ds]).0, 0);
    let ops = tmp.0.join("ops.json");
    fs::write(
        &ops,
        r#"{"schema":4,"ops":[
            {"op":"create","id":"L0","kind":"Level","props":{"elevation":0}},
            {"op":"create","id":"M1","kind":"Material","props":{"name":"Brick"}},
            {"op":"create","id":"WT1","kind":"WallType","props":{"layer_thickness":[0.2],"layer_material":[{"ref":"M1"}],"layer_role":["core"]}},
            {"op":"create","id":"W1","kind":"Wall","props":{"x1":0,"y1":0,"x2":4,"y2":0,"height":3,"level":{"ref":"L0"},"type":{"ref":"WT1"}}},
            {"op":"create","id":"SITE","kind":"Site","props":{"ground_elevation":0,"earth_depth":1,"terrain_vertices":[-100,-100,0,100,-100,0,100,100,0,-100,100,0],"terrain_triangles":[0,1,2,0,2,3]}}
        ]}"#,
    )
    .unwrap();
    let (c, _o, e) = run_cli(&["apply", ds, ops.to_str().unwrap()]);
    assert_eq!(c, 0, "{e}");

    // inspect excludes Site from building_bounds.
    let (code, out, err) = run_cli(&["inspect", ds, "--json"]);
    assert_eq!(code, 0, "{err}");
    let insp: Value = serde_json::from_str(&out).unwrap();
    for key in [
        "hash",
        "active_branch",
        "entity_count",
        "by_kind",
        "levels",
        "room_count",
        "building_bounds",
        "diagnostics_count",
        "hard_clash_count",
    ] {
        assert!(insp.get(key).is_some(), "missing inspect key {key}: {insp}");
    }
    assert_eq!(insp["entity_count"], 5);
    assert_eq!(insp["by_kind"]["Wall"], 1);
    let b_min = insp["building_bounds"]["min"].as_array().unwrap();
    let b_max = insp["building_bounds"]["max"].as_array().unwrap();
    assert!(b_min[0].as_f64().unwrap() > -10.0, "Site leaked into min bound: {b_min:?}");
    assert!(b_max[0].as_f64().unwrap() < 10.0, "Site leaked into max bound: {b_max:?}");

    // list --kind Wall --props --json.
    let (code, out, err) = run_cli(&["list", ds, "--kind", "Wall", "--props", "--json"]);
    assert_eq!(code, 0, "{err}");
    let list_j: Value = serde_json::from_str(&out).unwrap();
    let ents = list_j["entities"].as_array().unwrap();
    assert_eq!(ents.len(), 1);
    assert_eq!(ents[0]["id"], "W1");
    assert_eq!(ents[0]["kind"], "Wall");
    assert_eq!(ents[0]["props"]["height"], 3.0);

    // Default list --json stays minimal (no props key).
    let (code, out, err) = run_cli(&["list", ds, "--json"]);
    assert_eq!(code, 0, "{err}");
    let raw_list: Value = serde_json::from_str(&out).unwrap();
    assert!(raw_list["entities"][0].get("props").is_none());

    // query --atom without program file.
    let (code, out, err) = run_cli(&["query", ds, "--atom", r#"entity(E, "Wall")"#, "--json"]);
    assert_eq!(code, 0, "{err}");
    let q_j: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(q_j["rows"], serde_json::json!([["W1", "Wall"]]));

    // query reading program from stdin `-`.
    let mut child = Command::new(env!("CARGO_BIN_EXE_bim"))
        .args(["query", ds, "-", "my_wall(E)", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(br#"my_wall(E) :- entity(E, "Wall")."#)
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
    let q_stdin: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(q_stdin["rows"], serde_json::json!([["W1"]]));

    // branch -c switches active branch.
    let (code, out, err) = run_cli(&["branch", ds, "alt", "-c", "--json"]);
    assert_eq!(code, 0, "{err}");
    let br_j: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(br_j["name"], "alt");
    assert_eq!(br_j["active"], true);

    let (code, out, err) = run_cli(&["branch", ds, "--json"]);
    assert_eq!(code, 0, "{err}");
    let list_br: Value = serde_json::from_str(&out).unwrap();
    let active: Vec<&str> = list_br
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["active"] == true)
        .filter_map(|b| b["name"].as_str())
        .collect();
    assert_eq!(active, vec!["alt"]);
}

#[test]
fn clash_detail_is_opt_in_and_preserves_default_keys() {
    let tmp = TempDir::new("clash-detail");
    let dir = tmp.0.join("proj");
    let ds = dir.to_str().unwrap();
    assert_eq!(run_cli(&["init", ds]).0, 0);
    let ops = tmp.0.join("ops.json");
    fs::write(
        &ops,
        r#"{"schema":4,"ops":[
            {"op":"create","id":"L0","kind":"Level","props":{"elevation":0}},
            {"op":"create","id":"L1","kind":"Level","props":{"elevation":3}},
            {"op":"create","id":"C1","kind":"Column","props":{"x":0,"y":0,"section_b":0.6,"section_h":0.6,"base":{"ref":"L0"},"top":{"ref":"L1"}}},
            {"op":"create","id":"C2","kind":"Column","props":{"x":0.2,"y":0,"section_b":0.6,"section_h":0.6,"base":{"ref":"L0"},"top":{"ref":"L1"}}}
        ]}"#,
    )
    .unwrap();
    let (c, _o, e) = run_cli(&["apply", ds, ops.to_str().unwrap()]);
    assert_eq!(c, 0, "{e}");

    let (code, out, _err) = run_cli(&["clash", ds, "--json"]);
    assert_eq!(code, 1);
    let j: Value = serde_json::from_str(&out).unwrap();
    let h = &j["hard"][0];
    assert!(h.get("a").is_some() && h.get("b").is_some() && h.get("volume").is_some());
    assert!(h.get("part_a").is_none() && h.get("centroid").is_none(), "default clash leaked detail: {h}");

    let (code, out_d, _err) = run_cli(&["clash", ds, "--detail", "--json"]);
    assert_eq!(code, 1);
    let jd: Value = serde_json::from_str(&out_d).unwrap();
    let hd = &jd["hard"][0];
    assert!(hd.get("part_a").is_some() && hd.get("part_b").is_some());
    assert!(hd["centroid"].as_array().unwrap().len() == 3);
    assert!(hd["overlap_bbox"].as_array().unwrap().len() == 2);
}
