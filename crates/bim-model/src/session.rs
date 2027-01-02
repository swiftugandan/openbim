//! [`Session`]: the incremental building compiler. It owns a [`Document`], mirrors it into the
//! `bim-incr` inputs of [`crate::query`] (maintaining entity indices and the spatial wall-join
//! index incrementally in `O(affected)` work) and, after every batch of ops, brings every affected
//! element solid and every registered drawing up to date, reporting exactly which solid and
//! drawing queries re-executed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use bim_doc::{Document, Entity, EntityId, Op, Value};
use bim_incr::Db;
use bim_schema::KindRegistry;
use bim_spatial::{Aabb as SpatialAabb, RStarTree};

use crate::build::{self, Built, LayerSolid, Quantities, WallPlan};
use crate::drawing::{self, ViewQuery};
use crate::material::MaterialTable;
use crate::query::{
    extension_geometries, DimensionsForInput, ElementIdsInput, ElementSolid, EntitySet,
    ExtensionGeometries, ExtensionProviderInput, GlobalKindInput, GradingPadsOfInput, GridAnchoredWallsInput,
    HasParametricInput, HostInterfaceGraphQuery, IntersectingSlabsInput, IntersectingWallsInput,
    IsDefinitionShapeInput, KindList, KindOnLevelInput, OpeningsOfInput, Record, ResolvedParams,
    RoofOpeningsOfInput, RoofPlanesOfInput, SlabOpeningsOfInput, SolidIdsInput,
    StairFlightsOfInput, StairLandingsOfInput, WallJoinsOfInput, WallLayers, DRAWN_KINDS,
    ELEMENT_KINDS,
};
use crate::{entity_name, ConflictDiagnostic, Element, HostInterfaceGraph, Model, ResolvedParamsData, WallJoins};

const GLOBAL_KINDS: [&str; 6] = ["Site", "Grid", "Scene", "Level", "SectionMarker", "Constraint"];

/// What one [`Session::apply`] or [`Session::set_kinds`] recomputed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecomputeStats {
    /// The `_name` (else id) of every entity whose solid query re-executed (walls, slabs, columns,
    /// beams, curtain walls, stairs, ramps, shapes, extension elements, openings, chimneys), each once, in
    /// name order.
    pub solids: Vec<String>,
    /// Every registered view whose drawing re-executed, each once, in registration order.
    pub views: Vec<String>,
    /// `(entity_id, dz)` for every updated solid that shifted rigidly along world Z with unchanged
    /// shape, materials, and joins (allowing renderers to translate the instance directly).
    pub rigid_z_shifts: Vec<(EntityId, f64)>,
}

/// Metadata slice that affects [`Session`]'s entity indices (unrelated prop edits leave it equal).
#[derive(Clone, PartialEq, Eq)]
struct EntityMeta {
    name: String,
    kind: String,
    levels: Vec<EntityId>,
    opening_host: Option<EntityId>,
    slab_opening_host: Option<EntityId>,
    roof_opening_host: Option<EntityId>,
    roof_plane_roof: Option<EntityId>,
    flight_stair: Option<EntityId>,
    landing_stair: Option<EntityId>,
    grading_pad_site: Option<EntityId>,
    dim_view: Option<String>,
    comp_def_shape: Option<EntityId>,
}

impl EntityMeta {
    fn of(e: &Entity) -> Self {
        let mut levels = Vec::new();
        match e.kind.as_str() {
            "Wall" | "Slab" | "Furniture" | "Space" => {
                if let Some(Value::Ref(l)) = e.props.get("level") {
                    levels.push(*l);
                }
            }
            "Chimney" => {
                for key in ["level", "top"] {
                    if let Some(Value::Ref(l)) = e.props.get(key) {
                        levels.push(*l);
                    }
                }
                levels.sort();
                levels.dedup();
            }
            "Stair" => {
                for key in ["base", "top"] {
                    if let Some(Value::Ref(l)) = e.props.get(key) {
                        levels.push(*l);
                    }
                }
                levels.sort();
                levels.dedup();
            }
            _ => {}
        }
        let host = match e.props.get("host") {
            Some(Value::Ref(h)) => Some(*h),
            _ => None,
        };
        let opening_host = if e.kind == "Opening" { host } else { None };
        let slab_opening_host = if e.kind == "SlabOpening" { host } else { None };
        let roof_opening_host = if e.kind == "RoofOpening" { host } else { None };
        let roof_plane_roof = if e.kind == "RoofPlane" {
            match e.props.get("roof") {
                Some(Value::Ref(r)) => Some(*r),
                _ => None,
            }
        } else {
            None
        };
        let stair_ref = match e.props.get("stair") {
            Some(Value::Ref(s)) => Some(*s),
            _ => None,
        };
        let flight_stair = if e.kind == "StairFlight" { stair_ref } else { None };
        let landing_stair = if e.kind == "StairLanding" { stair_ref } else { None };
        let grading_pad_site = if e.kind == "GradingPad" {
            match e.props.get("site") {
                Some(Value::Ref(s)) => Some(*s),
                _ => None,
            }
        } else {
            None
        };
        let dim_view = if e.kind == "Dimension" {
            match e.props.get("view") {
                Some(Value::Text(v)) => Some(v.clone()),
                _ => None,
            }
        } else {
            None
        };
        let comp_def_shape = if e.kind == "ComponentDefinition" {
            match e.props.get("shape") {
                Some(Value::Ref(s)) => Some(*s),
                _ => None,
            }
        } else {
            None
        };
        Self {
            name: entity_name(e),
            kind: e.kind.clone(),
            levels,
            opening_host,
            slab_opening_host,
            roof_opening_host,
            roof_plane_roof,
            flight_stair,
            landing_stair,
            grading_pad_site,
            dim_view,
            comp_def_shape,
        }
    }
}

/// Incremental R*-tree index producing exact `WallJoins` in `O(affected log N)` per edit.
#[derive(Default)]
struct JoinIndex {
    plans: HashMap<EntityId, WallPlan>,
    aabbs: HashMap<EntityId, SpatialAabb>,
    ends: HashMap<EntityId, [(Option<EntityId>, Vec<(EntityId, usize)>); 2]>,
    abutters: HashMap<EntityId, BTreeSet<(String, EntityId)>>,
    tree: RStarTree<EntityId>,
}

impl JoinIndex {
    fn is_solid_kind_wall(doc: &Document, id: EntityId) -> bool {
        doc.get(id).map_or(false, |e| e.kind == "Wall")
    }

    fn compute_ends(&self, plan: &WallPlan, cands: &mut Vec<EntityId>) -> [(Option<EntityId>, Vec<(EntityId, usize)>); 2] {
        let mut out: [(Option<EntityId>, Vec<(EntityId, usize)>); 2] = [(None, Vec::new()), (None, Vec::new())];
        for (k, slot) in out.iter_mut().enumerate() {
            let p = plan.end(k);
            let q = plan.end_query_aabb(k);
            cands.clear();
            for &oi in self.tree.query_intersects(&q) {
                if oi != plan.id {
                    cands.push(oi);
                }
            }
            cands.sort_unstable_by(|a, b| {
                let pa = &self.plans[a];
                let pb = &self.plans[b];
                pa.name.cmp(&pb.name).then(a.cmp(b))
            });
            for &oi in cands.iter() {
                let o = &self.plans[&oi];
                if !build::z_overlaps_range(plan.z0, plan.h, o.z0, o.h) {
                    continue;
                }
                for ko in 0..2 {
                    let d = build::sub(o.end(ko), p);
                    if build::dot(d, d).sqrt() <= crate::JOIN_TOL {
                        slot.1.push((oi, ko));
                    }
                }
                if slot.0.is_none() && o.on_interior(p) {
                    slot.0 = Some(oi);
                }
            }
        }
        out
    }

    fn write_joins(&self, db: &Db, id: EntityId) {
        let Some(ends) = self.ends.get(&id) else {
            db.set::<WallJoinsOfInput>(&id, None);
            return;
        };
        let abutters: Vec<EntityId> = self
            .abutters
            .get(&id)
            .map(|s| s.iter().map(|&(_, aid)| aid).collect())
            .unwrap_or_default();
        if ends[0].0.is_none() && ends[0].1.is_empty() && ends[1].0.is_none() && ends[1].1.is_empty() && abutters.is_empty() {
            db.set::<WallJoinsOfInput>(&id, None);
        } else {
            db.set::<WallJoinsOfInput>(&id, Some(Arc::new(WallJoins { ends: ends.clone(), abutters })));
        }
    }

