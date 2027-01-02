//! Parametric reusable sub-assemblies (`AssemblyDefinition` / `AssemblyInstance`, `spec/schema.md`).
//!
//! * `AssemblyDefinition { name, members: List[Ref] }` defines reusable template entities authored
//!   in the local assembly frame. Template members are excluded from direct top-level compilation so
//!   they do not appear un-transformed at the origin.
//! * `AssemblyInstance { definition, level?, transform (16 col-major), overrides?: List[Text] }`
//!   instantiates the member graph into an isolated temporary document under `transform` (plus
//!   `level.elevation` along world Z when `level` is set), applying per-instance
//!   `"<member>:<key>=<value>"` overrides without mutating the template or any sibling instance.
//! * Derived element ids/names are deterministic: `EntityId::derive("asm:<inst>/<member>")` and
//!   `"<inst>/<member>"`. Expanded elements participate in compiled geometry, `bim clash`, BOQ,
//!   drawings, and `bim render`.
//! * Structured [`GeometryDiagnostic`] entries are emitted for missing/dangling definitions
//!   (`geom.missing_assembly_def`), cyclic assembly graphs (`geom.cyclic_assembly`), invalid
//!   transforms (`geom.invalid_transform`), invalid levels (`geom.invalid_level`), and invalid or
//!   unparseable overrides (`geom.assembly.invalid_override`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bim_doc::{Document, Entity, EntityId, Op, Value};
use bim_geom::Point3;
use bim_schema::KindRegistry;

use crate::material::MaterialDef;
use crate::phase::own_lifecycle;
use crate::{
    entity_name, CurtainWallGeom, Element, GeometryDiagnostic, Mesh, Model, RoofGeom, Session,
    SlabGeom, StairGeom, WallGeom,
};

/// 4×4 column-major identity matrix.
pub(crate) const MAT4_IDENTITY: [f64; 16] = [
    1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 0.0,
    0.0, 0.0, 0.0, 1.0,
];

/// Parses an optional 16-element column-major finite matrix (`identity` when `None`).
pub(crate) fn parse_transform_opt(v: Option<&Value>) -> Option<[f64; 16]> {
    match v {
        None => Some(MAT4_IDENTITY),
        Some(Value::List(items)) if items.len() == 16 => {
            let mut m = [0.0; 16];
            for (i, item) in items.iter().enumerate() {
                match item {
                    Value::Num(x) if x.is_finite() => m[i] = *x,
                    _ => return None,
                }
            }
            Some(m)
        }
        Some(_) => None,
    }
}

/// Column-major 4×4 matrix product `a · b`.
pub(crate) fn mat4_mul(a: &[f64; 16], b: &[f64; 16]) -> [f64; 16] {
    let mut out = [0.0; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[col * 4 + k]).sum();
        }
    }
    out
}

/// Column-major translation matrix along world Z by `dz`.
pub(crate) fn mat4_translate_z(dz: f64) -> [f64; 16] {
    let mut m = MAT4_IDENTITY;
    m[14] = dz;
    m
}

/// Determinant of the upper-left 3×3 linear part of a column-major 4×4 matrix.
pub(crate) fn mat4_det3(m: &[f64; 16]) -> f64 {
    m[0] * (m[5] * m[10] - m[9] * m[6])
        - m[4] * (m[1] * m[10] - m[9] * m[2])
        + m[8] * (m[1] * m[6] - m[5] * m[2])
}

/// Applies column-major 4×4 matrix `m` to every vertex in `mesh`, flipping triangle winding when
/// `det3(m) < 0` so outward orientation is preserved.
pub(crate) fn transform_mesh(mesh: &mut Mesh, m: &[f64; 16]) {
    if *m == MAT4_IDENTITY {
        return;
    }
    for p in &mut mesh.positions {
        let w = m[3] * p.x + m[7] * p.y + m[11] * p.z + m[15];
        let w = if w != 0.0 && w.is_finite() { w } else { 1.0 };
        let nx = (m[0] * p.x + m[4] * p.y + m[8] * p.z + m[12]) / w;
        let ny = (m[1] * p.x + m[5] * p.y + m[9] * p.z + m[13]) / w;
        let nz = (m[2] * p.x + m[6] * p.y + m[10] * p.z + m[14]) / w;
        *p = Point3::new(nx, ny, nz);
    }
    if mat4_det3(m) < 0.0 {
        for tri in &mut mesh.triangles {
            tri.swap(1, 2);
        }
    }
}

