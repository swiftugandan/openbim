//! Project access, trade/standard registry, and shared read projections over `<dir>`.
//!
//! Nothing is cached on disk or in memory across calls: [`open`] re-reads `<dir>/plugins` and
//! `<dir>/doc.oplog` on every tool/resource request so external edits take effect immediately.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use bim_arch::ArchEngine;
use bim_carbon::CarbonEngine;
use bim_cli::ops;
use bim_cli::project::Project;
use bim_cost_schedule::CostScheduleEngine;
use bim_doc::{Document, EntityId, Op, Value as DocValue};
use bim_energy::EnergyEngine;
use bim_mep::MepEngine;
use bim_model::clash::ClashReport;
use bim_model::links::fs_loader::{load_and_mount_links, LinkError};
use bim_model::phase::{resolve_option, resolve_phase};
use bim_model::{Model, ModelDiagnostic};
use bim_plugin::{
    EngineContext, EngineError, Metric, Registry, Room, StandardRuleSet, TradeEngine, Violation,
    WasmTradeEngine,
};
use bim_schema::KindRegistry;
use bim_struct::StructEngine;
use serde_json::{json, Map, Number, Value};

/// Lazy wrapper around a trade package's `openbim:trade@1.0.0` component so missing or invalid
/// engine files fail only when the engine (or rule set) is actually invoked (spec/plugins.md).
struct PackageTrade {
    name: String,
    path: PathBuf,
    loaded: OnceLock<Result<WasmTradeEngine, EngineError>>,
}

impl PackageTrade {
    fn new(name: String, path: PathBuf) -> Arc<PackageTrade> {
        Arc::new(PackageTrade { name, path, loaded: OnceLock::new() })
    }

    fn engine(&self) -> Result<&WasmTradeEngine, EngineError> {
        self.loaded
            .get_or_init(|| WasmTradeEngine::load(&self.path, &self.name))
            .as_ref()
            .map_err(Clone::clone)
    }
}

struct PackageHandle(Arc<PackageTrade>);

impl TradeEngine for PackageHandle {
    fn name(&self) -> &str {
        &self.0.name
    }

    fn solve(&self, ctx: &EngineContext<'_>) -> Result<Value, EngineError> {
        self.0.engine()?.solve(ctx)
    }

    fn metrics(&self, result: &Value) -> Vec<Metric> {
        self.0
            .loaded
            .get()
            .and_then(|r| r.as_ref().ok())
            .map(|e| e.metrics(result))
            .unwrap_or_default()
    }
}

impl StandardRuleSet for PackageHandle {
    fn id(&self) -> &str {
        &self.0.name
    }

    fn check(&self, ctx: &EngineContext<'_>) -> Vec<Violation> {
        match self.try_check(ctx) {
            Ok(violations) => violations,
            Err(e) => panic!("{e}"),
        }
    }

    fn try_check(&self, ctx: &EngineContext<'_>) -> Result<Vec<Violation>, EngineError> {
        self.0.engine()?.try_check(ctx)
    }
}

/// Opens `<dir>` fresh from disk, validating trade packages and replaying `doc.oplog`.
pub fn open(dir: &Path) -> Result<Project, String> {
    Project::open(dir).map_err(|e| e.to_string())
}