    fn sync(
        &mut self,
        doc: &Document,
        dirty_walls: &HashSet<EntityId>,
        db: &Db,
        resolved: Option<&ResolvedParamsData>,
    ) {
        if dirty_walls.is_empty() {
            return;
        }
        let mut updates: Vec<(EntityId, Option<WallPlan>)> = Vec::with_capacity(dirty_walls.len());
        for &id in dirty_walls {
            let new_plan = if Self::is_solid_kind_wall(doc, id) {
                build::wall_plan_from_doc(doc, id, resolved)
            } else {
                None
            };
            let old_plan = self.plans.get(&id);
            if old_plan == new_plan.as_ref() {
                continue;
            }
            updates.push((id, new_plan));
        }
        if updates.is_empty() {
            return;
        }

        let bulk = self.plans.is_empty() || updates.len() > self.plans.len() / 8 + 64;
        if bulk {
            let mut cleared = Vec::new();
            for (id, new_plan) in updates {
                match new_plan {
                    Some(p) => {
                        self.aabbs.insert(id, p.aabb());
                        self.plans.insert(id, p);
                    }
                    None => {
                        self.plans.remove(&id);
                        self.aabbs.remove(&id);
                        self.ends.remove(&id);
                        cleared.push(id);
                    }
                }
            }
            let entries: Vec<(SpatialAabb, EntityId)> = self.aabbs.iter().map(|(&id, &b)| (b, id)).collect();
            self.tree = RStarTree::bulk_load(entries);
            self.ends.clear();
            self.abutters.clear();
            let mut cands = Vec::new();
            let all_ids: Vec<EntityId> = self.plans.keys().copied().collect();
            for &id in &all_ids {
                let p = &self.plans[&id];
                let e = self.compute_ends(p, &mut cands);
                for (t, _) in &e {
                    if let Some(tid) = *t {
                        self.abutters.entry(tid).or_default().insert((p.name.clone(), id));
                    }
                }
                self.ends.insert(id, e);
            }
            for &id in &all_ids {
                self.write_joins(db, id);
            }
            for id in cleared {
                db.set::<WallJoinsOfInput>(&id, None);
            }
            return;
        }

        // Incremental path: remove/insert only changed wall plans and recompute only local neighbors.
        let mut affected: HashSet<EntityId> = HashSet::new();
        let mut query_boxes: Vec<SpatialAabb> = Vec::new();
        let mut deleted: Vec<EntityId> = Vec::new();
        let mut old_names: HashMap<EntityId, String> = HashMap::new();
        let mut changed_abutters: HashSet<EntityId> = HashSet::new();

        for (id, new_plan) in updates {
            if let Some(old_p) = self.plans.remove(&id) {
                old_names.insert(id, old_p.name.clone());
                query_boxes.push(old_p.query_aabb());
                if let Some(old_b) = self.aabbs.remove(&id) {
                    self.tree.remove(&old_b, &id);
                }
                if let Some(old_e) = self.ends.get(&id) {
                    for (t, l) in old_e {
                        if let Some(tid) = *t {
                            affected.insert(tid);
                            if let Some(set) = self.abutters.get_mut(&tid) {
                                set.remove(&(old_p.name.clone(), id));
                            }
                            changed_abutters.insert(tid);
                        }
                        for &(oid, _) in l {
                            affected.insert(oid);
                        }
                    }
                }
                if let Some(abs) = self.abutters.get(&id) {
                    for &(_, aid) in abs {
                        affected.insert(aid);
                    }
                }
            }
            match new_plan {
                Some(p) => {
                    let b = p.aabb();
                    query_boxes.push(p.query_aabb());
                    self.tree.insert(b, id);
                    self.aabbs.insert(id, b);
                    self.plans.insert(id, p);
                    affected.insert(id);
                }
                None => {
                    self.ends.remove(&id);
                    self.abutters.remove(&id);
                    deleted.push(id);
                }
            }
        }

        for q in &query_boxes {
            for &cid in self.tree.query_intersects(q) {
                affected.insert(cid);
            }
        }

        // Remove old T-join registrations for every wall about to be recomputed.
        for &id in &affected {
            if let Some(old_e) = self.ends.get(&id) {
                let nm = old_names.get(&id).or_else(|| self.plans.get(&id).map(|p| &p.name));
                if let Some(nm) = nm {
                    for (t, _) in old_e {
                        if let Some(tid) = *t {
                            if let Some(set) = self.abutters.get_mut(&tid) {
                                set.remove(&(nm.clone(), id));
                            }
                            changed_abutters.insert(tid);
                        }
                    }
                }
            }
        }

        let mut cands = Vec::new();
        let mut to_write: HashSet<EntityId> = changed_abutters;
        to_write.extend(deleted);
        for &id in &affected {
            let Some(p) = self.plans.get(&id) else {
                self.ends.remove(&id);
                to_write.insert(id);
                continue;
            };
            let new_e = self.compute_ends(p, &mut cands);
            for (t, _) in &new_e {
                if let Some(tid) = *t {
                    if self.abutters.entry(tid).or_default().insert((p.name.clone(), id)) {
                        to_write.insert(tid);
                    }
                }
            }
            if self.ends.get(&id) != Some(&new_e) {
                self.ends.insert(id, new_e);
                to_write.insert(id);
            }
        }

        for id in to_write {
            self.write_joins(db, id);
        }
    }

    fn joined_wall_pairs(&self) -> HashSet<(EntityId, EntityId)> {
        let mut pairs = HashSet::new();
        for (&wall_id, ends) in &self.ends {
            for (t, l) in ends {
                for other in l.iter().map(|&(oi, _)| oi).chain(*t) {
                    pairs.insert((wall_id.min(other), wall_id.max(other)));
                }
            }
        }
        pairs
    }
}

/// Reverse references tracked solely to find which walls' `WallPlan` might change on an edit.
#[derive(Default)]
struct WallDeps {
    wall_level: HashMap<EntityId, EntityId>,
    level_to_walls: HashMap<EntityId, HashSet<EntityId>>,
    wall_type: HashMap<EntityId, EntityId>,
    walltype_to_walls: HashMap<EntityId, HashSet<EntityId>>,
    wall_product: HashMap<EntityId, EntityId>,
    product_to_walls: HashMap<EntityId, HashSet<EntityId>>,
    level_product: HashMap<EntityId, EntityId>,
    product_to_levels: HashMap<EntityId, HashSet<EntityId>>,
}

impl WallDeps {
    fn ref_of(e: &Entity, key: &str) -> Option<EntityId> {
        match e.props.get(key) {
            Some(Value::Ref(id)) => Some(*id),
            _ => None,
        }
    }

    fn set_edge(
        owner: EntityId,
        new_target: Option<EntityId>,
        fwd: &mut HashMap<EntityId, EntityId>,
        rev: &mut HashMap<EntityId, HashSet<EntityId>>,
    ) {
        let old_target = fwd.get(&owner).copied();
        if old_target == new_target {
            return;
        }
        if let Some(old) = old_target {
            if let Some(set) = rev.get_mut(&old) {
                set.remove(&owner);
                if set.is_empty() {
                    rev.remove(&old);
                }
            }
        }
        if let Some(new) = new_target {
            fwd.insert(owner, new);
            rev.entry(new).or_default().insert(owner);
        } else {
            fwd.remove(&owner);
        }
    }

    fn update_entity(&mut self, id: EntityId, entity: Option<&Entity>, dirty_walls: &mut HashSet<EntityId>) {
        let is_wall = entity.map_or(false, |e| e.kind == "Wall");
        let is_level = entity.map_or(false, |e| e.kind == "Level");

        let new_level = if is_wall { entity.and_then(|e| Self::ref_of(e, "level")) } else { None };
        let new_type = if is_wall { entity.and_then(|e| Self::ref_of(e, "type")) } else { None };
        let new_wprod = if is_wall { entity.and_then(|e| Self::ref_of(e, "product")) } else { None };
        let new_lprod = if is_level { entity.and_then(|e| Self::ref_of(e, "product")) } else { None };

        let was_wall = self.wall_level.contains_key(&id) || self.wall_type.contains_key(&id) || self.wall_product.contains_key(&id);
        let was_level = self.level_product.contains_key(&id) || self.level_to_walls.contains_key(&id);

        Self::set_edge(id, new_level, &mut self.wall_level, &mut self.level_to_walls);
        Self::set_edge(id, new_type, &mut self.wall_type, &mut self.walltype_to_walls);
        Self::set_edge(id, new_wprod, &mut self.wall_product, &mut self.product_to_walls);
        Self::set_edge(id, new_lprod, &mut self.level_product, &mut self.product_to_levels);

        if is_wall || was_wall {
            dirty_walls.insert(id);
        }
        if is_level || was_level {
            if let Some(ws) = self.level_to_walls.get(&id) {
                dirty_walls.extend(ws.iter().copied());
            }
        }
        if let Some(ws) = self.walltype_to_walls.get(&id) {
            dirty_walls.extend(ws.iter().copied());
        }
        if let Some(ws) = self.product_to_walls.get(&id) {
            dirty_walls.extend(ws.iter().copied());
        }
        if let Some(lvls) = self.product_to_levels.get(&id) {
            for lvl in lvls {
                if let Some(ws) = self.level_to_walls.get(lvl) {
                    dirty_walls.extend(ws.iter().copied());
                }
            }
        }
    }
}

