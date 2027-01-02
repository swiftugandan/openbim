//! Extension kind solids and optional custom `geometry-provider` hook (spec/schema.md,
//! "Extension kinds" and "Derived geometry rules"; spec/plugins.md, `geometry-provider`).
//!
//! * `box`: axis-aligned cuboid centred at `centre` with edge lengths `size` along x, y, z.
//! * `segment`: round 16-gon prism from `from` to `to` with `diameter`, reusing
//!   [`crate::segment::segment_mesh`].
//! * Custom provider (`GeometryProvider`): optional host hook (e.g. a WASM `geometry-provider`
//!   component in `bim-plugin`) supplying custom multi-material 3D meshes and typed 2D vector IR
//!   JSON symbology for extension kinds.
//!
//! Each coordinate, size or diameter entry is a prop name or a number literal; a template solid
//! exists only when every named prop is present (as a finite number) and all extents are strictly
//! positive.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::Arc;

use bim_doc::{Document, Entity, EntityId, Value};
use bim_geom::Point3;
use bim_schema::{Geometry, Term};

use crate::build::{Built, Cx, Quantities};
use crate::material::{self, MaterialDef, PartRole, TextureKind};
use crate::segment::{segment_mesh, Section};
use crate::{entity_name, Mesh};

/// Raw multi-material mesh returned by a custom geometry provider (matching `openbim:trade@1.0.0`'s
/// `mesh-data` record).
#[derive(Debug, Clone, PartialEq)]
pub struct CustomMeshData {
    /// Flat `[x0, y0, z0, x1, y1, z1, ...]` vertex positions in metres.
    pub positions: Vec<f32>,
    /// Flat `[nx0, ny0, nz0, ...]` normals (empty or matching `positions.len()`).
    pub normals: Vec<f32>,
    /// Flat triangle vertex indices `[i0, i1, i2, ...]`.
    pub indices: Vec<u32>,
    /// Optional per-triangle material ids (empty or matching `indices.len() / 3`).
    pub material_ids: Vec<u32>,
}

/// Optional provider hook supplying custom 3D multi-material meshes and 2D vector IR symbology
/// for extension kinds (spec/plugins.md, `geometry-provider`).
pub trait GeometryProvider: Send + Sync {
    /// Returns `true` if this provider handles extension kind `kind` (e.g. `"widget:Tower"`).
    fn supports_kind(&self, _kind: &str) -> bool {
        true
    }

    /// Builds a custom multi-material 3D mesh for extension entity `entity`.
    /// Returns `None` to fall back to the manifest's `box`/`segment` template.
    fn build_mesh(&self, name: &str, entity: &Entity, props_json: &str) -> Option<Result<CustomMeshData, String>>;

    /// Returns typed `bim-draw` vector IR JSON primitives for `entity` in `view_kind`
    /// (`"plan"`, `"section"`, or `"elevation"`).
    fn draw_2d(
        &self,
        _name: &str,
        _entity: &Entity,
        _props_json: &str,
        _view_kind: &str,
    ) -> Option<Result<String, String>> {
        None
    }
}

/// `Arc<dyn GeometryProvider>` wrapper usable as a `bim-incr` input value (compared by pointer identity).
#[derive(Clone)]
pub struct ProviderHandle(pub Arc<dyn GeometryProvider>);

impl PartialEq for ProviderHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for ProviderHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProviderHandle")
    }
}

thread_local! {
    static ACTIVE_PROVIDER: RefCell<Option<Arc<dyn GeometryProvider>>> = const { RefCell::new(None) };
}

/// Returns the thread-local active [`GeometryProvider`], if any.
pub fn active_geometry_provider() -> Option<Arc<dyn GeometryProvider>> {
    ACTIVE_PROVIDER.with(|slot| slot.borrow().clone())
}

/// Sets (or clears) the thread-local active [`GeometryProvider`], returning the previous value.
pub fn set_active_geometry_provider(provider: Option<Arc<dyn GeometryProvider>>) -> Option<Arc<dyn GeometryProvider>> {
    ACTIVE_PROVIDER.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), provider))
}

/// Runs `f` with `provider` installed as the thread-local active [`GeometryProvider`], restoring
/// the previous provider on exit (even across panics).
pub fn with_geometry_provider<R>(provider: Arc<dyn GeometryProvider>, f: impl FnOnce() -> R) -> R {
    struct Guard(Option<Arc<dyn GeometryProvider>>);
    impl Drop for Guard {
        fn drop(&mut self) {
            set_active_geometry_provider(self.0.take());
        }
    }
    let _guard = Guard(set_active_geometry_provider(Some(provider)));
    f()
}

