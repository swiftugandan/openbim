//! `bim-wasm`: WebAssembly bindings implementing the `Model` contract of `spec/web.md`.
//!
//! Geometry buffers (`positions`, `normals`, `indices`, `triangleEntity`, `instances`,
//! `instanceMesh`) are exposed as zero-copy typed-array views directly over WebAssembly linear
//! memory. Views remain valid until the next successful `apply`; callers re-fetch after
//! `generation()` changes.

mod ops;

use std::collections::HashMap;

use bim_arch::ArchEngine;
use bim_doc::EntityId;
use bim_mep::MepEngine;
use bim_model::Session;
use bim_plugin::{EngineContext, Registry};
use bim_struct::StructEngine;
use js_sys::{Float32Array, Uint32Array};
use wasm_bindgen::prelude::*;

fn js_err(msg: impl Into<String>) -> JsValue {
    js_sys::Error::new(&msg.into()).into()
}

fn trade_registry() -> Registry {
    let mut registry = Registry::new();
    registry.register_engine(Box::new(ArchEngine::new()));
    registry.register_engine(Box::new(StructEngine::new()));
    registry.register_engine(Box::new(MepEngine::new()));
    registry
}

/// WebAssembly BIM document, incremental geometry compiler, trade solver, and drawing exporter.
#[wasm_bindgen]
pub struct Model {
    session: Session,
    names: HashMap<EntityId, String>,
    generation: u32,
    positions: Vec<f32>,
    normals: Vec<f32>,
    indices: Vec<u32>,
    triangle_entity: Vec<u32>,
    entity_names: Vec<String>,
    instances: Vec<f32>,
    instance_mesh: Vec<u32>,
}

#[wasm_bindgen]
impl Model {
    /// Builds a new model from a JSON ops document (`spec/cli.md`), validating atomically.
    #[wasm_bindgen(js_name = fromOps)]
    pub fn from_ops(json: &str) -> Result<Model, JsValue> {
        let mut model = Model {
            session: Session::new(),
            names: HashMap::new(),
            generation: 0,
            positions: Vec::new(),
            normals: Vec::new(),
            indices: Vec::new(),
            triangle_entity: Vec::new(),
            entity_names: Vec::new(),
            instances: Vec::new(),
            instance_mesh: Vec::new(),
        };
        let (doc_ops, names) = ops::validate_and_prepare(model.session.document(), json).map_err(js_err)?;
        model.commit(doc_ops, names, false);
        Ok(model)
    }

    /// Atomically applies a JSON ops document. On error, state and `generation()` are unchanged.
    pub fn apply(&mut self, json: &str) -> Result<(), JsValue> {
        let (doc_ops, names) = ops::validate_and_prepare(self.session.document(), json).map_err(js_err)?;
        self.commit(doc_ops, names, true);
        Ok(())
    }

    /// Document content hash as 16 lowercase hex digits (matches `bim hash`).
    pub fn hash(&self) -> String {
        format!("{:016x}", self.session.document().content_hash())
    }

    /// Monotonic counter bumped on every successful `apply`.
    pub fn generation(&self) -> u32 {
        self.generation
    }

    /// Zero-copy view of flattened world-space vertex coordinates (metres, z-up).
    pub fn positions(&self) -> Float32Array {
        // SAFETY: the caller must re-fetch views after `apply`; no allocations occur before returning.
        unsafe { Float32Array::view(&self.positions) }
    }

    /// Zero-copy view of unit outward vertex normals matching `positions()`.
    pub fn normals(&self) -> Float32Array {
        // SAFETY: the caller must re-fetch views after `apply`; no allocations occur before returning.
        unsafe { Float32Array::view(&self.normals) }
    }

    /// Zero-copy view of triangle vertex indices into `positions()`.
    pub fn indices(&self) -> Uint32Array {
        // SAFETY: the caller must re-fetch views after `apply`; no allocations occur before returning.
        unsafe { Uint32Array::view(&self.indices) }
    }

    /// Zero-copy view mapping each triangle index to its entity index.
    #[wasm_bindgen(js_name = triangleEntity)]
    pub fn triangle_entity(&self) -> Uint32Array {
        // SAFETY: the caller must re-fetch views after `apply`; no allocations occur before returning.
        unsafe { Uint32Array::view(&self.triangle_entity) }
    }

    /// Returns the entity `_name` (or id string) for an entity index from `triangleEntity()`.
    #[wasm_bindgen(js_name = entityName)]
    pub fn entity_name(&self, index: u32) -> String {
        self.entity_names.get(index as usize).cloned().unwrap_or_default()
    }