/// Interns `def` into `mats`, returning its dense palette index.
pub(crate) fn intern_material(mats: &mut Vec<MaterialDef>, def: &MaterialDef) -> u32 {
    if let Some(pos) = mats.iter().position(|m| m == def) {
        return pos as u32;
    }
    let idx = mats.len() as u32;
    mats.push(def.clone());
    idx
}

/// Remaps `mesh.material_ids` and `mesh.parts` from `src_mats` into `dst_mats`.
pub(crate) fn remap_mesh_materials(
    mesh: &mut Mesh,
    src_mats: &[MaterialDef],
    dst_mats: &mut Vec<MaterialDef>,
) {
    let map: Vec<u32> = src_mats.iter().map(|d| intern_material(dst_mats, d)).collect();
    for m in &mut mesh.material_ids {
        *m = map.get(*m as usize).copied().unwrap_or(0);
    }
    for p in &mut mesh.parts {
        p.material_id = map.get(p.material_id as usize).copied().unwrap_or(0);
    }
}

/// Returns the set of entity IDs that belong to any `AssemblyDefinition.members` (including
/// hosted dependent children such as `Opening`, `SlabOpening`, `RoofOpening`, `RoofPlane`,
/// `StairFlight`, `StairLanding`). These template entities are excluded from direct top-level
/// compilation and only appear when instantiated via an `AssemblyInstance`.
pub fn template_member_ids(doc: &Document) -> BTreeSet<EntityId> {
    let mut ids = BTreeSet::new();
    for e in doc.entities() {
        if e.kind == "AssemblyDefinition" {
            if let Some(Value::List(items)) = e.props.get("members") {
                for item in items {
                    if let Value::Ref(mid) = item {
                        if doc.get(*mid).is_some() {
                            ids.insert(*mid);
                        }
                    }
                }
            }
        }
    }
    if ids.is_empty() {
        return ids;
    }
    include_hosted_children(doc, &mut ids);
    ids
}

fn include_hosted_children(doc: &Document, member_ids: &mut BTreeSet<EntityId>) {
    loop {
        let mut added = Vec::new();
        for e in doc.entities() {
            if member_ids.contains(&e.id) {
                continue;
            }
            let parent_key = match e.kind.as_str() {
                "Opening" | "SlabOpening" | "RoofOpening" | "Foundation" => Some("host"),
                "RoofPlane" => Some("roof"),
                "StairFlight" | "StairLanding" | "Railing" => Some("stair"),
                _ => None,
            };
            if let Some(pk) = parent_key {
                if let Some(Value::Ref(pid)) = e.props.get(pk) {
                    if member_ids.contains(pid) {
                        added.push(e.id);
                    }
                }
            }
        }
        if added.is_empty() {
            break;
        }
        member_ids.extend(added);
    }
}

/// True iff `doc` contains at least one `AssemblyDefinition` or `AssemblyInstance`.
pub fn has_assemblies(doc: &Document) -> bool {
    doc.entities()
        .any(|e| e.kind == "AssemblyDefinition" || e.kind == "AssemblyInstance")
}

/// Expands all top-level `AssemblyInstance` entities in `doc` into `model`.
///
/// Emits structured [`GeometryDiagnostic`] entries on missing/cyclic definitions, invalid
/// transforms, invalid levels, or malformed/invalid overrides. Never mutates `doc` or any
/// template entity.
pub fn expand_assemblies(
    doc: &Document,
    kinds: &KindRegistry,
    model: &mut Model,
    template_ids: &BTreeSet<EntityId>,
) {
    let mut top_instances: Vec<(String, &Entity)> = doc
        .entities()
        .filter(|e| e.kind == "AssemblyInstance" && !template_ids.contains(&e.id))
        .map(|e| (entity_name(e), e))
        .collect();
    top_instances.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.id.cmp(&b.1.id)));

    // Also diagnose cyclic AssemblyDefinition graphs even if no top-level instance triggers them.
    if top_instances.is_empty() {
        detect_def_cycles_without_instances(doc, model);
        return;
    }

    // Build shared resource-entity list (non-template non-solid entities such as Level, Material,
    // WallType, Product, Phase, DesignOption, MepSystem, Shape definitions, etc.).
    let resource_entities: Vec<&Entity> = doc
        .entities()
        .filter(|e| !template_ids.contains(&e.id) && e.kind != "AssemblyInstance" && is_resource_kind(&e.kind))
        .collect();

    let mut host_names: BTreeMap<String, EntityId> = BTreeMap::new();
    for e in doc.entities() {
        host_names.entry(entity_name(e)).or_insert(e.id);
    }

    let mut expanded_any = false;
    for (inst_name, inst) in top_instances {
        let mut active_defs = BTreeSet::new();
        expand_instance(
            doc,
            kinds,
            &resource_entities,
            &host_names,
            inst,
            inst.id,
            &MAT4_IDENTITY,
            &inst_name,
            &mut active_defs,
            model,
        );
        expanded_any = true;
    }

    if expanded_any {
        model.elements.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        model.walls.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        model.slabs.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        model.stairs.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        model.curtain_walls.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        model.roofs.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    }
}

