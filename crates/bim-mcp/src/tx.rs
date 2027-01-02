//! Transactional dry-run proposals and atomic commits (`propose_transaction` / `commit_transaction`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use bim_cli::ops::{self, LineOp};
use bim_doc::{Document, EntityId, Value as DocValue};
use bim_model::clash::{clash, DEFAULT_CLEARANCE};
use bim_plugin::EngineContext;
use bim_schema::{KindRegistry, SchemaError};
use bim_solver::{Constraint as SolverConstraint, Sketch};
use serde_json::{json, Map, Value};

use crate::project;

/// Coordinates and constraint values whose magnitude exceeds this are skipped by the solver check
/// (matching `bim-crdt`'s `MAX_MAGNITUDE`).
const MAX_MAGNITUDE: f64 = 1e100;

/// Shipped declarative standards packs summed in `violations` (spec/mcp.md, TASKS.md T6.3).
const SHIPPED_PACKS: [&str; 3] = ["ibc", "eurocode", "accessibility"];

struct PendingTx {
    base_hash: u64,
    ops: Vec<LineOp>,
}

/// Per-server session state holding valid, uncommitted transaction proposals.
#[derive(Default)]
pub struct TxStore {
    next_id: u64,
    pending: HashMap<String, PendingTx>,
}

impl TxStore {
    /// Creates an empty transaction store.
    pub fn new() -> Self {
        Self::default()
    }

    fn insert(&mut self, base_hash: u64, ops: Vec<LineOp>) -> String {
        self.next_id += 1;
        let id = format!("tx-{}", self.next_id);
        self.pending.insert(id.clone(), PendingTx { base_hash, ops });
        id
    }
}

