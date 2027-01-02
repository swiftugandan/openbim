//! `bim-cost-schedule`: 5D BOQ cost estimation and 4D CPM schedule engine
//! ([`CostScheduleEngine`], trade `cost_schedule`).
//!
//! * **5D Cost:** sums `Material.cost_rate × quantity` across compiled elements (wall layers, slabs,
//!   roofs, foundations, columns, beams, chimneys, stairs, ramps, railings, curtain walls, openings,
//!   finishes, and MEP segments), attributing per-element costs to `wbs_task` (`tasks[].cost`) and
//!   `phase_created` (`phase_cashflow[]`).
//! * **4D Schedule (CPM):** runs a forward/backward Critical Path Method pass over all
//!   `ScheduleTask` entities (`wbs`, `name`, `start_day`, `duration_days`, `predecessors`),
//!   computing early/late dates, flagging `is_critical`, extracting `critical_path`, and rejecting
//!   cyclic precedence graphs with [`EngineError::Input`].
//!
//! Output JSON matches `spec/cli.md`:
//! `{"total_cost","duration_days","critical_path":[task_id],"tasks":[{"id","wbs","name","start_day","end_day","duration_days","cost","is_critical"}],"phase_cashflow":[{"phase","cost"}]}`.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use bim_doc::{Document, Entity, EntityId, Value};
use bim_model::{Model, PartRole};
use bim_plugin::{EngineContext, EngineError, Metric, TradeEngine};
use serde_json::{json, Value as Json};

/// The `cost_schedule` trade engine.
#[derive(Debug, Clone, Copy, Default)]
pub struct CostScheduleEngine;

impl CostScheduleEngine {
    pub fn new() -> Self {
        CostScheduleEngine
    }
}

impl TradeEngine for CostScheduleEngine {
    fn name(&self) -> &str {
        "cost_schedule"
    }

    fn solve(&self, ctx: &EngineContext<'_>) -> Result<Json, EngineError> {
        solve_cost_schedule(ctx)
    }

    fn metrics(&self, result: &Json) -> Vec<Metric> {
        let total_cost = result
            .get("total_cost")
            .and_then(Json::as_f64)
            .filter(|x| x.is_finite())
            .unwrap_or(0.0);
        let duration_days = result
            .get("duration_days")
            .and_then(Json::as_f64)
            .filter(|x| x.is_finite())
            .unwrap_or(0.0);
        vec![
            Metric { key: "total_cost".to_string(), value: total_cost },
            Metric { key: "duration_days".to_string(), value: duration_days },
        ]
    }
}

struct TaskIn {
    id: EntityId,
    name_id: String,
    wbs: String,
    label: String,
    authored_start: f64,
    duration: f64,
    preds: Vec<EntityId>,
}