/// Evaluates a geometry template entry against `e`'s own props.
fn eval_term(e: &Entity, term: &Term) -> Option<f64> {
    match term {
        Term::Num(x) => x.is_finite().then_some(*x),
        Term::Prop(name) => match e.props.get(name) {
            Some(Value::Num(x)) if x.is_finite() => Some(*x),
            _ => None,
        },
    }
}

fn eval_vec3(e: &Entity, terms: &[Term; 3]) -> Option<[f64; 3]> {
    Some([eval_term(e, &terms[0])?, eval_term(e, &terms[1])?, eval_term(e, &terms[2])?])
}

/// Encodes `entity.props` as canonical JSON matching `bim-plugin`'s `EngineContext::props_json`
/// (keys sorted by `BTreeMap`, `Ref` encoded as `{"ref": "<name>"}`).
pub fn entity_props_json(entity: &Entity, name_of: impl Fn(EntityId) -> String) -> String {
    let mut out = String::from("{");
    for (i, (k, v)) in entity.props.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_json_str(&mut out, k);
        out.push(':');
        write_value_json(&mut out, v, &name_of);
    }
    out.push('}');
    out
}

/// Encodes `entity.props` using `doc` to resolve `Ref` target names.
pub fn entity_props_json_in_doc(doc: &Document, entity: &Entity) -> String {
    entity_props_json(entity, |id| {
        doc.get(id)
            .map(entity_name)
            .unwrap_or_else(|| id.to_string())
    })
}

fn write_value_json(out: &mut String, value: &Value, name_of: &impl Fn(EntityId) -> String) {
    match value {
        Value::Num(x) => {
            if !x.is_finite() {
                out.push_str("null");
            } else if *x == 0.0 {
                out.push('0');
            } else if x.fract() == 0.0 && x.abs() <= 9_007_199_254_740_992.0 {
                let _ = write!(out, "{}", *x as i64);
            } else {
                let _ = write!(out, "{x}");
            }
        }
        Value::Text(s) => write_json_str(out, s),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Ref(id) => {
            out.push_str("{\"ref\":");
            write_json_str(out, &name_of(*id));
            out.push('}');
        }
        Value::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value_json(out, item, name_of);
            }
            out.push(']');
        }
    }
}

fn write_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Validates and converts [`CustomMeshData`] into a multi-material [`Mesh`] and dense material id
/// list (preserving distinct material ids without unbounded allocation for sparse ids).
pub fn custom_mesh_to_mesh(data: &CustomMeshData) -> Result<(Mesh, Vec<u32>), String> {
    if data.positions.is_empty() || data.positions.len() % 3 != 0 {
        return Err("custom mesh `positions` must be non-empty and a multiple of 3".to_string());
    }
    if !data.positions.iter().all(|v| v.is_finite()) {
        return Err("custom mesh `positions` must contain only finite numbers".to_string());
    }
    if !data.normals.is_empty() {
        if data.normals.len() != data.positions.len() {
            return Err("custom mesh `normals` must be empty or match `positions` length".to_string());
        }
        if !data.normals.iter().all(|v| v.is_finite()) {
            return Err("custom mesh `normals` must contain only finite numbers".to_string());
        }
    }
    if data.indices.is_empty() || data.indices.len() % 3 != 0 {
        return Err("custom mesh `indices` must be non-empty and a multiple of 3".to_string());
    }
    let vert_count = (data.positions.len() / 3) as u32;
    if data.indices.iter().any(|&i| i >= vert_count) {
        return Err("custom mesh `indices` contains an out-of-bounds vertex index".to_string());
    }
    let tri_count = data.indices.len() / 3;
    if !data.material_ids.is_empty() && data.material_ids.len() != tri_count {
        return Err("custom mesh `material_ids` must be empty or match triangle count".to_string());
    }

    let positions: Vec<Point3> = data
        .positions
        .chunks_exact(3)
        .map(|c| Point3::new(f64::from(c[0]), f64::from(c[1]), f64::from(c[2])))
        .collect();
    let triangles: Vec<[u32; 3]> = data
        .indices
        .chunks_exact(3)
        .map(|c| [c[0], c[1], c[2]])
        .collect();
    let mut mesh = Mesh::new(positions, triangles);

    if data.material_ids.is_empty() {
        mesh.set_single_part(PartRole::Solid, 0);
        return Ok((mesh, vec![0]));
    }

    // Remap arbitrary sparse u32 material ids densely in sorted order so a single large id
    // cannot trigger an unbounded host palette allocation.
    let mut remap: BTreeMap<u32, u32> = BTreeMap::new();
    for &orig in &data.material_ids {
        remap.entry(orig).or_insert(0);
    }
    let mut orig_ids = Vec::with_capacity(remap.len());
    for (dense, (orig, slot)) in remap.iter_mut().enumerate() {
        *slot = dense as u32;
        orig_ids.push(*orig);
    }
    mesh.assign_parts(|i| {
        let orig = data.material_ids[i];
        (PartRole::Solid, remap[&orig])
    });
    Ok((mesh, orig_ids))
}