fn is_resource_kind(kind: &str) -> bool {
    matches!(
        kind,
        "Level"
            | "Material"
            | "WallType"
            | "Product"
            | "Phase"
            | "DesignOption"
            | "MepSystem"
            | "ComponentDefinition"
            | "Shape"
            | "Grid"
            | "Site"
            | "AssemblyDefinition"
    )
}

fn detect_def_cycles_without_instances(doc: &Document, model: &mut Model) {
    let mut defs: Vec<(String, &Entity)> = doc
        .entities()
        .filter(|e| e.kind == "AssemblyDefinition")
        .map(|e| (entity_name(e), e))
        .collect();
    defs.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.id.cmp(&b.1.id)));

    fn dfs(
        doc: &Document,
        def_id: EntityId,
        visiting: &mut BTreeSet<EntityId>,
        visited: &mut BTreeSet<EntityId>,
        model: &mut Model,
    ) {
        if visited.contains(&def_id) {
            return;
        }
        let Some(def) = doc.get(def_id).filter(|e| e.kind == "AssemblyDefinition") else {
            return;
        };
        if !visiting.insert(def_id) {
            model.diagnostics.push(GeometryDiagnostic {
                entity: entity_name(def),
                code: "geom.cyclic_assembly".to_string(),
                prop: Some("members".to_string()),
                message: format!("AssemblyDefinition `{}` participates in a cycle", entity_name(def)),
            });
            return;
        }
        if let Some(Value::List(items)) = def.props.get("members") {
            for item in items {
                if let Value::Ref(mid) = item {
                    if let Some(m) = doc.get(*mid) {
                        if m.kind == "AssemblyInstance" {
                            if let Some(Value::Ref(child_def)) = m.props.get("definition") {
                                dfs(doc, *child_def, visiting, visited, model);
                            }
                        } else if m.kind == "AssemblyDefinition" {
                            dfs(doc, m.id, visiting, visited, model);
                        }
                    }
                }
            }
        }
        visiting.remove(&def_id);
        visited.insert(def_id);
    }

    let mut visited = BTreeSet::new();
    for (_, def) in defs {
        let mut visiting = BTreeSet::new();
        dfs(doc, def.id, &mut visiting, &mut visited, model);
    }
}

