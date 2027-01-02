//! `bim inspect <dir> [--link-root <dir>] [--json]`: one-shot project snapshot for agents.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use bim_model::clash::{clash, DEFAULT_CLEARANCE};
use bim_model::Model;
use bim_plugin::EngineContext;
use serde_json::json;

use crate::commands::emit;
use crate::geometry::parse;
use crate::project::{arch_rooms, Project};
use crate::sync::active_branch_name;
use crate::CliError;

/// Runs `bim inspect <dir> [--link-root <dir>] [--json]`.
pub(crate) fn inspect_command(args: &[OsString], out: &mut dyn Write) -> Result<u8, CliError> {
    let form = "inspect <dir> [--link-root <dir>] [--json]";
    let p = parse(args, &["--link-root"], form)?;
    let dir = Path::new(p.positional[0]);
    let link_root = p.value("--link-root").map(Path::new);
    let project = Project::open(dir)?;
    let mut model = Model::compile_with_kinds(&project.doc, &project.kinds);
    crate::links::mount_project_links(&project, &mut model, link_root)?;

    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    let mut levels = Vec::new();
    for e in project.doc.entities() {
        *by_kind.entry(e.kind.clone()).or_default() += 1;
        if e.kind == "Level" {
            let elev = match e.props.get("elevation") {
                Some(bim_doc::Value::Num(x)) if x.is_finite() => *x,
                _ => 0.0,
            };
            levels.push((elev, project.name(e.id)));
        }
    }
    levels.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    // Compute building AABB excluding Site terrain skirts.
    let mut b_min = [f64::INFINITY; 3];
    let mut b_max = [f64::NEG_INFINITY; 3];
    let mut has_bounds = false;
    for el in &model.elements {
        if el.kind == "Site" {
            continue;
        }
        if let Some((lo, hi)) = el.mesh.bounds() {
            has_bounds = true;
            b_min[0] = b_min[0].min(lo.x);
            b_min[1] = b_min[1].min(lo.y);
            b_min[2] = b_min[2].min(lo.z);
            b_max[0] = b_max[0].max(hi.x);
            b_max[1] = b_max[1].max(hi.y);
            b_max[2] = b_max[2].max(hi.z);
        }
    }
    let building_bounds = has_bounds.then(|| json!({ "min": b_min, "max": b_max }));

    let ctx = EngineContext::new(&project.doc)
        .with_names(project.names_map().clone())
        .with_kinds(&project.kinds)
        .with_rooms_fn(arch_rooms);
    let rooms = arch_rooms(&ctx);
    let clash_report = clash(&project.doc, &model, DEFAULT_CLEARANCE);
    let active_branch = active_branch_name(dir).unwrap_or_else(|_| "main".to_string());
    let hash = format!("{:016x}", project.doc.content_hash());
    let entity_count = project.doc.entities().count();
    let diagnostics_count = model.diagnostics.len();
    let hard_clash_count = clash_report.hard.len();

    if p.json {
        let level_json: Vec<_> = levels
            .iter()
            .map(|(elev, name)| json!({ "id": name, "elevation": elev }))
            .collect();
        let payload = json!({
            "hash": hash,
            "active_branch": active_branch,
            "entity_count": entity_count,
            "by_kind": by_kind,
            "levels": level_json,
            "room_count": rooms.len(),
            "building_bounds": building_bounds,
            "diagnostics_count": diagnostics_count,
            "hard_clash_count": hard_clash_count,
        });
        emit(out, &serde_json::to_string(&payload).map_err(|e| CliError::Internal(e.to_string()))?)?;
    } else {
        emit(
            out,
            &format!(
                "hash={hash} branch={active_branch} entities={entity_count} rooms={} diagnostics={diagnostics_count} hard_clashes={hard_clash_count}",
                rooms.len()
            ),
        )?;
        if has_bounds {
            emit(
                out,
                &format!(
                    "bounds=[{:.2},{:.2},{:.2}]..[{:.2},{:.2},{:.2}]",
                    b_min[0], b_min[1], b_min[2], b_max[0], b_max[1], b_max[2]
                ),
            )?;
        }
        for (k, v) in &by_kind {
            emit(out, &format!("  {k}: {v}"))?;
        }
    }
    Ok(0)
}