fn provider_material(cx: &Cx, e: &Entity, orig_id: u32, dense_idx: usize) -> MaterialDef {
    const PALETTE: [[f32; 4]; 6] = [
        [0.18, 0.48, 0.78, 1.0],
        [0.82, 0.34, 0.16, 1.0],
        [0.22, 0.62, 0.36, 1.0],
        [0.72, 0.56, 0.14, 1.0],
        [0.54, 0.32, 0.68, 1.0],
        [0.28, 0.62, 0.68, 1.0],
    ];
    if dense_idx == 0 && orig_id == 0 {
        return material::element_material(cx, e);
    }
    let base_color = PALETTE[(orig_id as usize) % PALETTE.len()];
    MaterialDef {
        id: None,
        name: format!("{}:mat_{orig_id}", e.kind),
        base_color,
        roughness: 0.45,
        metallic: if orig_id % 2 == 1 { 0.35 } else { 0.05 },
        transmission: 0.0,
        conductivity: None,
        density: None,
        fc: None,
        bearing_capacity: None,
        join_priority: 500.0,
        texture: TextureKind::None,
        texture_scale: 1.0,
        hatch_pattern: "ansi31".into(),
        cut_color: base_color,
    }
}

/// Builds an extension entity using an active [`GeometryProvider`] when available, falling back
/// to the manifest's declared `box`/`segment` geometry template.
pub(crate) fn build_extension_element(cx: &Cx, e: &Entity, kind: &str) -> Option<Built> {
    if let Some(provider) = cx.geometry_provider() {
        if provider.supports_kind(kind) {
            let name = entity_name(e);
            let props_json = entity_props_json(e, |id| {
                cx.get(id)
                    .map(|ent| entity_name(&ent))
                    .unwrap_or_else(|| id.to_string())
            });
            if let Some(res) = provider.build_mesh(&name, e, &props_json) {
                if let Ok(data) = res {
                    if let Ok((mesh, orig_ids)) = custom_mesh_to_mesh(&data) {
                        let mats: Vec<MaterialDef> = orig_ids
                            .iter()
                            .enumerate()
                            .map(|(dense, &orig)| provider_material(cx, e, orig, dense))
                            .collect();
                        return Some(Built::with_materials(e, Quantities::None, mesh, mats));
                    }
                }
            }
        }
    }
    let geom = cx.extension_geometry(kind)?;
    extension_element(e, &geom).map(|m| Built::new(e, Quantities::None, m))
}

/// An axis-aligned, closed, outward-oriented cuboid centred at `centre` with edge lengths `size`,
/// or `None` if any coordinate is non-finite, any size is non-positive, or rounding collapses an edge.
pub fn box_mesh(centre: [f64; 3], size: [f64; 3]) -> Option<Mesh> {
    if !centre.iter().chain(&size).all(|x| x.is_finite()) || size.iter().any(|&s| !(s > 0.0)) {
        return None;
    }
    let [x0, y0, z0] = [centre[0] - size[0] / 2.0, centre[1] - size[1] / 2.0, centre[2] - size[2] / 2.0];
    let [x1, y1, z1] = [centre[0] + size[0] / 2.0, centre[1] + size[1] / 2.0, centre[2] + size[2] / 2.0];
    if !(x1 > x0 && y1 > y0 && z1 > z0) {
        return None;
    }
    let positions = vec![
        Point3::new(x0, y0, z0),
        Point3::new(x1, y0, z0),
        Point3::new(x1, y1, z0),
        Point3::new(x0, y1, z0),
        Point3::new(x0, y0, z1),
        Point3::new(x1, y0, z1),
        Point3::new(x1, y1, z1),
        Point3::new(x0, y1, z1),
    ];
    let triangles = vec![
        [0, 2, 1], [0, 3, 2], // -z
        [4, 5, 6], [4, 6, 7], // +z
        [0, 1, 5], [0, 5, 4], // -y
        [2, 3, 7], [2, 7, 6], // +y
        [1, 2, 6], [1, 6, 5], // +x
        [3, 0, 4], [3, 4, 7], // -x
    ];
    Some(Mesh::new(positions, triangles))
}

