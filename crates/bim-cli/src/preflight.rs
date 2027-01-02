//! In-memory preflight validation shared by `bim apply --dry-run` (and reusable by frontends).
//! Runs schema/desugaring validation, geometry compilation, diagnostics, clash delta, shared
//! authoring lint rules, and optional trade/standards checks without mutating disk.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use bim_doc::EntityId;
use bim_model::clash::{clash, DEFAULT_CLEARANCE};
use bim_model::lint::{clash_warnings, lint_document, AuthoringWarning};
use bim_plugin::EngineContext;
use serde_json::{json, Map, Value};

use crate::engines;
use crate::ops::{self, AuthoredOp, LineOp};
use crate::project::{arch_rooms, Project};

/// Shipped declarative standards packs checked when `with_trades` is enabled.
const SHIPPED_PACKS: [&str; 3] = ["ibc", "eurocode", "accessibility"];

/// Result of running [`preflight_ops`] against a project without mutating disk.
#[derive(Debug, Clone)]
pub struct PreflightResult {
    pub valid: bool,
    pub reasons: Vec<String>,
    pub ops: Vec<LineOp>,
    pub after_hash: String,
    pub clashes_before: usize,
    pub clashes_after: usize,
    pub diagnostics_before: usize,
    pub diagnostics_after: usize,
    pub new_diagnostics: Vec<Value>,
    pub warnings: Vec<AuthoringWarning>,
    pub trades: Option<Value>,
    pub violations_before: Option<usize>,
    pub violations_after: Option<usize>,
    pub new_violations: Option<Vec<Value>>,
}

impl PreflightResult {
    /// Serializes the preflight result as JSON suitable for `bim apply --dry-run --json`.
    pub fn to_json(&self) -> Value {
        if !self.valid {
            return json!({
                "ok": false,
                "valid": false,
                "dry_run": true,
                "error": self.reasons.first().map(String::as_str).unwrap_or(""),
                "errors": self.reasons,
                "reasons": self.reasons,
            });
        }
        let warnings_json: Vec<Value> = self
            .warnings
            .iter()
            .map(|w| {
                json!({
                    "entity": w.entity,
                    "code": w.code,
                    "message": w.message,
                })
            })
            .collect();
        let mut obj = Map::new();
        obj.insert("ok".into(), json!(true));
        obj.insert("valid".into(), json!(true));
        obj.insert("dry_run".into(), json!(true));
        obj.insert("ops_applied".into(), json!(self.ops.len()));
        obj.insert("hash".into(), json!(self.after_hash));
        obj.insert(
            "clashes".into(),
            json!({ "before": self.clashes_before, "after": self.clashes_after }),
        );
        obj.insert(
            "diagnostics".into(),
            json!({
                "before": self.diagnostics_before,
                "after": self.diagnostics_after,
                "new": self.new_diagnostics,
            }),
        );
        obj.insert("warnings".into(), json!(warnings_json));
        if let Some(trades) = &self.trades {
            obj.insert("trades".into(), trades.clone());
        }
        if let (Some(vb), Some(va), Some(vn)) =
            (self.violations_before, self.violations_after, &self.new_violations)
        {
            obj.insert(
                "violations".into(),
                json!({ "before": vb, "after": va, "new": vn }),
            );
        }
        Value::Object(obj)
    }
}

