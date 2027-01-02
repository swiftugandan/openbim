//! Confined read-only `ModelLink` federation (`spec/schema.md`).
//!
//! Pure data types and in-memory mounting (`ModelLinkSpec`, `MountedLink`, `collect_link_specs`,
//! `mount_link`) compile on all targets including `wasm32`. Filesystem resolution, path confinement
//! (`..` traversal and escaping symlink rejection), and cycle detection are gated behind
//! `#[cfg(not(target_arch = "wasm32"))]`.

use std::collections::BTreeMap;
use std::sync::Arc;

use bim_doc::{Document, EntityId, Value};

use crate::assembly::{parse_transform_opt, remap_mesh_materials, transform_mesh};
use crate::phase::own_lifecycle;
use crate::{entity_name, Element, GeometryDiagnostic, Model};

/// Parsed `ModelLink` specification from a [`Document`].
#[derive(Debug, Clone, PartialEq)]
pub struct ModelLinkSpec {
    pub id: EntityId,
    pub name: String,
    pub path: String,
    pub discipline: String,
    pub transform: [f64; 16],
    pub active: bool,
}

/// An in-memory linked submodel ready to be mounted into a host [`Model`].
#[derive(Debug, Clone)]
pub struct MountedLink {
    pub spec: ModelLinkSpec,
    pub model: Model,
}

/// Collects all `ModelLink` specs from `doc`, sorted deterministically by `(name, id)`.
/// Emits `GeometryDiagnostic` entries on malformed `transform` props.
pub fn collect_link_specs(doc: &Document) -> (Vec<ModelLinkSpec>, Vec<GeometryDiagnostic>) {
    let mut specs = Vec::new();
    let mut diags = Vec::new();
    let mut entities: Vec<_> = doc.entities().filter(|e| e.kind == "ModelLink").collect();
    entities.sort_by_key(|e| (entity_name(e), e.id));

    for e in entities {
        let name = entity_name(e);
        let path = match e.props.get("path") {
            Some(Value::Text(p)) if !p.trim().is_empty() => p.clone(),
            _ => {
                diags.push(GeometryDiagnostic {
                    entity: name,
                    code: "geom.invalid_link".to_string(),
                    prop: Some("path".to_string()),
                    message: "ModelLink is missing a non-empty `path`".to_string(),
                });
                continue;
            }
        };
        let discipline = match e.props.get("discipline") {
            Some(Value::Text(d)) => d.clone(),
            _ => String::new(),
        };
        let transform = match parse_transform_opt(e.props.get("transform")) {
            Some(m) => m,
            None => {
                diags.push(GeometryDiagnostic {
                    entity: name,
                    code: "geom.invalid_transform".to_string(),
                    prop: Some("transform".to_string()),
                    message: "ModelLink has invalid `transform` (expected 16 finite numbers)".to_string(),
                });
                continue;
            }
        };
        let active = match e.props.get("active") {
            None => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => true,
        };
        specs.push(ModelLinkSpec {
            id: e.id,
            name,
            path,
            discipline,
            transform,
            active,
        });
    }
    (specs, diags)
}

/// Mounts an already-compiled `linked` [`Model`] into `host` under `spec.transform`, prefixing
/// element names with `<link_name>/` and deriving collision-free [`EntityId`]s.
///
/// Inactive links (`!spec.active`) are skipped. Intra-link intentional contact/penetration edges
/// are preserved so internal link openings/joins remain excluded from clash, while cross-link and
/// link-vs-host pairs are NOT excluded so cross-discipline clashes are always caught.
pub fn mount_link(host: &mut Model, host_doc: &Document, spec: &ModelLinkSpec, linked: &Model) {
    if !spec.active {
        return;
    }
    let link_lc = host_doc
        .get(spec.id)
        .map(own_lifecycle)
        .unwrap_or_default();

    let mut id_remap: BTreeMap<EntityId, EntityId> = BTreeMap::new();
    for el in &linked.elements {
        let derived_name = format!("{}/{}", spec.name, el.name);
        let derived_id = EntityId::derive(&format!("link:{derived_name}"));
        id_remap.insert(el.id, derived_id);

        let mut mesh = el.mesh.clone();
        transform_mesh(&mut mesh, &spec.transform);
        remap_mesh_materials(&mut mesh, &linked.materials, &mut host.materials);

        host.elements.push(Element {
            id: derived_id,
            name: derived_name,
            kind: el.kind.clone(),
            mesh,
        });
        host.element_origins.insert(derived_id, spec.id);
        let member_lc = linked
            .lifecycle
            .elements
            .get(&el.id)
            .copied()
            .unwrap_or_default();
        host.lifecycle.set_element(derived_id, member_lc.with_fallback(link_lc));
    }

    if !linked.host_interface_graph.edges.is_empty() {
        Arc::make_mut(&mut host.host_interface_graph)
            .merge_edges_remapped(&linked.host_interface_graph, &id_remap);
    }

    for d in &linked.diagnostics {
        host.diagnostics.push(GeometryDiagnostic {
            entity: format!("{}/{}", spec.name, d.entity),
            code: d.code.clone(),
            prop: d.prop.clone(),
            message: d.message.clone(),
        });
    }

    host.elements.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    host.diagnostics.sort();
    host.diagnostics.dedup();
}