/// Validates `ops_value` against `<dir>` without modifying disk and returns either
/// `{"valid": false, "reasons": [...]}` or the full before/after diff report with a `tx` id.
pub fn propose(dir: &Path, store: &mut TxStore, ops_value: &Value) -> Result<Value, String> {
    if !ops_value.is_array() {
        return Err("argument `ops` must be an array".to_string());
    }
    let project = project::open(dir)?;

    let wrapped = json!({
        "schema": Document::SCHEMA_VERSION,
        "ops": ops_value,
    });
    let wrapped_text = serde_json::to_string(&wrapped).map_err(|e| e.to_string())?;
    let parsed = match ops::parse_authored_json_ops(&wrapped_text) {
        Ok(parsed) => parsed,
        Err(reason) => return Ok(invalid(vec![reason])),
    };

    let reserved_reasons: Vec<String> = parsed
        .iter()
        .filter_map(|(index, op)| {
            op.key().filter(|key| key.starts_with('_')).map(|key| {
                format!(
                    "ops[{index}]: key `{key}` is reserved (keys starting with `_` are set by bim itself)"
                )
            })
        })
        .collect();
    if !reserved_reasons.is_empty() {
        return Ok(invalid(reserved_reasons));
    }

    let authored: Vec<(String, ops::AuthoredOp)> = parsed
        .into_iter()
        .map(|(index, op)| (format!("ops[{index}]"), op))
        .collect();
    let mut after_doc = project.doc.clone();
    let ops: Vec<LineOp> = match ops::desugar_and_validate(
        &authored,
        &mut after_doc,
        &project.kinds,
        project.names_map(),
    ) {
        Ok(ops) => ops,
        Err(reason) => return Ok(invalid(vec![enrich_schema_error(&reason, &project.kinds)])),
    };

    let mut after_names: HashMap<EntityId, String> =
        project.doc.entities().map(|e| (e.id, project.name(e.id))).collect();
    for d in project.dangling() {
        after_names.entry(d.target).or_insert_with(|| project.name(d.target));
    }
    for op in &ops {
        for name in op.names() {
            after_names
                .entry(ops::resolve_id(name))
                .or_insert_with(|| name.to_string());
        }
    }

    let before_ctx = project.engine_context();
    let after_ctx = EngineContext::new(&after_doc)
        .with_names(after_names.clone())
        .with_kinds(&project.kinds)
        .with_rooms_fn(project::arch_rooms);

    let registry = project::registry_for(&project.dir, &project.kinds);

    let solver = evaluate_solver(&after_doc);

    let mut trades = Map::new();
    for name in registry.engine_names() {
        let Some(engine) = registry.engine(&name) else {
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
        for (key, (before, after)) in pairs {
            trade_obj.insert(
                key,
                json!({
                    "before": project::json_num(before),
                    "after": project::json_num(after),
                }),
            );
        }
        trades.insert(name, Value::Object(trade_obj));
    }

    let before_clash = clash(&project.doc, before_ctx.model(), DEFAULT_CLEARANCE);
    let after_clash = clash(&after_doc, after_ctx.model(), DEFAULT_CLEARANCE);
    let clashes_before = before_clash.hard.len();
    let clashes_after = after_clash.hard.len();

    let mut before_violations = Vec::new();
    let mut after_violations = Vec::new();
    for pack in SHIPPED_PACKS {
        let rule_set = registry
            .rule_set(pack)
            .ok_or_else(|| format!("rule set `{pack}` is not registered"))?;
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
    let new_violations: Vec<Value> = after_violations
        .iter()
        .filter(|v| !old_keys.contains(&(v.rule.clone(), v.entity.clone())))
        .map(project::violation_json)
        .collect();

    let conflicts = project::conflicts_json(&after_ctx);

    let before_diags = &before_ctx.model().diagnostics;
    let after_diags = &after_ctx.model().diagnostics;
    let old_diag_keys: HashSet<(String, String, Option<String>, String)> = before_diags
        .iter()
        .map(|d| (d.entity.clone(), d.code.clone(), d.prop.clone(), d.message.clone()))
        .collect();
    let new_diags: Vec<_> = after_diags
        .iter()
        .filter(|d| {
            !old_diag_keys.contains(&(d.entity.clone(), d.code.clone(), d.prop.clone(), d.message.clone()))
        })
        .cloned()
        .collect();

    let warnings = collect_warnings(&after_doc, &after_names, &ops, &before_clash, &after_clash);

    let tx_id = store.insert(project.doc.content_hash(), ops);

    Ok(json!({
        "tx": tx_id,
        "valid": true,
        "solver": solver,
        "trades": Value::Object(trades),
        "clashes": {
            "before": clashes_before,
            "after": clashes_after,
        },
        "violations": {
            "before": before_violations.len(),
            "after": after_violations.len(),
            "new": new_violations,
        },
        "conflicts": conflicts,
        "diagnostics": {
            "before": before_diags.len(),
            "after": after_diags.len(),
            "new": project::diagnostics_json(&new_diags),
        },
        "warnings": warnings,
    }))
}

/// Atomically applies a previously proposed transaction if `<dir>` still matches its `base_hash`.
pub fn commit(dir: &Path, store: &mut TxStore, tx_id: &str) -> Result<Value, String> {
    if !store.pending.contains_key(tx_id) {
        return Err(format!("unknown transaction `{tx_id}`"));
    }
    let project = project::open(dir)?;
    let pending = store
        .pending
        .remove(tx_id)
        .ok_or_else(|| format!("unknown transaction `{tx_id}`"))?;

    let current_hash = project.doc.content_hash();
    if current_hash != pending.base_hash {
        return Err(format!(
            "transaction `{tx_id}` is stale (expected hash {:016x}, found {:016x})",
            pending.base_hash, current_hash
        ));
    }

    let mut scratch = project.doc.clone();
    let mut touched = std::collections::BTreeSet::new();
    for op in &pending.ops {
        check_kinds(&project.kinds, &scratch, op).map_err(|e| e.to_string())?;
        op.apply_to(&mut scratch).map_err(|e| op.describe_error(&e))?;
        match op {
            LineOp::Create { seed, .. } | LineOp::Set { seed, .. } => {
                touched.insert(ops::resolve_id(seed));
            }
            LineOp::Delete { seed } => {
                touched.remove(&ops::resolve_id(seed));
            }
        }
    }
    for id in touched {
        if let Some(entity) = scratch.get(id) {
            project
                .kinds
                .check_entity(&scratch, entity)
                .map_err(|e| e.to_string())?;
        }
    }
    project
        .apply_ops(&pending.ops, &scratch)
        .map_err(|e| e.to_string())?;

    Ok(json!({ "hash": format!("{:016x}", scratch.content_hash()) }))
}

fn invalid(reasons: Vec<String>) -> Value {
    json!({
        "valid": false,
        "reasons": reasons,
    })
}

/// Mirrors `bim apply`'s kind-registry validation (spec/schema.md, Extension kinds).
fn check_kinds(kinds: &KindRegistry, doc: &Document, op: &LineOp) -> Result<(), SchemaError> {
    match op {
        LineOp::Create { kind, .. } => kinds.check_author_create(kind, &[]),
        LineOp::Set { seed, key, value } => match doc.get(ops::resolve_id(seed)) {
            Some(entity) if kinds.kind(&entity.kind).is_some() => {
                kinds.check_author_set(&entity.kind, key, &value.to_value())
            }
            _ => Ok(()),
        },
        LineOp::Delete { .. } => Ok(()),
    }
}

fn finite_num(v: Option<&DocValue>) -> Option<f64> {
    match v {
        Some(DocValue::Num(x)) if x.is_finite() && x.abs() <= MAX_MAGNITUDE => Some(*x),
        _ => None,
    }
}

fn point_xy(doc: &Document, id: EntityId) -> Option<(f64, f64)> {
    let e = doc.get(id)?;
    if e.kind != "Point" {
        return None;
    }
    Some((finite_num(e.props.get("x"))?, finite_num(e.props.get("y"))?))
}

fn evaluate_solver(doc: &Document) -> Value {
    let mut sketch = Sketch::new();
    let mut handles = BTreeMap::new();

    for e in doc.entities() {
        if e.kind != "Constraint" {
            continue;
        }
        let kind = match e.props.get("kind") {
            Some(DocValue::Text(k)) if k == "coincident" => None,
            Some(DocValue::Text(k)) if k == "distance" => match finite_num(e.props.get("value")) {
                Some(d) => Some(d),
                None => continue,
            },
            _ => continue,
        };
        let (Some(DocValue::Ref(a)), Some(DocValue::Ref(b))) = (e.props.get("a"), e.props.get("b"))
        else {
            continue;
        };
        let (Some(axy), Some(bxy)) = (point_xy(doc, *a), point_xy(doc, *b)) else {
            continue;
        };
        let pa = *handles.entry(*a).or_insert_with(|| sketch.add_point(axy.0, axy.1));
        let pb = *handles.entry(*b).or_insert_with(|| sketch.add_point(bxy.0, bxy.1));
        sketch.add(match kind {
            None => SolverConstraint::Coincident(pa, pb),
            Some(d) => SolverConstraint::Distance(pa, pb, d),
        });
    }

    let report = sketch.solve();
    json!({
        "status": format!("{:?}", report.status),
        "dof": report.dof,
    })
}

fn enrich_schema_error(reason: &str, kinds: &KindRegistry) -> String {
    if let Some(idx) = reason.find("declares no prop `") {
        // Message format: "... kind `<Kind>` declares no prop `<prop>`"
        let prefix = &reason[..idx];
        if let Some(kind_start) = prefix.rfind("kind `") {
            let after_marker = &prefix[kind_start + "kind `".len()..];
            if let Some(kind_end) = after_marker.find('`') {
                let kind_name = &after_marker[..kind_end];
                if let Some(def) = kinds.kind(kind_name) {
                    let valid_props: Vec<&str> = def.props.keys().map(String::as_str).collect();
                    if !valid_props.is_empty() {
                        return format!(
                            "{reason} (valid props for `{kind_name}`: {}; see bim://doc/schema)",
                            valid_props.join(", ")
                        );
                    }
                }
            }
        }
        return format!("{reason} (see bim://doc/schema)");
    }
    if reason.contains("unknown kind `") {
        return format!("{reason} (see bim://doc/schema for valid kinds)");
    }
    reason.to_string()
}

fn dedup_boundary_vertices(boundary: &DocValue) -> Option<Vec<[f64; 2]>> {
    let DocValue::List(items) = boundary else {
        return None;
    };
    if items.len() < 6 || items.len() % 2 != 0 {
        return None;
    }
    let mut flat = Vec::with_capacity(items.len());
    for item in items {
        match item {
            DocValue::Num(x) if x.is_finite() => flat.push(*x),
            _ => return None,
        }
    }
    let mut pts: Vec<[f64; 2]> = Vec::with_capacity(flat.len() / 2);
    for chunk in flat.chunks_exact(2) {
        let p = [chunk[0], chunk[1]];
        if pts
            .last()
            .is_some_and(|prev| (prev[0] - p[0]).hypot(prev[1] - p[1]) <= 1e-12)
        {
            continue;
        }
        pts.push(p);
    }
    if pts.len() >= 2 {
        let first = pts[0];
        let last = pts[pts.len() - 1];
        if (first[0] - last[0]).hypot(first[1] - last[1]) <= 1e-12 {
            pts.pop();
        }
    }
    (pts.len() >= 3).then_some(pts)
}

fn collect_warnings(
    after_doc: &Document,
    after_names: &HashMap<EntityId, String>,
    ops: &[LineOp],
    before_clash: &bim_model::clash::ClashReport,
    after_clash: &bim_model::clash::ClashReport,
) -> Vec<Value> {
    let mut touched = std::collections::BTreeSet::new();
    for op in ops {
        match op {
            LineOp::Create { seed, .. } | LineOp::Set { seed, .. } => {
                touched.insert(ops::resolve_id(seed));
            }
            LineOp::Delete { .. } => {}
        }
    }

    let mut warnings = Vec::new();
    for id in touched {
        let Some(entity) = after_doc.get(id) else {
            continue;
        };
        let entity_name = after_names
            .get(&id)
            .cloned()
            .or_else(|| match entity.props.get("_name") {
                Some(DocValue::Text(s)) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_else(|| id.to_string());

        match entity.kind.as_str() {
            "WallType" => {
                if let Some(DocValue::List(items)) = entity.props.get("layer_role") {
                    let roles: Vec<&str> = items
                        .iter()
                        .filter_map(|v| match v {
                            DocValue::Text(s) => Some(s.as_str()),
                            _ => None,
                        })
                        .collect();
                    if roles.len() >= 2
                        && roles[0] == "cladding"
                        && roles[1..]
                            .iter()
                            .any(|r| *r == "core" || *r == "finish_int")
                    {
                        warnings.push(json!({
                            "entity": entity_name,
                            "code": "hint.wall_type.cladding_first",
                            "message": format!(
                                "WallType `{entity_name}` lists `cladding` as layer 0 before `core`/`finish_int`. Layers run left-to-right along wall direction (x1,y1 -> x2,y2), so for CCW exterior perimeter walls layer 0 faces inward and exterior `cladding` normally belongs last."
                            ),
                        }));
                    }
                }
            }
            "RoofPlane" => {
                if entity.props.contains_key("vault_radius") {
                    continue;
                }
                let has_eave = entity.props.contains_key("eave_elevation");
                let has_ridge = entity.props.contains_key("ridge_elevation");
                if has_eave == has_ridge {
                    continue;
                }
                let (Some(slope), Some(angle)) = (
                    finite_num(entity.props.get("slope")),
                    finite_num(entity.props.get("angle")),
                ) else {
                    continue;
                };
                if !(slope > 0.0) {
                    continue;
                }
                let Some(boundary) = entity.props.get("boundary") else {
                    continue;
                };
                let Some(pts) = dedup_boundary_vertices(boundary) else {
                    continue;
                };
                let n = pts.len();
                let anchor_idx = match entity.props.get("anchor_edge") {
                    None => 0usize,
                    Some(DocValue::Num(x))
                        if x.is_finite()
                            && x.fract() == 0.0
                            && *x >= 0.0
                            && (*x as usize) < n =>
                    {
                        *x as usize
                    }
                    Some(_) => continue,
                };
                let (ca, sa) = (angle.cos(), angle.sin());
                let projs: Vec<f64> = pts.iter().map(|p| p[0] * ca + p[1] * sa).collect();
                let s_min = projs.iter().copied().fold(f64::INFINITY, f64::min);
                let s_max = projs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let pa_proj = projs[anchor_idx];
                let pb_proj = projs[(anchor_idx + 1) % n];

                if has_eave {
                    let anchor_s = pa_proj.min(pb_proj);
                    if anchor_s > s_min + 1e-3 {
                        let best_edge = (0..n)
                            .min_by(|&i, &j| {
                                let mi = projs[i].max(projs[(i + 1) % n]);
                                let mj = projs[j].max(projs[(j + 1) % n]);
                                mi.total_cmp(&mj).then_with(|| i.cmp(&j))
                            })
                            .unwrap_or(0);
                        let drop = slope * (anchor_s - s_min);
                        warnings.push(json!({
                            "entity": entity_name,
                            "code": "hint.roof_plane.eave_not_lowest_edge",
                            "message": format!(
                                "RoofPlane `{entity_name}` sets `eave_elevation` on `anchor_edge` {anchor_idx}, which is not the lowest edge along `angle` — the eave will drop {drop:.3} m below `eave_elevation`. Reorder `boundary` to start on edge {best_edge}, set `anchor_edge: {best_edge}`, or use `ridge_elevation`."
                            ),
                        }));
                    }
                } else {
                    let anchor_s = pa_proj.max(pb_proj);
                    if anchor_s < s_max - 1e-3 {
                        let best_edge = (0..n)
                            .max_by(|&i, &j| {
                                let mi = projs[i].min(projs[(i + 1) % n]);
                                let mj = projs[j].min(projs[(j + 1) % n]);
                                mi.total_cmp(&mj).then_with(|| j.cmp(&i))
                            })
                            .unwrap_or(0);
                        warnings.push(json!({
                            "entity": entity_name,
                            "code": "hint.roof_plane.ridge_not_highest_edge",
                            "message": format!(
                                "RoofPlane `{entity_name}` sets `ridge_elevation` on `anchor_edge` {anchor_idx}, which is not the highest edge along `angle`. Reorder `boundary` to start on edge {best_edge}, set `anchor_edge: {best_edge}`, or use `eave_elevation`."
                            ),
                        }));
                    }
                }
            }
            _ => {}
        }
    }

    let old_pairs: HashSet<(&str, &str)> = before_clash
        .hard
        .iter()
        .map(|c| (c.a.as_str(), c.b.as_str()))
        .collect();
    for c in after_clash
        .hard
        .iter()
        .filter(|c| !old_pairs.contains(&(c.a.as_str(), c.b.as_str())))
        .take(10)
    {
        warnings.push(json!({
            "entity": c.a,
            "code": "hint.clash.new_hard",
            "message": format!(
                "New hard clash between `{}` and `{}` (overlap {:.4} m³). Inspect with `clash_matrix` before committing.",
                c.a, c.b, c.volume
            ),
        }));
    }

    warnings
}
