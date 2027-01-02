//! `bim-wasm`: WebAssembly bindings implementing the `Model` contract of `spec/web.md`.
//!
//! Geometry buffers (`positions`, `normals`, `indices`, `triangleEntity`, `triangleMaterial`,
//! `materials`, `entityFlags`, `instances`, `instanceMesh`) are exposed as zero-copy typed-array
//! views directly over WebAssembly linear memory. Views remain valid until the next successful
//! `apply` or `setVisibility`; callers re-fetch after `generation()` changes.

mod infer;
mod ops;

use std::collections::{BTreeSet, HashMap};

use bim_arch::ArchEngine;
use bim_doc::{Document, EntityId, Op, Value};
use bim_mep::MepEngine;
use bim_model::Session;
use bim_plugin::{EngineContext, Registry};
use bim_schema::kind_discipline;
use bim_sketch::{InferScene, Measurement};
use bim_struct::StructEngine;
use js_sys::{Float32Array, Uint32Array};
use wasm_bindgen::prelude::*;

fn js_err(msg: impl Into<String>) -> JsValue {
    js_sys::Error::new(&msg.into()).into()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct VisibilityMask {
    disciplines: Option<BTreeSet<String>>,
    hide_kinds: BTreeSet<String>,
    hide_levels: BTreeSet<String>,
}

impl VisibilityMask {
    fn parse(json: &str) -> Result<Self, String> {
        let val: serde_json::Value =
            serde_json::from_str(json).map_err(|e| format!("invalid visibility JSON: {e}"))?;
        let Some(obj) = val.as_object() else {
            return Err("visibility mask must be a JSON object".into());
        };
        let parse_str_set = |val: &serde_json::Value, field: &str| -> Result<BTreeSet<String>, String> {
            let Some(arr) = val.as_array() else {
                return Err(format!("`{field}` must be an array of strings"));
            };
            let mut set = BTreeSet::new();
            for item in arr {
                let Some(s) = item.as_str() else {
                    return Err(format!("`{field}` entries must be strings"));
                };
                set.insert(s.to_string());
            }
            Ok(set)
        };

        let disciplines = match obj.get("disciplines") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => Some(parse_str_set(v, "disciplines")?),
        };
        let hide_kinds = match obj.get("hideKinds").or_else(|| obj.get("hide_kinds")) {
            None | Some(serde_json::Value::Null) => BTreeSet::new(),
            Some(v) => parse_str_set(v, "hideKinds")?,
        };
        let hide_levels = match obj.get("hideLevels").or_else(|| obj.get("hide_levels")) {
            None | Some(serde_json::Value::Null) => BTreeSet::new(),
            Some(v) => parse_str_set(v, "hideLevels")?,
        };
        Ok(Self {
            disciplines,
            hide_kinds,
            hide_levels,
        })
    }
}

fn hatch_id(pattern: &str) -> f32 {
    bim_model::material::HATCH_PATTERNS
        .iter()
        .position(|&h| h == pattern)
        .unwrap_or(0) as f32
}

fn element_level(doc: &Document, id: EntityId) -> Option<EntityId> {
    let mut cur = doc.get(id)?;
    for _ in 0..4 {
        for key in ["level", "base"] {
            if let Some(Value::Ref(lid)) = cur.props.get(key) {
                if doc.get(*lid).is_some_and(|e| e.kind == "Level") {
                    return Some(*lid);
                }
            }
        }
        let parent = match cur.kind.as_str() {
            "Opening" | "Foundation" | "SlabOpening" => cur.props.get("host"),
            "RoofPlane" => cur.props.get("roof"),
            "StairFlight" | "StairLanding" | "Railing" => cur.props.get("stair"),
            _ => None,
        };
        match parent {
            Some(Value::Ref(pid)) => {
                let Some(next) = doc.get(*pid) else { break };
                cur = next;
            }
            _ => break,
        }
    }
    None
}

fn trade_registry() -> Registry {
    let mut registry = Registry::new();
    registry.register_engine(Box::new(ArchEngine::new()));
    registry.register_engine(Box::new(StructEngine::new()));
    registry.register_engine(Box::new(MepEngine::new()));
    for rule_set in bim_codes::shipped() {
        registry.register_rule_set(rule_set);
    }
    registry
}

/// Parses a direct-modelling measurement string via `bim_sketch::parse_measurement` (`spec/sketch.md`).
#[wasm_bindgen(js_name = parseMeasurement)]
pub fn parse_measurement(text: &str, default_unit: &str, angle: bool) -> Result<String, JsValue> {
    let parsed = bim_sketch::parse_measurement(text, default_unit, angle)
        .map_err(|e| js_err(e.to_string()))?;
    let val = match parsed {
        Measurement::Length(v) => serde_json::json!({ "kind": "length", "value": v }),
        Measurement::Lengths(a, b) => serde_json::json!({ "kind": "lengths", "a": a, "b": b }),
        Measurement::Angle(v) => serde_json::json!({ "kind": "angle", "value": v }),
        Measurement::Array(n) => serde_json::json!({ "kind": "array", "count": n }),
        Measurement::Divide(n) => serde_json::json!({ "kind": "divide", "count": n }),
    };
    serde_json::to_string(&val).map_err(|e| js_err(format!("JSON serialization failed: {e}")))
}