/// Reverse references tracked solely to find which slabs' 3D AABB might change on an edit.
#[derive(Default)]
struct SlabDeps {
    slab_level: HashMap<EntityId, EntityId>,
    level_to_slabs: HashMap<EntityId, HashSet<EntityId>>,
}

impl SlabDeps {
    fn update_entity(&mut self, id: EntityId, entity: Option<&Entity>, dirty_slabs: &mut HashSet<EntityId>) {
        let is_slab = entity.map_or(false, |e| e.kind == "Slab");
        let is_level = entity.map_or(false, |e| e.kind == "Level");
        let new_level = if is_slab { entity.and_then(|e| WallDeps::ref_of(e, "level")) } else { None };
        let was_slab = self.slab_level.contains_key(&id);
        let was_level = self.level_to_slabs.contains_key(&id);
        WallDeps::set_edge(id, new_level, &mut self.slab_level, &mut self.level_to_slabs);
        if is_slab || was_slab {
            dirty_slabs.insert(id);
        }
        if is_level || was_level {
            if let Some(ss) = self.level_to_slabs.get(&id) {
                dirty_slabs.extend(ss.iter().copied());
            }
        }
    }
}

/// Incremental R*-tree index maintaining `IntersectingSlabsInput` and `IntersectingWallsInput`
/// strictly for overlapping wall–slab 3D AABBs (preserving T3.1 cross-level & touching-only isolation).
#[derive(Default)]
struct WallSlabIndex {
    wall_aabbs: HashMap<EntityId, SpatialAabb>,
    slab_aabbs: HashMap<EntityId, SpatialAabb>,
    wall_tree: RStarTree<EntityId>,
    slab_tree: RStarTree<EntityId>,
    wall_slabs: HashMap<EntityId, BTreeSet<EntityId>>,
    slab_walls: HashMap<EntityId, BTreeSet<EntityId>>,
}

impl WallSlabIndex {
    #[inline]
    fn strictly_overlaps(a: &SpatialAabb, b: &SpatialAabb) -> bool {
        let tol = crate::JOIN_TOL;
        a.min[0] < b.max[0] - tol
            && a.max[0] > b.min[0] + tol
            && a.min[1] < b.max[1] - tol
            && a.max[1] > b.min[1] + tol
            && a.min[2] < b.max[2] - tol
            && a.max[2] > b.min[2] + tol
    }

    fn write_wall(db: &Db, wid: EntityId, set: Option<&BTreeSet<EntityId>>) {
        let v = set.filter(|s| !s.is_empty()).map(|s| Arc::new(s.iter().copied().collect::<Vec<_>>()));
        db.set::<IntersectingSlabsInput>(&wid, v);
    }

    fn write_slab(db: &Db, sid: EntityId, set: Option<&BTreeSet<EntityId>>) {
        let v = set.filter(|s| !s.is_empty()).map(|s| Arc::new(s.iter().copied().collect::<Vec<_>>()));
        db.set::<IntersectingWallsInput>(&sid, v);
    }

    fn sync(
        &mut self,
        doc: &Document,
        dirty_walls: &HashSet<EntityId>,
        dirty_slabs: &HashSet<EntityId>,
        db: &Db,
        resolved: Option<&ResolvedParamsData>,
    ) {
        if dirty_walls.is_empty() && dirty_slabs.is_empty() {
            return;
        }
        let mut wall_updates: Vec<(EntityId, Option<SpatialAabb>)> = Vec::new();
        for &wid in dirty_walls {
            let new_bb = build::wall_aabb_from_doc(doc, wid, resolved);
            if self.wall_aabbs.get(&wid) != new_bb.as_ref() {
                wall_updates.push((wid, new_bb));
            }
        }
        let mut slab_updates: Vec<(EntityId, Option<SpatialAabb>)> = Vec::new();
        for &sid in dirty_slabs {
            let new_bb = build::slab_aabb_from_doc(doc, sid, resolved);
            if self.slab_aabbs.get(&sid) != new_bb.as_ref() {
                slab_updates.push((sid, new_bb));
            }
        }
        if wall_updates.is_empty() && slab_updates.is_empty() {
            return;
        }

        let mut moved_walls: HashSet<EntityId> = HashSet::new();
        let mut moved_slabs: HashSet<EntityId> = HashSet::new();
        let mut db_dirty_walls: HashSet<EntityId> = HashSet::new();
        let mut db_dirty_slabs: HashSet<EntityId> = HashSet::new();

        // Update walls first: detach old edges and update wall_tree.
        for (wid, new_bb) in wall_updates {
            if let Some(old_bb) = self.wall_aabbs.remove(&wid) {
                self.wall_tree.remove(&old_bb, &wid);
            }
            if let Some(old_ss) = self.wall_slabs.remove(&wid) {
                for sid in old_ss {
                    if let Some(ws) = self.slab_walls.get_mut(&sid) {
                        if ws.remove(&wid) {
                            db_dirty_slabs.insert(sid);
                        }
                        if ws.is_empty() {
                            self.slab_walls.remove(&sid);
                        }
                    }
                }
                db_dirty_walls.insert(wid);
            }
            if let Some(bb) = new_bb {
                self.wall_tree.insert(bb, wid);
                self.wall_aabbs.insert(wid, bb);
                moved_walls.insert(wid);
            }
        }

        // Update slabs: detach old edges and update slab_tree.
        for (sid, new_bb) in slab_updates {
            if let Some(old_bb) = self.slab_aabbs.remove(&sid) {
                self.slab_tree.remove(&old_bb, &sid);
            }
            if let Some(old_ws) = self.slab_walls.remove(&sid) {
                for wid in old_ws {
                    if let Some(ss) = self.wall_slabs.get_mut(&wid) {
                        if ss.remove(&sid) {
                            db_dirty_walls.insert(wid);
                        }
                        if ss.is_empty() {
                            self.wall_slabs.remove(&wid);
                        }
                    }
                }
                db_dirty_slabs.insert(sid);
            }
            if let Some(bb) = new_bb {
                self.slab_tree.insert(bb, sid);
                self.slab_aabbs.insert(sid, bb);
                moved_slabs.insert(sid);
            }
        }

        // Re-link newly overlapping pairs involving moved walls.
        if !self.slab_aabbs.is_empty() {
            for &wid in &moved_walls {
                let Some(&wbb) = self.wall_aabbs.get(&wid) else { continue };
                let mut hit_slabs = self.wall_slabs.get(&wid).cloned().unwrap_or_default();
                let mut wall_changed = false;
                for &sid in self.slab_tree.query_intersects(&wbb) {
                    if let Some(&sbb) = self.slab_aabbs.get(&sid) {
                        if Self::strictly_overlaps(&wbb, &sbb) {
                            if hit_slabs.insert(sid) {
                                wall_changed = true;
                            }
                            if self.slab_walls.entry(sid).or_default().insert(wid) {
                                db_dirty_slabs.insert(sid);
                            }
                        }
                    }
                }
                if wall_changed {
                    db_dirty_walls.insert(wid);
                }
                if !hit_slabs.is_empty() {
                    self.wall_slabs.insert(wid, hit_slabs);
                }
            }
        }

        // Re-link newly overlapping pairs involving moved slabs.
        if !self.wall_aabbs.is_empty() {
            for &sid in &moved_slabs {
                let Some(&sbb) = self.slab_aabbs.get(&sid) else { continue };
                let mut hit_walls = self.slab_walls.get(&sid).cloned().unwrap_or_default();
                let mut slab_changed = false;
                for &wid in self.wall_tree.query_intersects(&sbb) {
                    if let Some(&wbb) = self.wall_aabbs.get(&wid) {
                        if Self::strictly_overlaps(&wbb, &sbb) {
                            if hit_walls.insert(wid) {
                                slab_changed = true;
                            }
                            if self.wall_slabs.entry(wid).or_default().insert(sid) {
                                db_dirty_walls.insert(wid);
                            }
                        }
                    }
                }
                if slab_changed {
                    db_dirty_slabs.insert(sid);
                }
                if !hit_walls.is_empty() {
                    self.slab_walls.insert(sid, hit_walls);
                }
            }
        }

        for wid in db_dirty_walls {
            Self::write_wall(db, wid, self.wall_slabs.get(&wid));
        }
        for sid in db_dirty_slabs {
            Self::write_slab(db, sid, self.slab_walls.get(&sid));
        }
    }
}