/// Builds the solid of an extension entity from its declared [`Geometry`] template.
pub(crate) fn extension_element(e: &Entity, geom: &Geometry) -> Option<Mesh> {
    match geom {
        Geometry::Box { centre, size } => box_mesh(eval_vec3(e, centre)?, eval_vec3(e, size)?),
        Geometry::Segment { from, to, diameter } => {
            segment_mesh(eval_vec3(e, from)?, eval_vec3(e, to)?, Section::Round { diameter: eval_term(e, diameter)? })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::EntityId;

    #[test]
    fn box_mesh_is_closed_outward_and_exact() {
        let m = box_mesh([2.0, 1.5, 2.7], [0.3, 0.4, 0.2]).unwrap();
        assert!(m.is_closed());
        assert!(m.to_solid().is_closed_manifold());
        assert!((m.volume() - 0.3 * 0.4 * 0.2).abs() < 1e-12);
        let (lo, hi) = m.bounds().unwrap();
        assert!((lo.x - 1.85).abs() < 1e-12 && (hi.x - 2.15).abs() < 1e-12);
        assert!((lo.y - 1.3).abs() < 1e-12 && (hi.y - 1.7).abs() < 1e-12);
        assert!((lo.z - 2.6).abs() < 1e-12 && (hi.z - 2.8).abs() < 1e-12);
        assert!(box_mesh([0.0; 3], [0.0, 1.0, 1.0]).is_none());
        assert!(box_mesh([0.0; 3], [-0.1, 1.0, 1.0]).is_none());
        assert!(box_mesh([f64::NAN, 0.0, 0.0], [1.0, 1.0, 1.0]).is_none());
        assert!(box_mesh([0.0; 3], [f64::INFINITY, 1.0, 1.0]).is_none());
    }

    #[test]
    fn missing_or_non_numeric_props_yield_no_solid() {
        let mut e = Entity { id: EntityId::derive("S"), kind: "fire:Sprinkler".into(), props: Default::default() };
        e.props.insert("x".into(), Value::Num(1.0));
        e.props.insert("y".into(), Value::Num(2.0));
        e.props.insert("z".into(), Value::Num(3.0));
        let box_geom = Geometry::Box {
            centre: [Term::Prop("x".into()), Term::Prop("y".into()), Term::Prop("z".into())],
            size: [Term::Num(0.3), Term::Prop("w".into()), Term::Num(0.2)],
        };
        assert!(extension_element(&e, &box_geom).is_none());
        e.props.insert("w".into(), Value::Num(0.4));
        let m = extension_element(&e, &box_geom).unwrap();
        assert!((m.volume() - 0.3 * 0.4 * 0.2).abs() < 1e-12);

        let seg_geom = Geometry::Segment {
            from: [Term::Prop("x".into()), Term::Prop("y".into()), Term::Num(0.0)],
            to: [Term::Prop("x".into()), Term::Prop("y".into()), Term::Prop("z".into())],
            diameter: Term::Num(0.15),
        };
        let sm = extension_element(&e, &seg_geom).unwrap();
        let a16 = 8.0 * (std::f64::consts::PI / 8.0).sin() * 0.075 * 0.075;
        assert!(sm.is_closed());
        assert!((sm.volume() - a16 * 3.0).abs() < 1e-12);
    }

    #[test]
    fn custom_mesh_remaps_sparse_material_ids_and_validates() {
        let data = CustomMeshData {
            positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            normals: Vec::new(),
            indices: vec![0, 2, 1, 0, 1, 3],
            material_ids: vec![42, 7],
        };
        let (mesh, orig_ids) = custom_mesh_to_mesh(&data).unwrap();
        assert_eq!(orig_ids, vec![7, 42]);
        assert_eq!(mesh.parts.len(), 2);
        assert_eq!(mesh.material_ids, vec![1, 0]);

        let bad = CustomMeshData { indices: vec![0, 1, 99], ..data };
        assert!(custom_mesh_to_mesh(&bad).is_err());
    }
}