/// WebAssembly BIM document, incremental geometry compiler, trade solver, and drawing exporter.
#[wasm_bindgen]
pub struct Model {
    session: Session,
    names: HashMap<EntityId, String>,
    generation: u32,
    visibility: VisibilityMask,
    positions: Vec<f32>,
    normals: Vec<f32>,
    indices: Vec<u32>,
    triangle_entity: Vec<u32>,
    triangle_material: Vec<u32>,
    materials: Vec<f32>,
    entity_names: Vec<String>,
    entity_flags: Vec<u32>,
    instances: Vec<f32>,
    instance_mesh: Vec<u32>,
    infer_scene: Option<InferScene>,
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
            visibility: VisibilityMask::default(),
            positions: Vec::new(),
            normals: Vec::new(),
            indices: Vec::new(),
            triangle_entity: Vec::new(),
            triangle_material: Vec::new(),
            materials: Vec::new(),
            entity_names: Vec::new(),
            entity_flags: Vec::new(),
            instances: Vec::new(),
            instance_mesh: Vec::new(),
            infer_scene: None,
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

    /// Monotonic counter bumped on every successful `apply` or visibility change.
    pub fn generation(&self) -> u32 {
        self.generation
    }

    /// Zero-copy view of flattened world-space vertex coordinates (metres, z-up).
    pub fn positions(&self) -> Float32Array {
        // SAFETY: the caller must re-fetch views after `apply`/`setVisibility`; no allocations occur before returning.
        unsafe { Float32Array::view(&self.positions) }
    }

    /// Zero-copy view of unit outward vertex normals matching `positions()`.
    pub fn normals(&self) -> Float32Array {
        // SAFETY: the caller must re-fetch views after `apply`/`setVisibility`; no allocations occur before returning.
        unsafe { Float32Array::view(&self.normals) }
    }

    /// Zero-copy view of triangle vertex indices into `positions()`.
    pub fn indices(&self) -> Uint32Array {
        // SAFETY: the caller must re-fetch views after `apply`/`setVisibility`; no allocations occur before returning.
        unsafe { Uint32Array::view(&self.indices) }
    }

    /// Zero-copy view mapping each triangle index to its entity index.
    #[wasm_bindgen(js_name = triangleEntity)]
    pub fn triangle_entity(&self) -> Uint32Array {
        // SAFETY: the caller must re-fetch views after `apply`/`setVisibility`; no allocations occur before returning.
        unsafe { Uint32Array::view(&self.triangle_entity) }
    }

    /// Zero-copy view mapping each triangle index to its material index into `materials()`.
    #[wasm_bindgen(js_name = triangleMaterial)]
    pub fn triangle_material(&self) -> Uint32Array {
        // SAFETY: the caller must re-fetch views after `apply`/`setVisibility`; no allocations occur before returning.
        unsafe { Uint32Array::view(&self.triangle_material) }
    }

    /// Zero-copy view of the packed PBR material table (`12` floats, `3 × vec4<f32>`, 48 B per
    /// material: `[r, g, b, a, roughness, metallic, transmission, hatch, texture_id, texture_scale, 0, 0]`).
    pub fn materials(&self) -> Float32Array {
        // SAFETY: the caller must re-fetch views after `apply`/`setVisibility`; no allocations occur before returning.
        unsafe { Float32Array::view(&self.materials) }
    }

    /// Zero-copy view of per-entity render flags (bit 0 = `Site` terrain entity for horizon fade).
    #[wasm_bindgen(js_name = entityFlags)]
    pub fn entity_flags(&self) -> Uint32Array {
        // SAFETY: the caller must re-fetch views after `apply`/`setVisibility`; no allocations occur before returning.
        unsafe { Uint32Array::view(&self.entity_flags) }
    }

    /// Applies a JSON visibility filter (`{disciplines?, hideKinds?, hideLevels?}`), refreshing views.
    #[wasm_bindgen(js_name = setVisibility)]
    pub fn set_visibility(&mut self, json: &str) -> Result<(), JsValue> {
        let mask = VisibilityMask::parse(json).map_err(js_err)?;
        if self.visibility != mask {
            self.visibility = mask;
            self.generation = self.generation.wrapping_add(1);
            self.rebuild_buffers();
        }
        Ok(())
    }

    /// Returns the entity `_name` (or id string) for an entity index from `triangleEntity()`.
    #[wasm_bindgen(js_name = entityName)]
    pub fn entity_name(&self, index: u32) -> String {
        self.entity_names.get(index as usize).cloned().unwrap_or_default()
    }

    /// Zero-copy view of column-major 4x4 instance transforms (16 floats per instance).
    pub fn instances(&self) -> Float32Array {
        // SAFETY: the caller must re-fetch views after `apply`/`setVisibility`; no allocations occur before returning.
        unsafe { Float32Array::view(&self.instances) }
    }

