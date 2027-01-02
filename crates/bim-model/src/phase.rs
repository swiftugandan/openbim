//! Canonical `Phase` and `DesignOption` lifecycle filtering (`spec/schema.md`).
//!
//! Every physical element kind accepts the optional lifecycle props `phase_created` (`Ref Phase`),
//! `phase_demolished` (`Ref Phase`), and `design_option` (`Ref DesignOption`).
//!
//! * **Phase predicate:** When a phase `p` is selected, an entity is active iff
//!   - it has no `phase_created` OR `phase_created.order <= p.order`, AND
//!   - it has no `phase_demolished` OR `phase_demolished.order > p.order`.
//! * **DesignOption predicate:** When an option `o` is selected, an entity is active iff
//!   - it has no `design_option`,
//!   - its `design_option == o`, OR
//!   - its `design_option` belongs to a different `set` than `o.set` AND has `is_primary == true`.
//!
//! Child entities (`Opening`, `SlabOpening`, `RoofOpening`, `RoofPlane`, `StairFlight`,
//! `StairLanding`) inherit unset lifecycle props from their host/parent (`host`, `roof`, `stair`).
//! Derived elements from `AssemblyInstance` / `ModelLink` inherit unset lifecycle props from their
//! owning host entity via [`LifecycleData`].

use std::collections::BTreeMap;

use bim_doc::{Document, Entity, EntityId, Op, Value};
use bim_schema::core_spec;

use crate::{entity_name, Model};

/// Lifecycle reference props carried by a physical entity or derived element.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntityLifecycle {
    pub phase_created: Option<EntityId>,
    pub phase_demolished: Option<EntityId>,
    pub design_option: Option<EntityId>,
}

impl EntityLifecycle {
    /// Combines a child/member lifecycle with an owning parent/instance/link lifecycle:
    /// child props win when explicitly set; unset fields fall back to the parent.
    pub fn with_fallback(self, parent: EntityLifecycle) -> EntityLifecycle {
        EntityLifecycle {
            phase_created: self.phase_created.or(parent.phase_created),
            phase_demolished: self.phase_demolished.or(parent.phase_demolished),
            design_option: self.design_option.or(parent.design_option),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.phase_created.is_none()
            && self.phase_demolished.is_none()
            && self.design_option.is_none()
    }
}

/// Self-contained lifecycle index embedded in [`Model`] so [`Model::filter_phase_option`] works
/// without needing a separate `&Document` reference (used by CLI, MCP, and WASM).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LifecycleData {
    /// `Phase` entity id -> chronological `order`.
    pub phases: BTreeMap<EntityId, f64>,
    /// `DesignOption` entity id -> `(set, is_primary)`.
    pub options: BTreeMap<EntityId, (String, bool)>,
    /// Compiled/derived element id -> effective lifecycle props.
    pub elements: BTreeMap<EntityId, EntityLifecycle>,
}

impl LifecycleData {
    /// Indexes all `Phase` and `DesignOption` entities and effective element lifecycle props from `doc`.
    pub fn from_document(doc: &Document) -> Self {
        let mut out = LifecycleData::default();
        for e in doc.entities() {
            match e.kind.as_str() {
                "Phase" => {
                    if let Some(Value::Num(order)) = e.props.get("order") {
                        if order.is_finite() {
                            out.phases.insert(e.id, *order);
                        }
                    }
                }
                "DesignOption" => {
                    let set = match e.props.get("set") {
                        Some(Value::Text(s)) => s.clone(),
                        _ => String::new(),
                    };
                    let is_primary = matches!(e.props.get("is_primary"), Some(Value::Bool(true)));
                    out.options.insert(e.id, (set, is_primary));
                }
                _ => {}
            }
        }
        for e in doc.entities() {
            let lc = effective_lifecycle_in_doc(doc, e);
            if !lc.is_empty() {
                out.elements.insert(e.id, lc);
            }
        }
        out
    }

