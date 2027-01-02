//! End-to-end AgentX workflow test (`init` -> `schema` -> `apply --dry-run` -> `apply` ->
//! `inspect` -> `list --kind --props` -> `query --atom` -> `branch -c` -> `sheet --dry-run` ->
//! `render --preset sw`) plus Python SDK parity check against `bim schema --json`.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("bim-agentx-e2e-{tag}-{}-{n}", std::process::id()));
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
fn full_agentx_workflow_end_to_end() {
    let tmp = TempDir::new("full");
    let proj = tmp.0.join("studio");
    let ds = proj.to_str().unwrap();

    // 1. init --json
    let (c, out, err) = run_cli(&["init", ds, "--json"]);
    assert_eq!(c, 0, "{err}");
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["ok"], true);

    // 2. schema --json
    let (c, out, err) = run_cli(&["schema", "--kind", "WallType", "--json"]);
    assert_eq!(c, 0, "{err}");
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["name"], "WallType");

    // 3. apply --dry-run --json (zero mutation)
    let ops = tmp.0.join("ops.json");
    fs::write(
        &ops,
        r##"{"schema":4,"ops":[
            {"op":"create","id":"L0","kind":"Level","props":{"elevation":0}},
            {"op":"create","id":"M_BRICK","kind":"Material","props":{"name":"Brick","texture":"brick","base_color":"#9b4d3a"}},
            {"op":"create","id":"M_INSUL","kind":"Material","props":{"name":"Wool","base_color":"#e5d8a8"}},
            {"op":"create","id":"M_BLOCK","kind":"Material","props":{"name":"Block","base_color":"#c9c9c4"}},
            {"op":"create","id":"WT_EXT","kind":"WallType","props":{"layer_thickness":[0.1,0.1,0.1],"layer_material":[{"ref":"M_BLOCK"},{"ref":"M_INSUL"},{"ref":"M_BRICK"}],"layer_role":["core","insulation","cladding"]}},
            {"op":"create","id":"W1","kind":"Wall","props":{"x1":0,"y1":0,"x2":6,"y2":0,"height":3,"level":{"ref":"L0"},"type":{"ref":"WT_EXT"}}},
            {"op":"create","id":"W2","kind":"Wall","props":{"x1":6,"y1":0,"x2":6,"y2":4,"height":3,"level":{"ref":"L0"},"type":{"ref":"WT_EXT"}}},
            {"op":"create","id":"W3","kind":"Wall","props":{"x1":6,"y1":4,"x2":0,"y2":4,"height":3,"level":{"ref":"L0"},"type":{"ref":"WT_EXT"}}},
            {"op":"create","id":"W4","kind":"Wall","props":{"x1":0,"y1":4,"x2":0,"y2":0,"height":3,"level":{"ref":"L0"},"type":{"ref":"WT_EXT"}}},
            {"op":"create","id":"SLAB0","kind":"Slab","props":{"level":{"ref":"L0"},"boundary":[0,0,6,0,6,4,0,4],"thickness":0.2}},
            {"op":"create","id":"SITE","kind":"Site","props":{"ground_elevation":-0.25,"earth_depth":1,"terrain_vertices":[-80,-80,-0.25,80,-80,-0.25,80,80,-0.25,-80,80,-0.25],"terrain_triangles":[0,1,2,0,2,3]}}
        ]}"##,
    )
    .unwrap();
    let (c, out, err) = run_cli(&["apply", ds, ops.to_str().unwrap(), "--dry-run", "--json"]);
    assert_eq!(c, 0, "{err} {out}");
    let dry: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(dry["valid"], true);
    assert_eq!(dry["warnings"].as_array().unwrap().len(), 0, "{dry}");

    // 4. apply --json
    let (c, out, err) = run_cli(&["apply", ds, ops.to_str().unwrap(), "--json"]);
    assert_eq!(c, 0, "{err}");
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["ok"], true);

    // 5. inspect --json (excludes Site from building_bounds)
    let (c, out, err) = run_cli(&["inspect", ds, "--json"]);
    assert_eq!(c, 0, "{err}");
    let insp: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(insp["diagnostics_count"], 0);
    assert_eq!(insp["hard_clash_count"], 0);
    assert_eq!(insp["room_count"], 1);
    assert!(insp["building_bounds"]["max"][0].as_f64().unwrap() < 10.0);

    // 6. list --kind Wall --props --json
    let (c, out, err) = run_cli(&["list", ds, "--kind", "Wall", "--props", "--json"]);
    assert_eq!(c, 0, "{err}");
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["entities"].as_array().unwrap().len(), 4);

    // 7. query --atom --json
    let (c, out, err) = run_cli(&["query", ds, "--atom", r#"entity(E, "Wall")"#, "--json"]);
    assert_eq!(c, 0, "{err}");
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["rows"].as_array().unwrap().len(), 4);

    // 8. branch -c --json
    let (c, out, err) = run_cli(&["branch", ds, "option-a", "-c", "--json"]);
    assert_eq!(c, 0, "{err}");
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["active"], true);

    // 9. sheet --dry-run --json (valid and invalid overlap)
    let sheet_ok = tmp.0.join("a101.json");
    fs::write(
        &sheet_ok,
        r#"{"size":"A3","viewports":[{"view":"plan:L0@1.2","scale":"auto","x":20,"y":120,"w":180,"h":140}],"title":{"project":"Studio","number":"A101"}}"#,
    )
    .unwrap();
    let (c, out, err) = run_cli(&["sheet", ds, sheet_ok.to_str().unwrap(), "--dry-run", "--json"]);
    assert_eq!(c, 0, "{err} {out}");
    let sj: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(sj["valid"], true);
    assert!(sj["paper_size"]["width_mm"].as_f64().unwrap() > 400.0);
    assert!(sj["title_block_rect"].is_array());
    assert_eq!(sj["viewports"].as_array().unwrap().len(), 1);

    let sheet_bad = tmp.0.join("bad.json");
    fs::write(
        &sheet_bad,
        r#"{"size":"A3","viewports":[
            {"view":"plan:L0@1.2","scale":"auto","x":20,"y":120,"w":200,"h":140},
            {"view":"elevation:s","scale":"auto","x":100,"y":120,"w":200,"h":140}
        ],"title":{"project":"Studio","number":"A102"}}"#,
    )
    .unwrap();
    let (c, out, _err) = run_cli(&["sheet", ds, sheet_bad.to_str().unwrap(), "--dry-run", "--json"]);
    assert_eq!(c, 2);
    let sbj: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(sbj["valid"], false);
    assert!(!sbj["errors"].as_array().unwrap().is_empty());

    // 10. render --preset sw (no --eye / --target required)
    let png = tmp.0.join("sw.png");
    let (c, _out, err) = run_cli(&[
        "render",
        ds,
        "--preset",
        "sw",
        "--size",
        "320x240",
        "--quality",
        "interactive",
        "--out",
        png.to_str().unwrap(),
    ]);
    assert_eq!(c, 0, "{err}");
    let bytes = fs::read(&png).unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
}

