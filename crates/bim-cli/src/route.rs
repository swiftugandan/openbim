//! `bim route <dir> (--system <id> | --all) [--chase x,y] [--riser x,y] [--dry-run] [--json]`
//!
//! Thin CLI adapter over the pure `bim_mep::route` auto-synthesizing orthogonal router.
//! Commits synthesized `Port`s, `Segment`s, drainage slopes/inverts, and collision-free
//! `waypoints` atomically (unless `--dry-run` is set).

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use bim_doc::{EntityId, Value};
use bim_mep::route::{route_all_with_model, route_document_with_model, RouteOptions};
use bim_model::Model;
use serde_json::Value as Json;

use crate::ops::LineOp;
use crate::project::Project;
use crate::CliError;

const FORM: &str = "route <dir> (--system <id> | --all) [--chase x,y] [--riser x,y] [--dry-run] [--json]";

/// Executes `bim route`.
pub(crate) fn route_command(args: &[OsString], out: &mut dyn Write) -> Result<u8, CliError> {
    let usage = |what: String| CliError::Usage(format!("`bim {FORM}`: {what}"));

    let mut dir: Option<&OsString> = None;
    let mut system: Option<&OsString> = None;
    let mut route_all = false;
    let mut chase_arg: Option<&OsString> = None;
    let mut riser_arg: Option<&OsString> = None;
    let mut dry_run = false;
    let mut as_json = false;

    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--system") => {
                let v = it.next().ok_or_else(|| usage("`--system` needs a value".into()))?;
                if system.replace(v).is_some() {
                    return Err(usage("`--system` given twice".into()));
                }
            }
            Some("--all") => {
                if route_all {
                    return Err(usage("`--all` given twice".into()));
                }
                route_all = true;
            }
            Some("--chase") => {
                let v = it.next().ok_or_else(|| usage("`--chase` needs `x,y`".into()))?;
                if chase_arg.replace(v).is_some() {
                    return Err(usage("`--chase` given twice".into()));
                }
            }
            Some("--riser") => {
                let v = it.next().ok_or_else(|| usage("`--riser` needs `x,y`".into()))?;
                if riser_arg.replace(v).is_some() {
                    return Err(usage("`--riser` given twice".into()));
                }
            }
            Some("--dry-run") => {
                if dry_run {
                    return Err(usage("`--dry-run` given twice".into()));
                }
                dry_run = true;
            }
            Some("--json") => {
                if as_json {
                    return Err(usage("`--json` given twice".into()));
                }
                as_json = true;
            }
            Some(s) if s.starts_with("--") => {
                return Err(usage(format!("unknown option `{s}`")));
            }
            _ => {
                if dir.replace(arg).is_some() {
                    return Err(usage("takes one directory operand".into()));
                }
            }
        }
    }

    let dir = dir.ok_or_else(|| usage("missing <dir>".into()))?;
    if route_all && system.is_some() {
        return Err(usage("`--system` and `--all` are mutually exclusive".into()));
    }
    if !route_all && system.is_none() {
        return Err(usage("either `--system <id>` or `--all` is required".into()));
    }
    let chase = match chase_arg {
        Some(v) => Some(parse_xy(v, "--chase", &usage)?),
        None => None,
    };
    let riser = match riser_arg {
        Some(v) => Some(parse_xy(v, "--riser", &usage)?),
        None => None,
    };

    let project = Project::open(Path::new(dir))?;
    let result = if route_all {
        route_all_systems(&project, chase, riser, dry_run)?
    } else {
        let system = system
            .expect("checked above")
            .to_str()
            .ok_or_else(|| usage("`--system` is not valid UTF-8".into()))?;
        route_system(&project, system, chase, riser, dry_run)?
    };
    if as_json {
        writeln!(out, "{result}")
            .map_err(|e| CliError::Input(format!("cannot write to standard output: {e}")))?;
    } else if let Some(arr) = result.get("routed").and_then(Json::as_array) {
        for item in arr {
            let id = item.get("id").and_then(Json::as_str).unwrap_or("");
            let elbows = item.get("elbows").and_then(Json::as_u64).unwrap_or(0);
            let length = item.get("length").and_then(Json::as_f64).unwrap_or(0.0);
            let clashes = item.get("clashes").and_then(Json::as_u64).unwrap_or(0);
            let size = item.get("size").and_then(Json::as_str).unwrap_or("");
            writeln!(out, "{id} size={size} elbows={elbows} length={length:.3} clashes={clashes}")
                .map_err(|e| CliError::Input(format!("cannot write to standard output: {e}")))?;
        }
    }
    Ok(0)
}