fn solve_cost_schedule(ctx: &EngineContext<'_>) -> Result<Json, EngineError> {
    let doc = ctx.document();
    let model = ctx.model();
    let ents = ctx.entities();
    let names: BTreeMap<EntityId, &str> = ents.iter().map(|(n, e)| (e.id, n.as_str())).collect();
    let by_id: BTreeMap<EntityId, &Entity> = ents.iter().map(|(_, e)| (e.id, *e)).collect();

    // Index Material.cost_rate by EntityId and name.
    let mut rate_by_mat_id: BTreeMap<EntityId, f64> = BTreeMap::new();
    let mut mat_id_by_name: BTreeMap<String, EntityId> = BTreeMap::new();
    for (name, e) in &ents {
        if e.kind == "Material" {
            let rate = get_num(e, "cost_rate").filter(|&r| r >= 0.0).unwrap_or(0.0);
            rate_by_mat_id.insert(e.id, rate);
            mat_id_by_name.insert(name.clone(), e.id);
            if let Some(Value::Text(mname)) = e.props.get("name") {
                mat_id_by_name.insert(mname.clone(), e.id);
            }
        }
    }

    let rate_for_mat = |mid: Option<EntityId>, fallback: Option<&str>| -> f64 {
        if let Some(id) = mid {
            if let Some(&r) = rate_by_mat_id.get(&id) {
                return r;
            }
        }
        if let Some(lbl) = fallback {
            if let Some(&id) = mat_id_by_name.get(lbl) {
                if let Some(&r) = rate_by_mat_id.get(&id) {
                    return r;
                }
            }
        }
        0.0
    };

    let rate_for_def = |mat_id: u32| -> f64 {
        if let Some(def) = model.materials.get(mat_id as usize) {
            rate_for_mat(def.id, Some(&def.name))
        } else {
            0.0
        }
    };

    let rate_for_product = |prod_id: EntityId| -> f64 {
        let Some(&prod) = by_id.get(&prod_id) else { return 0.0 };
        if let Some(r) = get_num(prod, "cost_rate").filter(|&r| r >= 0.0) {
            return r;
        }
        match prod.props.get("material") {
            Some(Value::Ref(mid)) => rate_for_mat(Some(*mid), None),
            _ => 0.0,
        }
    };

    let ref_mat = |e: &Entity, key: &str| -> Option<EntityId> {
        match e.props.get(key) {
            Some(Value::Ref(id)) if rate_by_mat_id.contains_key(id) => Some(*id),
            _ => None,
        }
    };

    // Phases ordered by Phase.order then name.
    let mut phases: Vec<(EntityId, String, f64)> = ents
        .iter()
        .filter(|(_, e)| e.kind == "Phase")
        .map(|(n, e)| {
            let label = match e.props.get("name") {
                Some(Value::Text(s)) if !s.is_empty() => s.clone(),
                _ => n.clone(),
            };
            let order = get_num(e, "order").unwrap_or(0.0);
            (e.id, label, order)
        })
        .collect();
    phases.sort_by(|a, b| a.2.total_cmp(&b.2).then(a.1.cmp(&b.1)));
    let phase_label_by_id: BTreeMap<EntityId, String> = phases.iter().map(|(id, l, _)| (*id, l.clone())).collect();

    // Tasks for CPM.
    let mut tasks_in: Vec<TaskIn> = ents
        .iter()
        .filter(|(_, e)| e.kind == "ScheduleTask")
        .map(|(name_id, e)| {
            let wbs = match e.props.get("wbs") {
                Some(Value::Text(s)) => s.clone(),
                _ => name_id.clone(),
            };
            let label = match e.props.get("name") {
                Some(Value::Text(s)) => s.clone(),
                _ => name_id.clone(),
            };
            let authored_start = get_num(e, "start_day").unwrap_or(0.0).max(0.0);
            let duration = get_num(e, "duration_days").unwrap_or(0.0).max(0.0);
            let preds = match e.props.get("predecessors") {
                Some(Value::List(items)) => items
                    .iter()
                    .filter_map(|v| match v {
                        Value::Ref(id) => Some(*id),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            TaskIn { id: e.id, name_id: name_id.clone(), wbs, label, authored_start, duration, preds }
        })
        .collect();
    tasks_in.sort_by(|a, b| a.wbs.cmp(&b.wbs).then(a.name_id.cmp(&b.name_id)));
    let task_idx: BTreeMap<EntityId, usize> = tasks_in.iter().enumerate().map(|(i, t)| (t.id, i)).collect();

    // Cost accumulators.
    let mut total_cost = 0.0;
    let mut task_costs: Vec<f64> = vec![0.0; tasks_in.len()];
    let mut phase_costs: BTreeMap<String, f64> = BTreeMap::new();
    let mut unphased_cost = 0.0;

    let mut charge = |e: Option<&Entity>, cost: f64| {
        if !(cost > 0.0 && cost.is_finite()) {
            return;
        }
        total_cost += cost;
        if let Some(ent) = e {
            if let Some(Value::Ref(tid)) = ent.props.get("wbs_task") {
                if let Some(&ti) = task_idx.get(tid) {
                    task_costs[ti] += cost;
                }
            }
            if let Some(Value::Ref(pid)) = ent.props.get("phase_created") {
                if let Some(pl) = phase_label_by_id.get(pid) {
                    *phase_costs.entry(pl.clone()).or_insert(0.0) += cost;
                    return;
                }
            }
        }
        unphased_cost += cost;
    };

    // 1. Walls: layer volumes (m3) + finishes (m2).
    for w in &model.walls {
        let ent = by_id.get(&w.id).copied();
        let mut cost = 0.0;
        for layer in &w.layers {
            cost += layer.volume.max(0.0) * rate_for_mat(layer.material_id, Some(&layer.material));
        }
        if let Some(e) = ent {
            for slot in ["finish_left", "finish_right"] {
                if let Some(Value::Ref(pid)) = e.props.get(slot) {
                    cost += w.side_area.max(0.0) * rate_for_product(*pid);
                }
            }
        }
        charge(ent, cost);
    }

    // 2. Slabs: volume (m3) + finishes (m2).
    for s in &model.slabs {
        let ent = by_id.get(&s.id).copied();
        let rate = ent
            .and_then(|e| ref_mat(e, "material"))
            .map(|m| rate_for_mat(Some(m), None))
            .or_else(|| {
                model.element(s.id).and_then(|el| el.mesh.parts.first().map(|p| rate_for_def(p.material_id)))
            })
            .unwrap_or(0.0);
        let mut cost = s.volume.max(0.0) * rate;
        if let Some(e) = ent {
            for slot in ["finish_top", "finish_bottom"] {
                if let Some(Value::Ref(pid)) = e.props.get(slot) {
                    cost += s.area.max(0.0) * rate_for_product(*pid);
                }
            }
        }
        charge(ent, cost);
    }

    // 3. Roof coverings (m2).
    for r in &model.roofs {
        let ent = by_id.get(&r.id).copied();
        let rate = ent
            .and_then(|e| match e.props.get("covering") {
                Some(Value::Ref(pid)) => Some(rate_for_product(*pid)),
                _ => ref_mat(e, "material").map(|m| rate_for_mat(Some(m), None)),
            })
            .unwrap_or(0.0);
        charge(ent, r.area.max(0.0) * rate);
    }

    // 4. Curtain walls: mullions (m) + glazing (m2).
    let cw_thickness: BTreeMap<EntityId, f64> = ents
        .iter()
        .filter(|(_, e)| e.kind == "CurtainWall")
        .filter_map(|(_, e)| Some((e.id, get_num(e, "panel_thickness").filter(|&t| t > 0.0)?)))
        .collect();
    for cw in &model.curtain_walls {
        let ent = by_id.get(&cw.id).copied();
        let rate = ent.and_then(|e| ref_mat(e, "mullion_material")).map(|m| rate_for_mat(Some(m), None)).unwrap_or(0.0);
        let mut cost = cw.mullion_length.max(0.0) * rate;
        if let (Some(&pt), Some(el)) = (cw_thickness.get(&cw.id), model.element(cw.id)) {
            for (k, part) in el.mesh.parts.iter().enumerate() {
                if part.role == PartRole::Glazing {
                    if let Some(pm) = el.mesh.part_mesh(k) {
                        cost += (pm.volume().abs() / pt) * rate_for_def(part.material_id);
                    }
                }
            }
        }
        charge(ent, cost);
    }

    // 5. Compiled element solids matching bim-arch BOQ units.
    for el in &model.elements {
        let ent = by_id.get(&el.id).copied();
        match el.kind.as_str() {
            "Roof" | "RoofPlane" => {
                // Roof volumes are costed per-part when no covering rate covered them, matching BOQ m3/m/m2.
                let (fascia_depth, plane_thickness) = if let Some(e) = ent {
                    let pt = get_num(e, "thickness").unwrap_or(0.0);
                    let roof_ent = if el.kind == "RoofPlane" {
                        match e.props.get("roof") {
                            Some(Value::Ref(rid)) => by_id.get(rid).copied(),
                            _ => None,
                        }
                    } else {
                        Some(e)
                    };
                    let fd = roof_ent.and_then(|r| get_num(r, "fascia_depth")).unwrap_or(0.20).max(0.0);
                    (fd, pt)
                } else {
                    (0.20, 0.0)
                };
                let mut cost = 0.0;
                for (k, part) in el.mesh.parts.iter().enumerate() {
                    let Some(pm) = el.mesh.part_mesh(k) else { continue };
                    let vol = pm.volume().abs();
                    let rate = rate_for_def(part.material_id);
                    let qty = match part.role {
                        PartRole::Fascia => {
                            let cs = 0.025 * (fascia_depth + plane_thickness);
                            if cs > 1e-9 { vol / cs } else { vol }
                        }
                        PartRole::Gutter => vol / (0.10 * 0.08 - 0.08 * 0.07),
                        PartRole::Soffit => {
                            let ts = 0.02_f64.min(if fascia_depth > 1e-6 { fascia_depth } else { 0.02 });
                            if ts > 1e-9 { vol / ts } else { vol }
                        }
                        _ => vol,
                    };
                    cost += qty * rate;
                }
                charge(ent, cost);
            }
            "Foundation" | "Column" | "Beam" | "Ramp" => {
                let rate = el
                    .mesh
                    .parts
                    .first()
                    .map(|p| rate_for_def(p.material_id))
                    .filter(|&r| r > 0.0)
                    .or_else(|| ent.and_then(|e| ref_mat(e, "material")).map(|m| rate_for_mat(Some(m), None)))
                    .unwrap_or(0.0);
                charge(ent, el.mesh.volume().abs() * rate);
            }
            "Chimney" | "Stair" | "StairFlight" | "StairLanding" => {
                let mut cost = 0.0;
                for (k, part) in el.mesh.parts.iter().enumerate() {
                    if let Some(pm) = el.mesh.part_mesh(k) {
                        cost += pm.volume().abs() * rate_for_def(part.material_id);
                    }
                }
                charge(ent, cost);
            }
            _ => {}
        }
    }

    // 6. Openings: count (via product) and glazing (m2).
    for (_, e) in &ents {
        if e.kind != "Opening" {
            continue;
        }
        let kind = get_eff_text(doc, e, "kind").unwrap_or("door");
        let (Some(w), Some(h)) = (get_eff_num(doc, e, "width"), get_eff_num(doc, e, "height")) else { continue };
        if !(w > 0.0 && h > 0.0) {
            continue;
        }
        let mut cost = 0.0;
        if let Some(Value::Ref(pid)) = e.props.get("product") {
            cost += rate_for_product(*pid);
        }
        let glass_area = if kind == "window" {
            w * h
        } else if kind == "door" {
            w * h * get_eff_num(doc, e, "glazing_ratio").unwrap_or(0.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if glass_area > 0.0 {
            if let Some(gm) = ref_mat(e, "glass_material") {
                cost += glass_area * rate_for_mat(Some(gm), None);
            }
        }
        charge(Some(*e), cost);
    }

    // 7. MEP Segments (m).
    for (_, e) in &ents {
        if e.kind != "Segment" {
            continue;
        }
        if let (Some(len), Some(mid)) = (segment_polyline_length(doc, e), ref_mat(e, "material")) {
            charge(Some(*e), len * rate_for_mat(Some(mid), None));
        }
    }

    // 4D CPM forward/backward pass.
    let n = tasks_in.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut pred_indices: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indeg: Vec<usize> = vec![0; n];

    for (i, t) in tasks_in.iter().enumerate() {
        let mut seen = BTreeSet::new();
        for &pid in &t.preds {
            if let Some(&pi) = task_idx.get(&pid) {
                if pi == i {
                    return Err(EngineError::Input(format!(
                        "ScheduleTask `{}` cannot depend on itself (cyclic schedule)",
                        t.name_id
                    )));
                }
                if seen.insert(pi) {
                    pred_indices[i].push(pi);
                    adj[pi].push(i);
                    indeg[i] += 1;
                }
            }
        }
    }

    // Kahn's topological sort with deterministic ordering.
    let mut queue: VecDeque<usize> = (0..n).filter(|&i| indeg[i] == 0).collect();
    let mut topo: Vec<usize> = Vec::with_capacity(n);
    while let Some(u) = queue.pop_front() {
        topo.push(u);
        for &v in &adj[u] {
            indeg[v] -= 1;
            if indeg[v] == 0 {
                queue.push_back(v);
            }
        }
    }
    if topo.len() != n {
        let stuck: Vec<&str> = (0..n)
            .filter(|&i| indeg[i] > 0)
            .map(|i| tasks_in[i].name_id.as_str())
            .collect();
        return Err(EngineError::Input(format!(
            "ScheduleTask cycle detected among: {}",
            stuck.join(", ")
        )));
    }

    // Forward pass.
    let mut es = vec![0.0; n];
    let mut ef = vec![0.0; n];
    for &u in &topo {
        let pred_end = pred_indices[u].iter().map(|&p| ef[p]).fold(0.0_f64, f64::max);
        es[u] = tasks_in[u].authored_start.max(pred_end);
        ef[u] = es[u] + tasks_in[u].duration;
    }

    let min_start = es.iter().copied().min_by(f64::total_cmp).unwrap_or(0.0);
    let max_end = ef.iter().copied().max_by(f64::total_cmp).unwrap_or(0.0);
    let duration_days = if n == 0 { 0.0 } else { (max_end - min_start).max(0.0) };

    // Backward pass.
    let mut ls = vec![0.0; n];
    let mut lf = vec![max_end; n];
    for &u in topo.iter().rev() {
        if !adj[u].is_empty() {
            lf[u] = adj[u].iter().map(|&v| ls[v]).fold(f64::INFINITY, f64::min);
        }
        ls[u] = lf[u] - tasks_in[u].duration;
    }

    let is_critical: Vec<bool> = (0..n).map(|i| (ls[i] - es[i]) <= 1e-6).collect();

    // Extract one canonical critical path chain from start to end using DP on critical tasks.
    let mut dp_len = vec![-1.0_f64; n];
    let mut next_on_cp: Vec<Option<usize>> = vec![None; n];
    for &u in topo.iter().rev() {
        if !is_critical[u] {
            continue;
        }
        let mut best_tail = 0.0;
        let mut best_next = None;
        for &v in &adj[u] {
            if is_critical[v] && (es[v] - ef[u]).abs() <= 1e-6 {
                let cand = dp_len[v];
                if cand > best_tail {
                    best_tail = cand;
                    best_next = Some(v);
                }
            }
        }
        dp_len[u] = tasks_in[u].duration + best_tail;
        next_on_cp[u] = best_next;
    }
    let mut critical_path: Vec<Json> = Vec::new();
    if let Some(mut cur) = (0..n)
        .filter(|&i| is_critical[i])
        .max_by(|&a, &b| dp_len[a].total_cmp(&dp_len[b]).then(tasks_in[b].wbs.cmp(&tasks_in[a].wbs)))
    {
        critical_path.push(Json::String(tasks_in[cur].name_id.clone()));
        while let Some(nxt) = next_on_cp[cur] {
            critical_path.push(Json::String(tasks_in[nxt].name_id.clone()));
            cur = nxt;
        }
    }

    let tasks_json: Vec<Json> = tasks_in
        .iter()
        .enumerate()
        .map(|(i, t)| {
            json!({
                "id": t.name_id,
                "wbs": t.wbs,
                "name": t.label,
                "start_day": num(es[i]),
                "end_day": num(ef[i]),
                "duration_days": num(t.duration),
                "cost": num(task_costs[i]),
                "is_critical": is_critical[i],
            })
        })
        .collect();

    let mut phase_cashflow: Vec<Json> = Vec::new();
    for (_, label, _) in &phases {
        let c = phase_costs.remove(label).unwrap_or(0.0);
        phase_cashflow.push(json!({ "phase": label, "cost": num(c) }));
    }
    if unphased_cost > 0.0 || (phases.is_empty() && total_cost > 0.0) {
        phase_cashflow.push(json!({ "phase": "unphased", "cost": num(unphased_cost) }));
    }

    let _ = names;
    let _ = model as &Model;
    Ok(json!({
        "total_cost": num(total_cost),
        "duration_days": num(duration_days),
        "critical_path": critical_path,
        "tasks": tasks_json,
        "phase_cashflow": phase_cashflow,
    }))
}

fn num(x: f64) -> Json {
    serde_json::Number::from_f64(x).map_or(Json::Null, Json::Number)
}

fn get_num(e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn get_eff_prop<'a>(doc: &'a Document, e: &'a Entity, key: &str) -> Option<&'a Value> {
    e.props.get(key).or_else(|| match e.props.get("product") {
        Some(Value::Ref(p)) if *p != e.id => doc.get(*p).and_then(|prod| prod.props.get(key)),
        _ => None,
    })
}

fn get_eff_num(doc: &Document, e: &Entity, key: &str) -> Option<f64> {
    match get_eff_prop(doc, e, key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn get_eff_text<'a>(doc: &'a Document, e: &'a Entity, key: &str) -> Option<&'a str> {
    match get_eff_prop(doc, e, key) {
        Some(Value::Text(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn segment_polyline_length(doc: &Document, e: &Entity) -> Option<f64> {
    let port_xyz = |key: &str| -> Option<[f64; 3]> {
        let Some(Value::Ref(pid)) = e.props.get(key) else { return None };
        let p = doc.get(*pid).filter(|p| p.kind == "Port")?;
        Some([get_num(p, "x")?, get_num(p, "y")?, get_num(p, "z")?])
    };
    let a = port_xyz("from")?;
    let b = port_xyz("to")?;
    let mut pts = vec![a];
    if let Some(Value::List(items)) = e.props.get("waypoints") {
        let flat: Option<Vec<f64>> = items
            .iter()
            .map(|v| match v {
                Value::Num(x) if x.is_finite() => Some(*x),
                _ => None,
            })
            .collect();
        if let Some(coords) = flat {
            if coords.len() % 3 == 0 {
                for c in coords.chunks_exact(3) {
                    pts.push([c[0], c[1], c[2]]);
                }
            }
        }
    }
    pts.push(b);
    let len: f64 = pts
        .windows(2)
        .map(|w| {
            let (dx, dy, dz) = (w[1][0] - w[0][0], w[1][1] - w[0][1], w[1][2] - w[0][2]);
            (dx * dx + dy * dy + dz * dz).sqrt()
        })
        .sum();
    (len > 0.0 && len.is_finite()).then_some(len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::{Document, Op};

    fn create(doc: &mut Document, name: &str, kind: &str, props: Vec<(&str, Value)>) {
        let id = EntityId::derive(name);
        doc.apply(Op::Create { id, kind: kind.into() }).unwrap();
        doc.apply(Op::Set { id, key: "_name".into(), value: Value::Text(name.into()) }).unwrap();
        for (k, v) in props {
            doc.apply(Op::Set { id, key: k.into(), value: v }).unwrap();
        }
    }

    fn r(name: &str) -> Value {
        Value::Ref(EntityId::derive(name))
    }

    fn n(x: f64) -> Value {
        Value::Num(x)
    }

    fn t(s: &str) -> Value {
        Value::Text(s.into())
    }

    #[test]
    fn empty_document_reports_zeros() {
        let doc = Document::new();
        let eng = CostScheduleEngine::new();
        let out = eng.solve(&EngineContext::new(&doc)).unwrap();
        assert_eq!(out["total_cost"], json!(0.0));
        assert_eq!(out["duration_days"], json!(0.0));
        assert_eq!(out["critical_path"], json!([]));
        assert_eq!(out["tasks"], json!([]));
        assert_eq!(out["phase_cashflow"], json!([]));
        assert_eq!(
            eng.metrics(&out),
            vec![
                Metric { key: "total_cost".into(), value: 0.0 },
                Metric { key: "duration_days".into(), value: 0.0 },
            ]
        );
    }

    #[test]
    fn cpm_multi_branch_dag_and_5d_cost_sums() {
        let mut doc = Document::new();
        create(&mut doc, "PH1", "Phase", vec![("name", t("Substructure")), ("order", n(1.0))]);
        create(&mut doc, "PH2", "Phase", vec![("name", t("Superstructure")), ("order", n(2.0))]);
        // T1 (5d) -> T2A (10d) -> T3 (4d) = 19d (critical)
        // T1 (5d) -> T2B (3d)  -> T3 (4d) = 12d (non-critical, float 7d)
        create(&mut doc, "T1", "ScheduleTask", vec![("wbs", t("1.0")), ("name", t("Ground")), ("start_day", n(0.0)), ("duration_days", n(5.0))]);
        create(&mut doc, "T2A", "ScheduleTask", vec![("wbs", t("2.1")), ("name", t("Frame")), ("start_day", n(0.0)), ("duration_days", n(10.0)), ("predecessors", Value::List(vec![r("T1")]))]);
        create(&mut doc, "T2B", "ScheduleTask", vec![("wbs", t("2.2")), ("name", t("Prep")), ("start_day", n(0.0)), ("duration_days", n(3.0)), ("predecessors", Value::List(vec![r("T1")]))]);
        create(&mut doc, "T3", "ScheduleTask", vec![("wbs", t("3.0")), ("name", t("Finish")), ("start_day", n(0.0)), ("duration_days", n(4.0)), ("predecessors", Value::List(vec![r("T2A"), r("T2B")]))]);

        create(&mut doc, "L0", "Level", vec![("elevation", n(0.0))]);
        create(&mut doc, "MC", "Material", vec![("name", t("Concrete")), ("cost_rate", n(120.0))]);
        // Slab: 4 m3 * 120 = 480
        create(&mut doc, "S1", "Slab", vec![
            ("level", r("L0")),
            ("material", r("MC")),
            ("thickness", n(0.2)),
            ("boundary", Value::List(vec![n(0.0), n(0.0), n(5.0), n(0.0), n(5.0), n(4.0), n(0.0), n(4.0)])),
            ("wbs_task", r("T1")),
            ("phase_created", r("PH1")),
        ]);

        let out = CostScheduleEngine::new().solve(&EngineContext::new(&doc)).unwrap();
        assert_eq!(out["duration_days"], json!(19.0));
        assert_eq!(out["critical_path"], json!(["T1", "T2A", "T3"]));
        assert!((out["total_cost"].as_f64().unwrap() - 480.0).abs() < 1e-6);

        let tasks = out["tasks"].as_array().unwrap();
        let by_id: BTreeMap<&str, &Json> = tasks.iter().map(|t| (t["id"].as_str().unwrap(), t)).collect();
        assert_eq!(by_id["T1"]["is_critical"], json!(true));
        assert_eq!(by_id["T1"]["cost"], json!(480.0));
        assert_eq!(by_id["T2A"]["is_critical"], json!(true));
        assert_eq!(by_id["T2A"]["start_day"], json!(5.0));
        assert_eq!(by_id["T2A"]["end_day"], json!(15.0));
        assert_eq!(by_id["T2B"]["is_critical"], json!(false));
        assert_eq!(by_id["T3"]["start_day"], json!(15.0));
        assert_eq!(by_id["T3"]["end_day"], json!(19.0));
        assert_eq!(out["phase_cashflow"][0], json!({"phase": "Substructure", "cost": 480.0}));
    }

    #[test]
    fn cyclic_schedule_returns_input_error() {
        let mut doc = Document::new();
        create(&mut doc, "A", "ScheduleTask", vec![("wbs", t("1")), ("name", t("A")), ("start_day", n(0.0)), ("duration_days", n(2.0)), ("predecessors", Value::List(vec![r("B")]))]);
        create(&mut doc, "B", "ScheduleTask", vec![("wbs", t("2")), ("name", t("B")), ("start_day", n(0.0)), ("duration_days", n(3.0)), ("predecessors", Value::List(vec![r("A")]))]);
        let err = CostScheduleEngine::new().solve(&EngineContext::new(&doc)).unwrap_err();
        assert!(matches!(err, EngineError::Input(_)), "{err:?}");
        assert_eq!(err.exit_code(), 2);
    }
}