/// Validates and dry-runs `authored` ops against `project` in memory (never mutating disk).
pub fn preflight_ops(
    project: &Project,
    authored: &[(String, AuthoredOp)],
    with_trades: bool,
) -> Result<PreflightResult, String> {
    let mut after_doc = project.doc.clone();
    let ops = match ops::desugar_and_validate_all(
        authored,
        &mut after_doc,
        &project.kinds,
        project.names_map(),
    ) {
        Ok(ops) => ops,
        Err(reasons) => {
            return Ok(PreflightResult {
                valid: false,
                reasons,
                ops: Vec::new(),
                after_hash: format!("{:016x}", project.doc.content_hash()),
                clashes_before: 0,
                clashes_after: 0,
                diagnostics_before: 0,
                diagnostics_after: 0,
                new_diagnostics: Vec::new(),
                warnings: Vec::new(),
                trades: None,
                violations_before: None,
                violations_after: None,
                new_violations: None,
            });
        }
    };

    let mut after_names: HashMap<EntityId, String> = project
        .doc
        .entities()
        .map(|e| (e.id, project.name(e.id)))
        .collect();
    for d in project.dangling() {
        after_names
            .entry(d.target)
            .or_insert_with(|| project.name(d.target));
    }
    let mut touched = BTreeSet::new();
    for op in &ops {
        for name in op.names() {
            after_names
                .entry(ops::resolve_id(name))
                .or_insert_with(|| name.to_string());
        }
        match op {
            LineOp::Create { seed, .. } | LineOp::Set { seed, .. } => {
                touched.insert(ops::resolve_id(seed));
            }
            LineOp::Delete { .. } => {}
        }
    }

    let before_ctx = project.engine_context();
    let after_ctx = EngineContext::new(&after_doc)
        .with_names(after_names.clone())
        .with_kinds(&project.kinds)
        .with_rooms_fn(arch_rooms);

    let before_clash = clash(&project.doc, before_ctx.model(), DEFAULT_CLEARANCE);
    let after_clash = clash(&after_doc, after_ctx.model(), DEFAULT_CLEARANCE);

    let before_diags = &before_ctx.model().diagnostics;
    let after_diags = &after_ctx.model().diagnostics;
    let old_diag_keys: HashSet<(String, String, Option<String>, String)> = before_diags
        .iter()
        .map(|d| (d.entity.clone(), d.code.clone(), d.prop.clone(), d.message.clone()))
        .collect();
    let new_diagnostics: Vec<Value> = after_diags
        .iter()
        .filter(|d| {
            !old_diag_keys.contains(&(d.entity.clone(), d.code.clone(), d.prop.clone(), d.message.clone()))
        })
        .map(|d| {
            json!({
                "entity": d.entity,
                "code": d.code,
                "prop": d.prop,
                "message": d.message,
            })
        })
        .collect();

    let mut warnings = lint_document(&after_doc, &after_names, Some(&touched));
    warnings.extend(clash_warnings(&before_clash, &after_clash));

    let (mut trades_out, mut vb_out, mut va_out, mut vn_out) = (None, None, None, None);
    if with_trades {
        let reg = engines::registry_for(&project.dir, &project.kinds);
        let mut trades = Map::new();
        for name in reg.engine_names() {
            let Some(engine) = reg.engine(&name) else {
                continue;
            };
            let before_res = engine
                .solve(&before_ctx)
                .map_err(|e| format!("engine `{name}` failed: {e}"))?;
            let before_metrics = engine.metrics(&before_res);
            let after_res = engine
                .solve(&after_ctx)
                .map_err(|e| format!("engine `{name}` failed: {e}"))?;
            let after_metrics = engine.metrics(&after_res);
            let mut pairs: BTreeMap<String, (f64, f64)> = BTreeMap::new();
            for m in before_metrics {
                pairs.entry(m.key).or_insert((0.0, 0.0)).0 = m.value;
            }
            for m in after_metrics {
                pairs.entry(m.key).or_insert((0.0, 0.0)).1 = m.value;
            }
            let mut trade_obj = Map::new();
            for (k, (b, a)) in pairs {
                trade_obj.insert(k, json!({ "before": b, "after": a }));
            }
            trades.insert(name, Value::Object(trade_obj));
        }
        trades_out = Some(Value::Object(trades));

        let mut before_violations = Vec::new();
        let mut after_violations = Vec::new();
        for pack in SHIPPED_PACKS {
            let Some(rule_set) = reg.rule_set(pack) else {
                continue;
            };
            before_violations.extend(
                rule_set
                    .try_check(&before_ctx)
                    .map_err(|e| format!("rule set `{pack}` failed: {e}"))?,
            );
            after_violations.extend(
                rule_set
                    .try_check(&after_ctx)
                    .map_err(|e| format!("rule set `{pack}` failed: {e}"))?,
            );
        }
        let old_keys: HashSet<(String, String)> = before_violations
            .iter()
            .map(|v| (v.rule.clone(), v.entity.clone()))
            .collect();
        let new_v: Vec<Value> = after_violations
            .iter()
            .filter(|v| !old_keys.contains(&(v.rule.clone(), v.entity.clone())))
            .map(|v| {
                json!({
                    "rule": v.rule,
                    "entity": v.entity,
                    "message": v.message,
                    "measured": v.measured,
                    "limit": v.limit,
                })
            })
            .collect();
        vb_out = Some(before_violations.len());
        va_out = Some(after_violations.len());
        vn_out = Some(new_v);
    }

    Ok(PreflightResult {
        valid: true,
        reasons: Vec::new(),
        ops,
        after_hash: format!("{:016x}", after_doc.content_hash()),
        clashes_before: before_clash.hard.len(),
        clashes_after: after_clash.hard.len(),
        diagnostics_before: before_diags.len(),
        diagnostics_after: after_diags.len(),
        new_diagnostics,
        warnings,
        trades: trades_out,
        violations_before: vb_out,
        violations_after: va_out,
        new_violations: vn_out,
    })
}