/// An incrementally compiled building: a document plus the memoized solids and drawings over it.
pub struct Session {
    doc: Document,
    db: Db,
    kinds: KindRegistry,
    ext_kinds: BTreeSet<String>,
    views: Vec<String>,
    /// Incrementally maintained entity metadata and sorted indices.
    meta: HashMap<EntityId, EntityMeta>,
    by_kind: BTreeMap<String, BTreeSet<(String, EntityId)>>,
    by_kind_level: HashMap<(String, EntityId), BTreeSet<(String, EntityId)>>,
    openings: HashMap<EntityId, BTreeSet<(String, EntityId)>>,
    slab_openings: HashMap<EntityId, BTreeSet<(String, EntityId)>>,
    roof_openings: HashMap<EntityId, BTreeSet<(String, EntityId)>>,
    roof_planes: HashMap<EntityId, BTreeSet<(String, EntityId)>>,
    stair_flights: HashMap<EntityId, BTreeSet<(String, EntityId)>>,
    stair_landings: HashMap<EntityId, BTreeSet<(String, EntityId)>>,
    grading_pads: HashMap<EntityId, BTreeSet<(String, EntityId)>>,
    dimensions: HashMap<String, BTreeSet<(String, EntityId)>>,
    def_shapes: HashMap<EntityId, usize>,
    /// Incrementally maintained wall plan dependencies, slab deps, spatial join index, and wall-slab overlap index.
    wall_deps: WallDeps,
    slab_deps: SlabDeps,
    joins: JoinIndex,
    wall_slabs: WallSlabIndex,
    /// Stratum 1 parametric tracking: walls with `grid_a`/`grid_b`, active flag, and last resolved output.
    grid_anchored_walls: BTreeSet<EntityId>,
    has_parametric: bool,
    resolved: Arc<ResolvedParamsData>,
    /// The current solid of every entity that has one (non-empty mesh), by id, with `mesh.material_ids`
    /// and `mesh.parts` mapped into `self.materials`.
    built: HashMap<EntityId, Arc<Built>>,
    /// Session-wide canonical material palette (index 0 is [`crate::MaterialDef::default`]).
    materials: MaterialTable,
    /// Number of live `built` elements referencing each material id in `materials`.
    mat_counts: Vec<usize>,
    /// Every entity with a solid query, `(name, id)` sorted by name then id.
    ids: Vec<(String, EntityId)>,
    /// Set mirror of `ids` for O(1) liveness checks.
    solid_id_set: HashSet<EntityId>,
    /// `_name` → id for every entity with a solid query (the first id for a repeated name).
    names: HashMap<String, EntityId>,
}

impl Default for Session {
    fn default() -> Self {
        Session::new()
    }
}

impl Session {
    /// An empty session: no entities, no views, core kinds only.
    pub fn new() -> Session {
        let db = Db::new();
        db.set::<EntitySet>(&(), Some(BTreeSet::new()));
        db.set::<ExtensionGeometries>(&(), Some(Default::default()));
        db.set::<ElementIdsInput>(&(), Some(Vec::new()));
        db.set::<SolidIdsInput>(&(), Some(Vec::new()));
        db.set::<HasParametricInput>(&(), Some(false));
        db.set::<GridAnchoredWallsInput>(&(), Some(Arc::new(Vec::new())));
        Session {
            doc: Document::new(),
            db,
            kinds: KindRegistry::core(),
            ext_kinds: BTreeSet::new(),
            views: Vec::new(),
            meta: HashMap::new(),
            by_kind: BTreeMap::new(),
            by_kind_level: HashMap::new(),
            openings: HashMap::new(),
            slab_openings: HashMap::new(),
            roof_openings: HashMap::new(),
            roof_planes: HashMap::new(),
            stair_flights: HashMap::new(),
            stair_landings: HashMap::new(),
            grading_pads: HashMap::new(),
            dimensions: HashMap::new(),
            def_shapes: HashMap::new(),
            wall_deps: WallDeps::default(),
            slab_deps: SlabDeps::default(),
            joins: JoinIndex::default(),
            wall_slabs: WallSlabIndex::default(),
            grid_anchored_walls: BTreeSet::new(),
            has_parametric: false,
            resolved: Arc::new(ResolvedParamsData::default()),
            built: HashMap::new(),
            materials: MaterialTable::new(),
            mat_counts: vec![1],
            ids: Vec::new(),
            solid_id_set: HashSet::new(),
            names: HashMap::new(),
        }
    }

    /// A session holding a copy of `doc`'s entities (its op log is not replayed), with every
    /// solid computed (core kinds only).
    pub fn from_document(doc: &Document) -> Session {
        Session::from_document_with_kinds(doc, &KindRegistry::core())
    }

    /// A session holding a copy of `doc`'s entities with extension kind geometry templates taken
    /// from `kinds`, with every solid computed. Picks up the thread-local active
    /// [`crate::extension::GeometryProvider`], if one is installed.
    pub fn from_document_with_kinds(doc: &Document, kinds: &KindRegistry) -> Session {
        let provider = crate::extension::active_geometry_provider();
        Session::from_document_with_kinds_and_provider(doc, kinds, provider)
    }

    /// Like [`Session::from_document_with_kinds`], with an explicit optional [`crate::extension::GeometryProvider`].
    pub fn from_document_with_kinds_and_provider(
        doc: &Document,
        kinds: &KindRegistry,
        provider: Option<Arc<dyn crate::extension::GeometryProvider>>,
    ) -> Session {
        let mut s = Session::new();
        let ext = extension_geometries(kinds);
        s.kinds = kinds.clone();
        s.ext_kinds = ext.keys().cloned().collect();
        if let Some(ref prov) = provider {
            for e in doc.entities() {
                if e.kind.contains(':') && kinds.kind(&e.kind).is_some() && prov.supports_kind(&e.kind) {
                    s.ext_kinds.insert(e.kind.clone());
                }
            }
            s.db.set::<ExtensionProviderInput>(&(), Some(crate::extension::ProviderHandle(Arc::clone(prov))));
        }
        s.db.set::<ExtensionGeometries>(&(), Some(ext));
        s.doc = doc.clone();
        let mut touched: BTreeSet<EntityId> = BTreeSet::new();
        for e in doc.entities() {
            s.db.set::<Record>(&e.id, Some(e.clone()));
            touched.insert(e.id);
        }
        let added = s.update_indices(&touched, false);
        let empty_dz = HashMap::new();
        s.refresh(added.0, added.1, &empty_dz);
        s.db.take_log();
        s
    }

    /// Replaces the extension kind geometry templates with those in `kinds`, bringing every solid
    /// and registered view up to date, and returns what re-executed.
    pub fn set_kinds(&mut self, kinds: &KindRegistry) -> RecomputeStats {
        self.db.take_log();
        let ext = extension_geometries(kinds);
        self.kinds = kinds.clone();
        let mut new_ext_kinds: BTreeSet<String> = ext.keys().cloned().collect();
        if let Some(prov) = self.db.input::<ExtensionProviderInput>(&()) {
            for e in self.doc.entities() {
                if e.kind.contains(':') && kinds.kind(&e.kind).is_some() && prov.0.supports_kind(&e.kind) {
                    new_ext_kinds.insert(e.kind.clone());
                }
            }
        }
        let kinds_changed = new_ext_kinds != self.ext_kinds;
        self.ext_kinds = new_ext_kinds;
        self.db.set::<ExtensionGeometries>(&(), Some(ext));
        let (added, removed) = if kinds_changed { self.rebuild_id_lists() } else { (Vec::new(), Vec::new()) };
        let empty_dz = HashMap::new();
        let rigid_z_shifts = self.refresh(added, removed, &empty_dz);
        self.collect_stats(rigid_z_shifts)
    }

    /// Applies `ops` in order (an op the document rejects is skipped) and brings every element
    /// solid and every registered view up to date. Returns what re-executed: on the first apply
    /// every element; after a no-op edit nothing.
    pub fn apply(&mut self, ops: Vec<Op>) -> RecomputeStats {
        self.db.take_log();
        let mut level_only_elev = !ops.is_empty();
        let mut pre_levels: HashMap<EntityId, Option<f64>> = HashMap::new();
        if level_only_elev && self.has_parametric {
            if let Some(lvls) = self.by_kind.get("Level") {
                for &(_, lid) in lvls {
                    let elev = self.resolved.get(lid, "elevation").or_else(|| {
                        match self.doc.get(lid).and_then(|e| e.props.get("elevation")) {
                            Some(Value::Num(x)) if x.is_finite() => Some(*x),
                            _ => None,
                        }
                    });
                    pre_levels.insert(lid, elev);
                }
            }
        } else {
            for op in &ops {
                match op {
                    Op::Set { id, key, .. } if key == "elevation" => match self.doc.get(*id) {
                        Some(e) if e.kind == "Level" => {
                            pre_levels.entry(*id).or_insert_with(|| match e.props.get("elevation") {
                                Some(Value::Num(x)) if x.is_finite() => Some(*x),
                                _ => None,
                            });
                        }
                        _ => level_only_elev = false,
                    },
                    _ => level_only_elev = false,
                }
            }
        }
        let mut touched: BTreeSet<EntityId> = BTreeSet::new();
        for op in ops {
            let id = match &op {
                Op::Create { id, .. } | Op::Delete { id } | Op::Set { id, .. } => *id,
            };
            if self.doc.apply(op).is_ok() {
                touched.insert(id);
            }
        }
        for id in &touched {
            self.db.set::<Record>(id, self.doc.get(*id).cloned());
        }
        let prev_resolved = if self.has_parametric {
            Some(Arc::clone(&self.resolved))
        } else {
            None
        };
        let (added, removed) = self.update_indices(&touched, false);
        let mut level_dz: HashMap<EntityId, f64> = HashMap::new();
        if level_only_elev {
            let non_level_changed = prev_resolved.as_ref().is_some_and(|old_r| {
                let mut ids: HashSet<EntityId> = old_r.values.keys().copied().collect();
                ids.extend(self.resolved.values.keys().copied());
                ids.into_iter().any(|id| {
                    old_r.values.get(&id) != self.resolved.values.get(&id)
                        && self.doc.get(id).is_some_and(|e| e.kind != "Level")
                })
            });
            if !non_level_changed {
                for (lid, old_opt) in pre_levels {
                    if let Some(old_z) = old_opt {
                        let new_opt = self.resolved.get(lid, "elevation").or_else(|| {
                            match self.doc.get(lid).and_then(|e| e.props.get("elevation")) {
                                Some(Value::Num(x)) if x.is_finite() => Some(*x),
                                _ => None,
                            }
                        });
                        if let Some(new_z) = new_opt {
                            let dz = new_z - old_z;
                            if new_z.is_finite() && dz.is_finite() && dz != 0.0 {
                                level_dz.insert(lid, dz);
                            }
                        }
                    }
                }
            }
        }
        let rigid_z_shifts = self.refresh(added, removed, &level_dz);
        self.collect_stats(rigid_z_shifts)
    }