/// Calls the pure [`bim_mep::route::route_document_with_model`] router and commits the returned
/// ops atomically to `project` unless `dry_run` is `true`.
pub fn route_system(
    project: &Project,
    system: &str,
    chase: Option<[f64; 2]>,
    riser: Option<[f64; 2]>,
    dry_run: bool,
) -> Result<Json, CliError> {
    let model = Model::compile_with_kinds(&project.doc, &project.kinds);
    let plan = route_document_with_model(
        &project.doc,
        &model,
        system,
        RouteOptions { chase, riser, dry_run },
    )
    .map_err(|e| CliError::Input(e.to_string()))?;

    commit_route_ops(project, &plan.ops, dry_run)?;
    Ok(plan.output.to_json())
}

/// Calls the pure [`bim_mep::route::route_all_with_model`] coordinated router and commits the
/// returned ops atomically to `project` unless `dry_run` is `true`.
pub fn route_all_systems(
    project: &Project,
    chase: Option<[f64; 2]>,
    riser: Option<[f64; 2]>,
    dry_run: bool,
) -> Result<Json, CliError> {
    let model = Model::compile_with_kinds(&project.doc, &project.kinds);
    let plan = route_all_with_model(
        &project.doc,
        &model,
        RouteOptions { chase, riser, dry_run },
    )
    .map_err(|e| CliError::Input(e.to_string()))?;

    commit_route_ops(project, &plan.ops, dry_run)?;
    Ok(plan.output.to_json())
}

fn commit_route_ops(project: &Project, ops: &[bim_doc::Op], dry_run: bool) -> Result<(), CliError> {
    if !dry_run && !ops.is_empty() {
        let mut scratch = project.doc.clone();
        for op in ops {
            scratch
                .apply(op.clone())
                .map_err(|e| CliError::Input(format!("route op failed: {e}")))?;
        }
        let name_of = |id: EntityId| -> String {
            if let Some(Value::Text(s)) = scratch.get(id).and_then(|e| e.props.get("_name")) {
                return s.clone();
            }
            project.name(id)
        };
        let line_ops = LineOp::from_doc_ops(ops, &name_of);
        project.apply_ops(&line_ops, &scratch)?;
    }
    Ok(())
}

fn parse_xy(
    raw: &OsString,
    flag: &str,
    usage: &impl Fn(String) -> CliError,
) -> Result<[f64; 2], CliError> {
    let s = raw
        .to_str()
        .ok_or_else(|| usage(format!("`{flag}` is not valid UTF-8")))?;
    parse_xy_str(s).map_err(|msg| usage(format!("`{flag}` {msg}")))
}

