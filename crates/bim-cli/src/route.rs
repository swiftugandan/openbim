//! `bim route <dir> --system <id> [--chase x,y] [--riser x,y] [--dry-run] [--json]`
//!
//! Computes collision-free orthogonal 3D `waypoints` along wall cavities, ceiling voids, and
//! optional vertical chases/risers for all `Segment`s in `<system>`, applying them atomically
//! (unless `--dry-run` is set).

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use bim_doc::{Entity, EntityId, Value};
use bim_model::clash::{intersection_volume, HARD_MIN_VOLUME};
use bim_model::segment::{segment_polyline_mesh, Section};
use bim_model::{Mesh, Model};
use serde_json::{json, Value as Json};

use crate::ops::{self, LineOp, LineValue};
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
            writeln!(out, "{id} elbows={elbows} length={length:.3} clashes={clashes}")
                .map_err(|e| CliError::Input(format!("cannot write to standard output: {e}")))?;
        }
    }
    Ok(0)
}

/// Computes orthogonal 3D waypoints for all `Segment`s in `system`, optionally applying them
/// atomically to `project`. Shared by `bim route` and MCP `route_mep`.
pub fn route_system(
    project: &Project,
    system: &str,
    chase: Option<[f64; 2]>,
    riser: Option<[f64; 2]>,
    dry_run: bool,
) -> Result<Json, CliError> {
    let sys_id = ops::resolve_id(system);
    let Some(sys_ent) = project.doc.get(sys_id) else {
        return Err(CliError::Input(format!("system `{system}` not found")));
    };
    if sys_ent.kind != "MepSystem" {
        return Err(CliError::Input(format!(
            "`{system}` is a {}, not an MepSystem",
            sys_ent.kind
        )));
    }

    let model = Model::compile_with_kinds(&project.doc, &project.kinds);

    // Collect obstacles: closed non-Segment, non-Site elements.
    struct Obstacle<'a> {
        mesh: &'a Mesh,
        min: [f64; 3],
        max: [f64; 3],
    }
    let obstacles: Vec<Obstacle<'_>> = model
        .elements
        .iter()
        .filter(|el| el.kind != "Segment" && el.kind != "Site" && !el.mesh.triangles.is_empty() && el.mesh.is_closed())
        .map(|el| {
            let (min, max) = mesh_aabb(&el.mesh);
            Obstacle { mesh: &el.mesh, min, max }
        })
        .collect();

    // Collect level elevations for ceiling-void / floor-zone Z candidates.
    let mut elevations: Vec<f64> = project
        .doc
        .entities()
        .filter(|e| e.kind == "Level")
        .filter_map(|e| num(e, "elevation"))
        .collect();
    elevations.sort_by(f64::total_cmp);
    elevations.dedup_by(|a, b| (*a - *b).abs() < 1e-6);

    // Collect all Segments belonging to `sys_id`, sorted by name for determinism.
    let mut seg_ents: Vec<(String, &Entity)> = project
        .doc
        .entities()
        .filter(|e| e.kind == "Segment")
        .filter(|e| segment_belongs_to(project, e, sys_id))
        .map(|e| (project.name(e.id), e))
        .collect();
    seg_ents.sort_by(|a, b| a.0.cmp(&b.0));

    let mut ops_to_apply: Vec<LineOp> = Vec::new();
    let mut routed_json: Vec<Json> = Vec::with_capacity(seg_ents.len());
    let mut total_clashes: u64 = 0;

    for (seg_name, seg) in &seg_ents {
        let Some(a) = port_xyz(project, seg, "from") else {
            continue;
        };
        let Some(b) = port_xyz(project, seg, "to") else {
            continue;
        };
        let Some(section) = segment_section(seg) else {
            continue;
        };
        let radius = match section {
            Section::Round { diameter } => diameter / 2.0,
            Section::Rect { width, height } => width.max(height) / 2.0,
        };

        let candidates = generate_candidates(a, b, chase, riser, &elevations, &obstacles, radius);

        let mut best_pts: Option<Vec<[f64; 3]>> = None;
        let mut best_score: (u64, u8, f64) = (u64::MAX, u8::MAX, f64::INFINITY);
        let mut best_clashes: u64 = 0;

        for raw in candidates {
            let pts = simplify_polyline(&raw);
            if pts.len() < 2 {
                continue;
            }
            let Some(mesh) = segment_polyline_mesh(&pts, section) else {
                continue;
            };
            let (cand_min, cand_max) = mesh_aabb(&mesh);
            let mut clashes: u64 = 0;
            for obs in &obstacles {
                if aabb_overlaps(cand_min, cand_max, obs.min, obs.max)
                    && intersection_volume(&mesh, obs.mesh) > HARD_MIN_VOLUME
                {
                    clashes += 1;
                }
            }
            let (len, _) = bim_mep::polyline_length_and_elbow_k(&pts);
            let elbows = pts.len().saturating_sub(2) as f64;
            let uses_hint = matches_hints(&pts, chase, riser);
            let hint_penalty: u8 = if uses_hint { 0 } else { 1 };
            let cost = len + 0.1 * elbows;
            let score = (clashes, hint_penalty, cost);
            if score.0 < best_score.0
                || (score.0 == best_score.0 && score.1 < best_score.1)
                || (score.0 == best_score.0 && score.1 == best_score.1 && score.2 < best_score.2)
            {
                best_score = score;
                best_clashes = clashes;
                best_pts = Some(pts);
            }
        }

        let pts = best_pts.unwrap_or_else(|| simplify_polyline(&[a, [b[0], a[1], a[2]], [b[0], b[1], a[2]], b]));
        let (length, _) = bim_mep::polyline_length_and_elbow_k(&pts);
        let interior = &pts[1..pts.len().saturating_sub(1)];
        let elbows = interior.len();
        let flat_waypoints: Vec<f64> = interior.iter().flat_map(|p| [round6(p[0]), round6(p[1]), round6(p[2])]).collect();

        total_clashes += best_clashes;
        routed_json.push(json!({
            "id": seg_name,
            "waypoints": flat_waypoints,
            "length": length,
            "elbows": elbows,
            "clashes": best_clashes,
        }));

        if !dry_run {
            let line_vals: Vec<LineValue> = flat_waypoints.iter().map(|&v| LineValue::Num(v)).collect();
            ops_to_apply.push(LineOp::Set {
                seed: seg_name.clone(),
                key: "waypoints".to_string(),
                value: LineValue::List(line_vals),
            });
        }
    }

    if !dry_run && !ops_to_apply.is_empty() {
        let mut scratch = project.doc.clone();
        for op in &ops_to_apply {
            op.apply_to(&mut scratch)
                .map_err(|e| CliError::Input(op.describe_error(&e)))?;
        }
        project.apply_ops(&ops_to_apply, &scratch)?;
    }

    Ok(json!({
        "system": project.name(sys_id),
        "dry_run": dry_run,
        "routed": routed_json,
        "total_clashes": total_clashes,
    }))
}

fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

fn num(e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn segment_belongs_to(project: &Project, seg: &Entity, sys_id: EntityId) -> bool {
    let port_sys = |key: &str| -> Option<EntityId> {
        let Value::Ref(pid) = seg.props.get(key)? else { return None };
        let port = project.doc.get(*pid)?;
        if port.kind != "Port" {
            return None;
        }
        match port.props.get("system") {
            Some(Value::Ref(sid)) => Some(*sid),
            _ => None,
        }
    };
    port_sys("from") == Some(sys_id) && port_sys("to") == Some(sys_id)
}

fn port_xyz(project: &Project, seg: &Entity, key: &str) -> Option<[f64; 3]> {
    let Value::Ref(pid) = seg.props.get(key)? else { return None };
    let port = project.doc.get(*pid)?;
    Some([num(port, "x")?, num(port, "y")?, num(port, "z")?])
}

fn segment_section(seg: &Entity) -> Option<Section> {
    match seg.props.get("shape") {
        Some(Value::Text(s)) if s == "round" => Some(Section::Round { diameter: num(seg, "diameter")? }),
        Some(Value::Text(s)) if s == "rect" => Some(Section::Rect { width: num(seg, "width")?, height: num(seg, "height")? }),
        _ => None,
    }
}

fn mesh_aabb(mesh: &Mesh) -> ([f64; 3], [f64; 3]) {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for p in &mesh.positions {
        min[0] = min[0].min(p.x);
        min[1] = min[1].min(p.y);
        min[2] = min[2].min(p.z);
        max[0] = max[0].max(p.x);
        max[1] = max[1].max(p.y);
        max[2] = max[2].max(p.z);
    }
    (min, max)
}

fn aabb_overlaps(a_min: [f64; 3], a_max: [f64; 3], b_min: [f64; 3], b_max: [f64; 3]) -> bool {
    a_min[0] <= b_max[0]
        && a_max[0] >= b_min[0]
        && a_min[1] <= b_max[1]
        && a_max[1] >= b_min[1]
        && a_min[2] <= b_max[2]
        && a_max[2] >= b_min[2]
}

fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn simplify_polyline(pts: &[[f64; 3]]) -> Vec<[f64; 3]> {
    if pts.is_empty() {
        return Vec::new();
    }
    let mut dedup: Vec<[f64; 3]> = Vec::with_capacity(pts.len());
    dedup.push(pts[0]);
    for &p in &pts[1..] {
        if dist3(*dedup.last().unwrap(), p) > 1e-6 {
            dedup.push(p);
        }
    }
    if dedup.len() <= 2 {
        return dedup;
    }
    let mut out = Vec::with_capacity(dedup.len());
    out.push(dedup[0]);
    for i in 1..dedup.len() - 1 {
        let prev = *out.last().unwrap();
        let cur = dedup[i];
        let next = dedup[i + 1];
        let v1 = [cur[0] - prev[0], cur[1] - prev[1], cur[2] - prev[2]];
        let v2 = [next[0] - cur[0], next[1] - cur[1], next[2] - cur[2]];
        let l1 = (v1[0] * v1[0] + v1[1] * v1[1] + v1[2] * v1[2]).sqrt();
        let l2 = (v2[0] * v2[0] + v2[1] * v2[1] + v2[2] * v2[2]).sqrt();
        if l1 <= 1e-6 || l2 <= 1e-6 {
            continue;
        }
        let cos_a = (v1[0] * v2[0] + v1[1] * v2[1] + v1[2] * v2[2]) / (l1 * l2);
        if cos_a < 1.0 - 1e-9 {
            out.push(cur);
        }
    }
    out.push(*dedup.last().unwrap());
    out
}

fn push_ortho_xy(path: &mut Vec<[f64; 3]>, target_xy: [f64; 2], x_first: bool) {
    let cur = *path.last().unwrap();
    if x_first {
        path.push([target_xy[0], cur[1], cur[2]]);
        path.push([target_xy[0], target_xy[1], cur[2]]);
    } else {
        path.push([cur[0], target_xy[1], cur[2]]);
        path.push([target_xy[0], target_xy[1], cur[2]]);
    }
}

fn matches_hints(pts: &[[f64; 3]], chase: Option<[f64; 2]>, riser: Option<[f64; 2]>) -> bool {
    let has_xy = |xy: [f64; 2]| {
        pts.iter()
            .any(|p| (p[0] - xy[0]).hypot(p[1] - xy[1]) < 1e-3)
    };
    let chase_ok = chase.map_or(true, has_xy);
    let riser_ok = riser.map_or(true, has_xy);
    chase_ok && riser_ok
}

fn generate_candidates<T>(
    a: [f64; 3],
    b: [f64; 3],
    chase: Option<[f64; 2]>,
    riser: Option<[f64; 2]>,
    elevations: &[f64],
    obstacles: &[T],
    radius: f64,
) -> Vec<Vec<[f64; 3]>> {
    let _ = (obstacles, radius);
    let mut cands: Vec<Vec<[f64; 3]>> = Vec::new();

    // 1. Explicit chase + riser orthogonal routes.
    if let (Some(c), Some(r)) = (chase, riser) {
        for xf1 in [true, false] {
            for xf2 in [true, false] {
                let mut p = vec![a];
                push_ortho_xy(&mut p, c, xf1);
                push_ortho_xy(&mut p, r, xf2);
                p.push([r[0], r[1], b[2]]);
                push_ortho_xy(&mut p, [b[0], b[1]], xf1);
                cands.push(p);
            }
        }
    }

    // 2. Explicit riser-only orthogonal routes (vertical transition at riser XY).
    if let Some(r) = riser {
        for xf1 in [true, false] {
            for xf2 in [true, false] {
                let mut p = vec![a];
                push_ortho_xy(&mut p, r, xf1);
                p.push([r[0], r[1], b[2]]);
                push_ortho_xy(&mut p, [b[0], b[1]], xf2);
                cands.push(p);
            }
        }
    }

    // 3. Explicit chase-only orthogonal routes.
    if let Some(c) = chase {
        for xf1 in [true, false] {
            for xf2 in [true, false] {
                let mut p = vec![a];
                push_ortho_xy(&mut p, c, xf1);
                p.push([c[0], c[1], b[2]]);
                push_ortho_xy(&mut p, [b[0], b[1]], xf2);
                cands.push(p);
            }
        }
    }

    // 4. Standard 6-permutation Manhattan 3D routes (no diagonal runs).
    cands.push(vec![a, [b[0], a[1], a[2]], [b[0], b[1], a[2]], b]); // X -> Y -> Z
    cands.push(vec![a, [a[0], b[1], a[2]], [b[0], b[1], a[2]], b]); // Y -> X -> Z
    cands.push(vec![a, [b[0], a[1], a[2]], [b[0], a[1], b[2]], b]); // X -> Z -> Y
    cands.push(vec![a, [a[0], b[1], a[2]], [a[0], b[1], b[2]], b]); // Y -> Z -> X
    cands.push(vec![a, [a[0], a[1], b[2]], [b[0], a[1], b[2]], b]); // Z -> X -> Y
    cands.push(vec![a, [a[0], a[1], b[2]], [a[0], b[1], b[2]], b]); // Z -> Y -> X

    // 5. Ceiling-void and floor-zone horizontal runs derived from Level elevations.
    let mut z_voids: Vec<f64> = Vec::new();
    for i in 0..elevations.len() {
        let z0 = elevations[i];
        let z1 = elevations.get(i + 1).copied().unwrap_or(z0 + 3.0);
        z_voids.push(z0 + 0.15);
        z_voids.push(z1 - 0.15);
        z_voids.push(z1 - 0.30);
    }
    for zv in z_voids {
        cands.push(vec![a, [a[0], a[1], zv], [b[0], a[1], zv], [b[0], b[1], zv], b]);
        cands.push(vec![a, [a[0], a[1], zv], [a[0], b[1], zv], [b[0], b[1], zv], b]);
    }

    cands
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
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 2 {
        return Err(format!("expects `x,y`, got `{s}`"));
    }
    let x: f64 = parts[0]
        .trim()
        .parse()
        .map_err(|_| format!("invalid x coordinate `{}`", parts[0]))?;
    let y: f64 = parts[1]
        .trim()
        .parse()
        .map_err(|_| format!("invalid y coordinate `{}`", parts[1]))?;
    if !x.is_finite() || !y.is_finite() {
        return Err("coordinates must be finite".to_string());
    }
    Ok([x, y])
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
              "schema": 3,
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
