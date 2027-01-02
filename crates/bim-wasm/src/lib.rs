//! `bim-wasm`: WebAssembly bindings implementing the `Model` contract of `spec/web.md`.
//!
//! Geometry buffers (`familyPositions`, `familyNormals`, `familyIndices`,
//! `familyTriangleMaterial`, `familyRanges`, `instances`, `instanceMesh`, `instanceEntity`,
//! `materials`, `entityFlags`) are exposed as zero-copy typed-array views directly over
//! WebAssembly linear memory via `bim_render::RenderScene`. There are no flat world-space
//! vertex/index buffers. Views remain valid until the next successful `apply`, `setVisibility`,
//! or `setPhase`; callers re-fetch after `generation()` changes.

mod history;
mod infer;
mod ops;
mod spatial;

use std::collections::{BTreeSet, HashMap};

use bim_arch::ArchEngine;
use bim_carbon::CarbonEngine;
use bim_cost_schedule::CostScheduleEngine;
use bim_doc::{Document, EntityId, Op, Value};
use bim_energy::EnergyEngine;
use bim_mep::MepEngine;
use bim_model::Session;
use bim_plugin::{EngineContext, Registry};
use bim_render::{
    hatch_pattern_id, EntityMeta, MaterialUniform, RenderScene, VisibilityFilter,
    ENTITY_FLAG_PHASE_DEMOLISHED,
};
use bim_schema::{kind_discipline, KindRegistry};
use bim_sketch::{InferScene, Measurement};
use bim_struct::StructEngine;
use history::HistoryEntry;
use js_sys::{Float32Array, Uint32Array, Uint8Array};
use spatial::SpatialIndex;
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