    fn is_solid_kind(&self, kind: &str) -> bool {
        ELEMENT_KINDS.contains(&kind) || self.ext_kinds.contains(kind)
    }

    fn rebuild_id_lists(&mut self) -> (Vec<EntityId>, Vec<EntityId>) {
        let mut elem_ids: Vec<(String, EntityId)> = DRAWN_KINDS
            .iter()
            .filter_map(|k| self.by_kind.get(*k))
            .chain(self.ext_kinds.iter().filter(|k| !DRAWN_KINDS.contains(&k.as_str())).filter_map(|k| self.by_kind.get(k)))
            .flatten()
            .cloned()
            .collect();
        elem_ids.sort();
        self.db.set::<ElementIdsInput>(&(), Some(elem_ids));

        let mut solid_ids: Vec<(String, EntityId)> = ELEMENT_KINDS
            .iter()
            .copied()
            .filter_map(|k| self.by_kind.get(k))
            .chain(
                self.ext_kinds
                    .iter()
                    .filter(|k| !ELEMENT_KINDS.contains(&k.as_str()))
                    .filter_map(|k| self.by_kind.get(k)),
            )
            .flatten()
            .cloned()
            .collect();
        solid_ids.sort();

        let new_set: HashSet<EntityId> = solid_ids.iter().map(|&(_, id)| id).collect();
        let added: Vec<EntityId> = solid_ids
            .iter()
            .map(|&(_, id)| id)
            .filter(|id| !self.solid_id_set.contains(id))
            .collect();
        let removed: Vec<EntityId> = self
            .ids
            .iter()
            .map(|&(_, id)| id)
            .filter(|id| !new_set.contains(id))
            .collect();

        let mut names = HashMap::with_capacity(solid_ids.len());
        for (name, id) in &solid_ids {
            names.entry(name.clone()).or_insert(*id);
        }
        self.ids = solid_ids.clone();
        self.solid_id_set = new_set;
        self.names = names;
        self.db.set::<SolidIdsInput>(&(), Some(solid_ids));
        (added, removed)
    }