    /// Registers or updates the effective lifecycle of a compiled/derived element.
    pub fn set_element(&mut self, id: EntityId, lc: EntityLifecycle) {
        if lc.is_empty() {
            self.elements.remove(&id);
        } else {
            self.elements.insert(id, lc);
        }
    }

    /// Returns `true` iff element `id` is active under `(phase_id, option_id)`.
    pub fn is_active(
        &self,
        id: EntityId,
        phase_id: Option<EntityId>,
        option_id: Option<EntityId>,
    ) -> bool {
        if phase_id.is_none() && option_id.is_none() {
            return true;
        }
        let lc = self.elements.get(&id).copied().unwrap_or_default();
        if let Some(pid) = phase_id {
            let Some(&target_order) = self.phases.get(&pid) else {
                return false;
            };
            if let Some(created) = lc.phase_created {
                match self.phases.get(&created) {
                    Some(&c_order) if c_order <= target_order => {}
                    _ => return false,
                }
            }
            if let Some(demolished) = lc.phase_demolished {
                if let Some(&d_order) = self.phases.get(&demolished) {
                    if d_order <= target_order {
                        return false;
                    }
                }
            }
        }
        if let Some(oid) = option_id {
            let Some((selected_set, _)) = self.options.get(&oid) else {
                return false;
            };
            if let Some(eo) = lc.design_option {
                if eo != oid {
                    match self.options.get(&eo) {
                        Some((set, is_primary)) => {
                            if set == selected_set || !*is_primary {
                                return false;
                            }
                        }
                        None => return false,
                    }
                }
            }
        }
        true
    }

    /// Returns `true` iff element `id` is demolished at or before `phase_id` (`phase_demolished.order <= p.order`).
    pub fn is_demolished_in_phase(&self, id: EntityId, phase_id: EntityId) -> bool {
        let Some(&target_order) = self.phases.get(&phase_id) else {
            return false;
        };
        let lc = self.elements.get(&id).copied().unwrap_or_default();
        let Some(demolished) = lc.phase_demolished else {
            return false;
        };
        self.phases
            .get(&demolished)
            .is_some_and(|&d_order| d_order <= target_order)
    }
}

/// Reads an entity's own lifecycle props without following host/parent references.
pub fn own_lifecycle(entity: &Entity) -> EntityLifecycle {
    let ref_of = |key: &str| match entity.props.get(key) {
        Some(Value::Ref(id)) => Some(*id),
        _ => None,
    };
    EntityLifecycle {
        phase_created: ref_of("phase_created"),
        phase_demolished: ref_of("phase_demolished"),
        design_option: ref_of("design_option"),
    }
}

/// Reads an entity's effective lifecycle props, inheriting unset fields from its parent
/// (`Opening`/`SlabOpening`/`RoofOpening` -> `host`, `RoofPlane` -> `roof`,
/// `StairFlight`/`StairLanding` -> `stair`, up to 4 hops).
pub fn effective_lifecycle_in_doc(doc: &Document, entity: &Entity) -> EntityLifecycle {
    let mut lc = own_lifecycle(entity);
    let mut cur = entity;
    for _ in 0..4 {
        let parent_key = match cur.kind.as_str() {
            "Opening" | "SlabOpening" | "RoofOpening" | "Foundation" => Some("host"),
            "RoofPlane" => Some("roof"),
            "StairFlight" | "StairLanding" | "Railing" => Some("stair"),
            _ => None,
        };
        let Some(pk) = parent_key else { break };
        let Some(Value::Ref(pid)) = cur.props.get(pk) else { break };
        let Some(parent) = doc.get(*pid) else { break };
        lc = lc.with_fallback(own_lifecycle(parent));
        cur = parent;
    }
    lc
}

/// Resolves a `Phase` selector (display `name`, `_name`, or entity id/seed) to its [`EntityId`].
pub fn resolve_phase(doc: &Document, selector: &str) -> Option<EntityId> {
    resolve_by_kind(doc, "Phase", selector)
}

