//! Project access, trade/standard registry, and shared read projections over `<dir>`.
//!
//! Nothing is cached on disk or in memory across calls: [`open`] re-reads `<dir>/plugins` and
//! `<dir>/doc.oplog` on every tool/resource request so external edits take effect immediately.

use std::path::Path;

use bim_arch::ArchEngine;
use bim_cli::ops;
use bim_cli::project::Project;
use bim_mep::MepEngine;
use bim_model::clash::ClashReport;
use bim_model::Model;
use bim_plugin::Registry;
use bim_struct::StructEngine;
use serde_json::{Map, Number, Value};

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
    for rule_set in bim_codes::shipped() {
        registry.register_rule_set(rule_set);
    }
    registry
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

/// Renders a 2D drawing view as SVG, matching `bim export --format svg --view <view>`.
pub fn render_svg(project: &Project, view: &str) -> Result<String, String> {
    let parsed = bim_draw::View::parse(&project.doc, view).map_err(|e| e.to_string())?;
    let model = Model::compile(&project.doc);
    let drawing = bim_draw::draw(&project.doc, &model, &parsed);
    Ok(bim_draw::svg::to_svg(&drawing))
}

/// Encodes a [`ClashReport`] in the exact shape of `bim clash --json`.
pub fn clash_report_json(report: &ClashReport) -> Value {
    let hard: Vec<Value> = report
        .hard
        .iter()
        .map(|c| {
            let mut obj = Map::new();
            obj.insert("a".to_string(), Value::String(c.a.clone()));
            obj.insert("b".to_string(), Value::String(c.b.clone()));
            obj.insert("volume".to_string(), json_num(c.volume));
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