    /// Updates entity indices and wall joins only for touched entities and their reverse deps.
    fn update_indices(&mut self, touched: &BTreeSet<EntityId>, force_ids: bool) -> (Vec<EntityId>, Vec<EntityId>) {
        if touched.is_empty() && !force_ids {
            return (Vec::new(), Vec::new());
        }
        let mut dirty_openings: HashSet<EntityId> = HashSet::new();
        let mut dirty_slab_openings: HashSet<EntityId> = HashSet::new();
        let mut dirty_roof_openings: HashSet<EntityId> = HashSet::new();
        let mut dirty_roof_planes: HashSet<EntityId> = HashSet::new();
        let mut dirty_stair_flights: HashSet<EntityId> = HashSet::new();
        let mut dirty_stair_landings: HashSet<EntityId> = HashSet::new();
        let mut dirty_grading_pads: HashSet<EntityId> = HashSet::new();
        let mut dirty_dims: HashSet<String> = HashSet::new();
        let mut dirty_def_shapes: HashSet<EntityId> = HashSet::new();
        let mut dirty_kind_levels: HashSet<(String, EntityId)> = HashSet::new();
        let mut dirty_global_kinds: HashSet<String> = HashSet::new();
        let mut dirty_walls: HashSet<EntityId> = HashSet::new();
        let mut dirty_slabs: HashSet<EntityId> = HashSet::new();
        let mut ids_dirty = force_ids;
        let mut membership_dirty = false;
        let mut grid_anchors_dirty = false;

        for &id in touched {
            let entity = self.doc.get(id);
            self.wall_deps.update_entity(id, entity, &mut dirty_walls);
            self.slab_deps.update_entity(id, entity, &mut dirty_slabs);
            let now_anchored = entity.is_some_and(crate::parametric::has_grid_anchor);
            if now_anchored {
                if self.grid_anchored_walls.insert(id) {
                    grid_anchors_dirty = true;
                }
            } else if self.grid_anchored_walls.remove(&id) {
                grid_anchors_dirty = true;
            }

            let new_meta = entity.map(EntityMeta::of);
            let old_meta = self.meta.get(&id).cloned();
            if old_meta == new_meta {
                continue;
            }
            if old_meta.is_some() != new_meta.is_some() {
                membership_dirty = true;
            }

            if let Some(old) = old_meta {
                if let Some(set) = self.by_kind.get_mut(&old.kind) {
                    set.remove(&(old.name.clone(), id));
                }
                if GLOBAL_KINDS.contains(&old.kind.as_str()) {
                    dirty_global_kinds.insert(old.kind.clone());
                }
                for lvl in &old.levels {
                    let key = (old.kind.clone(), *lvl);
                    if let Some(set) = self.by_kind_level.get_mut(&key) {
                        set.remove(&(old.name.clone(), id));
                        if set.is_empty() {
                            self.by_kind_level.remove(&key);
                        }
                    }
                    dirty_kind_levels.insert(key);
                }
                if let Some(h) = old.opening_host {
                    if let Some(set) = self.openings.get_mut(&h) {
                        set.remove(&(old.name.clone(), id));
                        if set.is_empty() {
                            self.openings.remove(&h);
                        }
                    }
                    dirty_openings.insert(h);
                }
                if let Some(h) = old.slab_opening_host {
                    if let Some(set) = self.slab_openings.get_mut(&h) {
                        set.remove(&(old.name.clone(), id));
                        if set.is_empty() {
                            self.slab_openings.remove(&h);
                        }
                    }
                    dirty_slab_openings.insert(h);
                }
                if let Some(h) = old.roof_opening_host {
                    if let Some(set) = self.roof_openings.get_mut(&h) {
                        set.remove(&(old.name.clone(), id));
                        if set.is_empty() {
                            self.roof_openings.remove(&h);
                        }
                    }
                    dirty_roof_openings.insert(h);
                }
                if let Some(r) = old.roof_plane_roof {
                    if let Some(set) = self.roof_planes.get_mut(&r) {
                        set.remove(&(old.name.clone(), id));
                        if set.is_empty() {
                            self.roof_planes.remove(&r);
                        }
                    }
                    dirty_roof_planes.insert(r);
                }
                if let Some(s) = old.flight_stair {
                    if let Some(set) = self.stair_flights.get_mut(&s) {
                        set.remove(&(old.name.clone(), id));
                        if set.is_empty() {
                            self.stair_flights.remove(&s);
                        }
                    }
                    dirty_stair_flights.insert(s);
                }
                if let Some(s) = old.landing_stair {
                    if let Some(set) = self.stair_landings.get_mut(&s) {
                        set.remove(&(old.name.clone(), id));
                        if set.is_empty() {
                            self.stair_landings.remove(&s);
                        }
                    }
                    dirty_stair_landings.insert(s);
                }
                if let Some(site_id) = old.grading_pad_site {
                    if let Some(set) = self.grading_pads.get_mut(&site_id) {
                        set.remove(&(old.name.clone(), id));
                        if set.is_empty() {
                            self.grading_pads.remove(&site_id);
                        }
                    }
                    dirty_grading_pads.insert(site_id);
                }
                if let Some(v) = old.dim_view {
                    if let Some(set) = self.dimensions.get_mut(&v) {
                        set.remove(&(old.name.clone(), id));
                        if set.is_empty() {
                            self.dimensions.remove(&v);
                        }
                    }
                    dirty_dims.insert(v);
                }
                if let Some(s) = old.comp_def_shape {
                    if let Some(cnt) = self.def_shapes.get_mut(&s) {
                        *cnt -= 1;
                        if *cnt == 0 {
                            self.def_shapes.remove(&s);
                        }
                    }
                    dirty_def_shapes.insert(s);
                }
                if self.is_solid_kind(&old.kind) {
                    ids_dirty = true;
                }
            }

            if let Some(new) = new_meta {
                self.by_kind.entry(new.kind.clone()).or_default().insert((new.name.clone(), id));
                if GLOBAL_KINDS.contains(&new.kind.as_str()) {
                    dirty_global_kinds.insert(new.kind.clone());
                }
                for lvl in &new.levels {
                    let key = (new.kind.clone(), *lvl);
                    self.by_kind_level.entry(key.clone()).or_default().insert((new.name.clone(), id));
                    dirty_kind_levels.insert(key);
                }
                if let Some(h) = new.opening_host {
                    self.openings.entry(h).or_default().insert((new.name.clone(), id));
                    dirty_openings.insert(h);
                }
                if let Some(h) = new.slab_opening_host {
                    self.slab_openings.entry(h).or_default().insert((new.name.clone(), id));
                    dirty_slab_openings.insert(h);
                }
                if let Some(h) = new.roof_opening_host {
                    self.roof_openings.entry(h).or_default().insert((new.name.clone(), id));
                    dirty_roof_openings.insert(h);
                }
                if let Some(r) = new.roof_plane_roof {
                    self.roof_planes.entry(r).or_default().insert((new.name.clone(), id));
                    dirty_roof_planes.insert(r);
                }
                if let Some(s) = new.flight_stair {
                    self.stair_flights.entry(s).or_default().insert((new.name.clone(), id));
                    dirty_stair_flights.insert(s);
                }
                if let Some(s) = new.landing_stair {
                    self.stair_landings.entry(s).or_default().insert((new.name.clone(), id));
                    dirty_stair_landings.insert(s);
                }
                if let Some(site_id) = new.grading_pad_site {
                    self.grading_pads.entry(site_id).or_default().insert((new.name.clone(), id));
                    dirty_grading_pads.insert(site_id);
                }
                if let Some(v) = new.dim_view.clone() {
                    self.dimensions.entry(v.clone()).or_default().insert((new.name.clone(), id));
                    dirty_dims.insert(v);
                }
                if let Some(s) = new.comp_def_shape {
                    *self.def_shapes.entry(s).or_insert(0) += 1;
                    dirty_def_shapes.insert(s);
                }
                if self.is_solid_kind(&new.kind) {
                    ids_dirty = true;
                }
                self.meta.insert(id, new);
            } else {
                self.meta.remove(&id);
            }
        }

        if membership_dirty {
            self.db.set::<EntitySet>(&(), Some(self.doc.entities().map(|e| e.id).collect()));
        }
        for key in dirty_kind_levels {
            let v = self.by_kind_level.get(&key).map(|s| s.iter().cloned().collect());
            self.db.set::<KindOnLevelInput>(&key, v);
        }
        for kind in dirty_global_kinds {
            let v = self
                .by_kind
                .get(&kind)
                .filter(|s| !s.is_empty())
                .map(|s| s.iter().cloned().collect());
            self.db.set::<GlobalKindInput>(&kind, v);
        }
        for h in dirty_openings {
            let v = self.openings.get(&h).map(|s| s.iter().map(|&(_, id)| id).collect());
            self.db.set::<OpeningsOfInput>(&h, v);
        }
        for h in dirty_slab_openings {
            let v = self.slab_openings.get(&h).map(|s| s.iter().map(|&(_, id)| id).collect());
            self.db.set::<SlabOpeningsOfInput>(&h, v);
        }
        for h in dirty_roof_openings {
            let v = self.roof_openings.get(&h).map(|s| s.iter().map(|&(_, id)| id).collect());
            self.db.set::<RoofOpeningsOfInput>(&h, v);
        }
        for r in dirty_roof_planes {
            let v = self.roof_planes.get(&r).map(|s| s.iter().map(|&(_, id)| id).collect());
            self.db.set::<RoofPlanesOfInput>(&r, v);
        }
        for s in dirty_stair_flights {
            let v = self.stair_flights.get(&s).map(|set| set.iter().map(|&(_, id)| id).collect());
            self.db.set::<StairFlightsOfInput>(&s, v);
        }
        for s in dirty_stair_landings {
            let v = self.stair_landings.get(&s).map(|set| set.iter().map(|&(_, id)| id).collect());
            self.db.set::<StairLandingsOfInput>(&s, v);
        }
        for site_id in dirty_grading_pads {
            let v = self.grading_pads.get(&site_id).map(|set| set.iter().map(|&(_, id)| id).collect());
            self.db.set::<GradingPadsOfInput>(&site_id, v);
        }
        for view in dirty_dims {
            let v = self.dimensions.get(&view).map(|s| s.iter().map(|&(_, id)| id).collect());
            self.db.set::<DimensionsForInput>(&view, v);
        }
        for s in dirty_def_shapes {
            let flag = self.def_shapes.contains_key(&s);
            self.db.set::<IsDefinitionShapeInput>(&s, if flag { Some(true) } else { None });
        }

        if grid_anchors_dirty {
            let list: Vec<EntityId> = self.grid_anchored_walls.iter().copied().collect();
            self.db.set::<GridAnchoredWallsInput>(&(), Some(Arc::new(list)));
        }
        let now_has_parametric = self.by_kind.get("Constraint").is_some_and(|s| !s.is_empty())
            || !self.grid_anchored_walls.is_empty();
        if now_has_parametric != self.has_parametric {
            self.has_parametric = now_has_parametric;
            self.db.set::<HasParametricInput>(&(), Some(now_has_parametric));
        }
        if self.has_parametric || !self.resolved.is_empty() {
            let new_resolved = if self.has_parametric {
                Arc::clone(&*self.db.get::<ResolvedParams>(&()))
            } else {
                Arc::new(ResolvedParamsData::default())
            };
            if new_resolved.values != self.resolved.values {
                let mut changed_ids: BTreeSet<EntityId> = BTreeSet::new();
                for (&eid, map) in &new_resolved.values {
                    if self.resolved.values.get(&eid) != Some(map) {
                        changed_ids.insert(eid);
                    }
                }
                for &eid in self.resolved.values.keys() {
                    if !new_resolved.values.contains_key(&eid) {
                        changed_ids.insert(eid);
                    }
                }
                for eid in changed_ids {
                    match self.doc.get(eid).map(|e| e.kind.as_str()) {
                        Some("Wall") => {
                            dirty_walls.insert(eid);
                        }
                        Some("Slab") => {
                            dirty_slabs.insert(eid);
                        }
                        Some("Level") => {
                            if let Some(ws) = self.wall_deps.level_to_walls.get(&eid) {
                                dirty_walls.extend(ws.iter().copied());
                            }
                            if let Some(ss) = self.slab_deps.level_to_slabs.get(&eid) {
                                dirty_slabs.extend(ss.iter().copied());
                            }
                        }
                        _ => {}
                    }
                }
            }
            self.resolved = new_resolved;
        }
        let resolved_opt = if self.has_parametric {
            Some(&*self.resolved)
        } else {
            None
        };
        self.joins.sync(&self.doc, &dirty_walls, &self.db, resolved_opt);
        self.wall_slabs.sync(&self.doc, &dirty_walls, &dirty_slabs, &self.db, resolved_opt);

        if ids_dirty {
            self.rebuild_id_lists()
        } else {
            (Vec::new(), Vec::new())
        }
    }

    fn collect_stats(&mut self, mut rigid_z_shifts: Vec<(EntityId, f64)>) -> RecomputeStats {
        let mut solids: BTreeSet<String> = BTreeSet::new();
        let mut views: BTreeSet<String> = BTreeSet::new();
        for e in self.db.take_log() {
            if let Some(id) = e.key::<ElementSolid>() {
                solids.insert(self.doc.get(*id).map(entity_name).unwrap_or_else(|| id.to_string()));
            } else if let Some(view) = e.key::<ViewQuery>() {
                if self.views.contains(view) {
                    views.insert(view.clone());
                }
            }
        }
        rigid_z_shifts.sort_by_key(|&(id, _)| id);
        RecomputeStats {
            solids: solids.into_iter().collect(),
            views: self.views.iter().filter(|v| views.contains(*v)).cloned().collect(),
            rigid_z_shifts,
        }
    }

    /// Registers a view (`plan:<level>@<h>`, `section:x0,y0,x1,y1`, `elevation:<n|s|e|w>`) and
    /// draws it now; later applies report it when its drawing re-executes. Registering a view
    /// twice is a no-op.
    pub fn add_view(&mut self, view: &str) {
        if !self.views.iter().any(|v| v == view) {
            self.views.push(view.to_string());
        }
        self.db.get::<ViewQuery>(&view.to_string());
        self.db.take_log();
    }