/// Resolves a `DesignOption` selector (display `name`, `_name`, or entity id/seed) to its [`EntityId`].
pub fn resolve_option(doc: &Document, selector: &str) -> Option<EntityId> {
    resolve_by_kind(doc, "DesignOption", selector)
}

fn resolve_by_kind(doc: &Document, kind: &str, selector: &str) -> Option<EntityId> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Exact _name or id match first (deterministic).
    let parsed = EntityId::parse(trimmed);
    let mut by_display_name: Vec<(String, EntityId)> = Vec::new();
    for e in doc.entities() {
        if e.kind != kind {
            continue;
        }
        let ename = entity_name(e);
        if e.id == parsed || ename == trimmed || e.id.to_string() == trimmed {
            return Some(e.id);
        }
        if let Some(Value::Text(dn)) = e.props.get("name") {
            if dn == trimmed {
                by_display_name.push((ename, e.id));
            }
        }
    }
    by_display_name.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    by_display_name.first().map(|&(_, id)| id)
}

/// Returns `true` iff `entity` is active under `(phase_id, option_id)` according to `spec/schema.md`.
pub fn is_entity_active(
    doc: &Document,
    entity: &Entity,
    phase_id: Option<EntityId>,
    option_id: Option<EntityId>,
) -> bool {
    if phase_id.is_none() && option_id.is_none() {
        return true;
    }
    let lc = effective_lifecycle_in_doc(doc, entity);
    if let Some(pid) = phase_id {
        let Some(target_order) = phase_order(doc, pid) else {
            return false;
        };
        if let Some(created) = lc.phase_created {
            match phase_order(doc, created) {
                Some(c_order) if c_order <= target_order => {}
                _ => return false,
            }
        }
        if let Some(demolished) = lc.phase_demolished {
            if let Some(d_order) = phase_order(doc, demolished) {
                if d_order <= target_order {
                    return false;
                }
            }
        }
    }
    if let Some(oid) = option_id {
        let Some((selected_set, _)) = option_meta(doc, oid) else {
            return false;
        };
        if let Some(eo) = lc.design_option {
            if eo != oid {
                match option_meta(doc, eo) {
                    Some((set, is_primary)) => {
                        if set == selected_set || !is_primary {
                            return false;
                        }
                    }
                    None => return false,
                }
            }
        }
    }
    true
}

/// Returns `true` iff `entity` has a `phase_demolished` whose `order <= phase_id.order`.
pub fn is_entity_demolished_in_phase(doc: &Document, entity: &Entity, phase_id: EntityId) -> bool {
    let Some(target_order) = phase_order(doc, phase_id) else {
        return false;
    };
    let lc = effective_lifecycle_in_doc(doc, entity);
    let Some(demolished) = lc.phase_demolished else {
        return false;
    };
    phase_order(doc, demolished).is_some_and(|d_order| d_order <= target_order)
}