#[allow(clippy::too_many_arguments)]
fn expand_instance(
    doc: &Document,
    kinds: &KindRegistry,
    resource_entities: &[&Entity],
    host_names: &BTreeMap<String, EntityId>,
    inst: &Entity,
    top_inst_id: EntityId,
    parent_mat: &[f64; 16],
    prefix: &str,
    active_defs: &mut BTreeSet<EntityId>,
    model: &mut Model,
) {
    let inst_name = entity_name(inst);
    let inst_lc = own_lifecycle(inst);

    let def_id = match inst.props.get("definition") {
        Some(Value::Ref(id)) => *id,
        _ => {
            model.diagnostics.push(GeometryDiagnostic {
                entity: inst_name,
                code: "geom.missing_assembly_def".to_string(),
                prop: Some("definition".to_string()),
                message: "AssemblyInstance is missing a valid `definition` Ref".to_string(),
            });
            return;
        }
    };
    let Some(def) = doc.get(def_id).filter(|e| e.kind == "AssemblyDefinition") else {
        model.diagnostics.push(GeometryDiagnostic {
            entity: inst_name.clone(),
            code: "geom.missing_assembly_def".to_string(),
            prop: Some("definition".to_string()),
            message: format!("AssemblyInstance `{inst_name}` references missing or non-AssemblyDefinition entity"),
        });
        return;
    };

    if !active_defs.insert(def_id) {
        model.diagnostics.push(GeometryDiagnostic {
            entity: inst_name.clone(),
            code: "geom.cyclic_assembly".to_string(),
            prop: Some("definition".to_string()),
            message: format!(
                "AssemblyInstance `{inst_name}` forms a cyclic reference through AssemblyDefinition `{}`",
                entity_name(def)
            ),
        });
        return;
    }

    let Some(local_mat) = parse_transform_opt(inst.props.get("transform")) else {
        active_defs.remove(&def_id);
        model.diagnostics.push(GeometryDiagnostic {
            entity: inst_name.clone(),
            code: "geom.invalid_transform".to_string(),
            prop: Some("transform".to_string()),
            message: format!("AssemblyInstance `{inst_name}` has invalid `transform` (expected 16 finite numbers)"),
        });
        return;
    };

    let level_z = match inst.props.get("level") {
        None => 0.0,
        Some(Value::Ref(lid)) => match doc.get(*lid).filter(|e| e.kind == "Level") {
            Some(lvl) => match lvl.props.get("elevation") {
                Some(Value::Num(z)) if z.is_finite() => *z,
                _ => {
                    model.diagnostics.push(GeometryDiagnostic {
                        entity: inst_name.clone(),
                        code: "geom.invalid_level".to_string(),
                        prop: Some("level".to_string()),
                        message: format!("AssemblyInstance `{inst_name}` level has no finite `elevation`"),
                    });
                    0.0
                }
            },
            None => {
                model.diagnostics.push(GeometryDiagnostic {
                    entity: inst_name.clone(),
                    code: "geom.invalid_level".to_string(),
                    prop: Some("level".to_string()),
                    message: format!("AssemblyInstance `{inst_name}` references missing or invalid `level`"),
                });
                0.0
            }
        },
        Some(_) => {
            model.diagnostics.push(GeometryDiagnostic {
                entity: inst_name.clone(),
                code: "geom.invalid_level".to_string(),
                prop: Some("level".to_string()),
                message: format!("AssemblyInstance `{inst_name}` prop `level` must be a Ref Level"),
            });
            0.0
        }
    };

    let inst_mat = mat4_mul(&mat4_translate_z(level_z), &local_mat);
    let world_mat = mat4_mul(parent_mat, &inst_mat);
    let vol_scale = mat4_det3(&world_mat).abs();

    let mut direct_ids: BTreeSet<EntityId> = BTreeSet::new();
    let mut nested_insts: Vec<(String, &Entity)> = Vec::new();
    if let Some(Value::List(items)) = def.props.get("members") {
        for item in items {
            let Value::Ref(mid) = item else { continue };
            let Some(m) = doc.get(*mid) else { continue };
            if m.kind == "AssemblyInstance" {
                nested_insts.push((entity_name(m), m));
            } else if m.kind == "AssemblyDefinition" {
                // Direct self/def reference inside members -> cycle check diagnostic.
                if active_defs.contains(&m.id) {
                    model.diagnostics.push(GeometryDiagnostic {
                        entity: inst_name.clone(),
                        code: "geom.cyclic_assembly".to_string(),
                        prop: Some("members".to_string()),
                        message: format!("AssemblyDefinition `{}` contains cyclic member `{}`", entity_name(def), entity_name(m)),
                    });
                }
            } else {
                direct_ids.insert(*mid);
            }
        }
    }
    include_hosted_children(doc, &mut direct_ids);

    // Deterministic remap of direct member ids -> derived ids scoped to `prefix`.
    let mut id_remap: BTreeMap<EntityId, EntityId> = BTreeMap::new();
    let mut member_lookup: BTreeMap<String, EntityId> = BTreeMap::new();
    let mut member_entities: Vec<(String, &Entity)> = direct_ids
        .iter()
        .filter_map(|id| doc.get(*id).map(|e| (entity_name(e), e)))
        .collect();
    member_entities.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.id.cmp(&b.1.id)));

    for (mname, ment) in &member_entities {
        let derived_name = format!("{prefix}/{mname}");
        let derived_id = EntityId::derive(&format!("asm:{derived_name}"));
        id_remap.insert(ment.id, derived_id);
        member_lookup.insert(mname.clone(), ment.id);
        member_lookup.insert(ment.id.to_string(), ment.id);
    }

    // Build isolated mini-document with shared resource entities + cloned direct members.
    let mut mini_doc = Document::new();
    for &res in resource_entities {
        if id_remap.contains_key(&res.id) {
            continue;
        }
        let _ = mini_doc.apply(Op::Create {
            id: res.id,
            kind: res.kind.clone(),
        });
        for (k, v) in &res.props {
            let _ = mini_doc.apply(Op::Set {
                id: res.id,
                key: k.clone(),
                value: v.clone(),
            });
        }
    }

    for (mname, ment) in &member_entities {
        let derived_id = id_remap[&ment.id];
        let derived_name = format!("{prefix}/{mname}");
        let _ = mini_doc.apply(Op::Create {
            id: derived_id,
            kind: ment.kind.clone(),
        });
        for (k, v) in &ment.props {
            if k == "_name" {
                continue;
            }
            let remapped = remap_value_refs(v, &id_remap);
            let _ = mini_doc.apply(Op::Set {
                id: derived_id,
                key: k.clone(),
                value: remapped,
            });
        }
        let _ = mini_doc.apply(Op::Set {
            id: derived_id,
            key: "_name".to_string(),
            value: Value::Text(derived_name),
        });
    }

    // Apply per-instance overrides strictly inside `mini_doc` (isolated from template & siblings).
    if let Some(ov_val) = inst.props.get("overrides") {
        match ov_val {
            Value::List(items) => {
                for item in items {
                    let Value::Text(spec) = item else {
                        model.diagnostics.push(GeometryDiagnostic {
                            entity: inst_name.clone(),
                            code: "geom.assembly.invalid_override".to_string(),
                            prop: Some("overrides".to_string()),
                            message: format!("AssemblyInstance `{inst_name}` has non-text override entry"),
                        });
                        continue;
                    };
                    apply_override(
                        doc,
                        kinds,
                        host_names,
                        &member_lookup,
                        &id_remap,
                        &inst_name,
                        spec,
                        &mut mini_doc,
                        model,
                    );
                }
            }
            _ => {
                model.diagnostics.push(GeometryDiagnostic {
                    entity: inst_name.clone(),
                    code: "geom.assembly.invalid_override".to_string(),
                    prop: Some("overrides".to_string()),
                    message: format!("AssemblyInstance `{inst_name}` prop `overrides` must be List[Text]"),
                });
            }
        }
    }

    // Compile the isolated mini-document.
    if !member_entities.is_empty() {
        let mini_model = Session::from_document_with_kinds(&mini_doc, kinds).model();

        // Track only ids that actually belong to this assembly's cloned members.
        let derived_set: BTreeSet<EntityId> = id_remap.values().copied().collect();
        let mut self_remap: BTreeMap<EntityId, EntityId> = BTreeMap::new();
        for &did in &derived_set {
            self_remap.insert(did, did);
        }

        // Merge intra-assembly intentional exclusions (e.g. Opening inside Wall, joined walls).
        if !mini_model.host_interface_graph.edges.is_empty() {
            Arc::make_mut(&mut model.host_interface_graph)
                .merge_edges_remapped(&mini_model.host_interface_graph, &self_remap);
        }

        for el in &mini_model.elements {
            if !derived_set.contains(&el.id) {
                continue;
            }
            let mut mesh = el.mesh.clone();
            transform_mesh(&mut mesh, &world_mat);
            remap_mesh_materials(&mut mesh, &mini_model.materials, &mut model.materials);

            let member_lc = mini_model
                .lifecycle
                .elements
                .get(&el.id)
                .copied()
                .unwrap_or_default();
            let eff_lc = member_lc.with_fallback(inst_lc);

            model.elements.push(Element {
                id: el.id,
                name: el.name.clone(),
                kind: el.kind.clone(),
                mesh,
            });
            model.element_origins.insert(el.id, top_inst_id);
            model.lifecycle.set_element(el.id, eff_lc);
        }

        for w in &mini_model.walls {
            if !derived_set.contains(&w.id) {
                continue;
            }
            let mut wg: WallGeom = w.clone();
            wg.volume *= vol_scale;
            for l in &mut wg.layers {
                l.volume *= vol_scale;
            }
            model.walls.push(wg);
        }
        for s in &mini_model.slabs {
            if !derived_set.contains(&s.id) {
                continue;
            }
            let mut sg: SlabGeom = s.clone();
            sg.volume *= vol_scale;
            model.slabs.push(sg);
        }
        for s in &mini_model.stairs {
            if !derived_set.contains(&s.id) {
                continue;
            }
            let mut st: StairGeom = s.clone();
            st.volume *= vol_scale;
            model.stairs.push(st);
        }
        for c in &mini_model.curtain_walls {
            if !derived_set.contains(&c.id) {
                continue;
            }
            let mut cw: CurtainWallGeom = c.clone();
            cw.volume *= vol_scale;
            model.curtain_walls.push(cw);
        }
        for r in &mini_model.roofs {
            if !derived_set.contains(&r.id) {
                continue;
            }
            let mut rg: RoofGeom = r.clone();
            rg.volume *= vol_scale;
            model.roofs.push(rg);
        }
        for d in mini_model.diagnostics {
            if derived_set.iter().any(|id| mini_doc.get(*id).is_some_and(|e| entity_name(e) == d.entity)) {
                model.diagnostics.push(d);
            }
        }
    }

    // Recurse into nested AssemblyInstance members.
    nested_insts.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
    for (child_name, child_inst) in nested_insts {
        let child_prefix = format!("{prefix}/{child_name}");
        expand_instance(
            doc,
            kinds,
            resource_entities,
            host_names,
            child_inst,
            top_inst_id,
            &world_mat,
            &child_prefix,
            active_defs,
            model,
        );
    }

    active_defs.remove(&def_id);
}