    fn remap_built(raw: &Built, table: &mut MaterialTable, mat_counts: &mut Vec<usize>) -> Arc<Built> {
        let mut cloned = raw.clone();
        if raw.materials.len() == 1 {
            let mid = table.lookup(&raw.materials[0]).unwrap_or_else(|| table.intern(&raw.materials[0]));
            if mid as usize >= mat_counts.len() {
                mat_counts.resize(mid as usize + 1, 0);
            }
            mat_counts[mid as usize] += 1;
            for m in &mut cloned.mesh.material_ids {
                *m = if *m == 0 { mid } else { 0 };
            }
            for p in &mut cloned.mesh.parts {
                p.material_id = if p.material_id == 0 { mid } else { 0 };
            }
            return Arc::new(cloned);
        }
        let map: Vec<u32> = raw
            .materials
            .iter()
            .map(|d| {
                let mid = table.intern(d);
                if mid as usize >= mat_counts.len() {
                    mat_counts.resize(mid as usize + 1, 0);
                }
                mid
            })
            .collect();
        let mut uniq = map.clone();
        uniq.sort_unstable();
        uniq.dedup();
        for mid in uniq {
            mat_counts[mid as usize] += 1;
        }
        for m in &mut cloned.mesh.material_ids {
            *m = map.get(*m as usize).copied().unwrap_or(0);
        }
        for p in &mut cloned.mesh.parts {
            p.material_id = map.get(p.material_id as usize).copied().unwrap_or(0);
        }
        Arc::new(cloned)
    }

    fn release_built_materials(old: &Built, table: &MaterialTable, mat_counts: &mut [usize]) -> bool {
        if old.materials.len() == 1 {
            if let Some(mid) = table.lookup(&old.materials[0]) {
                if let Some(c) = mat_counts.get_mut(mid as usize) {
                    *c = c.saturating_sub(1);
                    return mid != 0 && *c == 0;
                }
            }
            return false;
        }
        let mut uniq: Vec<u32> = old.materials.iter().filter_map(|d| table.lookup(d)).collect();
        uniq.sort_unstable();
        uniq.dedup();
        let mut dropped_to_zero = false;
        for mid in uniq {
            if let Some(c) = mat_counts.get_mut(mid as usize) {
                *c = c.saturating_sub(1);
                if mid != 0 && *c == 0 {
                    dropped_to_zero = true;
                }
            }
        }
        dropped_to_zero
    }

    fn repack_canonical(&mut self) {
        self.materials = MaterialTable::new();
        self.mat_counts = vec![1];
        self.built.clear();
        for &(_, id) in &self.ids {
            if let Some(raw) = self.db.get::<ElementSolid>(&id).as_ref() {
                if !raw.mesh.triangles.is_empty() {
                    let mapped = Self::remap_built(raw, &mut self.materials, &mut self.mat_counts);
                    self.built.insert(id, mapped);
                }
            }
        }
    }

    fn rigid_z_delta(
        doc: &Document,
        wall_slabs: &WallSlabIndex,
        id: EntityId,
        old: &Built,
        raw: &Built,
        level_dz: &HashMap<EntityId, f64>,
    ) -> Option<f64> {
        if level_dz.is_empty()
            || old.materials != raw.materials
            || old.quantities != raw.quantities
            || old.mesh.positions.len() != raw.mesh.positions.len()
            || old.mesh.triangles.len() != raw.mesh.triangles.len()
            || old.mesh.positions.is_empty()
        {
            return None;
        }
        let ent = doc.get(id)?;
        let dz = match ent.kind.as_str() {
            "Wall" => {
                if ent.props.contains_key("top_attach")
                    || wall_slabs.wall_slabs.get(&id).is_some_and(|s| !s.is_empty())
                {
                    return None;
                }
                let lid = WallDeps::ref_of(ent, "level")?;
                *level_dz.get(&lid)?
            }
            "Slab" => {
                if wall_slabs.slab_walls.get(&id).is_some_and(|s| !s.is_empty()) {
                    return None;
                }
                let lid = WallDeps::ref_of(ent, "level")?;
                *level_dz.get(&lid)?
            }
            "Beam" | "Furniture" | "Roof" => {
                let lid = WallDeps::ref_of(ent, "level")?;
                *level_dz.get(&lid)?
            }
            "RoofPlane" => {
                let roof_id = WallDeps::ref_of(ent, "roof")?;
                let roof = doc.get(roof_id)?;
                let lid = WallDeps::ref_of(roof, "level")?;
                *level_dz.get(&lid)?
            }
            "Column" | "Stair" | "Ramp" => {
                let base = WallDeps::ref_of(ent, "base")?;
                let top = WallDeps::ref_of(ent, "top")?;
                let dz_b = *level_dz.get(&base)?;
                let dz_t = *level_dz.get(&top)?;
                if (dz_b - dz_t).abs() > 1e-12 {
                    return None;
                }
                dz_b
            }
            "Opening" => {
                let host_id = WallDeps::ref_of(ent, "host")?;
                let host = doc.get(host_id)?;
                if host.kind != "Wall"
                    || host.props.contains_key("top_attach")
                    || wall_slabs.wall_slabs.get(&host_id).is_some_and(|s| !s.is_empty())
                {
                    return None;
                }
                let lid = WallDeps::ref_of(host, "level")?;
                *level_dz.get(&lid)?
            }
            _ => return None,
        };
        if (raw.mesh.positions[0].z - (old.mesh.positions[0].z + dz)).abs() <= 1e-9 {
            Some(dz)
        } else {
            None
        }
    }

    /// Demands added solids and any dirty memoized solids, updates `self.built` (keeping
    /// `self.materials` in canonical `(name, id)` first-seen order in `O(updated)` on ordinary
    /// geometry edits), and updates registered views.
    fn refresh(
        &mut self,
        added: Vec<EntityId>,
        removed: Vec<EntityId>,
        level_dz: &HashMap<EntityId, f64>,
    ) -> Vec<(EntityId, f64)> {
        let was_empty = self.built.is_empty() && self.materials.defs().len() <= 1;
        let mut needs_repack = false;
        let mut rigid_z_shifts: Vec<(EntityId, f64)> = Vec::new();
        for id in removed {
            if let Some(old) = self.built.remove(&id) {
                if Self::release_built_materials(&old, &self.materials, &mut self.mat_counts) {
                    needs_repack = true;
                }
            }
        }
        let log_start = self.db.log_len();
        #[cfg(feature = "parallel")]
        if added.len() >= 16 {
            use rayon::prelude::*;
            added.par_iter().for_each(|id| {
                let _ = self.db.get::<ElementSolid>(id);
            });
        } else {
            for id in &added {
                let _ = self.db.get::<ElementSolid>(id);
            }
        }
        #[cfg(not(feature = "parallel"))]
        for id in &added {
            let _ = self.db.get::<ElementSolid>(id);
        }
        let solid_id_set = &self.solid_id_set;
        self.db.ensure_dirty_par::<ElementSolid>(|id| solid_id_set.contains(id));

        if was_empty {
            self.repack_canonical();
        } else {
            let mut updated_ids: Vec<EntityId> = Vec::new();
            self.db.visit_log_from(log_start, |entry| {
                if let Some(&id) = entry.key::<ElementSolid>() {
                    updated_ids.push(id);
                }
            });
            for id in updated_ids {
                if !self.solid_id_set.contains(&id) {
                    if let Some(old) = self.built.remove(&id) {
                        if Self::release_built_materials(&old, &self.materials, &mut self.mat_counts) {
                            needs_repack = true;
                        }
                    }
                    continue;
                }
                let raw_opt = self.db.get::<ElementSolid>(&id).as_ref().clone();
                match raw_opt {
                    Some(raw) if !raw.mesh.triangles.is_empty() => {
                        let old_ref = self.built.get(&id);
                        if !level_dz.is_empty() {
                            if let Some(old) = old_ref {
                                if let Some(dz) = Self::rigid_z_delta(
                                    &self.doc,
                                    &self.wall_slabs,
                                    id,
                                    old,
                                    &raw,
                                    level_dz,
                                ) {
                                    rigid_z_shifts.push((id, dz));
                                }
                            }
                        }
                        let same_mats = old_ref.is_some_and(|old| old.materials == raw.materials);
                        if same_mats {
                            let mapped = if raw.materials.len() == 1 {
                                let mid = self.materials.lookup(&raw.materials[0]).unwrap_or(0);
                                let mut cloned = (*raw).clone();
                                for m in &mut cloned.mesh.material_ids {
                                    *m = if *m == 0 { mid } else { 0 };
                                }
                                for p in &mut cloned.mesh.parts {
                                    p.material_id = if p.material_id == 0 { mid } else { 0 };
                                }
                                Arc::new(cloned)
                            } else {
                                let map: Vec<u32> = raw
                                    .materials
                                    .iter()
                                    .map(|d| self.materials.lookup(d).unwrap_or(0))
                                    .collect();
                                let mut cloned = (*raw).clone();
                                for m in &mut cloned.mesh.material_ids {
                                    *m = map.get(*m as usize).copied().unwrap_or(0);
                                }
                                for p in &mut cloned.mesh.parts {
                                    p.material_id = map.get(p.material_id as usize).copied().unwrap_or(0);
                                }
                                Arc::new(cloned)
                            };
                            self.built.insert(id, mapped);
                        } else {
                            if let Some(old) = self.built.remove(&id) {
                                if Self::release_built_materials(&old, &self.materials, &mut self.mat_counts) {
                                    needs_repack = true;
                                }
                            }
                            if raw.materials.iter().any(|d| self.materials.lookup(d).is_none()) {
                                needs_repack = true;
                            }
                            let mapped = Self::remap_built(&raw, &mut self.materials, &mut self.mat_counts);
                            self.built.insert(id, mapped);
                        }
                    }
                    _ => {
                        if let Some(old) = self.built.remove(&id) {
                            if Self::release_built_materials(&old, &self.materials, &mut self.mat_counts) {
                                needs_repack = true;
                            }
                        }
                    }
                }
            }
            if needs_repack {
                self.repack_canonical();
            }
        }
        for v in &self.views {
            self.db.get::<ViewQuery>(v);
        }
        rigid_z_shifts
    }