    /// Zero-copy view of column-major 4x4 instance transforms (16 floats per instance).
    pub fn instances(&self) -> Float32Array {
        // SAFETY: the caller must re-fetch views after `apply`; no allocations occur before returning.
        unsafe { Float32Array::view(&self.instances) }
    }

    /// Zero-copy view mapping each instance index to its family mesh index.
    #[wasm_bindgen(js_name = instanceMesh)]
    pub fn instance_mesh(&self) -> Uint32Array {
        // SAFETY: the caller must re-fetch views after `apply`; no allocations occur before returning.
        unsafe { Uint32Array::view(&self.instance_mesh) }
    }

    /// Runs a built-in trade engine (`arch`, `struct`, `mep`) and returns JSON matching `bim solve --json`.
    pub fn solve(&self, trade: &str) -> Result<String, JsValue> {
        let registry = trade_registry();
        let engine = registry
            .engine(trade)
            .ok_or_else(|| js_err(format!("unknown trade `{trade}`")))?;
        let ctx = EngineContext::new(self.session.document()).with_names(self.names.clone());
        let result = engine.solve(&ctx).map_err(|e| js_err(e.to_string()))?;
        serde_json::to_string(&result).map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Exports a 2D view (`plan:...`, `section:...`, `elevation:...`) as SVG or DXF.
    #[wasm_bindgen(js_name = exportView)]
    pub fn export_view(&self, view: &str, format: &str) -> Result<String, JsValue> {
        if format != "svg" && format != "dxf" {
            return Err(js_err(format!("unsupported format `{format}` (expected svg or dxf)")));
        }
        let doc = self.session.document();
        let parsed = bim_draw::View::parse(doc, view).map_err(|e| js_err(e.to_string()))?;
        let model = self.session.model();
        let drawing = bim_draw::draw(doc, &model, &parsed);
        match format {
            "svg" => Ok(bim_draw::svg::to_svg(&drawing)),
            "dxf" => Ok(bim_draw::dxf::to_dxf(&drawing)),
            _ => unreachable!(),
        }
    }
}

impl Model {
    fn commit(&mut self, doc_ops: Vec<bim_doc::Op>, names: Vec<(EntityId, String)>, bump: bool) {
        self.session.apply(doc_ops);
        for (id, name) in names {
            self.names.entry(id).or_insert(name);
        }
        if bump {
            self.generation = self.generation.wrapping_add(1);
        }
        self.rebuild_buffers();
    }

    fn rebuild_buffers(&mut self) {
        self.positions.clear();
        self.normals.clear();
        self.indices.clear();
        self.triangle_entity.clear();
        self.entity_names.clear();
        self.instances.clear();
        self.instance_mesh.clear();

        let model = self.session.model();
        for el in &model.elements {
            if el.mesh.bounds().is_none() || el.mesh.triangles.is_empty() {
                continue;
            }
            let ent_idx = self.entity_names.len() as u32;
            self.entity_names.push(el.name.clone());

            self.instances.extend_from_slice(&[
                1.0, 0.0, 0.0, 0.0,
                0.0, 1.0, 0.0, 0.0,
                0.0, 0.0, 1.0, 0.0,
                0.0, 0.0, 0.0, 1.0,
            ]);
            self.instance_mesh.push(ent_idx);

            for tri in &el.mesh.triangles {
                let a = el.mesh.positions[tri[0] as usize];
                let b = el.mesh.positions[tri[1] as usize];
                let c = el.mesh.positions[tri[2] as usize];
                let ux = b.x - a.x;
                let uy = b.y - a.y;
                let uz = b.z - a.z;
                let vx = c.x - a.x;
                let vy = c.y - a.y;
                let vz = c.z - a.z;
                let nx = uy * vz - uz * vy;
                let ny = uz * vx - ux * vz;
                let nz = ux * vy - uy * vx;
                let len = (nx * nx + ny * ny + nz * nz).sqrt();
                let n = if len > 1e-30 && len.is_finite() {
                    [(nx / len) as f32, (ny / len) as f32, (nz / len) as f32]
                } else {
                    [0.0, 0.0, 1.0]
                };

                let base = (self.positions.len() / 3) as u32;
                for p in [a, b, c] {
                    self.positions.extend_from_slice(&[p.x as f32, p.y as f32, p.z as f32]);
                    self.normals.extend_from_slice(&n);
                }
                self.indices.extend_from_slice(&[base, base + 1, base + 2]);
                self.triangle_entity.push(ent_idx);
            }
        }
    }
}
