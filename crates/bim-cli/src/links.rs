//! Read-only federated `ModelLink` loading (project directories and `.ifc` submodels) and
//! `--phase` / `--option` selector resolution for `bim` commands.

use std::ffi::OsString;
use std::fs;
use std::path::Path;

use bim_doc::{Document, EntityId, Op, Value};
use bim_model::links::fs_loader::{load_and_mount_links, LinkError};
use bim_model::phase::{resolve_option, resolve_phase};
use bim_model::Model;
use bim_schema::KindRegistry;

use crate::project::Project;
use crate::CliError;

/// Loads and mounts all active `ModelLink`s referenced by `project.doc` into `model`.
///
/// Path confinement is enforced strictly against `project.dir` (or `link_root` when `--link-root`
/// is provided). Path traversal (`..`) and escaping symlinks return `CliError::Input` (exit 2).
/// Cyclic link graphs emit `GeometryDiagnostic` (`geom.cyclic_link`) without recursing infinitely.
pub(crate) fn mount_project_links(
    project: &Project,
    model: &mut Model,
    link_root: Option<&Path>,
) -> Result<(), CliError> {
    mount_doc_links(&project.doc, &project.dir, model, link_root)
}

/// Loads and mounts all active `ModelLink`s present in `doc` relative to `project_dir`.
pub(crate) fn mount_doc_links(
    doc: &Document,
    project_dir: &Path,
    model: &mut Model,
    link_root: Option<&Path>,
) -> Result<(), CliError> {
    if !doc.entities().any(|e| e.kind == "ModelLink") {
        return Ok(());
    }
    load_and_mount_links(doc, model, project_dir, link_root, &load_link_target)
        .map_err(|e| CliError::Input(e.to_string()))
}

fn load_link_target(canon_path: &Path) -> Result<(Document, KindRegistry), LinkError> {
    if canon_path.is_dir() {
        let sub = Project::open(canon_path)
            .map_err(|e| LinkError::Io(format!("cannot open linked project `{}`: {e}", canon_path.display())))?;
        return Ok((sub.doc, sub.kinds));
    }
    if canon_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ifc"))
    {
        let bytes = fs::read(canon_path)
            .map_err(|e| LinkError::Io(format!("cannot read linked IFC `{}`: {e}", canon_path.display())))?;
        let step = bim_ifc::StepFile::read(&bytes[..])
            .map_err(|e| LinkError::Io(format!("cannot parse linked IFC `{}`: {e}", canon_path.display())))?;
        let imported = bim_ifc::import::import_ifc(&step)
            .map_err(|e| LinkError::Io(format!("cannot import linked IFC `{}`: {e}", canon_path.display())))?;
        let mut doc = Document::new();
        for ent in imported.entities {
            let _ = doc.apply(Op::Create {
                id: ent.id,
                kind: ent.kind,
            });
            let _ = doc.apply(Op::Set {
                id: ent.id,
                key: "_name".to_string(),
                value: Value::Text(ent.seed),
            });
            for (k, v) in ent.props {
                let _ = doc.apply(Op::Set {
                    id: ent.id,
                    key: k,
                    value: v,
                });
            }
        }
        return Ok((doc, KindRegistry::core()));
    }
    Err(LinkError::Io(format!(
        "ModelLink target `{}` must be a bim project directory or an .ifc file",
        canon_path.display()
    )))
}

/// Resolves optional `--phase <p>` and `--option <o>` CLI selectors against `doc`.
pub(crate) fn resolve_phase_option(
    doc: &Document,
    phase: Option<&OsString>,
    option: Option<&OsString>,
) -> Result<(Option<EntityId>, Option<EntityId>), CliError> {
    let phase_id = match phase {
        Some(raw) => {
            let s = raw
                .to_str()
                .ok_or_else(|| CliError::Usage("`--phase` value is not valid UTF-8".into()))?;
            let id = resolve_phase(doc, s)
                .ok_or_else(|| CliError::Input(format!("unknown phase `{s}`")))?;
            Some(id)
        }
        None => None,
    };
    let option_id = match option {
        Some(raw) => {
            let s = raw
                .to_str()
                .ok_or_else(|| CliError::Usage("`--option` value is not valid UTF-8".into()))?;
            let id = resolve_option(doc, s)
                .ok_or_else(|| CliError::Input(format!("unknown design option `{s}`")))?;
            Some(id)
        }
        None => None,
    };
    Ok((phase_id, option_id))
}