    /// The id `name` denotes: an entity's `_name`, else the id string itself (its 32-digit hex
    /// form, a ULID, or the seed it was derived from).
    pub fn resolve(&self, name: &str) -> EntityId {
        if let Some(id) = self.names.get(name) {
            return *id;
        }
        if name.len() == 32 {
            if let Ok(v) = u128::from_str_radix(name, 16) {
                if self.doc.get(EntityId(v)).is_some() {
                    return EntityId(v);
                }
            }
        }
        let parsed = EntityId::parse(name);
        if self.doc.get(parsed).is_some() {
            return parsed;
        }
        EntityId::derive(name)
    }

    /// Every unordered pair of joined walls, as `(min, max)` of their ids.
    pub(crate) fn joined_wall_pairs(&self) -> HashSet<(EntityId, EntityId)> {
        self.joins.joined_wall_pairs()
    }

    /// The current solid of entity `id` (its `_name` or id string), when it has one.
    pub fn solid(&self, id: &str) -> Option<&bim_geom::Solid> {
        self.built.get(&self.resolve(id)).map(|b| b.solid())
    }

    /// The current solid of entity `id` by exact `EntityId`, when it has one.
    pub fn solid_by_id(&self, id: EntityId) -> Option<&bim_geom::Solid> {
        self.built.get(&id).map(|b| b.solid())
    }

    /// The current mesh of entity `id` (its `_name` or id string), when it has one.
    pub fn mesh(&self, id: &str) -> Option<&crate::Mesh> {
        self.built.get(&self.resolve(id)).map(|b| &b.mesh)
    }

    /// The current mesh of entity `id` by exact `EntityId`, when it has one.
    pub fn mesh_by_id(&self, id: EntityId) -> Option<&crate::Mesh> {
        self.built.get(&id).map(|b| &b.mesh)
    }

    /// Lazily computes and memoizes the closed 2-manifold per-layer solids of wall `id`
    /// (`_name` or id string); `None` when `id` is not a valid buildable `Wall`.
    pub fn wall_layers(&self, id: &str) -> Option<Arc<Vec<LayerSolid>>> {
        self.wall_layers_by_id(self.resolve(id))
    }

    /// Lazily computes and memoizes the closed 2-manifold per-layer solids of wall `id` by
    /// exact `EntityId`.
    pub fn wall_layers_by_id(&self, id: EntityId) -> Option<Arc<Vec<LayerSolid>>> {
        self.db.get::<WallLayers>(&id).as_ref().clone()
    }

    /// The canonical material palette of the session, indexed by `Mesh.material_ids`.
    pub fn materials(&self) -> &[crate::MaterialDef] {
        self.materials.defs()
    }

    /// `(name, id)` of every entity with a solid query, sorted by name then id.
    pub fn solid_ids(&self) -> &[(String, EntityId)] {
        &self.ids
    }

    /// Iterates over every currently built element with a non-empty mesh.
    pub fn built_elements(&self) -> impl Iterator<Item = (&EntityId, &Arc<Built>)> {
        self.built.iter()
    }

    /// The SVG of a registered view, equal to `bim export --format svg --view <view>` of the
    /// session's document. `None` for an unregistered or invalid view.
    pub fn svg(&self, view: &str) -> Option<String> {
        if !self.views.iter().any(|v| v == view) {
            return None;
        }
        let drawing = self.db.get::<ViewQuery>(&view.to_string());
        drawing.as_ref().as_ref().map(|d| drawing::svg::to_svg(d))
    }

    /// The drawing of a registered view. `None` for an unregistered or invalid view.
    pub fn drawing(&self, view: &str) -> Option<Arc<drawing::Drawing>> {
        if !self.views.iter().any(|v| v == view) {
            return None;
        }
        self.db.get::<ViewQuery>(&view.to_string()).as_ref().clone()
    }

    /// The registered views, in registration order.
    pub fn views(&self) -> &[String] {
        &self.views
    }

    /// The document as edited so far.
    pub fn document(&self) -> &Document {
        &self.doc
    }

    /// The incremental database (for further queries over the session, e.g. `bim_draw`'s SVG
    /// query). Queries demanded through it are memoized like the session's own.
    pub fn db(&self) -> &Db {
        &self.db
    }

    /// Deterministic conflict diagnostics materialized by the Stratum 1 `bim-solver` pass.
    pub fn conflicts(&self) -> &[ConflictDiagnostic] {
        &self.resolved.conflicts
    }

    /// Stratum 1 resolved numeric parameter overrides produced by `bim-solver`.
    pub fn resolved_params(&self) -> &Arc<ResolvedParamsData> {
        &self.resolved
    }

    /// Stratum 2 [`HostInterfaceGraph`] computed strictly from Stratum 1 footprints
    /// (intentional contact/penetration edges and per-host auto-void 2D polygons).
    pub fn host_interface_graph(&self) -> Arc<HostInterfaceGraph> {
        Arc::clone(&*self.db.get::<HostInterfaceGraphQuery>(&()))
    }

    /// The compiled building as a [`Model`]: every element with a non-empty mesh, the canonical
    /// [`Model::materials`] palette, quantities, diagnostics, solver conflicts, and the Stratum 2
    /// [`HostInterfaceGraph`], all sorted by name then id.
    pub fn model(&self) -> Model {
        let host_interface_graph = self.host_interface_graph();
        let has_asm = self.by_kind.get("AssemblyDefinition").is_some_and(|s| !s.is_empty())
            || self.by_kind.get("AssemblyInstance").is_some_and(|s| !s.is_empty());
        let template_ids = if has_asm {
            crate::assembly::template_member_ids(&self.doc)
        } else {
            BTreeSet::new()
        };
        let lifecycle = crate::phase::LifecycleData::from_document(&self.doc);
        let mut model = Model {
            materials: self.materials.defs().to_vec(),
            conflicts: self.resolved.conflicts.clone(),
            resolved_params: Arc::clone(&self.resolved),
            host_interface_graph,
            lifecycle,
            ..Model::default()
        };
        for (_, id) in &self.ids {
            if template_ids.contains(id) {
                continue;
            }
            let Some(raw) = self.db.get::<ElementSolid>(id).as_ref().clone() else {
                if let Some(ent) = self.doc.get(*id) {
                    let cx = build::Cx { db: &self.db };
                    model.diagnostics.extend(crate::diagnose::diagnose_missing(&cx, ent));
                }
                continue;
            };
            match &raw.quantities {
                Quantities::Wall(g) => model.walls.push(g.clone()),
                Quantities::Slab(g) => model.slabs.push(g.clone()),
                Quantities::CurtainWall(g) => model.curtain_walls.push(g.clone()),
                Quantities::Stair(g) => model.stairs.push(g.clone()),
                Quantities::Roof(g) => model.roofs.push(g.clone()),
                Quantities::None => {}
            }
            if !raw.diagnostics.is_empty() {
                model.diagnostics.extend(raw.diagnostics.iter().cloned());
            }
            if let Some(b) = self.built.get(id) {
                model.elements.push(Element {
                    id: b.id,
                    name: b.name.clone(),
                    kind: b.kind.clone(),
                    mesh: b.mesh.clone(),
                });
            }
        }
        for (_, sid) in self.db.get::<KindList>(&"Site".to_string()).iter() {
            if let Some(gs) = self.db.get::<crate::query::GradedSite>(sid).as_ref() {
                model.site.cut_volume_m3 += gs.cut_volume_m3;
                model.site.fill_volume_m3 += gs.fill_volume_m3;
            }
        }
        {
            let cx = build::Cx { db: &self.db };
            for ent in self.doc.entities() {
                if template_ids.contains(&ent.id) {
                    continue;
                }
                if ent.kind == "SlabOpening" || ent.kind == "RoofOpening" || ent.kind == "GradingPad" {
                    model.diagnostics.extend(crate::diagnose::diagnose_auxiliary(&cx, ent));
                }
            }
        }
        if has_asm {
            crate::assembly::expand_assemblies(&self.doc, &self.kinds, &mut model, &template_ids);
        }
        model.diagnostics.sort();
        model.diagnostics.dedup();
        model
    }
}