/// Builds the [`Registry`] of shipped trade engines and declarative standards packs.
pub fn registry() -> Registry {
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

/// Builds the [`Registry`] of shipped trades/standards plus every trade package in `kinds` that
/// declares an `engine` component (registered lazily under its package name).
pub fn registry_for(dir: &Path, kinds: &KindRegistry) -> Registry {
    let mut reg = registry();
    for pkg in kinds.packages() {
        if let Some(engine_rel) = &pkg.engine {
            let wasm_path = dir.join("plugins").join(&pkg.name).join(engine_rel);
            let trade = PackageTrade::new(pkg.name.clone(), wasm_path);
            reg.register_engine(Box::new(PackageHandle(Arc::clone(&trade))));
            reg.register_rule_set(Box::new(PackageHandle(trade)));
        }
    }
    reg
}

/// Lazy room provider for `trade-engine` plugins, matching `bim solve --trade arch`.
pub fn arch_rooms(ctx: &EngineContext<'_>) -> Vec<Room> {
    let Ok(result) = ArchEngine::new().solve(ctx) else {
        return Vec::new();
    };
    let Some(rooms) = result.get("rooms").and_then(Value::as_array) else {
        return Vec::new();
    };
    rooms
        .iter()
        .filter_map(|r| {
            let id = r.get("id")?.as_str()?.to_string();
            let level = r.get("level")?.as_str()?.to_string();
            let area = r.get("area")?.as_f64()?;
            let boundary = r
                .get("boundary")?
                .as_array()?
                .iter()
                .flat_map(|pt| {
                    pt.as_array()
                        .into_iter()
                        .flat_map(|coords| coords.iter().filter_map(Value::as_f64))
                })
                .collect();
            Some(Room { id, level, area, boundary })
        })
        .collect()
}

/// Encodes a [`Violation`] in the exact shape of `bim validate --json`.
pub fn violation_json(v: &Violation) -> Value {
    let mut obj = Map::new();
    obj.insert("rule".to_string(), Value::String(v.rule.clone()));
    obj.insert("entity".to_string(), Value::String(v.entity.clone()));
    obj.insert("message".to_string(), Value::String(v.message.clone()));
    obj.insert("measured".to_string(), json_num(v.measured));
    obj.insert("limit".to_string(), json_num(v.limit));
    Value::Object(obj)
}

/// Encodes materialized `ConflictDiagnostic` entities in the exact shape of `bim validate --json`.
pub fn conflicts_json(ctx: &EngineContext<'_>) -> Vec<Value> {
    ctx.entities()
        .into_iter()
        .filter(|(_, e)| e.kind == "ConflictDiagnostic")
        .map(|(name, e)| {
            let mut c = Map::new();
            c.insert("id".to_string(), Value::String(name));
            for key in ["entity", "key", "target", "reason"] {
                let value = e.props.get(key).map_or(Value::Null, |v| ctx.value_json(v));
                c.insert(key.to_string(), value);
            }
            Value::Object(c)
        })
        .collect()
}

/// Encodes an `f64` as a JSON number, mapping non-finite values to `null` (spec/schema.md).
pub fn json_num(x: f64) -> Value {
    Number::from_f64(x).map_or(Value::Null, Value::Number)
}

/// Formats a live entity in the exact shape of `bim show --json`: `{"id","kind","props"}`.
pub fn entity_json(project: &Project, name: &str) -> Result<Value, String> {
    let id = ops::resolve_id(name);
    let entity = project.doc.get(id).ok_or_else(|| format!("entity `{name}` not found"))?;
    let ctx = project.engine_context();
    let mut out = Map::new();
    out.insert("id".to_string(), Value::String(project.name(id)));
    out.insert("kind".to_string(), Value::String(entity.kind.clone()));
    out.insert("props".to_string(), ctx.props_json(entity));
    Ok(Value::Object(out))
}

/// Lists all live entities as `[{"id","kind"}]`, sorted by `id` byte-wise.
pub fn entities_list(project: &Project) -> Vec<Value> {
    let ctx = project.engine_context();
    ctx.entities()
        .into_iter()
        .map(|(id, entity)| {
            let mut obj = Map::new();
            obj.insert("id".to_string(), Value::String(id));
            obj.insert("kind".to_string(), Value::String(entity.kind.clone()));
            Value::Object(obj)
        })
        .collect()
}

/// Encodes materialized [`ModelDiagnostic`] records in the exact shape of `bim diagnostics --json`.
pub fn diagnostics_json(diags: &[ModelDiagnostic]) -> Vec<Value> {
    diags
        .iter()
        .map(|d| {
            json!({
                "entity": d.entity,
                "code": d.code,
                "prop": d.prop,
                "message": d.message,
            })
        })
        .collect()
}

/// Loads and mounts all active `ModelLink`s present in `doc` relative to `project_dir`.
pub fn mount_doc_links(
    doc: &Document,
    project_dir: &Path,
    model: &mut Model,
    link_root: Option<&Path>,
) -> Result<(), String> {
    if !doc.entities().any(|e| e.kind == "ModelLink") {
        return Ok(());
    }
    load_and_mount_links(doc, model, project_dir, link_root, &load_link_target)
        .map_err(|e| e.to_string())
}

fn load_link_target(canon_path: &Path) -> Result<(Document, KindRegistry), LinkError> {
    if canon_path.is_dir() {
        let sub = open(canon_path)
            .map_err(|e| LinkError::Io(format!("cannot open linked project `{}`: {e}", canon_path.display())))?;
        return Ok((sub.doc, sub.kinds));
    }
    if canon_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ifc"))
    {
        let bytes = std::fs::read(canon_path)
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
                value: DocValue::Text(ent.seed),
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

/// Compiles `project.doc` with extension kinds and mounts all active `ModelLink`s.
pub fn compile_with_links(project: &Project) -> Result<Model, String> {
    let mut model = Model::compile_with_kinds(&project.doc, &project.kinds);
    mount_doc_links(&project.doc, &project.dir, &mut model, None)?;
    Ok(model)
}

/// Resolves optional `phase` and `option` selectors against `doc`.
pub fn resolve_phase_option(
    doc: &Document,
    phase: Option<&str>,
    option: Option<&str>,
) -> Result<(Option<EntityId>, Option<EntityId>), String> {
    let phase_id = match phase {
        Some(s) => {
            let id = resolve_phase(doc, s).ok_or_else(|| format!("unknown phase `{s}`"))?;
            Some(id)
        }
        None => None,
    };
    let option_id = match option {
        Some(s) => {
            let id = resolve_option(doc, s).ok_or_else(|| format!("unknown design option `{s}`"))?;
            Some(id)
        }
        None => None,
    };
    Ok((phase_id, option_id))
}

/// Extracts site geolocation `(latitude, longitude, true_north_angle)` from `doc`, defaulting to `(0, 0, 0)`.
pub fn site_geolocation(doc: &Document) -> (f64, f64, f64) {
    let mut sites: Vec<_> = doc.entities().filter(|e| e.kind == "Site").collect();
    sites.sort_by_key(|e| e.id);
    let Some(site) = sites.first() else {
        return (0.0, 0.0, 0.0);
    };
    let num_or_zero = |k: &str| -> f64 {
        match site.props.get(k) {
            Some(DocValue::Num(v)) if v.is_finite() => *v,
            _ => 0.0,
        }
    };
    (
        num_or_zero("latitude").clamp(-90.0, 90.0),
        num_or_zero("longitude").clamp(-180.0, 180.0),
        num_or_zero("true_north_angle"),
    )
}

/// Renders a 2D drawing view as SVG, matching `bim export --format svg --view <view>`.
pub fn render_svg(project: &Project, view: &str) -> Result<String, String> {
    render_svg_with_opts(project, view, None, None, None, None, None, None)
}

/// Renders a 2D drawing view as SVG with optional depth, hidden-line, auto-dims, discipline,
/// phase, and design-option overrides (matching `bim export --format svg`).
#[allow(clippy::too_many_arguments)]
pub fn render_svg_with_opts(
    project: &Project,
    view: &str,
    depth: Option<f64>,
    hidden: Option<bool>,
    auto_dims: Option<bool>,
    discipline: Option<&str>,
    phase: Option<&str>,
    option: Option<&str>,
) -> Result<String, String> {
    let mut parsed = bim_draw::View::parse(&project.doc, view).map_err(|e| e.to_string())?;
    if let Some(d) = depth {
        if !(d.is_finite() && d > 0.0) {
            return Err("argument `depth` must be a positive finite number".to_string());
        }
        parsed.depth = Some(d);
    }
    if let Some(h) = hidden {
        parsed.hidden = Some(h);
    }
    if let Some(ad) = auto_dims {
        parsed.auto_dims = ad;
    }
    if let Some(ds_str) = discipline {
        let ds = bim_draw::parse_disciplines(ds_str)
            .map_err(|m| format!("invalid `discipline`: {m}"))?;
        parsed.disciplines = Some(ds);
    }
    let (phase_id, option_id) = resolve_phase_option(&project.doc, phase, option)?;
    let mut model = Model::compile_with_kinds(&project.doc, &project.kinds);
    mount_doc_links(&project.doc, &project.dir, &mut model, None)?;
    let model = model.filter_phase_option(phase_id, option_id);
    let filtered_doc = if phase_id.is_some() || option_id.is_some() {
        Some(bim_model::phase::filter_document(&project.doc, phase_id, option_id))
    } else {
        None
    };
    let draw_doc = filtered_doc.as_ref().unwrap_or(&project.doc);
    let drawing = bim_draw::draw(draw_doc, &model, &parsed);
    Ok(bim_draw::svg::to_svg(&drawing))
}

/// Encodes a [`ClashReport`] in the exact shape of `bim clash --json`.
pub fn clash_report_json(report: &ClashReport) -> Value {
    clash_report_json_with_detail(report, false)
}

pub fn clash_report_json_with_detail(report: &ClashReport, detail: bool) -> Value {
    let hard: Vec<Value> = report
        .hard
        .iter()
        .map(|c| {
            let mut obj = Map::new();
            obj.insert("a".to_string(), Value::String(c.a.clone()));
            obj.insert("b".to_string(), Value::String(c.b.clone()));
            obj.insert("volume".to_string(), json_num(c.volume));
            if detail {
                obj.insert(
                    "part_a".to_string(),
                    c.part_a.clone().map(Value::String).unwrap_or(Value::Null),
                );
                obj.insert(
                    "part_b".to_string(),
                    c.part_b.clone().map(Value::String).unwrap_or(Value::Null),
                );
                obj.insert(
                    "centroid".to_string(),
                    c.centroid
                        .map(|[x, y, z]| Value::Array(vec![json_num(x), json_num(y), json_num(z)]))
                        .unwrap_or(Value::Null),
                );
                obj.insert(
                    "overlap_bbox".to_string(),
                    c.overlap_bbox
                        .map(|(lo, hi)| {
                            Value::Array(vec![
                                Value::Array(vec![json_num(lo[0]), json_num(lo[1]), json_num(lo[2])]),
                                Value::Array(vec![json_num(hi[0]), json_num(hi[1]), json_num(hi[2])]),
                            ])
                        })
                        .unwrap_or(Value::Null),
                );
            }
            Value::Object(obj)
        })
        .collect();

    let soft: Vec<Value> = report
        .soft
        .iter()
        .map(|c| {
            let mut obj = Map::new();
            obj.insert("a".to_string(), Value::String(c.a.clone()));
            obj.insert("b".to_string(), Value::String(c.b.clone()));
            obj.insert("distance".to_string(), json_num(c.distance));
            Value::Object(obj)
        })
        .collect();

    let mut matrix = Map::new();
    for (kind, row) in &report.matrix {
        let mut row_map = Map::new();
        for (other, count) in row {
            row_map.insert(other.clone(), Value::Number(Number::from(*count)));
        }
        matrix.insert(kind.clone(), Value::Object(row_map));
    }

    let mut out = Map::new();
    out.insert("hard".to_string(), Value::Array(hard));
    out.insert("soft".to_string(), Value::Array(soft));
    out.insert("matrix".to_string(), Value::Object(matrix));
    Value::Object(out)
}