    /// Zero-copy view mapping each instance index to its family mesh index.
    #[wasm_bindgen(js_name = instanceMesh)]
    pub fn instance_mesh(&self) -> Uint32Array {
        // SAFETY: the caller must re-fetch views after `apply`/`setVisibility`; no allocations occur before returning.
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

    /// Runs a built-in standard rule set (`ibc`, `eurocode`, `accessibility`) and returns JSON
    /// matching `bim validate --standard <s> --json`.
    pub fn validate(&self, standard: &str) -> Result<String, JsValue> {
        let registry = trade_registry();
        let doc = self.session.document();
        let ctx = EngineContext::new(doc).with_names(self.names.clone());
        let violations = if standard.is_empty() {
            Vec::new()
        } else {
            let rule_set = registry
                .rule_set(standard)
                .ok_or_else(|| js_err(format!("unknown standard `{standard}`")))?;
            rule_set.try_check(&ctx).map_err(|e| js_err(e.to_string()))?
        };

        let violation_json: Vec<serde_json::Value> = violations
            .into_iter()
            .map(|v| {
                serde_json::json!({
                    "rule": v.rule,
                    "entity": v.entity,
                    "message": v.message,
                    "measured": v.measured,
                    "limit": v.limit,
                })
            })
            .collect();

        let mut dangling = Vec::new();
        for (source, key) in doc.dangling_refs() {
            let Some(value) = doc.get(source).and_then(|e| e.props.get(&key)) else {
                continue;
            };
            let mut targets: Vec<EntityId> = Vec::new();
            value.for_each_ref(&mut |t| {
                if doc.get(t).is_none() && !targets.contains(&t) {
                    targets.push(t);
                }
            });
            let src_name = self.name_of(source);
            for target in targets {
                dangling.push(serde_json::json!({
                    "source": src_name,
                    "key": key,
                    "target": self.name_of(target),
                }));
            }
        }

        let mut conflicts = Vec::new();
        for (name, entity) in ctx.entities() {
            if entity.kind != "ConflictDiagnostic" {
                continue;
            }
            let mut obj = serde_json::Map::new();
            obj.insert("id".to_string(), serde_json::Value::String(name));
            for key in ["entity", "key", "target", "reason"] {
                let value = entity
                    .props
                    .get(key)
                    .map_or(serde_json::Value::Null, |v| ctx.value_json(v));
                obj.insert(key.to_string(), value);
            }
            conflicts.push(serde_json::Value::Object(obj));
        }

        let model = self.session.model();
        let geometry_diagnostics: Vec<serde_json::Value> = model
            .diagnostics
            .iter()
            .map(|d| {
                serde_json::json!({
                    "entity": d.entity,
                    "code": d.code,
                    "prop": d.prop,
                    "message": d.message,
                })
            })
            .collect();

        let out = serde_json::json!({
            "violations": violation_json,
            "dangling": dangling,
            "conflicts": conflicts,
            "geometry_diagnostics": geometry_diagnostics,
        });
        serde_json::to_string(&out).map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Returns JSON `{"diagnostics":[{"entity","code","prop","message"}]}` matching `bim diagnostics --json`.
    pub fn diagnostics(&self) -> Result<String, JsValue> {
        let model = self.session.model();
        let diagnostics: Vec<serde_json::Value> = model
            .diagnostics
            .iter()
            .map(|d| {
                serde_json::json!({
                    "entity": d.entity,
                    "code": d.code,
                    "prop": d.prop,
                    "message": d.message,
                })
            })
            .collect();
        let out = serde_json::json!({ "diagnostics": diagnostics });
        serde_json::to_string(&out).map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Returns JSON array `[{id, title, status, entities: [id strings]}]` of all `Issue` entities.
    pub fn issues(&self) -> Result<String, JsValue> {
        let doc = self.session.document();
        let mut out = Vec::new();
        for entity in doc.entities() {
            if entity.kind != "Issue" {
                continue;
            }
            let title = match entity.props.get("title") {
                Some(Value::Text(s)) => s.clone(),
                _ => String::new(),
            };
            let status = match entity.props.get("status") {
                Some(Value::Text(s)) => s.clone(),
                _ => String::new(),
            };
            let mut entities = Vec::new();
            if let Some(val) = entity.props.get("entities") {
                val.for_each_ref(&mut |tid| {
                    entities.push(self.name_of(tid));
                });
            }
            out.push(serde_json::json!({
                "id": self.name_of(entity.id),
                "title": title,
                "status": status,
                "entities": entities,
            }));
        }
        serde_json::to_string(&out).map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Synthesizes and/or routes MEP segments for `system_id` via `bim_mep::route::route_document_with_model`.
    /// Optional `opts_json`: `{"chase"?: [x, y], "riser"?: [x, y], "dry_run"?: bool}`.
    /// Applies ops atomically (bumping `generation()`) unless `dry_run` is `true`, and returns JSON matching `bim route --json`.
    #[wasm_bindgen(js_name = routeSystem)]
    pub fn route_system(&mut self, system_id: &str, opts_json: Option<String>) -> Result<String, JsValue> {
        let opts = parse_route_options(opts_json.as_deref()).map_err(js_err)?;
        let model = self.session.model();
        let plan = bim_mep::route::route_document_with_model(
            self.session.document(),
            &model,
            system_id,
            opts,
        )
        .map_err(|e| js_err(e.to_string()))?;

        if !opts.dry_run && !plan.ops.is_empty() {
            let mut scratch = self.session.document().clone();
            let mut new_names: Vec<(EntityId, String)> = Vec::new();
            for op in &plan.ops {
                if let Op::Set {
                    id,
                    key,
                    value: Value::Text(name),
                } = op
                {
                    if key == "_name" {
                        new_names.push((*id, name.clone()));
                    }
                }
                scratch
                    .apply(op.clone())
                    .map_err(|e| js_err(format!("route op failed: {e}")))?;
            }
            self.commit(plan.ops, new_names, true);
        }

        serde_json::to_string(&plan.output.to_json())
            .map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Exports the full model as `"ifc"`, `"ifcjson"`, `"gltf"`, or `"glb_base64"` matching `bim export`.
    #[wasm_bindgen(js_name = exportModel)]
    pub fn export_model(&self, format: &str) -> Result<String, JsValue> {
        let doc = self.session.document();
        match format {
            "ifc" => {
                let text = bim_ifc::export::export_ifc4_string(doc, "model.ifc");
                if text.is_empty() {
                    return Err(js_err("the model has values IFC cannot represent"));
                }
                Ok(text)
            }
            "ifcjson" => bim_ifc::ifcjson::export_ifcjson_string(doc).map_err(js_err),
            "gltf" => {
                let model = self.session.model();
                Ok(bim_model::gltf::model_to_gltf_with_doc(doc, &model))
            }
            "glb_base64" => {
                let model = self.session.model();
                let bytes = bim_model::gltf::model_to_glb_with_doc(doc, &model);
                Ok(bim_model::gltf::base64(&bytes))
            }
            _ => Err(js_err(format!(
                "unsupported model format `{format}` (expected ifc, ifcjson, gltf, or glb_base64)"
            ))),
        }
    }

    /// Composes a multi-viewport ISO 19650 sheet from `spec_json` and exports as
    /// `"svg"`, `"dxf"`, or `"pdf_base64"` matching `bim sheet`.
    #[wasm_bindgen(js_name = composeSheet)]
    pub fn compose_sheet(&self, spec_json: &str, format: &str) -> Result<String, JsValue> {
        if !matches!(format, "svg" | "dxf" | "pdf_base64") {
            return Err(js_err(format!(
                "unsupported sheet format `{format}` (expected svg, dxf, or pdf_base64)"
            )));
        }
        let spec = bim_draw::sheet::parse_sheet_spec(spec_json).map_err(js_err)?;
        let doc = self.session.document();
        let model = self.session.model();
        let composed = bim_draw::sheet::compose_sheet(doc, &model, &spec)
            .map_err(|e| js_err(e.to_string()))?;
        match format {
            "svg" => Ok(bim_draw::sheet::to_svg(&composed)),
            "dxf" => Ok(bim_draw::sheet::to_dxf(&composed)),
            "pdf_base64" => Ok(bim_model::gltf::base64(&bim_draw::sheet::to_pdf(&composed))),
            _ => unreachable!(),
        }
    }

    /// Exports a 2D view (`plan:...`, `section:...`, `elevation:...`) as SVG, DXF, or PDF (base64).
    #[wasm_bindgen(js_name = exportView)]
    pub fn export_view(&self, view: &str, format: &str) -> Result<String, JsValue> {
        if !matches!(format, "svg" | "dxf" | "pdf_base64") {
            return Err(js_err(format!(
                "unsupported format `{format}` (expected svg, dxf, or pdf_base64)"
            )));
        }
        let doc = self.session.document();
        let parsed = bim_draw::View::parse(doc, view).map_err(|e| js_err(e.to_string()))?;
        let model = self.session.model();
        let drawing = bim_draw::draw(doc, &model, &parsed);
        match format {
            "svg" => Ok(bim_draw::svg::to_svg(&drawing)),
            "dxf" => Ok(bim_draw::dxf::to_dxf(&drawing)),
            "pdf_base64" => Ok(bim_model::gltf::base64(&bim_draw::pdf::to_pdf(&drawing))),
            _ => unreachable!(),
        }
    }

    /// Exports a 2D view as structured typed `bim-draw` vector IR JSON (`spec/web.md`).
    /// Accepts either a plain view string (`"plan:L0@1.2"`) or a JSON object
    /// `{"view":"plan:L0@1.2","depth"?:...,"hidden"?:...,"auto_dims"?:...,"discipline"?:...,"scale"?:...}`.
    #[wasm_bindgen(js_name = drawing2d)]
    pub fn drawing_2d(&self, view_json: &str) -> Result<String, JsValue> {
        let doc = self.session.document();
        let trimmed = view_json.trim();
        let mut parsed = if trimmed.starts_with('{') {
            let val: serde_json::Value =
                serde_json::from_str(trimmed).map_err(|e| js_err(format!("invalid view JSON: {e}")))?;
            let view_str = val
                .get("view")
                .and_then(|v| v.as_str())
                .ok_or_else(|| js_err("view JSON object must contain string field `view`"))?;
            let mut spec = bim_draw::View::parse(doc, view_str).map_err(|e| js_err(e.to_string()))?;
            if let Some(d) = val.get("depth").and_then(|v| v.as_f64()).filter(|x| x.is_finite() && *x > 0.0) {
                spec.depth = Some(d);
            }
            if let Some(h) = val.get("hidden").and_then(|v| v.as_bool()) {
                spec.hidden = Some(h);
            } else if let Some(hs) = val.get("hidden").and_then(|v| v.as_str()) {
                spec.hidden = Some(hs == "on");
            }
            if let Some(ad) = val.get("auto_dims").or_else(|| val.get("autoDims")) {
                if let Some(b) = ad.as_bool() {
                    spec.auto_dims = b;
                } else if let Some(s) = ad.as_str() {
                    spec.auto_dims = match s {
                        "on" => true,
                        "off" => false,
                        _ => return Err(js_err(format!("auto_dims `{s}` must be `on`, `off`, or a boolean"))),
                    };
                }
            }
            if let Some(ds) = val.get("discipline").and_then(|v| v.as_str()) {
                let parsed_ds = bim_draw::parse_disciplines(ds).map_err(js_err)?;
                spec.disciplines = Some(parsed_ds);
            }
            if let Some(sc) = val.get("scale").and_then(|v| v.as_f64()).filter(|x| x.is_finite() && *x > 0.0) {
                spec.scale_denom = Some(sc);
            } else if let Some(scs) = val.get("scale").and_then(|v| v.as_str()) {
                spec.scale_denom = Some(bim_draw::parse_scale_denom(scs).map_err(js_err)?);
            }
            spec
        } else {
            bim_draw::View::parse(doc, trimmed).map_err(|e| js_err(e.to_string()))?
        };
        if let Some(ref allowed) = self.visibility.disciplines {
            if parsed.disciplines.is_none() && !allowed.is_empty() {
                let list = allowed.iter().cloned().collect::<Vec<_>>().join(",");
                if let Ok(ds) = bim_draw::parse_disciplines(&list) {
                    parsed.disciplines = Some(ds);
                }
            }
        }
        let model = self.session.model();
        let drawing = bim_draw::draw(doc, &model, &parsed);
        Ok(drawing.to_ir_json())
    }

    /// Returns JSON containing all `Product` entities and loaded catalog metadata (`spec/web.md`).
    pub fn catalogs(&self) -> Result<String, JsValue> {
        let doc = self.session.document();
        let name_for = |id: EntityId| -> String { self.name_of(id) };
        let mut products: Vec<serde_json::Value> = Vec::new();
        let mut by_catalog: std::collections::BTreeMap<String, (String, Vec<String>)> =
            std::collections::BTreeMap::new();

        for entity in doc.entities() {
            if entity.kind != "Product" {
                continue;
            }
            let id = self.name_of(entity.id);
            let str_prop = |k: &str| -> String {
                match entity.props.get(k) {
                    Some(Value::Text(s)) => s.clone(),
                    _ => String::new(),
                }
            };
            let catalog = str_prop("catalog");
            let catalog_version = str_prop("catalog_version");
            let sku = str_prop("sku");
            let category = str_prop("category");
            let name = str_prop("name");
            let manufacturer = str_prop("manufacturer");
            let material = match entity.props.get("material") {
                Some(Value::Ref(mid)) => serde_json::Value::String(self.name_of(*mid)),
                _ => serde_json::Value::Null,
            };

            let mut props_map = serde_json::Map::new();
            for (k, v) in &entity.props {
                if k.starts_with('_') {
                    continue;
                }
                props_map.insert(k.clone(), doc_value_to_json(v, &name_for));
            }

            if !catalog.is_empty() {
                let entry = by_catalog
                    .entry(catalog.clone())
                    .or_insert_with(|| (catalog_version.clone(), Vec::new()));
                if entry.0.is_empty() && !catalog_version.is_empty() {
                    entry.0 = catalog_version.clone();
                }
                entry.1.push(sku.clone());
            }

            products.push(serde_json::json!({
                "id": id,
                "catalog": catalog,
                "catalog_version": catalog_version,
                "sku": sku,
                "category": category,
                "name": name,
                "manufacturer": manufacturer,
                "material": material,
                "props": props_map,
            }));
        }

        products.sort_by(|a, b| {
            a.get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .cmp(b.get("id").and_then(|v| v.as_str()).unwrap_or(""))
        });

        let catalogs_meta: Vec<serde_json::Value> = by_catalog
            .into_iter()
            .map(|(cat, (ver, mut skus))| {
                skus.sort();
                serde_json::json!({
                    "catalog": cat,
                    "version": ver,
                    "count": skus.len(),
                    "skus": skus,
                })
            })
            .collect();

        let out = serde_json::json!({
            "catalogs": catalogs_meta,
            "products": products,
        });
        serde_json::to_string(&out).map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Applies direct-modelling commands (`spec/sketch.md`) atomically through `bim_sketch::apply`.
    pub fn sketch(&mut self, json: &str) -> Result<(), JsValue> {
        let outcome = bim_sketch::apply(self.session.document(), json)
            .map_err(|e| js_err(e.to_string()))?;
        self.commit(outcome.ops, outcome.names.into_iter().collect(), true);
        Ok(())
    }

    /// Dry-runs direct-modelling commands and returns the resulting JSON ops (`spec/cli.md`) without
    /// mutating the model, so the Studio can feed them through undo/redo and WebSocket sync.
    #[wasm_bindgen(js_name = planSketch)]
    pub fn plan_sketch(&self, json: &str) -> Result<String, JsValue> {
        let outcome = bim_sketch::apply(self.session.document(), json)
            .map_err(|e| js_err(e.to_string()))?;
        let name_for = |id: EntityId| -> String {
            outcome
                .names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| self.name_of(id))
        };
        let mut out_ops: Vec<serde_json::Value> = Vec::new();
        let mut created_idx: HashMap<EntityId, usize> = HashMap::new();
        for op in outcome.ops {
            match op {
                Op::Create { id, kind } => {
                    let idx = out_ops.len();
                    created_idx.insert(id, idx);
                    out_ops.push(serde_json::json!({
                        "op": "create",
                        "id": name_for(id),
                        "kind": kind,
                        "props": serde_json::Map::new(),
                    }));
                }
                Op::Set { id, key, value } => {
                    if key.starts_with('_') {
                        continue;
                    }
                    let json_val = doc_value_to_json(&value, &name_for);
                    if let Some(&idx) = created_idx.get(&id) {
                        if let Some(props) = out_ops[idx]
                            .as_object_mut()
                            .and_then(|o| o.get_mut("props"))
                            .and_then(|p| p.as_object_mut())
                        {
                            props.insert(key, json_val);
                            continue;
                        }
                    }
                    out_ops.push(serde_json::json!({
                        "op": "set",
                        "id": name_for(id),
                        "key": key,
                        "value": json_val,
                    }));
                }
                Op::Delete { id } => {
                    created_idx.remove(&id);
                    out_ops.push(serde_json::json!({
                        "op": "delete",
                        "id": name_for(id),
                    }));
                }
            }
        }
        let doc = serde_json::json!({
            "schema": Document::SCHEMA_VERSION,
            "ops": out_ops,
        });
        serde_json::to_string(&doc).map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Runs the `bim_sketch::infer` inference query against the model's world-space edges, faces,
    /// and guides, caching the spatial BVH index across queries until the next mutation.
    pub fn infer(&mut self, json: &str) -> Result<String, JsValue> {
        let (query, level_elevation) = infer::parse_query(json).map_err(js_err)?;
        if self.infer_scene.is_none() {
            self.infer_scene = Some(infer::build_scene(self.session.document(), &self.names));
        }
        let scene = self.infer_scene.as_ref().expect("infer scene populated");
        let inf = scene.infer(&query).map_err(|e| js_err(e.to_string()))?;
        let adjusted = infer::apply_level_elevation(inf, &query, level_elevation);
        Ok(adjusted.to_json())
    }
}

fn doc_value_to_json(value: &Value, name_for: &impl Fn(EntityId) -> String) -> serde_json::Value {
    match value {
        Value::Num(x) => serde_json::json!(if *x == 0.0 { 0.0 } else { *x }),
        Value::Text(s) => serde_json::Value::String(s.clone()),
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Ref(id) => serde_json::json!({ "ref": name_for(*id) }),
        Value::List(items) => serde_json::Value::Array(
            items.iter().map(|v| doc_value_to_json(v, name_for)).collect(),
        ),
    }
}

fn parse_opt_xy(obj: &serde_json::Map<String, serde_json::Value>, key: &str) -> Result<Option<[f64; 2]>, String> {
    let Some(val) = obj.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let Some(arr) = val.as_array() else {
        return Err(format!("`{key}` must be a [x, y] array of finite numbers"));
    };
    if arr.len() != 2 {
        return Err(format!("`{key}` must have length 2, got {}", arr.len()));
    }
    let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) else {
        return Err(format!("`{key}` entries must be finite numbers"));
    };
    if !x.is_finite() || !y.is_finite() {
        return Err(format!("`{key}` coordinates must be finite"));
    }
    Ok(Some([x, y]))
}

fn parse_route_options(opts_json: Option<&str>) -> Result<bim_mep::route::RouteOptions, String> {
    let Some(raw) = opts_json.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(bim_mep::route::RouteOptions::default());
    };
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid route options JSON: {e}"))?;
    let Some(obj) = val.as_object() else {
        return Err("route options must be a JSON object".into());
    };
    let chase = parse_opt_xy(obj, "chase")?;
    let riser = parse_opt_xy(obj, "riser")?;
    let dry_run = match obj.get("dry_run").or_else(|| obj.get("dryRun")) {
        None | Some(serde_json::Value::Null) => false,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| "`dry_run` must be a boolean".to_string())?,
    };
    Ok(bim_mep::route::RouteOptions {
        chase,
        riser,
        dry_run,
    })
}

impl Model {
    fn name_of(&self, id: EntityId) -> String {
        if let Some(Value::Text(name)) = self
            .session
            .document()
            .get(id)
            .and_then(|e| e.props.get("_name"))
        {
            return name.clone();
        }
        self.names
            .get(&id)
            .cloned()
            .unwrap_or_else(|| id.to_ulid_string())
    }

    fn commit(&mut self, doc_ops: Vec<Op>, names: Vec<(EntityId, String)>, bump: bool) {
        self.session.apply(doc_ops);
        for (id, name) in names {
            self.names.entry(id).or_insert(name);
        }
        if bump {
            self.generation = self.generation.wrapping_add(1);
        }
        self.infer_scene = None;
        self.rebuild_buffers();
    }

    fn is_element_visible(&self, doc: &Document, id: EntityId, kind: &str) -> bool {
        if let Some(allowed) = &self.visibility.disciplines {
            let disc = kind_discipline(kind).name();
            if !allowed.contains(disc) {
                return false;
            }
        }
        if self.visibility.hide_kinds.contains(kind) {
            return false;
        }
        if !self.visibility.hide_levels.is_empty() {
            if let Some(lid) = element_level(doc, id) {
                let lname = self.name_of(lid);
                if self.visibility.hide_levels.contains(&lname)
                    || self.visibility.hide_levels.contains(&lid.to_ulid_string())
                {
                    return false;
                }
            }
        }
        true
    }

    fn rebuild_buffers(&mut self) {
        self.positions.clear();
        self.normals.clear();
        self.indices.clear();
        self.triangle_entity.clear();
        self.triangle_material.clear();
        self.materials.clear();
        self.entity_names.clear();
        self.entity_flags.clear();
        self.instances.clear();
        self.instance_mesh.clear();

        let model = self.session.model();
        let default_mat;
        let mat_slice: &[bim_model::MaterialDef] = if model.materials.is_empty() {
            default_mat = [bim_model::MaterialDef::default()];
            &default_mat
        } else {
            &model.materials
        };
        self.materials.reserve(mat_slice.len() * 12);
        for m in mat_slice {
            let tex_id = m.texture.id() as f32;
            let tex_scale = if m.texture_scale.is_finite() && m.texture_scale > 0.0 {
                m.texture_scale as f32
            } else {
                1.0
            };
            self.materials.extend_from_slice(&[
                m.base_color[0].clamp(0.0, 1.0),
                m.base_color[1].clamp(0.0, 1.0),
                m.base_color[2].clamp(0.0, 1.0),
                m.base_color[3].clamp(0.0, 1.0),
                m.roughness.clamp(0.0, 1.0),
                m.metallic.clamp(0.0, 1.0),
                m.transmission.clamp(0.0, 1.0),
                hatch_id(&m.hatch_pattern),
                tex_id,
                tex_scale,
                0.0,
                0.0,
            ]);
        }
        let n_mats = mat_slice.len() as u32;

        let doc = self.session.document();
        let total_tris: usize = model.elements.iter().map(|el| el.mesh.triangles.len()).sum();
        self.positions.reserve(total_tris * 9);
        self.normals.reserve(total_tris * 9);
        self.indices.reserve(total_tris * 3);
        self.triangle_entity.reserve(total_tris);
        self.triangle_material.reserve(total_tris);
        self.entity_names.reserve(model.elements.len());
        self.entity_flags.reserve(model.elements.len());
        self.instances.reserve(model.elements.len() * 16);
        self.instance_mesh.reserve(model.elements.len());

        for el in &model.elements {
            if el.mesh.bounds().is_none() || el.mesh.triangles.is_empty() {
                continue;
            }
            if !self.is_element_visible(doc, el.id, &el.kind) {
                continue;
            }
            let ent_idx = self.entity_names.len() as u32;
            self.entity_names.push(el.name.clone());
            self.entity_flags.push(if el.kind == "Site" { 1 } else { 0 });

            self.instances.extend_from_slice(&[
                1.0, 0.0, 0.0, 0.0,
                0.0, 1.0, 0.0, 0.0,
                0.0, 0.0, 1.0, 0.0,
                0.0, 0.0, 0.0, 1.0,
            ]);
            self.instance_mesh.push(ent_idx);

            for (ti, tri) in el.mesh.triangles.iter().enumerate() {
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
                let raw_mat = el.mesh.material_ids.get(ti).copied().unwrap_or(0);
                self.triangle_material.push(if raw_mat < n_mats { raw_mat } else { 0 });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_mask_parsing_and_rejection() {
        assert_eq!(VisibilityMask::parse("{}").unwrap(), VisibilityMask::default());
        let m = VisibilityMask::parse(r#"{"disciplines":["struct"],"hideKinds":["Opening"],"hideLevels":["L2"]}"#).unwrap();
        assert_eq!(m.disciplines.as_ref().unwrap().iter().cloned().collect::<Vec<_>>(), vec!["struct"]);
        assert!(m.hide_kinds.contains("Opening"));
        assert!(m.hide_levels.contains("L2"));
        assert!(VisibilityMask::parse("{not json").is_err());
        assert!(VisibilityMask::parse("[]").is_err());
        assert!(VisibilityMask::parse(r#"{"hideKinds":123}"#).is_err());
    }

    #[test]
    fn materials_twelve_float_packing_and_entity_flags() {
        let mut model = Model {
            session: Session::new(),
            names: HashMap::new(),
            generation: 0,
            visibility: VisibilityMask::default(),
            positions: Vec::new(),
            normals: Vec::new(),
            indices: Vec::new(),
            triangle_entity: Vec::new(),
            triangle_material: Vec::new(),
            materials: Vec::new(),
            entity_names: Vec::new(),
            entity_flags: Vec::new(),
            instances: Vec::new(),
            instance_mesh: Vec::new(),
            infer_scene: None,
        };
        let ops_json = r##"{
            "schema": 4,
            "ops": [
                {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0}},
                {"op": "create", "id": "M_BRICK", "kind": "Material", "props": {"name": "brick", "base_color": "#a84632", "roughness": 0.85, "texture": "brick", "texture_scale": 0.85}},
                {"op": "create", "id": "M_GRASS", "kind": "Material", "props": {"name": "lawn", "base_color": "#4f7d32", "roughness": 0.95, "texture": "grass", "texture_scale": 2.5}},
                {"op": "create", "id": "WT", "kind": "WallType", "props": {"layer_thickness": [0.2], "layer_material": [{"ref": "M_BRICK"}], "layer_role": ["cladding"]}},
                {"op": "create", "id": "W1", "kind": "Wall", "props": {"level": {"ref": "L0"}, "x1": 0, "y1": 0, "x2": 3, "y2": 0, "height": 2.8, "type": {"ref": "WT"}}},
                {"op": "create", "id": "S1", "kind": "Site", "props": {"ground_elevation": 0.0, "earth_depth": 0.0, "terrain_vertices": [-10,-10,0, 10,-10,0, 10,10,0, -10,10,0], "terrain_triangles": [0,1,2,0,2,3], "material": {"ref": "M_GRASS"}}}
            ]
        }"##;
        let (doc_ops, names) = ops::validate_and_prepare(model.session.document(), ops_json).unwrap();
        model.commit(doc_ops, names, false);

        assert_eq!(model.materials.len() % 12, 0);
        let mut found_brick = false;
        let mut found_grass = false;
        for chunk in model.materials.chunks_exact(12) {
            assert_eq!(chunk[10], 0.0);
            assert_eq!(chunk[11], 0.0);
            if chunk[8] == 1.0 {
                found_brick = true;
                assert!((chunk[9] - 0.85).abs() < 1e-5);
            }
            if chunk[8] == 6.0 {
                found_grass = true;
                assert!((chunk[9] - 2.5).abs() < 1e-5);
            }
        }
        assert!(found_brick && found_grass, "expected brick(1, 0.85) and grass(6, 2.5) in 12-float table");

        assert_eq!(model.entity_flags.len(), model.entity_names.len());
        for (name, flag) in model.entity_names.iter().zip(&model.entity_flags) {
            if name == "S1" {
                assert_eq!(*flag & 1, 1);
            } else {
                assert_eq!(*flag & 1, 0);
            }
        }
    }

    #[test]
    fn route_options_parsing_and_rejection() {
        assert_eq!(parse_route_options(None).unwrap(), bim_mep::route::RouteOptions::default());
        assert_eq!(parse_route_options(Some("")).unwrap(), bim_mep::route::RouteOptions::default());
        assert_eq!(parse_route_options(Some("{}")).unwrap(), bim_mep::route::RouteOptions::default());
        let parsed = parse_route_options(Some(r#"{"chase":[1.5,2.5],"riser":[3.0,4.0],"dry_run":true}"#)).unwrap();
        assert_eq!(parsed.chase, Some([1.5, 2.5]));
        assert_eq!(parsed.riser, Some([3.0, 4.0]));
        assert!(parsed.dry_run);
        let parsed_camel = parse_route_options(Some(r#"{"dryRun":true}"#)).unwrap();
        assert!(parsed_camel.dry_run);
        assert!(parse_route_options(Some("[]")).is_err());
        assert!(parse_route_options(Some(r#"{"chase":[1]}"#)).is_err());
        assert!(parse_route_options(Some(r#"{"riser":"1,2"}"#)).is_err());
        assert!(parse_route_options(Some(r#"{"dry_run":"yes"}"#)).is_err());
        assert!(parse_route_options(Some("{bad")).is_err());
    }

    #[test]
    fn compose_sheet_export_model_and_route_system_core() {
        let mut session = Session::new();
        let ops_json = r##"{
            "schema": 4,
            "ops": [
                {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0, "name": "Ground Floor"}},
                {"op": "create", "id": "M1", "kind": "Material", "props": {"name": "brick", "base_color": "#a84632"}},
                {"op": "create", "id": "WT", "kind": "WallType", "props": {"layer_thickness": [0.2], "layer_material": [{"ref": "M1"}], "layer_role": ["cladding"]}},
                {"op": "create", "id": "W1", "kind": "Wall", "props": {"level": {"ref": "L0"}, "x1": 0, "y1": 0, "x2": 5, "y2": 0, "height": 2.8, "type": {"ref": "WT"}}},
                {"op": "create", "id": "SYS", "kind": "MepSystem", "props": {"name": "CW", "service": "cold_water", "medium": "water", "density": 998.2, "viscosity": 0.001}},
                {"op": "create", "id": "P1", "kind": "Port", "props": {"system": {"ref": "SYS"}, "x": 0.5, "y": 1.0, "z": 1.0, "kind": "source", "pressure": 300000.0}},
                {"op": "create", "id": "P2", "kind": "Port", "props": {"system": {"ref": "SYS"}, "x": 4.0, "y": 2.5, "z": 1.0, "kind": "sink", "flow": 0.001}}
            ]
        }"##;
        let (doc_ops, _) = ops::validate_and_prepare(session.document(), ops_json).unwrap();
        session.apply(doc_ops);

        // compose_sheet check
        let spec_json = r#"{"size":"A3","viewports":[{"view":"plan:L0@1.2,auto_dims=on","scale":"auto","x":15,"y":72,"w":235,"h":208}],"title":{"project":"Test","number":"A101","scale":"AUTO"}}"#;
        let spec = bim_draw::sheet::parse_sheet_spec(spec_json).unwrap();
        let doc = session.document();
        let model = session.model();
        let sheet = bim_draw::sheet::compose_sheet(doc, &model, &spec).unwrap();
        assert!(bim_draw::sheet::to_svg(&sheet).contains("<svg"));
        assert!(bim_draw::sheet::to_dxf(&sheet).contains("SECTION"));
        assert!(bim_draw::sheet::to_pdf(&sheet).starts_with(b"%PDF-"));

        // export_model check
        assert!(bim_ifc::export::export_ifc4_string(doc, "model.ifc").starts_with("ISO-10303-21;"));
        assert!(bim_ifc::ifcjson::export_ifcjson_string(doc).unwrap().contains("\"type\": \"ifcJSON\""));
        assert!(bim_model::gltf::model_to_gltf_with_doc(doc, &model).contains("\"asset\""));
        assert!(bim_model::gltf::model_to_glb_with_doc(doc, &model).starts_with(b"glTF"));

        // route_system check (dry_run vs commit)
        let dry = bim_mep::route::route_document_with_model(
            doc,
            &model,
            "SYS",
            bim_mep::route::RouteOptions { dry_run: true, ..Default::default() },
        )
        .unwrap();
        assert!(dry.ops.is_empty());
        assert!(!dry.output.synthesized_segments.is_empty());

        let plan = bim_mep::route::route_document_with_model(
            doc,
            &model,
            "SYS",
            bim_mep::route::RouteOptions::default(),
        )
        .unwrap();
        assert!(!plan.ops.is_empty());
        let hash_before = doc.content_hash();
        session.apply(plan.ops);
        assert_ne!(session.document().content_hash(), hash_before);
    }
}