/// Mounts a slice of in-memory [`MountedLink`]s into `host`.
pub fn mount_links(host: &mut Model, host_doc: &Document, links: &[MountedLink]) {
    for mounted in links {
        mount_link(host, host_doc, &mounted.spec, &mounted.model);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod fs_loader {
    use std::collections::BTreeSet;
    use std::fmt;
    use std::path::{Component, Path, PathBuf};

    use bim_doc::Document;
    use bim_schema::KindRegistry;

    use super::{collect_link_specs, mount_link};
    use crate::{GeometryDiagnostic, Model};

    /// Error returned when resolving or loading a confined `ModelLink`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum LinkError {
        /// `path` contains `..` traversal or escapes the project / `--link-root` confinement.
        Confinement(String),
        /// The link target does not exist or could not be loaded.
        Io(String),
    }

    impl fmt::Display for LinkError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                LinkError::Confinement(m) | LinkError::Io(m) => write!(f, "{m}"),
            }
        }
    }

    impl std::error::Error for LinkError {}

    /// Strictly resolves and canonicalizes `raw_path` inside `project_root` (or `link_root` when
    /// provided via CLI `--link-root <dir>`).
    ///
    /// Rejects:
    /// * empty paths,
    /// * any `..` (`Component::ParentDir`) traversal component,
    /// * absolute paths escaping `allow_root`,
    /// * symlinks whose canonical target escapes `allow_root`.
    pub fn confine_link_path(
        project_root: &Path,
        link_root: Option<&Path>,
        raw_path: &str,
    ) -> Result<PathBuf, LinkError> {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return Err(LinkError::Confinement("ModelLink path must not be empty".to_string()));
        }
        let rel = Path::new(trimmed);
        for comp in rel.components() {
            if matches!(comp, Component::ParentDir) {
                return Err(LinkError::Confinement(format!(
                    "ModelLink path `{raw_path}` rejected: `..` path traversal is forbidden"
                )));
            }
        }

        let canon_project = project_root
            .canonicalize()
            .map_err(|e| LinkError::Io(format!("cannot canonicalize project root `{}`: {e}", project_root.display())))?;
        let allow_root = match link_root {
            Some(lr) => lr
                .canonicalize()
                .map_err(|e| LinkError::Io(format!("cannot canonicalize --link-root `{}`: {e}", lr.display())))?,
            None => canon_project.clone(),
        };

        let candidate = if rel.is_absolute() {
            if link_root.is_none() {
                return Err(LinkError::Confinement(format!(
                    "ModelLink path `{raw_path}` rejected: absolute paths require --link-root"
                )));
            }
            rel.to_path_buf()
        } else {
            let under_proj = canon_project.join(rel);
            if under_proj.exists() || std::fs::symlink_metadata(&under_proj).is_ok() {
                under_proj
            } else if link_root.is_some() {
                allow_root.join(rel)
            } else {
                under_proj
            }
        };

        let canon_target = candidate.canonicalize().map_err(|e| {
            // Check if a symlink itself is dangling or escaping.
            LinkError::Io(format!("ModelLink path `{raw_path}` cannot be resolved: {e}"))
        })?;

        if !canon_target.starts_with(&allow_root) {
            return Err(LinkError::Confinement(format!(
                "ModelLink path `{raw_path}` rejected: canonical target `{}` escapes allowed root `{}`",
                canon_target.display(),
                allow_root.display()
            )));
        }

        Ok(canon_target)
    }

    /// Recursively loads, confines, and mounts all active `ModelLink`s referenced by `host_doc`
    /// into `host_model`, detecting cyclic link graphs (`A -> B -> A`) via canonical path tracking
    /// and emitting `GeometryDiagnostic` (`geom.cyclic_link`) instead of recursing infinitely.
    pub fn load_and_mount_links<F>(
        host_doc: &Document,
        host_model: &mut Model,
        project_root: &Path,
        link_root: Option<&Path>,
        load_doc: &F,
    ) -> Result<(), LinkError>
    where
        F: Fn(&Path) -> Result<(Document, KindRegistry), LinkError>,
    {
        let mut active_stack = BTreeSet::new();
        if let Ok(canon) = project_root.canonicalize() {
            active_stack.insert(canon);
        }
        load_and_mount_rec(
            host_doc,
            host_model,
            project_root,
            link_root,
            &mut active_stack,
            load_doc,
        )
    }

    fn load_and_mount_rec<F>(
        host_doc: &Document,
        host_model: &mut Model,
        current_root: &Path,
        link_root: Option<&Path>,
        active_stack: &mut BTreeSet<PathBuf>,
        load_doc: &F,
    ) -> Result<(), LinkError>
    where
        F: Fn(&Path) -> Result<(Document, KindRegistry), LinkError>,
    {
        let (specs, diags) = collect_link_specs(host_doc);
        if !diags.is_empty() {
            host_model.diagnostics.extend(diags);
            host_model.diagnostics.sort();
            host_model.diagnostics.dedup();
        }
        if specs.is_empty() {
            return Ok(());
        }

        let effective_allow_root = link_root.unwrap_or(current_root);
        for spec in specs {
            if !spec.active {
                continue;
            }
            let canon_target = confine_link_path(current_root, Some(effective_allow_root), &spec.path)?;
            if active_stack.contains(&canon_target) {
                host_model.diagnostics.push(GeometryDiagnostic {
                    entity: spec.name,
                    code: "geom.cyclic_link".to_string(),
                    prop: Some("path".to_string()),
                    message: format!(
                        "ModelLink `{}` forms a cyclic link graph targeting `{}`",
                        spec.path,
                        canon_target.display()
                    ),
                });
                host_model.diagnostics.sort();
                host_model.diagnostics.dedup();
                continue;
            }

            let (sub_doc, sub_kinds) = load_doc(&canon_target)?;
            let mut sub_model = Model::compile_with_kinds(&sub_doc, &sub_kinds);

            // Recursively mount nested links if the target is a directory.
            if canon_target.is_dir() {
                active_stack.insert(canon_target.clone());
                let res = load_and_mount_rec(
                    &sub_doc,
                    &mut sub_model,
                    &canon_target,
                    Some(effective_allow_root),
                    active_stack,
                    load_doc,
                );
                active_stack.remove(&canon_target);
                res?;
            }

            mount_link(host_model, host_doc, &spec, &sub_model);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::Op;

    fn create(doc: &mut Document, seed: &str, kind: &str, props: &[(&str, Value)]) -> EntityId {
        let id = EntityId::derive(seed);
        doc.apply(Op::Create { id, kind: kind.into() }).unwrap();
        doc.apply(Op::Set { id, key: "_name".into(), value: Value::Text(seed.into()) }).unwrap();
        for (k, v) in props {
            doc.apply(Op::Set { id, key: (*k).into(), value: v.clone() }).unwrap();
        }
        id
    }

    fn translate(x: f64, y: f64, z: f64) -> Value {
        Value::List(
            [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, y, z, 1.0]
                .into_iter()
                .map(Value::Num)
                .collect(),
        )
    }

    #[test]
    fn in_memory_mount_respects_transform_and_active_flag() {
        let mut host_doc = Document::new();
        let _lnk_on = create(&mut host_doc, "LinkOn", "ModelLink", &[
            ("path", Value::Text("sub".into())),
            ("discipline", Value::Text("struct".into())),
            ("transform", translate(5.0, 0.0, 0.0)),
            ("active", Value::Bool(true)),
        ]);
        let _lnk_off = create(&mut host_doc, "LinkOff", "ModelLink", &[
            ("path", Value::Text("sub".into())),
            ("discipline", Value::Text("mep".into())),
            ("active", Value::Bool(false)),
        ]);

        let mut sub_doc = Document::new();
        let l0 = create(&mut sub_doc, "L0", "Level", &[("elevation", Value::Num(0.0))]);
        let l1 = create(&mut sub_doc, "L1", "Level", &[("elevation", Value::Num(3.0))]);
        create(&mut sub_doc, "Col1", "Column", &[
            ("x", Value::Num(0.0)),
            ("y", Value::Num(0.0)),
            ("base", Value::Ref(l0)),
            ("top", Value::Ref(l1)),
            ("section_b", Value::Num(1.0)),
            ("section_h", Value::Num(1.0)),
        ]);
        let sub_model = Model::compile(&sub_doc);
        let mut host_model = Model::compile(&host_doc);
        let (specs, diags) = collect_link_specs(&host_doc);
        assert!(diags.is_empty());
        for spec in &specs {
            mount_link(&mut host_model, &host_doc, spec, &sub_model);
        }
        assert_eq!(host_model.elements.len(), 1);
        assert_eq!(host_model.elements[0].name, "LinkOn/Col1");
        let (lo, hi) = host_model.elements[0].mesh.bounds().unwrap();
        assert!((lo.x - 4.5).abs() < 1e-6 && (hi.x - 5.5).abs() < 1e-6);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn confinement_rejects_traversal_and_escaping_symlink() {
        use std::fs;
        use std::os::unix::fs::symlink;
        use std::time::{SystemTime, UNIX_EPOCH};

        let uniq = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("bim_link_test_{uniq}"));
        let proj = root.join("proj");
        let inside = proj.join("sub");
        let outside = root.join("outside");
        fs::create_dir_all(&inside).unwrap();
        fs::create_dir_all(&outside).unwrap();
        symlink(&outside, proj.join("escape_link")).unwrap();

        // Valid relative path inside project root succeeds.
        assert!(fs_loader::confine_link_path(&proj, None, "sub").is_ok());
        // .. traversal rejected even with --link-root.
        assert!(matches!(
            fs_loader::confine_link_path(&proj, Some(&root), "../outside"),
            Err(fs_loader::LinkError::Confinement(_))
        ));
        // Escaping symlink rejected.
        assert!(matches!(
            fs_loader::confine_link_path(&proj, None, "escape_link"),
            Err(fs_loader::LinkError::Confinement(_))
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn cyclic_link_graph_emits_diagnostic_without_recursing() {
        use std::fs;
        use std::time::{SystemTime, UNIX_EPOCH};

        let uniq = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("bim_link_cycle_{uniq}"));
        let a_dir = root.join("a");
        let b_dir = a_dir.join("b");
        fs::create_dir_all(&b_dir).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&a_dir, b_dir.join("back_to_a")).unwrap();

        let mut doc_a = Document::new();
        create(&mut doc_a, "ToB", "ModelLink", &[
            ("path", Value::Text("b".into())),
            ("discipline", Value::Text("arch".into())),
        ]);
        let mut doc_b = Document::new();
        create(&mut doc_b, "ToA", "ModelLink", &[
            ("path", Value::Text("back_to_a".into())),
            ("discipline", Value::Text("arch".into())),
        ]);

        let mut model_a = Model::compile(&doc_a);
        let canon_a = a_dir.canonicalize().unwrap();
        let canon_b = b_dir.canonicalize().unwrap();
        let res = fs_loader::load_and_mount_links(&doc_a, &mut model_a, &a_dir, None, &|p| {
            if p == canon_b {
                Ok((doc_b.clone(), bim_schema::KindRegistry::core()))
            } else if p == canon_a {
                Ok((doc_a.clone(), bim_schema::KindRegistry::core()))
            } else {
                Err(fs_loader::LinkError::Io(format!("unexpected path {}", p.display())))
            }
        });
        assert!(res.is_ok(), "{res:?}");
        assert!(
            model_a.diagnostics.iter().any(|d| d.code == "geom.cyclic_link"),
            "expected geom.cyclic_link, got {:?}",
            model_a.diagnostics
        );

        let _ = fs::remove_dir_all(&root);
    }
}