#[test]
fn python_sdk_builders_and_schema_parity() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let py_dir = manifest_dir.join("../bim-sdk/python");

    let (c, schema_out, err) = run_cli(&["schema", "--json"]);
    assert_eq!(c, 0, "{err}");
    let schema_json: Value = serde_json::from_str(&schema_out).unwrap();
    let tmp = TempDir::new("py-parity");
    let proj = tmp.0.join("proj");
    let ds = proj.to_str().unwrap();
    assert_eq!(run_cli(&["init", ds]).0, 0);

    let script = r#"
import json, math, sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from bim_sdk import ProjectBuilder, rect_boundary

schema = json.loads(sys.argv[2])
cli_core = {k["name"] if isinstance(k, dict) else k for k in schema["core_kinds"]}

pb = ProjectBuilder()
l0 = pb.level("L0", 0.0)
m_blk = pb.material("M_BLK", "block")
m_ins = pb.material("M_INS", "wool")
m_brk = pb.material("M_BRK", "brick")
wt = pb.wall_type_exterior("WT_EXT", (0.1, m_blk), (0.1, m_brk), insulation=(0.1, m_ins))
r0 = pb.roof("R0", l0)
# Deliberately give top edge first; roof_plane_from_eave rotates lowest edge to index 0.
rp = pb.roof_plane_from_eave("RP1", r0, [(0, 4), (6, 4), (6, 0), (0, 0)], 3.0, 0.5, math.pi / 2, 0.2)

raw_payload = pb.to_ops_json()
payload = json.loads(raw_payload) if isinstance(raw_payload, str) else raw_payload
out_path = Path(sys.argv[3])
out_path.write_text(json.dumps(payload))

# Verify WallType roles are ordered interior -> exterior (cladding last)
wt_op = next(o for o in payload["ops"] if o["id"] == "WT_EXT")
assert wt_op["props"]["layer_role"] == ["core", "insulation", "cladding"], wt_op
# Verify every emitted kind exists in CLI schema
for o in payload["ops"]:
    assert o["kind"] in cli_core, f"missing kind {o['kind']}"
print("PARITY_OK")
"#;

    let ops_file = tmp.0.join("py_ops.json");
    let status = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(&py_dir)
        .arg(schema_json.to_string())
        .arg(&ops_file)
        .output()
        .expect("python3 must be available");
    assert!(
        status.status.success(),
        "python parity failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&status.stdout),
        String::from_utf8_lossy(&status.stderr)
    );

    // Dry-run the Python-emitted ops via CLI: must be valid with zero authoring warnings!
    let (c, out, err) = run_cli(&["apply", ds, ops_file.to_str().unwrap(), "--dry-run", "--json"]);
    assert_eq!(c, 0, "{err} {out}");
    let dry: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(dry["valid"], true);
    assert_eq!(dry["warnings"].as_array().unwrap().len(), 0, "unexpected warnings from pit-of-success builders: {dry}");
}