fn material_uniform_from_def(m: &bim_model::MaterialDef) -> MaterialUniform {
    let texture_scale = if m.texture_scale.is_finite() && m.texture_scale > 0.0 {
        m.texture_scale as f32
    } else {
        1.0
    };
    MaterialUniform {
        base_color: [
            m.base_color[0].clamp(0.0, 1.0),
            m.base_color[1].clamp(0.0, 1.0),
            m.base_color[2].clamp(0.0, 1.0),
            m.base_color[3].clamp(0.0, 1.0),
        ],
        roughness: m.roughness.clamp(0.0, 1.0),
        metallic: m.metallic.clamp(0.0, 1.0),
        transmission: m.transmission.clamp(0.0, 1.0),
        hatch: hatch_pattern_id(&m.hatch_pattern) as f32,
        texture_id: m.texture.id() as f32,
        texture_scale,
        _pad: [0.0, 0.0],
    }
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
    registry.register_engine(Box::new(EnergyEngine::new()));
    registry.register_engine(Box::new(CarbonEngine::new()));
    registry.register_engine(Box::new(CostScheduleEngine::new()));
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

/// WebAssembly BIM document, incremental canonical instanced scene, trade solver, and drawing exporter.
#[wasm_bindgen]
pub struct Model {
    session: Session,
    names: HashMap<EntityId, String>,
    generation: u32,
    visibility: VisibilityMask,
    active_phase: Option<String>,
    active_option: Option<String>,
    scene: RenderScene,
    infer_scene: Option<InferScene>,
    spatial_index: Option<SpatialIndex>,
    undo_stack: Vec<HistoryEntry>,
    redo_stack: Vec<HistoryEntry>,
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
            active_phase: None,
            active_option: None,
            scene: RenderScene::new(),
            infer_scene: None,
            spatial_index: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        };
        let (doc_ops, names) = ops::validate_and_prepare(model.session.document(), json).map_err(js_err)?;
        model.commit(doc_ops, names, false, false);
        Ok(model)
    }

    /// Atomically applies a JSON ops document. On error, state and `generation()` are unchanged.
    pub fn apply(&mut self, json: &str) -> Result<(), JsValue> {
        let (doc_ops, names) = ops::validate_and_prepare(self.session.document(), json).map_err(js_err)?;
        self.commit(doc_ops, names, true, true);
        Ok(())
    }

    /// Reverts the last mutating transaction by appending compensating forward ops (never truncating
    /// `Document::log()`), bumping `generation()`. Throws if the undo stack is empty.
    pub fn undo(&mut self) -> Result<(), JsValue> {
        let entry = self
            .undo_stack
            .pop()
            .ok_or_else(|| js_err("cannot undo: history is empty"))?;
        self.commit(entry.undo_ops.clone(), entry.names.clone(), true, false);
        self.redo_stack.push(entry);
        Ok(())
    }

    /// Re-applies the last undone transaction by appending compensating forward ops (never
    /// truncating `Document::log()`), bumping `generation()`. Throws if the redo stack is empty.
    pub fn redo(&mut self) -> Result<(), JsValue> {
        let entry = self
            .redo_stack
            .pop()
            .ok_or_else(|| js_err("cannot redo: redo stack is empty"))?;
        self.commit(entry.redo_ops.clone(), entry.names.clone(), true, false);
        self.undo_stack.push(entry);
        Ok(())
    }

    /// Document content hash as 16 lowercase hex digits (matches `bim hash`).
    pub fn hash(&self) -> String {
        format!("{:016x}", self.session.document().content_hash())
    }

    /// Monotonic counter bumped on every successful `apply`, visibility, or phase change.
    pub fn generation(&self) -> u32 {
        self.generation
    }

    /// Zero-copy view of canonical local-space family mesh vertex coordinates (metres, z-up).
    #[wasm_bindgen(js_name = familyPositions)]
    pub fn family_positions(&self) -> Float32Array {
        // SAFETY: caller must re-fetch views after `apply`/`setVisibility`/`setPhase`.
        unsafe { Float32Array::view(self.scene.family_positions()) }
    }

    /// Zero-copy view of canonical local-space family outward unit normals.
    #[wasm_bindgen(js_name = familyNormals)]
    pub fn family_normals(&self) -> Float32Array {
        // SAFETY: caller must re-fetch views after `apply`/`setVisibility`/`setPhase`.
        unsafe { Float32Array::view(self.scene.family_normals()) }
    }

    /// Zero-copy view of canonical family triangle vertex indices (`0..v_cnt` per family range).
    #[wasm_bindgen(js_name = familyIndices)]
    pub fn family_indices(&self) -> Uint32Array {
        // SAFETY: caller must re-fetch views after `apply`/`setVisibility`/`setPhase`.
        unsafe { Uint32Array::view(self.scene.family_indices()) }
    }

    /// Zero-copy view mapping each canonical family triangle to its material index into `materials()`.
    #[wasm_bindgen(js_name = familyTriangleMaterial)]
    pub fn family_triangle_material(&self) -> Uint32Array {
        // SAFETY: caller must re-fetch views after `apply`/`setVisibility`/`setPhase`.
        unsafe { Uint32Array::view(self.scene.family_triangle_material()) }
    }

    /// Zero-copy view of packed `[v_off, v_cnt, i_off, i_cnt]` descriptors (4 `u32`s per family mesh).
    #[wasm_bindgen(js_name = familyRanges)]
    pub fn family_ranges(&self) -> Uint32Array {
        // SAFETY: caller must re-fetch views after `apply`/`setVisibility`/`setPhase`.
        unsafe { Uint32Array::view(self.scene.family_ranges()) }
    }

    /// Zero-copy view of column-major 4x4 proper-rigid instance transforms (16 floats per instance).
    pub fn instances(&self) -> Float32Array {
        // SAFETY: caller must re-fetch views after `apply`/`setVisibility`/`setPhase`.
        unsafe { Float32Array::view(self.scene.instances()) }
    }

    /// Zero-copy view mapping each instance index to its canonical family mesh index.
    #[wasm_bindgen(js_name = instanceMesh)]
    pub fn instance_mesh(&self) -> Uint32Array {
        // SAFETY: caller must re-fetch views after `apply`/`setVisibility`/`setPhase`.
        unsafe { Uint32Array::view(self.scene.instance_mesh()) }
    }

    /// Zero-copy view mapping each instance index to its entity index.
    #[wasm_bindgen(js_name = instanceEntity)]
    pub fn instance_entity(&self) -> Uint32Array {
        // SAFETY: caller must re-fetch views after `apply`/`setVisibility`/`setPhase`.
        unsafe { Uint32Array::view(self.scene.instance_entity()) }
    }

    /// Zero-copy view of the packed PBR material table (`12` floats, `3 × vec4<f32>`, 48 B per
    /// material: `[r, g, b, a, roughness, metallic, transmission, hatch, texture_id, texture_scale, 0, 0]`).
    pub fn materials(&self) -> Float32Array {
        // SAFETY: caller must re-fetch views after `apply`/`setVisibility`/`setPhase`.
        unsafe { Float32Array::view(self.scene.materials()) }
    }

    /// Zero-copy view of per-entity render flags (bit 0 = `Site`, bit 1 = `PhaseDemolished`, bit 2 = `Selected`).
    #[wasm_bindgen(js_name = entityFlags)]
    pub fn entity_flags(&self) -> Uint32Array {
        // SAFETY: caller must re-fetch views after `apply`/`setVisibility`/`setPhase`.
        unsafe { Uint32Array::view(self.scene.entity_flags()) }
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

    /// Sets the active `Phase` and `DesignOption` filters (`null` clears the filter), refreshing views.
    #[wasm_bindgen(js_name = setPhase)]
    pub fn set_phase(&mut self, phase_id: Option<String>, option_id: Option<String>) {
        let p = phase_id.filter(|s| !s.trim().is_empty());
        let o = option_id.filter(|s| !s.trim().is_empty());
        if self.active_phase != p || self.active_option != o {
            self.active_phase = p;
            self.active_option = o;
            self.generation = self.generation.wrapping_add(1);
            self.rebuild_buffers();
        }
    }

    /// Computes physical solar angles for an ISO-8601 timestamp using the model's `Site`
    /// `latitude`, `longitude`, and `true_north_angle` via `bim_render::solar` (NOAA/Meeus SPA).
    #[wasm_bindgen(js_name = solarPosition)]
    pub fn solar_position(&self, iso: &str) -> Result<String, JsValue> {
        let (lat, lon, true_north_rad) = self.site_geo();
        let angles = bim_render::solar::solar_position_iso(iso, lat, lon, true_north_rad)
            .map_err(js_err)?;
        let out = serde_json::json!({
            "azimuthDeg": angles.azimuth_model_deg,
            "azimuthTrueDeg": angles.azimuth_true_deg,
            "elevationDeg": angles.elevation_deg,
            "apparentElevationDeg": angles.apparent_elevation_deg,
            "declinationDeg": angles.declination_deg,
            "equationOfTimeMin": angles.equation_of_time_min,
            "latitude": lat,
            "longitude": lon,
            "trueNorthAngle": true_north_rad,
        });
        serde_json::to_string(&out).map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Returns the entity `_name` (or id string) for an entity index from `instanceEntity()`.
    #[wasm_bindgen(js_name = entityName)]
    pub fn entity_name(&self, index: u32) -> String {
        if (index as usize) >= self.scene.entity_flags().len() {
            return String::new();
        }
        self.name_of(self.scene.entity_id(index))
    }

    /// Runs a built-in trade engine (`arch`, `struct`, `mep`, `energy`, `carbon`, `cost_schedule`)
    /// and returns JSON matching `bim solve --json`.
    pub fn solve(&self, trade: &str) -> Result<String, JsValue> {
        let registry = trade_registry();
        let engine = registry
            .engine(trade)
            .ok_or_else(|| js_err(format!("unknown trade `{trade}`")))?;
        let ctx = EngineContext::new(self.session.document()).with_names(self.names.clone());
        let result = engine.solve(&ctx).map_err(|e| js_err(e.to_string()))?;
        serde_json::to_string(&result).map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Queries the live `bim-spatial` BVH/R*-tree (`within`, `nearest`, `raycast`, `clearance`).
    /// Returns JSON `{"hits":[{"entity","distance","point"?}]}` matching `spec/web.md` / `spec/mcp.md`.
    #[wasm_bindgen(js_name = spatialQuery)]
    pub fn spatial_query(&mut self, query_json: &str) -> Result<String, JsValue> {
        if self.spatial_index.is_none() {
            let compiled = self.session.model();
            self.spatial_index = Some(SpatialIndex::build(
                self.session.document(),
                &self.names,
                &compiled,
            ));
        }
        self.spatial_index
            .as_ref()
            .expect("spatial index populated")
            .query(query_json)
            .map_err(js_err)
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

    /// Returns JSON array of shared authoring lint warnings from `bim_model::lint::lint_document`.
    pub fn lint(&self) -> Result<String, JsValue> {
        let warnings: Vec<serde_json::Value> =
            bim_model::lint::lint_document(self.session.document(), &self.names, None)
                .into_iter()
                .map(|w| {
                    serde_json::json!({
                        "entity": w.entity,
                        "code": w.code,
                        "message": w.message,
                    })
                })
                .collect();
        serde_json::to_string(&warnings)
            .map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Returns the schema v4 catalog (core kinds, typed props, and conventions) from `bim-schema`.
    #[wasm_bindgen(js_name = describeSchema)]
    pub fn describe_schema(&self) -> Result<String, JsValue> {
        let kinds: Vec<serde_json::Value> = bim_schema::CORE_SPECS
            .iter()
            .map(|spec| {
                let props: Vec<serde_json::Value> = spec
                    .props
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "name": p.name,
                            "required": p.required,
                            "type": p.field.prop_type().name(),
                        })
                    })
                    .collect();
                serde_json::json!({
                    "name": spec.name,
                    "physical": spec.physical,
                    "closed": spec.closed,
                    "kernel_only": spec.kernel_only,
                    "props": props,
                })
            })
            .collect();
        let conventions: serde_json::Map<String, serde_json::Value> = bim_schema::CONVENTIONS
            .iter()
            .map(|c| (c.key.to_string(), serde_json::json!(c.summary)))
            .collect();
        let out = serde_json::json!({
            "schema_version": Document::SCHEMA_VERSION,
            "core_kinds": bim_schema::CORE_KINDS.as_slice(),
            "kinds": kinds,
            "conventions": conventions,
        });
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

    /// Synthesizes and/or routes MEP segments for `system_id` (or `"all"` for coordinated routing
    /// across every `MepSystem`) via `bim_mep::route`.
    /// Optional `opts_json`: `{"chase"?: [x, y], "riser"?: [x, y], "dry_run"?: bool}`.
    /// Applies ops atomically (bumping `generation()`) unless `dry_run` is `true`, and returns JSON matching `bim route --json`.
    #[wasm_bindgen(js_name = routeSystem)]
    pub fn route_system(&mut self, system_id: &str, opts_json: Option<String>) -> Result<String, JsValue> {
        let opts = parse_route_options(opts_json.as_deref()).map_err(js_err)?;
        let model = self.session.model();
        let (plan_ops, output_json) = if system_id == "all" {
            let plan = bim_mep::route::route_all_with_model(
                self.session.document(),
                &model,
                opts,
            )
            .map_err(|e| js_err(e.to_string()))?;
            (plan.ops, plan.output.to_json())
        } else {
            let plan = bim_mep::route::route_document_with_model(
                self.session.document(),
                &model,
                system_id,
                opts,
            )
            .map_err(|e| js_err(e.to_string()))?;
            (plan.ops, plan.output.to_json())
        };

        if !opts.dry_run && !plan_ops.is_empty() {
            let mut scratch = self.session.document().clone();
            let mut new_names: Vec<(EntityId, String)> = Vec::new();
            for op in &plan_ops {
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
            self.commit(plan_ops, new_names, true, true);
        }

        serde_json::to_string(&output_json)
            .map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Exports the full model as `"ifc"` / `"IFC4X3_ADD2"`, `"ifcjson"`, `"gltf"`, `"glb_base64"`, or `"gbxml"` matching `bim export`.
    #[wasm_bindgen(js_name = exportModel)]
    pub fn export_model(&self, format: &str) -> Result<String, JsValue> {
        let doc = self.session.document();
        match format {
            "ifc" | "IFC4X3_ADD2" | "ifc4x3_add2" => {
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
            "gbxml" => {
                let ctx = EngineContext::new(doc).with_names(self.names.clone());
                let energy_model = bim_energy::build_energy_model(&ctx);
                let bld_name = doc
                    .entities()
                    .find(|e| e.kind == "Site")
                    .and_then(|e| match e.props.get("name") {
                        Some(Value::Text(s)) if !s.trim().is_empty() => Some(s.as_str()),
                        _ => None,
                    })
                    .unwrap_or("Building");
                Ok(bim_energy::gbxml::to_gbxml(&energy_model, doc, bld_name))
            }
            _ => Err(js_err(format!(
                "unsupported model format `{format}` (expected ifc, IFC4X3_ADD2, ifcjson, gltf, glb_base64, or gbxml)"
            ))),
        }
    }

    /// Exports the full model directly as binary GLB bytes without base64 encoding.
    #[wasm_bindgen(js_name = exportGlb)]
    pub fn export_glb(&self) -> Uint8Array {
        let doc = self.session.document();
        let model = self.session.model();
        let bytes = bim_model::gltf::model_to_glb_with_doc(doc, &model);
        Uint8Array::from(bytes.as_slice())
    }

    /// Imports an IFC4X3/IFC4/IFC2X3 STEP or ifcJSON payload atomically into this model,
    /// returning JSON `{"ops": "<schema-4 JSON ops>", "warnings": [...], "count": <n>}`.
    #[wasm_bindgen(js_name = importIfc)]
    pub fn import_ifc(&mut self, data: &[u8], format: Option<String>) -> Result<String, JsValue> {
        let fmt = format.as_deref().unwrap_or("auto").to_ascii_lowercase();
        let is_json = match fmt.as_str() {
            "ifcjson" | "json" => true,
            "ifc" | "step" | "ifc4x3" | "ifc4x3_add2" => false,
            "auto" => data.iter().copied().find(|b| !b.is_ascii_whitespace()) == Some(b'{'),
            other => {
                return Err(js_err(format!(
                    "unsupported IFC import format `{other}` (expected auto, ifc, or ifcjson)"
                )));
            }
        };
        let imported = if is_json {
            let text = std::str::from_utf8(data)
                .map_err(|_| js_err("ifcJSON input is not valid UTF-8"))?;
            bim_ifc::ifcjson::import_ifcjson(text).map_err(|e| js_err(e.to_string()))?
        } else {
            let step = bim_ifc::StepFile::read(data).map_err(|e| js_err(e.to_string()))?;
            bim_ifc::import::import_ifc(&step).map_err(|e| js_err(e.to_string()))?
        };

        let seeds: HashMap<EntityId, String> = imported
            .entities
            .iter()
            .map(|e| (e.id, e.seed.clone()))
            .collect();
        let name_for = |id: EntityId| -> String {
            seeds
                .get(&id)
                .cloned()
                .unwrap_or_else(|| self.name_of(id))
        };

        let kinds = KindRegistry::core();
        let mut scratch = self.session.document().clone();
        let mut doc_ops: Vec<Op> = Vec::new();
        let mut new_names: Vec<(EntityId, String)> = Vec::new();
        let mut out_ops: Vec<serde_json::Value> = Vec::new();

        for ent in &imported.entities {
            let mut props_obj = serde_json::Map::new();
            let existing = match scratch.get(ent.id) {
                Some(e) if e.kind != ent.kind => {
                    return Err(js_err(format!(
                        "{} cannot be imported as a {}: the model holds it as a {}",
                        ent.seed, ent.kind, e.kind
                    )));
                }
                Some(e) => Some(e.props.clone()),
                None => {
                    if kinds.kind(&ent.kind).is_some() {
                        kinds
                            .check_author_create(&ent.kind, &[])
                            .map_err(|e| js_err(e.to_string()))?;
                    } else if bim_schema::is_kernel_only(&ent.kind) {
                        return Err(js_err(format!(
                            "kind `{}` is kernel-materialized and cannot be imported",
                            ent.kind
                        )));
                    }
                    let create_op = Op::Create {
                        id: ent.id,
                        kind: ent.kind.clone(),
                    };
                    let name_op = Op::Set {
                        id: ent.id,
                        key: "_name".to_string(),
                        value: Value::Text(ent.seed.clone()),
                    };
                    let schema_op = Op::Set {
                        id: ent.id,
                        key: "_schema".to_string(),
                        value: Value::Num(f64::from(Document::SCHEMA_VERSION)),
                    };
                    for op in [create_op, name_op, schema_op] {
                        scratch.apply(op.clone()).map_err(|e| js_err(e.to_string()))?;
                        doc_ops.push(op);
                    }
                    new_names.push((ent.id, ent.seed.clone()));
                    None
                }
            };

            let mut changed_any = existing.is_none();
            for (key, value) in &ent.props {
                if key.starts_with('_') {
                    continue;
                }
                if existing.as_ref().and_then(|p| p.get(key)) == Some(value) {
                    continue;
                }
                if kinds.kind(&ent.kind).is_some()
                    && !(key.contains('.') && bim_schema::core_spec(&ent.kind).is_some())
                {
                    kinds
                        .check_author_set(&ent.kind, key, value)
                        .map_err(|e| js_err(e.to_string()))?;
                }
                let sop = Op::Set {
                    id: ent.id,
                    key: key.clone(),
                    value: value.clone(),
                };
                scratch.apply(sop.clone()).map_err(|e| js_err(e.to_string()))?;
                doc_ops.push(sop);
                if existing.is_none() {
                    props_obj.insert(key.clone(), doc_value_to_json(value, &name_for));
                } else {
                    out_ops.push(serde_json::json!({
                        "op": "set",
                        "id": ent.seed,
                        "key": key,
                        "value": doc_value_to_json(value, &name_for),
                    }));
                }
                changed_any = true;
            }
            if existing.is_none() && changed_any {
                out_ops.push(serde_json::json!({
                    "op": "create",
                    "id": ent.seed,
                    "kind": ent.kind,
                    "props": props_obj,
                }));
            }
        }

        if !doc_ops.is_empty() {
            self.commit(doc_ops, new_names, true, true);
        }

        let ops_doc = serde_json::json!({
            "schema": Document::SCHEMA_VERSION,
            "ops": out_ops,
        });
        let ops_str = serde_json::to_string(&ops_doc)
            .map_err(|e| js_err(format!("JSON serialization failed: {e}")))?;
        let out = serde_json::json!({
            "ops": ops_str,
            "warnings": imported.warnings,
            "count": imported.entities.len(),
        });
        serde_json::to_string(&out).map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Serializes the current document state as a `"schema": 4` JSON ops document.
    #[wasm_bindgen(js_name = toOps)]
    pub fn to_ops(&self) -> Result<String, JsValue> {
        let doc = self.session.document();
        let name_for = |id: EntityId| -> String { self.name_of(id) };
        let mut out_ops = Vec::new();
        for ent in doc.entities() {
            let mut props = serde_json::Map::new();
            for (k, v) in &ent.props {
                if k.starts_with('_') {
                    continue;
                }
                props.insert(k.clone(), doc_value_to_json(v, &name_for));
            }
            out_ops.push(serde_json::json!({
                "op": "create",
                "id": self.name_of(ent.id),
                "kind": ent.kind,
                "props": props,
            }));
        }
        let ops_doc = serde_json::json!({
            "schema": Document::SCHEMA_VERSION,
            "ops": out_ops,
        });
        serde_json::to_string(&ops_doc)
            .map_err(|e| js_err(format!("JSON serialization failed: {e}")))
    }

    /// Composes a 1-to-N sheet ISO 19650 set from `spec_json` and exports as `"svg"`, `"dxf"`, or
    /// `"pdf"` matching `bim sheet`. Returns UTF-8 bytes (SVG/DXF) or PDF 1.7 bytes with the
    /// compact built-in TTF plus optional injected TTF/OTF font buffers (`fonts?: Uint8Array[]`),
    /// outline bookmarks, and clickable callout links.
    #[wasm_bindgen(js_name = composeSheet)]
    pub fn compose_sheet(
        &self,
        spec_json: &str,
        format: &str,
        #[wasm_bindgen(unchecked_param_type = "Uint8Array[] | null | undefined")]
        fonts: Option<js_sys::Array>,
    ) -> Result<Uint8Array, JsValue> {
        if !matches!(format, "svg" | "dxf" | "pdf") {
            return Err(js_err(format!(
                "unsupported sheet format `{format}` (expected svg, dxf, or pdf)"
            )));
        }
        let spec = bim_draw::sheet::parse_sheet_set_spec(spec_json).map_err(js_err)?;
        let mut font_buffers: Vec<Vec<u8>> = Vec::new();
        if format == "pdf" {
            if let Some(arr) = fonts {
                for (i, item) in arr.iter().enumerate() {
                    if !item.is_instance_of::<Uint8Array>() {
                        return Err(js_err(format!("fonts[{i}] must be a Uint8Array")));
                    }
                    let bytes = Uint8Array::new(&item).to_vec();
                    bim_draw::pdf::validate_font(&bytes)
                        .map_err(|e| js_err(format!("fonts[{i}]: {e}")))?;
                    font_buffers.push(bytes);
                }
            }
        }
        let doc = self.session.document();
        let model = self.session.model();
        let composed = bim_draw::sheet::compose_sheet_set(doc, &model, &spec)
            .map_err(|e| js_err(e.to_string()))?;
        let bytes = match format {
            "svg" => bim_draw::sheet::to_svg_set(&composed).into_bytes(),
            "dxf" => bim_draw::sheet::to_dxf_set(&composed).into_bytes(),
            "pdf" => {
                let slices: Vec<&[u8]> = font_buffers.iter().map(Vec::as_slice).collect();
                bim_draw::sheet::to_pdf_set_with_fonts(&composed, &slices)
            }
            _ => unreachable!(),
        };
        Ok(Uint8Array::from(bytes.as_slice()))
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
        self.commit(outcome.ops, outcome.names.into_iter().collect(), true, true);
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

    fn commit(
        &mut self,
        doc_ops: Vec<Op>,
        names: Vec<(EntityId, String)>,
        bump: bool,
        record_history: bool,
    ) {
        let tracked = if record_history {
            Some(history::snapshot_touched(self.session.document(), &doc_ops))
        } else {
            None
        };
        self.session.apply(doc_ops);
        for (id, name) in &names {
            self.names.entry(*id).or_insert_with(|| name.clone());
        }
        if let Some((touched, before)) = tracked {
            if let Some(entry) =
                history::build_entry(&touched, &before, self.session.document(), names)
            {
                self.undo_stack.push(entry);
                self.redo_stack.clear();
            }
        }
        if bump {
            self.generation = self.generation.wrapping_add(1);
        }
        self.infer_scene = None;
        self.spatial_index = None;
        self.rebuild_buffers();
    }

    fn site_geo(&self) -> (f64, f64, f64) {
        let doc = self.session.document();
        for ent in doc.entities() {
            if ent.kind == "Site" {
                let num_or_zero = |k: &str| match ent.props.get(k) {
                    Some(Value::Num(v)) if v.is_finite() => *v,
                    _ => 0.0,
                };
                let lat = num_or_zero("latitude").clamp(-90.0, 90.0);
                let lon = num_or_zero("longitude").clamp(-180.0, 180.0);
                let tn = num_or_zero("true_north_angle");
                return (lat, lon, tn);
            }
        }
        (0.0, 0.0, 0.0)
    }

    fn resolve_entity_by_label(&self, doc: &Document, kind: &str, label: &str) -> Option<EntityId> {
        doc.entities().find(|e| {
            e.kind == kind
                && (self.name_of(e.id) == label
                    || e.id.to_ulid_string() == label
                    || matches!(e.props.get("name"), Some(Value::Text(n)) if n == label))
        }).map(|e| e.id)
    }

    fn evaluate_phase_and_option(
        &self,
        doc: &Document,
        id: EntityId,
        active_phase_order: Option<f64>,
        active_option: Option<(EntityId, String)>,
    ) -> (bool, u32) {
        let Some(ent) = doc.get(id) else {
            return (true, 0);
        };
        let mut extra_flags = 0u32;

        if let Some(p_order) = active_phase_order {
            if let Some(Value::Ref(cid)) = ent.props.get("phase_created") {
                if let Some(Value::Num(c_order)) = doc.get(*cid).and_then(|p| p.props.get("order")) {
                    if *c_order > p_order {
                        return (false, 0);
                    }
                }
            }
            if let Some(Value::Ref(did)) = ent.props.get("phase_demolished") {
                if let Some(Value::Num(d_order)) = doc.get(*did).and_then(|p| p.props.get("order")) {
                    if *d_order < p_order {
                        return (false, 0);
                    }
                    if (*d_order - p_order).abs() <= 1e-9 {
                        extra_flags |= ENTITY_FLAG_PHASE_DEMOLISHED;
                    }
                }
            }
        }

        if let Some(Value::Ref(oid)) = ent.props.get("design_option") {
            if let Some(opt_ent) = doc.get(*oid) {
                let opt_set = match opt_ent.props.get("set") {
                    Some(Value::Text(s)) => s.as_str(),
                    _ => "",
                };
                let is_primary = matches!(opt_ent.props.get("is_primary"), Some(Value::Bool(true)));
                if let Some((active_oid, ref active_set)) = active_option {
                    if opt_set == active_set.as_str() {
                        if *oid != active_oid {
                            return (false, 0);
                        }
                    } else if !is_primary {
                        return (false, 0);
                    }
                } else if !is_primary {
                    return (false, 0);
                }
            }
        }

        (true, extra_flags)
    }

    fn rebuild_buffers(&mut self) {
        let mut scene = RenderScene::new();
        let model = self.session.model();

        let mat_uniforms: Vec<MaterialUniform> = if model.materials.is_empty() {
            vec![MaterialUniform::default()]
        } else {
            model.materials.iter().map(material_uniform_from_def).collect()
        };
        let n_mats = mat_uniforms.len() as u32;
        scene.set_materials(&mat_uniforms);

        let doc = self.session.document();
        let active_phase_order = self.active_phase.as_deref().and_then(|label| {
            let pid = self.resolve_entity_by_label(doc, "Phase", label)?;
            match doc.get(pid)?.props.get("order") {
                Some(Value::Num(o)) if o.is_finite() => Some(*o),
                _ => None,
            }
        });
        let active_option = self.active_option.as_deref().and_then(|label| {
            let oid = self.resolve_entity_by_label(doc, "DesignOption", label)?;
            let set = match doc.get(oid)?.props.get("set") {
                Some(Value::Text(s)) => s.clone(),
                _ => String::new(),
            };
            Some((oid, set))
        });

        let filter = VisibilityFilter {
            disciplines: self.visibility.disciplines.clone(),
            hide_kinds: self.visibility.hide_kinds.clone(),
            hide_levels: self.visibility.hide_levels.clone(),
        };
        scene.set_visibility(filter);

        for el in &model.elements {
            if el.mesh.bounds().is_none() || el.mesh.triangles.is_empty() {
                continue;
            }
            let (phase_vis, extra_flags) =
                self.evaluate_phase_and_option(doc, el.id, active_phase_order, active_option.clone());
            if !phase_vis {
                continue;
            }
            let level = element_level(doc, el.id).map(|lid| self.name_of(lid));
            let meta = EntityMeta {
                discipline: kind_discipline(&el.kind).name().to_string(),
                kind: el.kind.clone(),
                level,
            };
            let mat_ids: Vec<u32> = (0..el.mesh.triangles.len())
                .map(|ti| {
                    let raw = el.mesh.material_ids.get(ti).copied().unwrap_or(0);
                    if raw < n_mats { raw } else { 0 }
                })
                .collect();
            scene.set_mesh_with_materials(
                el.id,
                &el.mesh.positions,
                &el.mesh.triangles,
                &mat_ids,
                meta,
            );
            if extra_flags != 0 {
                scene.set_entity_flags(el.id, extra_flags);
            }
        }

        scene.flush();
        self.scene = scene;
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
    fn materials_twelve_float_packing_canonical_instancing_and_entity_flags() {
        let mut model = Model {
            session: Session::new(),
            names: HashMap::new(),
            generation: 0,
            visibility: VisibilityMask::default(),
            active_phase: None,
            active_option: None,
            scene: RenderScene::new(),
            infer_scene: None,
            spatial_index: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        };
        let ops_json = r##"{
            "schema": 4,
            "ops": [
                {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0}},
                {"op": "create", "id": "M_BRICK", "kind": "Material", "props": {"name": "brick", "base_color": "#a84632", "roughness": 0.85, "texture": "brick", "texture_scale": 0.85}},
                {"op": "create", "id": "M_GRASS", "kind": "Material", "props": {"name": "lawn", "base_color": "#4f7d32", "roughness": 0.95, "texture": "grass", "texture_scale": 2.5}},
                {"op": "create", "id": "WT", "kind": "WallType", "props": {"layer_thickness": [0.2], "layer_material": [{"ref": "M_BRICK"}], "layer_role": ["cladding"]}},
                {"op": "create", "id": "W1", "kind": "Wall", "props": {"level": {"ref": "L0"}, "x1": 0, "y1": 0, "x2": 3, "y2": 0, "height": 2.8, "type": {"ref": "WT"}}},
                {"op": "create", "id": "W2", "kind": "Wall", "props": {"level": {"ref": "L0"}, "x1": 0, "y1": 5, "x2": 3, "y2": 5, "height": 2.8, "type": {"ref": "WT"}}},
                {"op": "create", "id": "S1", "kind": "Site", "props": {"ground_elevation": 0.0, "earth_depth": 0.0, "terrain_vertices": [-10,-10,0, 10,-10,0, 10,10,0, -10,10,0], "terrain_triangles": [0,1,2,0,2,3], "material": {"ref": "M_GRASS"}}}
            ]
        }"##;
        let (doc_ops, names) = ops::validate_and_prepare(model.session.document(), ops_json).unwrap();
        model.commit(doc_ops, names, false, false);

        let mats = model.scene.materials();
        assert_eq!(mats.len() % 12, 0);
        let mut found_brick = false;
        let mut found_grass = false;
        for chunk in mats.chunks_exact(12) {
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

        // Congruent walls W1 and W2 share one canonical family mesh!
        assert_eq!(model.scene.instance_mesh().len(), 3);
        assert_eq!(model.scene.instance_entity().len(), 3);
        assert_eq!(model.scene.family_count(), 2, "W1 and W2 should deduplicate into one family");

        let flags = model.scene.entity_flags();
        assert_eq!(flags.len(), 3);
        for (idx, &flag) in flags.iter().enumerate() {
            let name = model.name_of(model.scene.entity_id(idx as u32));
            if name == "S1" {
                assert_eq!(flag & 1, 1);
            } else {
                assert_eq!(flag & 1, 0);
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

    #[test]
    fn undo_redo_compensating_ops_and_all_six_engines_and_spatial_and_gbxml_and_sheet_set() {
        let mut model = Model {
            session: Session::new(),
            names: HashMap::new(),
            generation: 0,
            visibility: VisibilityMask::default(),
            active_phase: None,
            active_option: None,
            scene: RenderScene::new(),
            infer_scene: None,
            spatial_index: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        };
        let ops_json = r##"{
            "schema": 4,
            "ops": [
                {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0, "name": "Ground"}},
                {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0, "name": "Roof"}},
                {"op": "create", "id": "M1", "kind": "Material", "props": {"name": "brick", "base_color": "#a84632", "conductivity": 0.7, "density": 1800, "embodied_carbon": 0.24, "cost_rate": 120.0}},
                {"op": "create", "id": "WT", "kind": "WallType", "props": {"layer_thickness": [0.2], "layer_material": [{"ref": "M1"}], "layer_role": ["cladding"]}},
                {"op": "create", "id": "W1", "kind": "Wall", "props": {"level": {"ref": "L0"}, "x1": 0, "y1": 0, "x2": 6, "y2": 0, "height": 3.0, "type": {"ref": "WT"}}},
                {"op": "create", "id": "W2", "kind": "Wall", "props": {"level": {"ref": "L0"}, "x1": 6, "y1": 0, "x2": 6, "y2": 4, "height": 3.0, "type": {"ref": "WT"}}},
                {"op": "create", "id": "W3", "kind": "Wall", "props": {"level": {"ref": "L0"}, "x1": 6, "y1": 4, "x2": 0, "y2": 4, "height": 3.0, "type": {"ref": "WT"}}},
                {"op": "create", "id": "W4", "kind": "Wall", "props": {"level": {"ref": "L0"}, "x1": 0, "y1": 4, "x2": 0, "y2": 0, "height": 3.0, "type": {"ref": "WT"}}},
                {"op": "create", "id": "SP1", "kind": "Space", "props": {"level": {"ref": "L0"}, "x": 3, "y": 2, "name": "Room", "use": "office"}},
                {"op": "create", "id": "S1", "kind": "Slab", "props": {"level": {"ref": "L1"}, "boundary": [0, 0, 6, 0, 6, 4, 0, 4], "thickness": 0.2}},
                {"op": "create", "id": "SYS1", "kind": "MepSystem", "props": {"name": "CW", "service": "cold_water", "medium": "water", "density": 998.2, "viscosity": 0.001}},
                {"op": "create", "id": "P1", "kind": "Port", "props": {"system": {"ref": "SYS1"}, "x": 0.5, "y": 1.0, "z": 1.0, "kind": "source", "pressure": 300000.0}},
                {"op": "create", "id": "P2", "kind": "Port", "props": {"system": {"ref": "SYS1"}, "x": 5.0, "y": 1.0, "z": 1.0, "kind": "sink", "flow": 0.001}},
                {"op": "create", "id": "SYS2", "kind": "MepSystem", "props": {"name": "HW", "service": "hot_water", "medium": "water", "density": 983.2, "viscosity": 0.0005}},
                {"op": "create", "id": "P3", "kind": "Port", "props": {"system": {"ref": "SYS2"}, "x": 0.5, "y": 3.0, "z": 1.0, "kind": "source", "pressure": 300000.0}},
                {"op": "create", "id": "P4", "kind": "Port", "props": {"system": {"ref": "SYS2"}, "x": 5.0, "y": 3.0, "z": 1.0, "kind": "sink", "flow": 0.001}}
            ]
        }"##;
        let (doc_ops, names) = ops::validate_and_prepare(model.session.document(), ops_json).unwrap();
        model.commit(doc_ops, names, false, false);
        let h0 = model.hash();
        let log0 = model.session.document().log().len();

        // All 6 built-in engines registered.
        let reg = trade_registry();
        for trade in ["arch", "struct", "mep", "energy", "carbon", "cost_schedule"] {
            let eng = reg.engine(trade).unwrap_or_else(|| panic!("missing engine {trade}"));
            let ctx = EngineContext::new(model.session.document()).with_names(model.names.clone());
            assert!(eng.solve(&ctx).is_ok(), "engine {trade} failed");
        }

        // Undo / redo via compensating forward ops preserves append-only log.
        let edit_json = r#"{"schema":4,"ops":[{"op":"set","id":"W1","key":"height","value":3.5},{"op":"set","id":"SP1","key":"name","value":"Studio"}]}"#;
        let (e_ops, e_names) = ops::validate_and_prepare(model.session.document(), edit_json).unwrap();
        model.commit(e_ops, e_names, true, true);
        let h1 = model.hash();
        let log1 = model.session.document().log().len();
        assert_ne!(h0, h1);
        assert!(log1 > log0);
        let entry = model.undo_stack.pop().unwrap();
        model.commit(entry.undo_ops.clone(), entry.names.clone(), true, false);
        model.redo_stack.push(entry);
        assert_eq!(model.hash(), h0);
        assert!(model.session.document().log().len() > log1, "undo must append forward ops");
        let entry = model.redo_stack.pop().unwrap();
        model.commit(entry.redo_ops.clone(), entry.names.clone(), true, false);
        model.undo_stack.push(entry);
        assert_eq!(model.hash(), h1);

        // Undo back to h0 so spatial/gbxml tests see clean heights.
        let entry = model.undo_stack.pop().unwrap();
        model.commit(entry.undo_ops.clone(), entry.names.clone(), true, false);
        assert_eq!(model.hash(), h0);

        // Spatial queries (all 4 kinds).
        let compiled = model.session.model();
        let idx = SpatialIndex::build(model.session.document(), &model.names, &compiled);
        let within: serde_json::Value = serde_json::from_str(
            &idx.query(r#"{"kind":"within","min":[-1,-1,-1],"max":[7,0.5,4]}"#).unwrap(),
        ).unwrap();
        assert!(within["hits"].as_array().unwrap().iter().any(|h| h["entity"] == "W1"));

        let nearest: serde_json::Value = serde_json::from_str(
            &idx.query(r#"{"kind":"nearest","point":[3,0.05,1.5],"k":1}"#).unwrap(),
        ).unwrap();
        assert_eq!(nearest["hits"][0]["entity"], "W1");

        let ray: serde_json::Value = serde_json::from_str(
            &idx.query(r#"{"kind":"raycast","origin":[3,-2,1.5],"direction":[0,1,0]}"#).unwrap(),
        ).unwrap();
        assert_eq!(ray["hits"][0]["entity"], "W1");
        assert!((ray["hits"][0]["distance"].as_f64().unwrap() - 1.9).abs() < 1e-4);

        let clr: serde_json::Value = serde_json::from_str(
            &idx.query(r#"{"kind":"clearance","entity":"W1","radius":5.0}"#).unwrap(),
        ).unwrap();
        assert!(!clr["hits"].as_array().unwrap().is_empty());

        // gbXML export.
        let ctx = EngineContext::new(model.session.document()).with_names(model.names.clone());
        let em = bim_energy::build_energy_model(&ctx);
        let gbxml = bim_energy::gbxml::to_gbxml(&em, model.session.document(), "Building");
        assert!(gbxml.contains("<gbXML") && gbxml.contains("</gbXML>"));

        // Coordinated route_all_with_model.
        let multi = bim_mep::route::route_all_with_model(
            model.session.document(),
            &compiled,
            bim_mep::route::RouteOptions { dry_run: true, ..Default::default() },
        ).unwrap();
        assert!(!multi.output.to_json().is_null());

        // 1-to-N sheet set composition.
        let set_json = r#"{"sheets":[
            {"size":"A3","viewports":[{"view":"plan:L0@1.2","scale":"auto","x":15,"y":120,"w":180,"h":140}],"title":{"project":"T","number":"A101"}},
            {"size":"A3","viewports":[{"view":"elevation:s","scale":"auto","x":15,"y":120,"w":180,"h":140}],"title":{"project":"T","number":"A201"}}
        ]}"#;
        let spec = bim_draw::sheet::parse_sheet_set_spec(set_json).unwrap();
        let set = bim_draw::sheet::compose_sheet_set(model.session.document(), &compiled, &spec).unwrap();
        assert!(bim_draw::sheet::to_svg_set(&set).contains("data-sheet-count=\"2\""));
        assert!(bim_draw::sheet::to_dxf_set(&set).contains("*Paper_Space0"));
        let pdf = bim_draw::sheet::to_pdf_set_with_fonts(&set, &[]);
        assert!(pdf.starts_with(b"%PDF-1.7"));
        assert!(String::from_utf8_lossy(&pdf).contains("/Count 2"));
    }
}
