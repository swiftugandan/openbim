//! `bim route <dir> --system <id> [--chase x,y] [--riser x,y] [--dry-run] [--json]`
//!
//! Thin CLI adapter over the pure `bim_mep::route` auto-synthesizing orthogonal router.
//! Commits synthesized `Port`s, `Segment`s, and collision-free `waypoints` atomically
//! (unless `--dry-run` is set).

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use bim_doc::{EntityId, Value};
use bim_mep::route::{route_document_with_model, RouteOptions};
use bim_model::Model;
use serde_json::Value as Json;

use crate::ops::LineOp;
use crate::project::Project;
use crate::CliError;

const FORM: &str = "route <dir> --system <id> [--chase x,y] [--riser x,y] [--dry-run] [--json]";

/// Executes `bim route`.
pub(crate) fn route_command(args: &[OsString], out: &mut dyn Write) -> Result<u8, CliError> {
    let usage = |what: String| CliError::Usage(format!("`bim {FORM}`: {what}"));

    let mut dir: Option<&OsString> = None;
    let mut system: Option<&OsString> = None;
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
    let system = system
        .ok_or_else(|| usage("`--system` is required".into()))?
        .to_str()
        .ok_or_else(|| usage("`--system` is not valid UTF-8".into()))?;
    let chase = match chase_arg {
        Some(v) => Some(parse_xy(v, "--chase", &usage)?),
        None => None,
    };
    let riser = match riser_arg {
        Some(v) => Some(parse_xy(v, "--riser", &usage)?),
        None => None,
    };

    let project = Project::open(Path::new(dir))?;
    let result = route_system(&project, system, chase, riser, dry_run)?;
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

    if !dry_run && !plan.ops.is_empty() {
        let mut scratch = project.doc.clone();
        for op in &plan.ops {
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
        let line_ops = LineOp::from_doc_ops(&plan.ops, &name_of);
        project.apply_ops(&line_ops, &scratch)?;
    }

    Ok(plan.output.to_json())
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
}