fn remap_value_refs(val: &Value, id_remap: &BTreeMap<EntityId, EntityId>) -> Value {
    match val {
        Value::Ref(id) => Value::Ref(id_remap.get(id).copied().unwrap_or(*id)),
        Value::List(items) => Value::List(items.iter().map(|v| remap_value_refs(v, id_remap)).collect()),
        other => other.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_override(
    host_doc: &Document,
    kinds: &KindRegistry,
    host_names: &BTreeMap<String, EntityId>,
    member_lookup: &BTreeMap<String, EntityId>,
    id_remap: &BTreeMap<EntityId, EntityId>,
    inst_name: &str,
    spec: &str,
    mini_doc: &mut Document,
    model: &mut Model,
) {
    let fail = |model: &mut Model, msg: String| {
        model.diagnostics.push(GeometryDiagnostic {
            entity: inst_name.to_string(),
            code: "geom.assembly.invalid_override".to_string(),
            prop: Some("overrides".to_string()),
            message: msg,
        });
    };

    let Some((member_raw, rest)) = spec.split_once(':') else {
        fail(model, format!("invalid override `{spec}`: expected `<member>:<key>=<value>`"));
        return;
    };
    let Some((key_raw, val_raw)) = rest.split_once('=') else {
        fail(model, format!("invalid override `{spec}`: expected `<member>:<key>=<value>`"));
        return;
    };
    let member_name = member_raw.trim();
    let key = key_raw.trim();
    let val_str = val_raw.trim();
    if member_name.is_empty() || key.is_empty() {
        fail(model, format!("invalid override `{spec}`: empty member or property name"));
        return;
    }
    if key.starts_with('_') {
        fail(model, format!("invalid override `{spec}`: reserved property `{key}` cannot be overridden"));
        return;
    }

    let Some(&orig_id) = member_lookup.get(member_name) else {
        fail(model, format!("invalid override `{spec}`: member `{member_name}` is not in assembly definition"));
        return;
    };
    let Some(&derived_id) = id_remap.get(&orig_id) else {
        fail(model, format!("invalid override `{spec}`: member `{member_name}` could not be remapped"));
        return;
    };
    let Some(ent) = mini_doc.get(derived_id) else {
        fail(model, format!("invalid override `{spec}`: member `{member_name}` missing in instance"));
        return;
    };
    let kind = ent.kind.clone();
    let existing_prop = ent.props.get(key).cloned();

    let parsed = match parse_override_value(val_str, host_doc, host_names, id_remap, existing_prop.as_ref()) {
        Ok(v) => v,
        Err(reason) => {
            fail(model, format!("invalid override `{spec}`: {reason}"));
            return;
        }
    };

    if let Err(err) = kinds.check_author_set(&kind, key, &parsed) {
        fail(model, format!("invalid override `{spec}`: {err}"));
        return;
    }

    let _ = mini_doc.apply(Op::Set {
        id: derived_id,
        key: key.to_string(),
        value: parsed,
    });
}

fn parse_override_value(
    raw: &str,
    host_doc: &Document,
    host_names: &BTreeMap<String, EntityId>,
    id_remap: &BTreeMap<EntityId, EntityId>,
    existing_prop: Option<&Value>,
) -> Result<Value, String> {
    let resolve_ref = |s: &str| -> EntityId {
        let orig = host_names.get(s).copied().unwrap_or_else(|| EntityId::parse(s));
        id_remap.get(&orig).copied().unwrap_or(orig)
    };

    if let Some(target) = raw.strip_prefix("ref:") {
        let name = target.trim();
        if name.is_empty() {
            return Err("empty ref target".to_string());
        }
        return Ok(Value::Ref(resolve_ref(name)));
    }
    if raw.starts_with('{') {
        if let Some(inner) = raw.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            if let Some((k, v)) = inner.split_once(':') {
                let k = k.trim().trim_matches('"');
                let v = v.trim().trim_matches('"');
                if k == "ref" && !v.is_empty() {
                    return Ok(Value::Ref(resolve_ref(v)));
                }
            }
        }
        return Err(format!("malformed ref object `{raw}`"));
    }
    if matches!(existing_prop, Some(Value::Ref(_))) {
        if host_names.contains_key(raw) {
            return Ok(Value::Ref(resolve_ref(raw)));
        }
    }
    if raw == "true" {
        return Ok(Value::Bool(true));
    }
    if raw == "false" {
        return Ok(Value::Bool(false));
    }
    if raw.starts_with('[') && raw.ends_with(']') {
        let inner = raw[1..raw.len() - 1].trim();
        if inner.is_empty() {
            return Ok(Value::List(Vec::new()));
        }
        let mut items = Vec::new();
        for part in inner.split(',') {
            items.push(parse_override_value(part.trim(), host_doc, host_names, id_remap, None)?);
        }
        return Ok(Value::List(items));
    }
    let lower = raw.to_ascii_lowercase();
    if matches!(lower.as_str(), "nan" | "+nan" | "-nan" | "inf" | "+inf" | "-inf" | "infinity" | "+infinity" | "-infinity") {
        return Err(format!("non-finite number `{raw}`"));
    }
    if let Ok(n) = raw.parse::<f64>() {
        if !n.is_finite() {
            return Err(format!("non-finite number `{raw}`"));
        }
        return Ok(Value::Num(n));
    }
    if let Some(stripped) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return Ok(Value::Text(stripped.to_string()));
    }
    // Check if the bare string names a resource entity in host_doc (e.g. `material=MatRed`).
    if let Some(&eid) = host_names.get(raw) {
        if let Some(ent) = host_doc.get(eid) {
            if matches!(ent.kind.as_str(), "Material" | "WallType" | "Product" | "Level" | "Phase" | "DesignOption") {
                return Ok(Value::Ref(resolve_ref(raw)));
            }
        }
    }
    Ok(Value::Text(raw.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::Op;

    fn set(doc: &mut Document, id: EntityId, key: &str, value: Value) {
        doc.apply(Op::Set { id, key: key.into(), value }).unwrap();
    }

    fn create(doc: &mut Document, seed: &str, kind: &str, props: &[(&str, Value)]) -> EntityId {
        let id = EntityId::derive(seed);
        doc.apply(Op::Create { id, kind: kind.into() }).unwrap();
        set(doc, id, "_name", Value::Text(seed.into()));
        for (k, v) in props {
            set(doc, id, k, v.clone());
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
    fn assembly_instances_expand_with_isolated_overrides() {
        let mut doc = Document::new();
        let l0 = create(&mut doc, "L0", "Level", &[("elevation", Value::Num(0.0))]);
        let l1 = create(&mut doc, "L1", "Level", &[("elevation", Value::Num(3.0))]);
        let l2 = create(&mut doc, "L2", "Level", &[("elevation", Value::Num(6.0))]);
        let m_a = create(&mut doc, "MatA", "Material", &[("name", Value::Text("Concrete".into()))]);
        let m_b = create(&mut doc, "MatB", "Material", &[("name", Value::Text("Steel".into()))]);
        let col = create(&mut doc, "Col", "Column", &[
            ("x", Value::Num(0.0)),
            ("y", Value::Num(0.0)),
            ("base", Value::Ref(l0)),
            ("top", Value::Ref(l1)),
            ("section_b", Value::Num(0.3)),
            ("section_h", Value::Num(0.3)),
            ("material", Value::Ref(m_a)),
        ]);
        let def = create(&mut doc, "ModDef", "AssemblyDefinition", &[
            ("name", Value::Text("Module".into())),
            ("members", Value::List(vec![Value::Ref(col)])),
        ]);
        let _ia = create(&mut doc, "InstA", "AssemblyInstance", &[
            ("definition", Value::Ref(def)),
            ("transform", translate(10.0, 0.0, 0.0)),
            ("overrides", Value::List(vec![
                Value::Text("Col:section_b=0.6".into()),
                Value::Text("Col:material=MatB".into()),
            ])),
        ]);
        let _ib = create(&mut doc, "InstB", "AssemblyInstance", &[
            ("definition", Value::Ref(def)),
            ("level", Value::Ref(l2)),
            ("transform", translate(20.0, 0.0, 0.0)),
        ]);

        let model = Model::compile(&doc);
        // Template `Col` must NOT appear at the origin.
        assert!(model.elements.iter().all(|e| e.name != "Col"));
        assert_eq!(model.elements.len(), 2);

        let ea = model.elements.iter().find(|e| e.name == "InstA/Col").unwrap();
        let eb = model.elements.iter().find(|e| e.name == "InstB/Col").unwrap();
        // InstA has section_b=0.6, section_h=0.3, h=3.0 => volume 0.54.
        assert!((ea.mesh.volume() - 0.54).abs() < 1e-6, "ea vol = {}", ea.mesh.volume());
        let (lo_a, hi_a) = ea.mesh.bounds().unwrap();
        assert!((lo_a.x - 9.7).abs() < 1e-6 && (hi_a.x - 10.3).abs() < 1e-6);
        assert!((lo_a.z - 0.0).abs() < 1e-6 && (hi_a.z - 3.0).abs() < 1e-6);
        // InstA material must be MatB (Steel).
        let mat_a = &model.materials[ea.mesh.parts[0].material_id as usize];
        assert_eq!(mat_a.id, Some(m_b));

        // InstB stays isolated: section_b=0.3, h=3.0 => volume 0.27, shifted to L2 (z=6..9).
        assert!((eb.mesh.volume() - 0.27).abs() < 1e-6, "eb vol = {}", eb.mesh.volume());
        let (lo_b, hi_b) = eb.mesh.bounds().unwrap();
        assert!((lo_b.x - 19.85).abs() < 1e-6 && (hi_b.x - 20.15).abs() < 1e-6);
        assert!((lo_b.z - 6.0).abs() < 1e-6 && (hi_b.z - 9.0).abs() < 1e-6);
        let mat_b = &model.materials[eb.mesh.parts[0].material_id as usize];
        assert_eq!(mat_b.id, Some(m_a));

        // Template entity itself was never mutated.
        assert_eq!(doc.get(col).unwrap().props.get("section_b"), Some(&Value::Num(0.3)));
        assert_eq!(doc.get(col).unwrap().props.get("material"), Some(&Value::Ref(m_a)));
        assert!(model.diagnostics.is_empty(), "{:?}", model.diagnostics);
    }

    #[test]
    fn cyclic_and_invalid_assemblies_emit_diagnostics() {
        let mut doc = Document::new();
        let def_a = create(&mut doc, "DefA", "AssemblyDefinition", &[("name", Value::Text("A".into())), ("members", Value::List(vec![]))]);
        let def_b = create(&mut doc, "DefB", "AssemblyDefinition", &[("name", Value::Text("B".into())), ("members", Value::List(vec![]))]);
        let inst_b = create(&mut doc, "InstB", "AssemblyInstance", &[("definition", Value::Ref(def_b)), ("transform", translate(0.0, 0.0, 0.0))]);
        let inst_a = create(&mut doc, "InstA", "AssemblyInstance", &[("definition", Value::Ref(def_a)), ("transform", translate(0.0, 0.0, 0.0))]);
        set(&mut doc, def_a, "members", Value::List(vec![Value::Ref(inst_b)]));
        set(&mut doc, def_b, "members", Value::List(vec![Value::Ref(inst_a)]));

        let model = Model::compile(&doc);
        assert!(
            model.diagnostics.iter().any(|d| d.code == "geom.cyclic_assembly"),
            "expected cyclic diagnostic, got {:?}",
            model.diagnostics
        );
    }

    #[test]
    fn invalid_override_emits_diagnostic() {
        let mut doc = Document::new();
        let l0 = create(&mut doc, "L0", "Level", &[("elevation", Value::Num(0.0))]);
        let l1 = create(&mut doc, "L1", "Level", &[("elevation", Value::Num(3.0))]);
        let col = create(&mut doc, "Col", "Column", &[
            ("x", Value::Num(0.0)),
            ("y", Value::Num(0.0)),
            ("base", Value::Ref(l0)),
            ("top", Value::Ref(l1)),
            ("section_b", Value::Num(0.3)),
            ("section_h", Value::Num(0.3)),
        ]);
        let def = create(&mut doc, "Def", "AssemblyDefinition", &[
            ("name", Value::Text("D".into())),
            ("members", Value::List(vec![Value::Ref(col)])),
        ]);
        let _inst = create(&mut doc, "Inst", "AssemblyInstance", &[
            ("definition", Value::Ref(def)),
            ("transform", translate(0.0, 0.0, 0.0)),
            ("overrides", Value::List(vec![
                Value::Text("bad_syntax".into()),
                Value::Text("Col:section_b=nan".into()),
                Value::Text("Missing:section_b=0.5".into()),
            ])),
        ]);
        let model = Model::compile(&doc);
        let count = model.diagnostics.iter().filter(|d| d.code == "geom.assembly.invalid_override").count();
        assert_eq!(count, 3, "{:?}", model.diagnostics);
    }
}