/// Parses `"x,y"` into `[x, y]` of finite numbers.
pub fn parse_xy_str(s: &str) -> Result<[f64; 2], String> {
    bim_mep::route::parse_xy(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use bim_model::clash::{clash, DEFAULT_CLEARANCE};

    #[test]
    fn route_eliminates_diagonal_obstacle_clash() {
        let dir = TempDir::new();
        let p = dir.path();
        let ops_file = p.join("setup.json");
        std::fs::write(
            &ops_file,
            r#"{
              "schema": 4,
              "ops": [
                {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 0.0}},
                {"op": "create", "id": "L2", "kind": "Level", "props": {"elevation": 3.0}},
                {"op": "create", "id": "MC", "kind": "Material", "props": {"name": "Concrete"}},
                {"op": "create", "id": "COL1", "kind": "Column", "props": {
                  "x": 2.0, "y": 2.0, "base": {"ref": "L1"}, "top": {"ref": "L2"},
                  "section_b": 0.6, "section_h": 0.6, "material": {"ref": "MC"}
                }},
                {"op": "create", "id": "SYS", "kind": "MepSystem", "props": {
                  "name": "CW", "service": "cold_water", "medium": "water", "density": 998.2, "viscosity": 0.001
                }},
                {"op": "create", "id": "P1", "kind": "Port", "props": {
                  "system": {"ref": "SYS"}, "x": 0.0, "y": 0.0, "z": 1.0, "kind": "source", "pressure": 300000.0
                }},
                {"op": "create", "id": "P2", "kind": "Port", "props": {
                  "system": {"ref": "SYS"}, "x": 4.0, "y": 4.0, "z": 1.0, "kind": "sink", "flow": 0.001
                }},
                {"op": "create", "id": "SEG1", "kind": "Segment", "props": {
                  "from": {"ref": "P1"}, "to": {"ref": "P2"}, "shape": "round", "diameter": 0.1, "roughness": 0.000045
                }}
              ]
            }"#,
        )
        .unwrap();

        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(crate::run(&["init".into(), p.as_os_str().to_owned()], &mut out, &mut err), 0);
        assert_eq!(
            crate::run(&["apply".into(), p.as_os_str().to_owned(), ops_file.as_os_str().to_owned()], &mut out, &mut err),
            0
        );

        // Before routing: straight diagonal pipe clashes with COL1 at (2, 2).
        let proj_before = Project::open(p).unwrap();
        let report_before = clash(&proj_before.doc, &Model::compile(&proj_before.doc), DEFAULT_CLEARANCE);
        assert!(!report_before.hard.is_empty(), "diagonal pipe should clash with COL1 before routing");

        // Route orthogonally.
        let res = route_system(&proj_before, "SYS", None, None, false).unwrap();
        assert_eq!(res["total_clashes"].as_u64(), Some(0));

        // After routing: zero hard clashes!
        let proj_after = Project::open(p).unwrap();
        let report_after = clash(&proj_after.doc, &Model::compile(&proj_after.doc), DEFAULT_CLEARANCE);
        assert!(report_after.hard.is_empty(), "orthogonal routed pipe must have 0 hard clashes, got {:?}", report_after.hard);
    }

    #[test]
    fn route_all_cli_validation_dry_run_and_zero_clashes() {
        let dir = TempDir::new();
        let p = dir.path();
        let ops_file = p.join("setup.json");
        std::fs::write(
            &ops_file,
            r#"{
              "schema": 4,
              "ops": [
                {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0}},
                {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0}},
                {"op": "create", "id": "MC", "kind": "Material", "props": {"name": "Concrete"}},
                {"op": "create", "id": "COL", "kind": "Column", "props": {
                  "x": 4.0, "y": 2.0, "base": {"ref": "L0"}, "top": {"ref": "L1"},
                  "section_b": 0.4, "section_h": 0.4, "material": {"ref": "MC"}
                }},
                {"op": "create", "id": "CW", "kind": "MepSystem", "props": {"name": "CW", "service": "cold_water", "medium": "water", "density": 998.2, "viscosity": 0.001}},
                {"op": "create", "id": "CW_A", "kind": "Port", "props": {"system": {"ref": "CW"}, "x": 0.0, "y": 1.6, "z": 1.0, "kind": "source", "pressure": 300000.0}},
                {"op": "create", "id": "CW_B", "kind": "Port", "props": {"system": {"ref": "CW"}, "x": 8.0, "y": 2.4, "z": 1.0, "kind": "sink", "flow": 0.001}},
                {"op": "create", "id": "CW_S", "kind": "Segment", "props": {"from": {"ref": "CW_A"}, "to": {"ref": "CW_B"}, "shape": "round", "diameter": 0.06, "roughness": 0.000045}},
                {"op": "create", "id": "HW", "kind": "MepSystem", "props": {"name": "HW", "service": "hot_water", "medium": "water", "density": 983.0, "viscosity": 0.00047}},
                {"op": "create", "id": "HW_A", "kind": "Port", "props": {"system": {"ref": "HW"}, "x": 0.0, "y": 2.4, "z": 1.0, "kind": "source", "pressure": 300000.0}},
                {"op": "create", "id": "HW_B", "kind": "Port", "props": {"system": {"ref": "HW"}, "x": 8.0, "y": 1.6, "z": 1.0, "kind": "sink", "flow": 0.001}},
                {"op": "create", "id": "HW_S", "kind": "Segment", "props": {"from": {"ref": "HW_A"}, "to": {"ref": "HW_B"}, "shape": "round", "diameter": 0.06, "roughness": 0.000045}},
                {"op": "create", "id": "EL", "kind": "MepSystem", "props": {"name": "EL", "service": "electrical", "medium": "electricity"}},
                {"op": "create", "id": "EL_A", "kind": "Port", "props": {"system": {"ref": "EL"}, "x": 0.0, "y": 2.0, "z": 1.0, "kind": "source"}},
                {"op": "create", "id": "EL_B", "kind": "Port", "props": {"system": {"ref": "EL"}, "x": 8.0, "y": 2.0, "z": 1.0, "kind": "sink"}},
                {"op": "create", "id": "EL_S", "kind": "Segment", "props": {"from": {"ref": "EL_A"}, "to": {"ref": "EL_B"}, "shape": "round", "diameter": 0.03, "roughness": 0.000015}}
              ]
            }"#,
        )
        .unwrap();

        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(crate::run(&["init".into(), p.as_os_str().to_owned()], &mut out, &mut err), 0);
        assert_eq!(
            crate::run(&["apply".into(), p.as_os_str().to_owned(), ops_file.as_os_str().to_owned()], &mut out, &mut err),
            0
        );

        // Missing both --system and --all -> exit 2.
        assert_eq!(crate::run(&["route".into(), p.as_os_str().to_owned()], &mut out, &mut err), 2);
        // Both --system and --all -> exit 2.
        assert_eq!(
            crate::run(&["route".into(), p.as_os_str().to_owned(), "--system".into(), "CW".into(), "--all".into()], &mut out, &mut err),
            2
        );

        // Dry run must leave document unchanged.
        out.clear();
        assert_eq!(
            crate::run(&["route".into(), p.as_os_str().to_owned(), "--all".into(), "--dry-run".into(), "--json".into()], &mut out, &mut err),
            0
        );
        let dry_json: Json = serde_json::from_slice(&out).unwrap();
        assert_eq!(dry_json["all"], true);
        assert_eq!(dry_json["dry_run"], true);

        // Real coordinated run.
        out.clear();
        err.clear();
        assert_eq!(
            crate::run(&["route".into(), p.as_os_str().to_owned(), "--all".into(), "--json".into()], &mut out, &mut err),
            0,
            "stderr: {}",
            String::from_utf8_lossy(&err)
        );
        let res_json: Json = serde_json::from_slice(&out).unwrap();
        assert_eq!(res_json["total_clashes"].as_u64(), Some(0), "res_json: {res_json}");
        assert_eq!(res_json["cross_system_clashes"].as_u64(), Some(0), "res_json: {res_json}");

        // Verify zero hard clashes in compiled model.
        let proj = Project::open(p).unwrap();
        let report = clash(&proj.doc, &Model::compile(&proj.doc), DEFAULT_CLEARANCE);
        assert!(report.hard.is_empty(), "hard clashes after bim route --all: {:?}", report.hard);
    }
}