fn phase_order(doc: &Document, id: EntityId) -> Option<f64> {
    let e = doc.get(id).filter(|e| e.kind == "Phase")?;
    match e.props.get("order") {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn option_meta(doc: &Document, id: EntityId) -> Option<(&str, bool)> {
    let e = doc.get(id).filter(|e| e.kind == "DesignOption")?;
    let set = match e.props.get("set") {
        Some(Value::Text(s)) => s.as_str(),
        _ => "",
    };
    let is_primary = matches!(e.props.get("is_primary"), Some(Value::Bool(true)));
    Some((set, is_primary))
}

/// Returns a filtered copy of `doc` keeping all non-physical entities and only those physical
/// entities active under `(phase_id, option_id)`.
pub fn filter_document(
    doc: &Document,
    phase_id: Option<EntityId>,
    option_id: Option<EntityId>,
) -> Document {
    if phase_id.is_none() && option_id.is_none() {
        return doc.clone();
    }
    let mut out = Document::new();
    for e in doc.entities() {
        let is_physical = core_spec(&e.kind).is_some_and(|s| s.physical)
            || (!e.kind.is_empty() && e.kind.contains(':'));
        if is_physical && !is_entity_active(doc, e, phase_id, option_id) {
            continue;
        }
        let _ = out.apply(Op::Create {
            id: e.id,
            kind: e.kind.clone(),
        });
        for (k, v) in &e.props {
            let _ = out.apply(Op::Set {
                id: e.id,
                key: k.clone(),
                value: v.clone(),
            });
        }
    }
    out
}

impl Model {
    /// Returns a filtered copy of this compiled [`Model`] containing only elements active under
    /// the given `phase_id` and/or `option_id` (`spec/schema.md`).
    ///
    /// Self-contained: uses the embedded [`Model::lifecycle`] metadata populated during compilation,
    /// assembly expansion, and link mounting, so callers (CLI, `T28.2` MCP, `T29.1` WASM) do not
    /// need to pass `&Document`.
    pub fn filter_phase_option(
        &self,
        phase_id: Option<EntityId>,
        option_id: Option<EntityId>,
    ) -> Model {
        if phase_id.is_none() && option_id.is_none() {
            return self.clone();
        }
        let active = |id: EntityId| self.lifecycle.is_active(id, phase_id, option_id);
        let mut out = self.clone();
        out.elements.retain(|e| active(e.id));
        out.walls.retain(|w| active(w.id));
        out.slabs.retain(|s| active(s.id));
        out.stairs.retain(|s| active(s.id));
        out.curtain_walls.retain(|c| active(c.id));
        out.roofs.retain(|r| active(r.id));
        out.element_origins.retain(|id, _| active(*id));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::Op;

    fn create(doc: &mut Document, seed: &str, kind: &str, props: &[(&str, Value)]) -> EntityId {
        let id = EntityId::derive(seed);
        doc.apply(Op::Create { id, kind: kind.into() }).unwrap();
        doc.apply(Op::Set { id, key: "_name".into(), value: Value::Text(seed.into()) }).unwrap();
        for (k, v) in props {
            doc.apply(Op::Set { id, key: (*k).into(), value: v.clone() }).unwrap();
        }
        id
    }

    #[test]
    fn phase_lifecycle_predicate_matches_spec() {
        let mut doc = Document::new();
        let p_exist = create(&mut doc, "P1", "Phase", &[("name", Value::Text("Existing".into())), ("order", Value::Num(1.0))]);
        let p_reno = create(&mut doc, "P2", "Phase", &[("name", Value::Text("Renovation".into())), ("order", Value::Num(2.0))]);
        let p_ext = create(&mut doc, "P3", "Phase", &[("name", Value::Text("Extension".into())), ("order", Value::Num(3.0))]);

        let w_always = create(&mut doc, "W_always", "Wall", &[]);
        let w_demo = create(&mut doc, "W_demo", "Wall", &[
            ("phase_created", Value::Ref(p_exist)),
            ("phase_demolished", Value::Ref(p_reno)),
        ]);
        let w_new = create(&mut doc, "W_new", "Wall", &[
            ("phase_created", Value::Ref(p_ext)),
        ]);

        assert_eq!(resolve_phase(&doc, "Existing"), Some(p_exist));
        assert_eq!(resolve_phase(&doc, "P2"), Some(p_reno));

        // Existing (order 1): always + demo active, new inactive
        assert!(is_entity_active(&doc, doc.get(w_always).unwrap(), Some(p_exist), None));
        assert!(is_entity_active(&doc, doc.get(w_demo).unwrap(), Some(p_exist), None));
        assert!(!is_entity_active(&doc, doc.get(w_new).unwrap(), Some(p_exist), None));
        assert!(!is_entity_demolished_in_phase(&doc, doc.get(w_demo).unwrap(), p_exist));

        // Renovation (order 2): always active, demo demolished (inactive!), new inactive
        assert!(is_entity_active(&doc, doc.get(w_always).unwrap(), Some(p_reno), None));
        assert!(!is_entity_active(&doc, doc.get(w_demo).unwrap(), Some(p_reno), None));
        assert!(is_entity_demolished_in_phase(&doc, doc.get(w_demo).unwrap(), p_reno));
        assert!(!is_entity_active(&doc, doc.get(w_new).unwrap(), Some(p_reno), None));

        // Extension (order 3): always + new active, demo inactive
        assert!(is_entity_active(&doc, doc.get(w_always).unwrap(), Some(p_ext), None));
        assert!(!is_entity_active(&doc, doc.get(w_demo).unwrap(), Some(p_ext), None));
        assert!(is_entity_active(&doc, doc.get(w_new).unwrap(), Some(p_ext), None));
    }

    #[test]
    fn design_option_predicate_matches_spec() {
        let mut doc = Document::new();
        let opt_a = create(&mut doc, "OptA", "DesignOption", &[
            ("name", Value::Text("Option A".into())),
            ("set", Value::Text("Layout".into())),
            ("is_primary", Value::Bool(true)),
        ]);
        let opt_b = create(&mut doc, "OptB", "DesignOption", &[
            ("name", Value::Text("Option B".into())),
            ("set", Value::Text("Layout".into())),
            ("is_primary", Value::Bool(false)),
        ]);
        let opt_f1 = create(&mut doc, "FacadeP", "DesignOption", &[
            ("name", Value::Text("Brick Facade".into())),
            ("set", Value::Text("Facade".into())),
            ("is_primary", Value::Bool(true)),
        ]);
        let opt_f2 = create(&mut doc, "FacadeS", "DesignOption", &[
            ("name", Value::Text("Stone Facade".into())),
            ("set", Value::Text("Facade".into())),
            ("is_primary", Value::Bool(false)),
        ]);

        let e_base = create(&mut doc, "Base", "Wall", &[]);
        let e_a = create(&mut doc, "WA", "Wall", &[("design_option", Value::Ref(opt_a))]);
        let e_b = create(&mut doc, "WB", "Wall", &[("design_option", Value::Ref(opt_b))]);
        let e_f1 = create(&mut doc, "WF1", "Wall", &[("design_option", Value::Ref(opt_f1))]);
        let e_f2 = create(&mut doc, "WF2", "Wall", &[("design_option", Value::Ref(opt_f2))]);

        // Selecting OptB: Base active, OptA hidden, OptB active, FacadeP (primary in unselected set) active, FacadeS hidden.
        assert!(is_entity_active(&doc, doc.get(e_base).unwrap(), None, Some(opt_b)));
        assert!(!is_entity_active(&doc, doc.get(e_a).unwrap(), None, Some(opt_b)));
        assert!(is_entity_active(&doc, doc.get(e_b).unwrap(), None, Some(opt_b)));
        assert!(is_entity_active(&doc, doc.get(e_f1).unwrap(), None, Some(opt_b)));
        assert!(!is_entity_active(&doc, doc.get(e_f2).unwrap(), None, Some(opt_b)));

        // Selecting OptA: Base + OptA + FacadeP active, OptB + FacadeS hidden.
        assert!(is_entity_active(&doc, doc.get(e_base).unwrap(), None, Some(opt_a)));
        assert!(is_entity_active(&doc, doc.get(e_a).unwrap(), None, Some(opt_a)));
        assert!(!is_entity_active(&doc, doc.get(e_b).unwrap(), None, Some(opt_a)));
        assert!(is_entity_active(&doc, doc.get(e_f1).unwrap(), None, Some(opt_a)));
        assert!(!is_entity_active(&doc, doc.get(e_f2).unwrap(), None, Some(opt_a)));
    }
}
