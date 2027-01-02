//! `bim-render`: CPU render core for OpenBIM.
//!
//! * Tessellates [`bim_geom::Solid`] values into canonical flat-shaded family meshes with outward
//!   normals and per-triangle material indices.
//! * Deduplicates solids congruent under a proper rigid motion (`R` orthogonal, `det(R) = +1`,
//!   within relative tolerance `1e-6`) into shared canonical instanced family buffers
//!   (`family_positions`, `family_normals`, `family_indices`, `family_triangle_material`,
//!   `family_ranges`, `instances`, `instance_mesh`, `instance_entity`, `materials`, `entity_flags`)
//!   with zero flat world-space vertex/index buffers.
//! * Tracks minimal [`DirtyRange`] slices on every [`RenderScene::flush`], keeping entity indices
//!   stable and reusing each entity's own instance slot on updates.
//! * Accelerates [`RenderScene::cull`] against a 6-plane [`Frustum`] with a flat SAH BVH built
//!   over [`bim_spatial::Aabb`] instance bounds and maintained with `O(log N)` refits.

mod bvh;
pub mod camera;
mod congruence;
#[cfg(feature = "gpu")]
pub mod gpu;
pub mod solar;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use bim_doc::EntityId;
use bim_geom::{Point3, Solid, Vec3};
pub use bim_shaders::{ENTITY_FLAG_PHASE_DEMOLISHED, ENTITY_FLAG_SELECTED, ENTITY_FLAG_SITE};
use bim_spatial::Aabb;
use bytemuck::{Pod, Zeroable};

pub use bvh::Frustum;
use bvh::InstanceBvh;
use congruence::{mul_mat3_vec, pack_transform_f32, FamilyRegistry, Mat3, PreparedSolid};

/// Allowed drafting hatch pattern names (`spec/schema.md`), ordered identically to `bim-model`.
pub const HATCH_PATTERNS: [&str; 8] = [
    "ansi31",
    "brick",
    "concrete",
    "insulation",
    "wood",
    "glass",
    "steel",
    "solid",
];

/// Maps a hatch pattern name to its compact numeric ID (`0..8`, defaulting to `0` for `ansi31`).
#[inline]
pub fn hatch_pattern_id(name: &str) -> u32 {
    HATCH_PATTERNS
        .iter()
        .position(|&h| h == name)
        .unwrap_or(0) as u32
}

/// Packed GPU/WASM PBR material record (`12` `f32`s = `48` bytes, `3 × vec4<f32>`):
/// `[r, g, b, a, roughness, metallic, transmission, hatch, texture_id, texture_scale, 0.0, 0.0]`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct MaterialUniform {
    pub base_color: [f32; 4],
    pub roughness: f32,
    pub metallic: f32,
    pub transmission: f32,
    pub hatch: f32,
    /// Procedural PBR texture family ID (`0`=none, `1`=brick, `2`=slate, `3`=wood, `4`=concrete,
    /// `5`=plaster, `6`=grass, `7`=tile).
    pub texture_id: f32,
    /// World-space procedural texture repeat scale in metres per tile (`> 0`, default `1.0`).
    pub texture_scale: f32,
    pub _pad: [f32; 2],
}

impl MaterialUniform {
    /// Number of `f32` scalars per packed material entry (`spec/web.md`).
    pub const STRIDE: usize = 12;

    /// Whether triangles using this material belong to the transmissive/alpha pass.
    #[inline]
    pub fn is_transmissive(&self) -> bool {
        self.transmission > 0.0 || self.base_color[3] < 1.0
    }
}

impl Default for MaterialUniform {
    fn default() -> Self {
        Self {
            base_color: [0.8, 0.8, 0.8, 1.0],
            roughness: 0.75,
            metallic: 0.0,
            transmission: 0.0,
            hatch: 0.0,
            texture_id: 0.0,
            texture_scale: 1.0,
            _pad: [0.0, 0.0],
        }
    }
}

/// Metadata associated with an entity in [`RenderScene`] for visibility filtering and flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntityMeta {
    pub discipline: String,
    pub kind: String,
    pub level: Option<String>,
}

/// Visibility filter (`disciplines`, `hideKinds`, `hideLevels`) masking entities in [`RenderScene`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VisibilityFilter {
    /// When `Some`, only entities whose `discipline` is contained in this allowlist remain visible.
    pub disciplines: Option<BTreeSet<String>>,
    /// Entity kinds (`"Opening"`, `"Column"`, `"oracle:Block"`, …) to hide.
    pub hide_kinds: BTreeSet<String>,
    /// Level names/identifiers (`"L2"`, …) whose hosted/contained entities are hidden.
    pub hide_levels: BTreeSet<String>,
}

impl VisibilityFilter {
    /// True when no discipline, kind, or level filter is active.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.disciplines.is_none() && self.hide_kinds.is_empty() && self.hide_levels.is_empty()
    }

    /// Evaluates whether an entity with `meta` passes this visibility mask.
    pub fn is_visible(&self, meta: &EntityMeta) -> bool {
        if let Some(allowed) = &self.disciplines {
            if !allowed.contains(&meta.discipline) {
                return false;
            }
        }
        if !meta.kind.is_empty() && self.hide_kinds.contains(&meta.kind) {
            return false;
        }
        if let Some(lvl) = &meta.level {
            if self.hide_levels.contains(lvl) {
                return false;
            }
        }
        true
    }
}

/// Identifies which canonical instanced render buffer slice a [`DirtyRange`] indexes into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferKind {
    FamilyPositions,
    FamilyNormals,
    FamilyIndices,
    FamilyTriangleMaterial,
    FamilyRanges,
    Instances,
    InstanceMesh,
    InstanceEntity,
    EntityFlags,
}

const ALL_KINDS: [BufferKind; 9] = [
    BufferKind::FamilyPositions,
    BufferKind::FamilyNormals,
    BufferKind::FamilyIndices,
    BufferKind::FamilyTriangleMaterial,
    BufferKind::FamilyRanges,
    BufferKind::Instances,
    BufferKind::InstanceMesh,
    BufferKind::InstanceEntity,
    BufferKind::EntityFlags,
];

#[inline]
fn kind_slot(kind: BufferKind) -> usize {
    match kind {
        BufferKind::FamilyPositions => 0,
        BufferKind::FamilyNormals => 1,
        BufferKind::FamilyIndices => 2,
        BufferKind::FamilyTriangleMaterial => 3,
        BufferKind::FamilyRanges => 4,
        BufferKind::Instances => 5,
        BufferKind::InstanceMesh => 6,
        BufferKind::InstanceEntity => 7,
        BufferKind::EntityFlags => 8,
    }
}

/// Half-open element range `[start, end)` within the slice returned by the corresponding accessor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyRange {
    pub kind: BufferKind,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone)]
struct EntitySlot {
    id: EntityId,
    instance: usize,
    meta: EntityMeta,
    extra_flags: u32,
    visible: bool,
    geom_state: Option<(u32, Mat3, Vec3)>,
}

impl EntitySlot {
    fn new(id: EntityId, instance: usize) -> Self {
        Self {
            id,
            instance,
            meta: EntityMeta::default(),
            extra_flags: 0,
            visible: true,
            geom_state: None,
        }
    }

    #[inline]
    fn effective_flags(&self) -> u32 {
        self.extra_flags | if self.meta.kind == "Site" { ENTITY_FLAG_SITE } else { 0 }
    }
}

#[derive(Default)]
struct DirtyCollector {
    runs: [Vec<(usize, usize)>; 9],
}

impl DirtyCollector {
    #[inline]
    fn push(&mut self, kind: BufferKind, start: usize, end: usize) {
        if start < end {
            self.runs[kind_slot(kind)].push((start, end));
        }
    }

    fn finish(self) -> Vec<DirtyRange> {
        let mut out = Vec::new();
        for (slot_idx, mut runs) in self.runs.into_iter().enumerate() {
            if runs.is_empty() {
                continue;
            }
            let kind = ALL_KINDS[slot_idx];
            runs.sort_unstable_by_key(|&(s, e)| (s, e));
            let (mut cs, mut ce) = runs[0];
            for (s, e) in runs.into_iter().skip(1) {
                if s <= ce {
                    if e > ce {
                        ce = e;
                    }
                } else {
                    out.push(DirtyRange { kind, start: cs, end: ce });
                    cs = s;
                    ce = e;
                }
            }
            out.push(DirtyRange { kind, start: cs, end: ce });
        }
        out
    }
}

#[derive(Debug, Clone)]
enum PendingGeom {
    Prepared(PreparedSolid),
    Mesh {
        positions: Vec<Point3>,
        triangles: Vec<[u32; 3]>,
        material_ids: Vec<u32>,
    },
}

/// Closed per-layer solid mesh attached lazily for a wall actively intersected by a section box.
#[derive(Debug, Clone)]
pub struct WallLayerCap {
    /// Material index into [`RenderScene::material_uniforms`].
    pub material_id: u32,
    /// World-space vertex positions of the closed layer solid.
    pub positions: Vec<Point3>,
    /// Outward-oriented triangle indices into `positions`.
    pub triangles: Vec<[u32; 3]>,
}

/// CPU scene holding **only** canonical instanced family buffers (`spec/web.md`), PBR material
/// table, per-entity flags, visibility masking, and a BVH over per-instance world AABBs.
///
/// There are zero flat world-space vertex/index buffers.
#[derive(Debug, Clone)]
pub struct RenderScene {
    id_to_index: HashMap<EntityId, u32>,
    entities: Vec<EntitySlot>,
    pending: BTreeMap<u32, PendingGeom>,
    pending_vis: BTreeSet<u32>,
    pending_flags: BTreeSet<u32>,
    pending_z_dirty: Vec<usize>,
    visibility: VisibilityFilter,
    materials: Vec<MaterialUniform>,
    cut_colors: Vec<[f32; 4]>,
    wall_layer_caps: BTreeMap<EntityId, Vec<WallLayerCap>>,
    layer_caps_gen: u64,
    point_lights: Vec<[f32; 4]>,
    families: FamilyRegistry,

    /// Canonical local-space family vertex positions (`xyz` triples).
    family_positions: Vec<f32>,
    /// Canonical local-space family outward unit normals (`xyz` triples).
    family_normals: Vec<f32>,
    /// Canonical family local triangle indices (`0..v_cnt` within each family's range).
    family_indices: Vec<u32>,
    /// Canonical family per-triangle material indices (`len() == family_indices.len() / 3`).
    family_triangle_material: Vec<u32>,
    /// Packed `[v_off, v_cnt, i_off, i_cnt]` ranges (4 `u32`s per family mesh).
    family_ranges: Vec<u32>,

    /// Column-major 4x4 proper-rigid transforms (`16` floats per instance; zeroed when hidden).
    instances: Vec<f32>,
    /// Family mesh index for each instance.
    instance_mesh: Vec<u32>,
    /// Entity index for each instance.
    instance_entity: Vec<u32>,
    /// World bounding box for each instance (`Aabb::EMPTY` when hidden/empty).
    instance_bounds: Vec<Aabb>,

    /// Per-entity flags (`bit 0 = Site`, `bit 1 = PhaseDemolished`, `bit 2 = Selected`).
    entity_flags: Vec<u32>,

    bvh: InstanceBvh,
}

impl Default for RenderScene {
    fn default() -> Self {
        Self {
            id_to_index: HashMap::new(),
            entities: Vec::new(),
            pending: BTreeMap::new(),
            pending_vis: BTreeSet::new(),
            pending_flags: BTreeSet::new(),
            pending_z_dirty: Vec::new(),
            visibility: VisibilityFilter::default(),
            materials: vec![MaterialUniform::default()],
            cut_colors: vec![[0.0, 0.0, 0.0, 1.0]],
            wall_layer_caps: BTreeMap::new(),
            layer_caps_gen: 0,
            point_lights: Vec::new(),
            families: FamilyRegistry::default(),
            family_positions: Vec::new(),
            family_normals: Vec::new(),
            family_indices: Vec::new(),
            family_triangle_material: Vec::new(),
            family_ranges: Vec::new(),
            instances: Vec::new(),
            instance_mesh: Vec::new(),
            instance_entity: Vec::new(),
            instance_bounds: Vec::new(),
            entity_flags: Vec::new(),
            bvh: InstanceBvh::default(),
        }
    }
}

impl RenderScene {
    /// Creates an empty render scene initialized with the default material at index `0`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pre-allocates instance/entity buffer capacity for bulk scene ingestion.
    ///
    /// Canonical family mesh buffers grow only as unique rigid-motion families appear.
    pub fn reserve(&mut self, entities: usize, _verts: usize, _tris: usize) {
        self.id_to_index.reserve(entities);
        self.entities.reserve(entities);
        self.entity_flags.reserve(entities);
        self.instances.reserve(entities * 16);
        self.instance_mesh.reserve(entities);
        self.instance_entity.reserve(entities);
        self.instance_bounds.reserve(entities);
    }

    /// Replaces the scene's PBR material uniform table (keeping `[MaterialUniform::default()]` if
    /// `materials` is empty so material index `0` is always valid) and resets `cut_colors` to the
    /// unset default `[0.0, 0.0, 0.0, 1.0]`.
    pub fn set_materials(&mut self, materials: &[MaterialUniform]) {
        if materials.is_empty() {
            self.materials.clear();
            self.materials.push(MaterialUniform::default());
        } else {
            self.materials.clear();
            self.materials.extend_from_slice(materials);
        }
        self.cut_colors.clear();
        self.cut_colors
            .resize(self.materials.len(), [0.0, 0.0, 0.0, 1.0]);
    }

    /// Replaces per-material linear RGBA section-box `cut_color` overrides aligned with
    /// [`RenderScene::material_uniforms`]. Default `[0.0, 0.0, 0.0, 1.0]` means unset.
    pub fn set_cut_colors(&mut self, cut_colors: &[[f32; 4]]) {
        self.cut_colors.clear();
        self.cut_colors
            .resize(self.materials.len(), [0.0, 0.0, 0.0, 1.0]);
        let n = self.cut_colors.len().min(cut_colors.len());
        self.cut_colors[..n].copy_from_slice(&cut_colors[..n]);
    }

    /// Returns the linear RGBA `cut_color` override for `mat_id` (default `[0.0, 0.0, 0.0, 1.0]`).
    pub fn material_cut_color(&self, mat_id: u32) -> [f32; 4] {
        self.cut_colors
            .get(mat_id as usize)
            .copied()
            .unwrap_or([0.0, 0.0, 0.0, 1.0])
    }

    /// Attaches lazy closed per-layer solids for wall `id` (used only when actively intersected
    /// by a section-box plane; never affects interactive instances or unclipped rendering).
    pub fn set_wall_layer_caps(&mut self, id: EntityId, layers: Vec<WallLayerCap>) {
        if layers.is_empty() {
            if self.wall_layer_caps.remove(&id).is_some() {
                self.layer_caps_gen = self.layer_caps_gen.wrapping_add(1);
            }
        } else {
            self.wall_layer_caps.insert(id, layers);
            self.layer_caps_gen = self.layer_caps_gen.wrapping_add(1);
        }
    }

    /// Removes all attached lazy per-layer wall cap solids.
    pub fn clear_wall_layer_caps(&mut self) {
        if !self.wall_layer_caps.is_empty() {
            self.wall_layer_caps.clear();
            self.layer_caps_gen = self.layer_caps_gen.wrapping_add(1);
        }
    }

    /// Returns true when any lazy per-layer wall cap solids are attached.
    #[inline]
    pub fn has_wall_layer_caps(&self) -> bool {
        !self.wall_layer_caps.is_empty()
    }

    /// Returns the attached lazy per-layer wall cap solids for `id`, if present.
    pub fn wall_layer_caps(&self, id: EntityId) -> Option<&[WallLayerCap]> {
        self.wall_layer_caps.get(&id).map(Vec::as_slice)
    }

    /// Iterates over wall entity IDs that have lazy per-layer cap solids attached.
    pub fn wall_layer_cap_ids(&self) -> impl Iterator<Item = &EntityId> {
        self.wall_layer_caps.keys()
    }

    /// Monotonic generation counter bumped whenever lazy wall layer caps change.
    #[inline]
    pub fn layer_caps_gen(&self) -> u64 {
        self.layer_caps_gen
    }

    /// Returns the global instance index associated with `id`, if present.
    pub fn entity_instance(&self, id: EntityId) -> Option<usize> {
        self.id_to_index
            .get(&id)
            .and_then(|&ei| self.entities.get(ei as usize))
            .map(|slot| slot.instance)
    }

    /// Returns the typed PBR material uniform table (`len() >= 1`).
    pub fn material_uniforms(&self) -> &[MaterialUniform] {
        &self.materials
    }

    /// Returns the packed PBR material float slice (`12` floats per material: `base_color` RGBA,
    /// `roughness`, `metallic`, `transmission`, `hatch`, `texture_id`, `texture_scale`, `0`, `0`).
    pub fn materials(&self) -> &[f32] {
        bytemuck::cast_slice(&self.materials)
    }

    /// Replaces the scene's warm interior fill point lights (`[x, y, z, intensity]`).
    pub fn set_point_lights(&mut self, lights: &[[f32; 4]]) {
        self.point_lights.clear();
        self.point_lights.extend_from_slice(lights);
    }

    /// Returns the scene's interior fill point lights (`[x, y, z, intensity]`).
    pub fn point_lights(&self) -> &[[f32; 4]] {
        &self.point_lights
    }

    /// Updates the active visibility filter, staging minimal instance updates for any entity whose
    /// effective visibility changes on the next [`RenderScene::flush`].
    pub fn set_visibility(&mut self, filter: VisibilityFilter) {
        if self.visibility == filter {
            return;
        }
        self.visibility = filter;
        for (idx, slot) in self.entities.iter().enumerate() {
            let want = self.visibility.is_visible(&slot.meta);
            if want != slot.visible || slot.geom_state.is_none() {
                self.pending_vis.insert(idx as u32);
            } else {
                self.pending_vis.remove(&(idx as u32));
            }
        }
    }

    /// Returns the currently active visibility filter.
    pub fn visibility(&self) -> &VisibilityFilter {
        &self.visibility
    }

    fn ensure_slot(&mut self, id: EntityId) -> u32 {
        match self.id_to_index.get(&id) {
            Some(&i) => i,
            None => {
                let i = self.entities.len() as u32;
                self.id_to_index.insert(id, i);
                self.entities.push(EntitySlot::new(id, i as usize));
                self.entity_flags.push(0);
                i
            }
        }
    }

    /// Updates visibility metadata (`discipline`, `kind`, `level`) for `id`.
    /// `ENTITY_FLAG_SITE` (bit 0) is automatically derived from `meta.kind == "Site"`.
    pub fn set_entity_meta(&mut self, id: EntityId, meta: EntityMeta) {
        let idx = self.ensure_slot(id);
        let slot = &mut self.entities[idx as usize];
        if slot.meta != meta {
            slot.meta = meta;
            let want = self.visibility.is_visible(&slot.meta);
            if want != slot.visible {
                self.pending_vis.insert(idx);
            }
            if slot.effective_flags() != self.entity_flags[idx as usize] {
                self.pending_flags.insert(idx);
            }
        }
    }

    /// Stages custom per-entity flag bits (`ENTITY_FLAG_PHASE_DEMOLISHED`, `ENTITY_FLAG_SELECTED`, …)
    /// for `id`. `ENTITY_FLAG_SITE` remains derived from `meta.kind == "Site"`.
    pub fn set_entity_flags(&mut self, id: EntityId, flags: u32) {
        let idx = self.ensure_slot(id);
        let slot = &mut self.entities[idx as usize];
        slot.extra_flags = flags & !ENTITY_FLAG_SITE;
        if slot.effective_flags() != self.entity_flags[idx as usize] {
            self.pending_flags.insert(idx);
        }
    }

    /// Inserts a new entity or stages a replacement with default material `0`.
    pub fn set_entity(&mut self, id: EntityId, solid: &Solid) {
        self.set_entity_with_material(id, solid, 0, EntityMeta::default());
    }

    /// Inserts or replaces an entity from a [`Solid`] with uniform `material_id` and `meta`.
    pub fn set_entity_with_material(
        &mut self,
        id: EntityId,
        solid: &Solid,
        material_id: u32,
        meta: EntityMeta,
    ) {
        let idx = self.ensure_slot(id);
        let slot = &mut self.entities[idx as usize];
        slot.meta = meta;
        if slot.effective_flags() != self.entity_flags[idx as usize] {
            self.pending_flags.insert(idx);
        }
        let is_trans = self
            .materials
            .get(material_id as usize)
            .is_some_and(|m| m.is_transmissive());
        let prepared = PreparedSolid::from_solid_with_material(solid, material_id, is_trans);
        self.pending.insert(idx, PendingGeom::Prepared(prepared));
    }

    /// Fast path inserting or replacing an entity directly from an indexed triangle mesh.
    pub fn set_mesh(&mut self, id: EntityId, positions: &[Point3], triangles: &[[u32; 3]]) {
        let idx = self.ensure_slot(id);
        self.pending.insert(
            idx,
            PendingGeom::Mesh {
                positions: positions.to_vec(),
                triangles: triangles.to_vec(),
                material_ids: Vec::new(),
            },
        );
    }

    /// Fast path inserting or replacing a multi-material entity from an indexed triangle mesh,
    /// per-triangle `material_ids`, and visibility `meta`.
    pub fn set_mesh_with_materials(
        &mut self,
        id: EntityId,
        positions: &[Point3],
        triangles: &[[u32; 3]],
        material_ids: &[u32],
        meta: EntityMeta,
    ) {
        let idx = self.ensure_slot(id);
        let slot = &mut self.entities[idx as usize];
        slot.meta = meta;
        if slot.effective_flags() != self.entity_flags[idx as usize] {
            self.pending_flags.insert(idx);
        }
        self.pending.insert(
            idx,
            PendingGeom::Mesh {
                positions: positions.to_vec(),
                triangles: triangles.to_vec(),
                material_ids: material_ids.to_vec(),
            },
        );
    }

    /// Translates an already-flushed entity rigidly along world Z by `dz`, shifting
    /// `instances[slot * 16 + 14] += dz as f32`, updating its world AABB and BVH leaf in
    /// `O(log N)`, and staging only `BufferKind::Instances` dirty for the next
    /// [`RenderScene::flush`]. Avoids `set_mesh` and PCA congruence re-matching.
    ///
    /// Returns `false` if the entity is missing, not yet flushed, has pending geometry changes, or
    /// `dz` is non-finite so the caller can fall back to [`RenderScene::set_mesh`].
    pub fn translate_entity_z(&mut self, id: EntityId, dz: f64) -> bool {
        if !dz.is_finite() {
            return false;
        }
        let Some(&ent_idx) = self.id_to_index.get(&id) else {
            return false;
        };
        if self.pending.contains_key(&ent_idx) {
            return false;
        }
        let ei = ent_idx as usize;
        let inst = self.entities[ei].instance;
        if inst >= self.instance_mesh.len() || self.instance_entity.get(inst) != Some(&ent_idx) {
            return false;
        }
        let Some((fam_id, rot, mut trans)) = self.entities[ei].geom_state else {
            return false;
        };
        if dz == 0.0 {
            return true;
        }
        trans.z += dz;
        self.entities[ei].geom_state = Some((fam_id, rot, trans));
        if self.entities[ei].visible && !self.instance_bounds[inst].is_empty() {
            let mbase = inst * 16;
            self.instances[mbase + 14] += dz as f32;
            let mut b = self.instance_bounds[inst];
            b.min[2] += dz;
            b.max[2] += dz;
            self.instance_bounds[inst] = b;
            self.bvh.sync(&self.instance_bounds, &[inst]);
            self.pending_z_dirty.push(inst);
        }
        true
    }

    fn append_family_buffers(&mut self, fam_id: u32, dirty: &mut DirtyCollector) {
        let v_off = (self.family_positions.len() / 3) as u32;
        let i_off = self.family_indices.len() as u32;
        let m_off = self.family_triangle_material.len();
        let r_off = self.family_ranges.len();

        let (pos, nrm, idx, mat) = self.families.take_mesh_arrays(fam_id);
        let v_cnt = (pos.len() / 3) as u32;
        let i_cnt = idx.len() as u32;

        if !pos.is_empty() {
            let s = self.family_positions.len();
            self.family_positions.extend_from_slice(&pos);
            dirty.push(BufferKind::FamilyPositions, s, self.family_positions.len());
        }
        if !nrm.is_empty() {
            let s = self.family_normals.len();
            self.family_normals.extend_from_slice(&nrm);
            dirty.push(BufferKind::FamilyNormals, s, self.family_normals.len());
        }
        if !idx.is_empty() {
            let s = self.family_indices.len();
            self.family_indices.extend_from_slice(&idx);
            dirty.push(BufferKind::FamilyIndices, s, self.family_indices.len());
        }
        if !mat.is_empty() {
            self.family_triangle_material.extend_from_slice(&mat);
            dirty.push(
                BufferKind::FamilyTriangleMaterial,
                m_off,
                self.family_triangle_material.len(),
            );
        }
        self.family_ranges
            .extend_from_slice(&[v_off, v_cnt, i_off, i_cnt]);
        dirty.push(BufferKind::FamilyRanges, r_off, self.family_ranges.len());
    }

    /// Applies all staged entity, flag, and visibility changes, updates the BVH, and returns
    /// minimal dirty ranges over canonical instanced buffers.
    pub fn flush(&mut self) -> Vec<DirtyRange> {
        if self.pending.is_empty()
            && self.pending_vis.is_empty()
            && self.pending_flags.is_empty()
            && self.pending_z_dirty.is_empty()
        {
            return Vec::new();
        }
        let mut pending = std::mem::take(&mut self.pending);
        let pending_vis = std::mem::take(&mut self.pending_vis);
        let pending_flags = std::mem::take(&mut self.pending_flags);
        let pending_z_dirty = std::mem::take(&mut self.pending_z_dirty);

        let mut dirty = DirtyCollector::default();
        for inst in pending_z_dirty {
            let off = inst * 16 + 14;
            dirty.push(BufferKind::Instances, off, off + 1);
        }
        for ent_idx in pending_flags {
            let ei = ent_idx as usize;
            let want = self.entities[ei].effective_flags();
            if self.entity_flags[ei] != want {
                self.entity_flags[ei] = want;
                dirty.push(BufferKind::EntityFlags, ei, ei + 1);
            }
        }

        let mut work_ids: Vec<u32> = pending.keys().copied().collect();
        if !pending_vis.is_empty() {
            for idx in pending_vis {
                if !pending.contains_key(&idx) {
                    work_ids.push(idx);
                }
            }
            work_ids.sort_unstable();
        }

        let mut changed_instances = Vec::with_capacity(work_ids.len());

        for ent_idx in work_ids {
            let geom_opt = pending.remove(&ent_idx);
            let inst_existing = self.entities[ent_idx as usize].instance;

            let resolved = if let Some(geom) = geom_opt {
                let prev_fams = self.families.len();
                let state: (u32, Mat3, Vec3) = match geom {
                    PendingGeom::Prepared(prepared) => self.families.find_or_insert(prepared),
                    PendingGeom::Mesh {
                        positions,
                        triangles,
                        material_ids,
                    } => {
                        let fast = if inst_existing < self.instance_mesh.len() {
                            let old_fam = self.instance_mesh[inst_existing];
                            let rot_opt = self.entities[ent_idx as usize]
                                .geom_state
                                .filter(|&(f, _, _)| f == old_fam)
                                .map(|(_, r, _)| r)
                                .or_else(|| {
                                    let mb = inst_existing * 16;
                                    let m = &self.instances[mb..mb + 16];
                                    Some([
                                        [m[0] as f64, m[4] as f64, m[8] as f64],
                                        [m[1] as f64, m[5] as f64, m[9] as f64],
                                        [m[2] as f64, m[6] as f64, m[10] as f64],
                                    ])
                                });
                            rot_opt.and_then(|rot| {
                                self.families
                                    .try_match_translation(
                                        old_fam,
                                        rot,
                                        &positions,
                                        &triangles,
                                        &material_ids,
                                    )
                                    .map(|t| (old_fam, rot, t))
                            })
                        } else {
                            None
                        };
                        fast.unwrap_or_else(|| {
                            self.families.find_or_insert_mesh_with_materials(
                                &positions,
                                &triangles,
                                &material_ids,
                                &self.materials,
                            )
                        })
                    }
                };
                if self.families.len() > prev_fams {
                    for new_fam in prev_fams..self.families.len() {
                        self.append_family_buffers(new_fam as u32, &mut dirty);
                    }
                }
                self.entities[ent_idx as usize].geom_state = Some(state);
                Some(state)
            } else {
                let slot = &self.entities[ent_idx as usize];
                let want = self.visibility.is_visible(&slot.meta);
                if want == slot.visible {
                    continue;
                }
                slot.geom_state
            };

            let Some((fam_id, rot, trans)) = resolved else {
                continue;
            };
            let want_vis = self
                .visibility
                .is_visible(&self.entities[ent_idx as usize].meta);
            let mut bounds = Aabb::EMPTY;
            if want_vis {
                let mesh = self.families.get_mesh(fam_id);
                for &lp in &mesh.positions_f64 {
                    let wp = mul_mat3_vec(rot, lp) + trans;
                    bounds.add_point([
                        (wp.x as f32) as f64,
                        (wp.y as f32) as f64,
                        (wp.z as f32) as f64,
                    ]);
                }
            }

            let slot = &mut self.entities[ent_idx as usize];
            slot.visible = want_vis;
            let inst = slot.instance;

            let mat = if want_vis {
                pack_transform_f32(rot, trans)
            } else {
                [0.0f32; 16]
            };
            if inst == self.instance_mesh.len() {
                let mbase = inst * 16;
                self.instances.extend_from_slice(&mat);
                self.instance_mesh.push(fam_id);
                self.instance_entity.push(ent_idx);
                self.instance_bounds.push(bounds);
                dirty.push(BufferKind::Instances, mbase, mbase + 16);
                dirty.push(BufferKind::InstanceMesh, inst, inst + 1);
                dirty.push(BufferKind::InstanceEntity, inst, inst + 1);
                changed_instances.push(inst);
            } else {
                let mbase = inst * 16;
                for (k, &val) in mat.iter().enumerate() {
                    if self.instances[mbase + k].to_bits() != val.to_bits() {
                        self.instances[mbase + k] = val;
                        dirty.push(BufferKind::Instances, mbase + k, mbase + k + 1);
                    }
                }
                if self.instance_mesh[inst] != fam_id {
                    self.instance_mesh[inst] = fam_id;
                    dirty.push(BufferKind::InstanceMesh, inst, inst + 1);
                }
                if self.instance_entity[inst] != ent_idx {
                    self.instance_entity[inst] = ent_idx;
                    dirty.push(BufferKind::InstanceEntity, inst, inst + 1);
                }
                if self.instance_bounds[inst] != bounds {
                    self.instance_bounds[inst] = bounds;
                    changed_instances.push(inst);
                }
            }
        }

        self.bvh.sync(&self.instance_bounds, &changed_instances);
        dirty.finish()
    }

    /// Canonical local-space family vertex positions (`xyz` triples).
    pub fn family_positions(&self) -> &[f32] {
        &self.family_positions
    }

    /// Canonical local-space family outward unit normals (`xyz` triples).
    pub fn family_normals(&self) -> &[f32] {
        &self.family_normals
    }

    /// Canonical family local triangle indices (`0..v_cnt` per family range).
    pub fn family_indices(&self) -> &[u32] {
        &self.family_indices
    }

    /// Canonical family per-triangle material indices (`len() == family_indices().len() / 3`).
    pub fn family_triangle_material(&self) -> &[u32] {
        &self.family_triangle_material
    }

    /// Packed `[v_off, v_cnt, i_off, i_cnt]` descriptors (4 `u32`s per family mesh).
    pub fn family_ranges(&self) -> &[u32] {
        &self.family_ranges
    }

    /// Per-entity flags (`bit 0 = Site`, `bit 1 = PhaseDemolished`, `bit 2 = Selected`).
    pub fn entity_flags(&self) -> &[u32] {
        &self.entity_flags
    }

    /// Returns the `EntityId` corresponding to a stable entity index.
    pub fn entity_id(&self, index: u32) -> EntityId {
        self.entities[index as usize].id
    }

    /// Column-major 4x4 proper-rigid transforms (`16` floats per instance; zeroed when hidden).
    pub fn instances(&self) -> &[f32] {
        &self.instances
    }

    /// Family mesh index for each instance.
    pub fn instance_mesh(&self) -> &[u32] {
        &self.instance_mesh
    }

    /// Entity index for each instance.
    pub fn instance_entity(&self) -> &[u32] {
        &self.instance_entity
    }

    /// Returns the per-entity flag bitmask for instance `inst`.
    pub fn instance_flags(&self, inst: usize) -> u32 {
        self.instance_entity
            .get(inst)
            .and_then(|&ei| self.entity_flags.get(ei as usize))
            .copied()
            .unwrap_or(0)
    }

    /// Whether instance `inst` is currently visible and non-empty.
    pub fn is_instance_visible(&self, inst: usize) -> bool {
        self.instance_bounds
            .get(inst)
            .is_some_and(|b| !b.is_empty())
    }

    /// Whether instance `inst` belongs to a `Site` terrain entity (`ENTITY_FLAG_SITE`).
    pub fn is_site_instance(&self, inst: usize) -> bool {
        (self.instance_flags(inst) & ENTITY_FLAG_SITE) != 0
    }

    /// Canonical local-space vertex positions (`xyz` triples) for family `mesh`.
    pub fn mesh_positions(&self, mesh: u32) -> &[f32] {
        let base = (mesh as usize) * 4;
        let v_off = self.family_ranges[base] as usize;
        let v_cnt = self.family_ranges[base + 1] as usize;
        &self.family_positions[v_off * 3..(v_off + v_cnt) * 3]
    }

    /// Canonical local-space outward unit vertex normals (`xyz` triples) for family `mesh`.
    pub fn mesh_normals(&self, mesh: u32) -> &[f32] {
        let base = (mesh as usize) * 4;
        let v_off = self.family_ranges[base] as usize;
        let v_cnt = self.family_ranges[base + 1] as usize;
        &self.family_normals[v_off * 3..(v_off + v_cnt) * 3]
    }

    /// Local triangle indices into `mesh_positions(mesh)` for family `mesh`.
    pub fn mesh_indices(&self, mesh: u32) -> &[u32] {
        let base = (mesh as usize) * 4;
        let i_off = self.family_ranges[base + 2] as usize;
        let i_cnt = self.family_ranges[base + 3] as usize;
        &self.family_indices[i_off..i_off + i_cnt]
    }

    /// Per-triangle material indices into `material_uniforms()` for family `mesh`.
    pub fn mesh_triangle_materials(&self, mesh: u32) -> &[u32] {
        let base = (mesh as usize) * 4;
        let t_off = (self.family_ranges[base + 2] as usize) / 3;
        let t_cnt = (self.family_ranges[base + 3] as usize) / 3;
        &self.family_triangle_material[t_off..t_off + t_cnt]
    }

    /// Contiguous index sub-range `0..opaque_end` in `mesh_indices(mesh)` belonging to opaque materials.
    pub fn mesh_opaque_index_range(&self, mesh: u32) -> Range<u32> {
        0..(self.families.get_mesh(mesh).opaque_tris * 3)
    }

    /// Optional contiguous index sub-range `start..end` in `mesh_indices(mesh)` belonging to
    /// transmissive/alpha materials (`transmission > 0` or `alpha < 1`).
    pub fn mesh_transparent_index_range(&self, mesh: u32) -> Option<Range<u32>> {
        let start = self.families.get_mesh(mesh).opaque_tris * 3;
        let end = self.family_ranges[(mesh as usize) * 4 + 3];
        if start < end {
            Some(start..end)
        } else {
            None
        }
    }

    /// Number of unique proper-rigid family meshes currently stored.
    pub fn family_count(&self) -> usize {
        self.family_ranges.len() / 4
    }

    /// Total number of rendered triangles across all visible instances (computed on demand with
    /// zero flat world-space buffer allocation).
    pub fn triangle_count(&self) -> usize {
        self.instance_mesh
            .iter()
            .enumerate()
            .filter(|&(inst, _)| self.is_instance_visible(inst))
            .map(|(_, &fam)| (self.family_ranges[(fam as usize) * 4 + 3] as usize) / 3)
            .sum()
    }

    /// Streams every visible world-space triangle on demand by transforming canonical family
    /// positions through each instance's column-major 4x4 matrix.
    pub fn for_each_world_triangle(&self, mut f: impl FnMut([[f64; 3]; 3])) {
        for (inst, &fam) in self.instance_mesh.iter().enumerate() {
            if !self.is_instance_visible(inst) {
                continue;
            }
            let mb = inst * 16;
            let m = &self.instances[mb..mb + 16];
            let xform = |p: &[f32]| -> [f64; 3] {
                let (x, y, z) = (p[0] as f64, p[1] as f64, p[2] as f64);
                [
                    (m[0] as f64) * x + (m[4] as f64) * y + (m[8] as f64) * z + (m[12] as f64),
                    (m[1] as f64) * x + (m[5] as f64) * y + (m[9] as f64) * z + (m[13] as f64),
                    (m[2] as f64) * x + (m[6] as f64) * y + (m[10] as f64) * z + (m[14] as f64),
                ]
            };
            let pos = self.mesh_positions(fam);
            let idx = self.mesh_indices(fam);
            for tri in idx.chunks_exact(3) {
                let i0 = (tri[0] as usize) * 3;
                let i1 = (tri[1] as usize) * 3;
                let i2 = (tri[2] as usize) * 3;
                f([
                    xform(&pos[i0..i0 + 3]),
                    xform(&pos[i1..i1 + 3]),
                    xform(&pos[i2..i2 + 3]),
                ]);
            }
        }
    }

    /// Root world bounding box across all non-empty visible instances, or `None` if empty.
    pub fn bounds(&self) -> Option<Aabb> {
        self.bvh.bounds()
    }

    /// World bounding box of each instance (aligned with `instance_mesh()` / `instance_entity()`).
    pub fn instance_bounds(&self) -> &[Aabb] {
        &self.instance_bounds
    }

    /// Returns sorted instance indices whose world AABB is not completely outside any plane of
    /// `frustum`, accelerated via the internal SAH BVH.
    pub fn cull(&self, frustum: &Frustum) -> Vec<u32> {
        self.bvh.cull(frustum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_geom::{Point2, Point3, Polygon, Vec3};

    fn make_box(w: f64, d: f64, h: f64, dx: f64, dy: f64, dz: f64, angle: f64) -> Solid {
        let (s, c) = angle.sin_cos();
        let rot = |x: f64, y: f64| Point2::new(c * x - s * y + dx, s * x + c * y + dy);
        let poly = Polygon::new(vec![rot(0.0, 0.0), rot(w, 0.0), rot(w, d), rot(0.0, d)]);
        Solid::extrude(&poly, dz, h)
    }

    fn rotate_solid_3d(solid: &Solid, axis: Vec3, angle: f64, offset: Vec3) -> Solid {
        let u = axis.normalized().unwrap();
        let (s, c) = angle.sin_cos();
        let rot = |p: Point3| {
            let v = p.to_vec();
            let rv = v * c + u.cross(v) * s + u * (u.dot(v) * (1.0 - c));
            (rv + offset).to_point()
        };
        let pts: Vec<Point3> = solid.vertices.iter().map(|v| rot(v.point)).collect();
        let faces: Vec<Vec<Vec<usize>>> = solid
            .faces
            .iter()
            .map(|f| f.loops.iter().map(|&h| solid.loop_vertices(h)).collect())
            .collect();
        Solid::from_faces(pts, faces)
    }

    fn reflect_x_outward(solid: &Solid) -> Solid {
        let pts: Vec<Point3> = solid
            .vertices
            .iter()
            .map(|v| Point3::new(-v.point.x, v.point.y, v.point.z))
            .collect();
        let faces: Vec<Vec<Vec<usize>>> = solid
            .faces
            .iter()
            .map(|f| {
                f.loops
                    .iter()
                    .map(|&h| {
                        let mut lv = solid.loop_vertices(h);
                        lv.reverse();
                        lv
                    })
                    .collect()
            })
            .collect();
        Solid::from_faces(pts, faces)
    }

    fn assert_proper_rigid(mat: &[f32]) {
        let col = |c: usize| {
            Vec3::new(
                mat[4 * c] as f64,
                mat[4 * c + 1] as f64,
                mat[4 * c + 2] as f64,
            )
        };
        let (c0, c1, c2) = (col(0), col(1), col(2));
        for (a, va) in [c0, c1, c2].iter().enumerate() {
            for (b, vb) in [c0, c1, c2].iter().enumerate() {
                let want = if a == b { 1.0 } else { 0.0 };
                assert!((va.dot(*vb) - want).abs() < 1e-5, "non-orthonormal: {mat:?}");
            }
        }
        let det = c0.dot(c1.cross(c2));
        assert!((det - 1.0).abs() < 1e-5, "expected det +1, got {det}");
        assert_eq!(mat[3], 0.0);
        assert_eq!(mat[7], 0.0);
        assert_eq!(mat[11], 0.0);
        assert_eq!(mat[15], 1.0);
    }

    #[test]
    fn hundred_identical_boxes_store_one_family_mesh_and_hundred_instances() {
        let mut sc = RenderScene::new();
        for i in 0..100 {
            let b = make_box(1.2, 0.4, 2.8, (i as f64) * 2.0, ((i % 10) as f64) * 3.0, 0.0, (i as f64) * 0.13);
            sc.set_entity(EntityId::derive(&format!("box_{i}")), &b);
        }
        sc.flush();

        assert_eq!(sc.family_count(), 1, "100 congruent boxes must collapse to 1 family mesh");
        assert_eq!(sc.family_ranges().len(), 4);
        assert_eq!(sc.family_indices().len(), 12 * 3, "1 box = 12 triangles in canonical family buffer");
        assert_eq!(sc.family_triangle_material().len(), 12);
        assert_eq!(sc.family_positions().len(), sc.family_normals().len());
        assert_eq!(sc.instance_mesh().len(), 100);
        assert_eq!(sc.instance_entity().len(), 100);
        assert_eq!(sc.instances().len(), 100 * 16);
        assert_eq!(sc.entity_flags().len(), 100);
        assert_eq!(sc.triangle_count(), 100 * 12);
    }

    #[test]
    fn reflection_of_chiral_solid_does_not_share_family() {
        let pts = vec![
            Point3::new(0.0, 0.0, 0.0),
            Point3::new(1.0, 0.0, 0.0),
            Point3::new(0.0, 2.0, 0.0),
            Point3::new(0.0, 0.0, 3.0),
        ];
        let faces = vec![
            vec![vec![0, 2, 1]],
            vec![vec![0, 1, 3]],
            vec![vec![1, 2, 3]],
            vec![vec![0, 3, 2]],
        ];
        let a = Solid::from_faces(pts, faces);
        let b = reflect_x_outward(&a);
        let c = rotate_solid_3d(&a, Vec3::new(1.0, 2.0, 3.0), 1.1, Vec3::new(4.0, -2.0, 7.0));
        let d = rotate_solid_3d(&b, Vec3::new(-2.0, 1.0, 0.5), 2.3, Vec3::new(-5.0, 3.0, 1.0));

        let mut sc = RenderScene::new();
        sc.set_entity(EntityId::derive("a"), &a);
        sc.set_entity(EntityId::derive("b"), &b);
        sc.set_entity(EntityId::derive("c"), &c);
        sc.set_entity(EntityId::derive("d"), &d);
        sc.flush();

        let meshes = sc.instance_mesh();
        assert_eq!(meshes[0], meshes[2], "proper 3D rotation of A must share A's family");
        assert_eq!(meshes[1], meshes[3], "proper 3D rotation of B must share B's family");
        assert_ne!(meshes[0], meshes[1], "chiral reflection must NOT share a family mesh");
        for i in 0..4 {
            assert_proper_rigid(&sc.instances()[16 * i..16 * i + 16]);
        }
    }

    #[test]
    fn congruence_3d_rotation_and_tolerance_boundary() {
        let base = make_box(0.4, 0.6, 3.0, 0.0, 0.0, 0.0, 0.0);
        let rot3d = rotate_solid_3d(&base, Vec3::new(1.0, -1.0, 2.0), 0.77, Vec3::new(12.0, -8.0, 5.0));
        let near = make_box(0.4, 0.6, 3.0 + 5e-7, 2.0, 0.0, 0.0, 0.0);
        let far = make_box(0.4, 0.6, 3.0 + 5e-5, 4.0, 0.0, 0.0, 0.0);

        let mut sc = RenderScene::new();
        sc.set_entity(EntityId::derive("base"), &base);
        sc.set_entity(EntityId::derive("rot3d"), &rot3d);
        sc.set_entity(EntityId::derive("near"), &near);
        sc.set_entity(EntityId::derive("far"), &far);
        sc.flush();

        let m = sc.instance_mesh();
        assert_eq!(m[0], m[1], "arbitrary 3D rotation must match");
        assert_eq!(m[0], m[2], "perturbation within 1e-6 must match");
        assert_ne!(m[0], m[3], "perturbation beyond 1e-6 must NOT match");
    }

    #[test]
    fn canonical_family_normals_are_unit_and_outward() {
        let s = make_box(2.0, 3.0, 4.0, 5.0, -1.0, 2.0, 0.4);
        let mut sc = RenderScene::new();
        sc.set_entity(EntityId::derive("b"), &s);
        sc.flush();

        let p = sc.mesh_positions(0);
        let n = sc.mesh_normals(0);
        let idx = sc.mesh_indices(0);
        assert_eq!(p.len(), n.len());
        for v in 0..(p.len() / 3) {
            let nv = Vec3::new(n[3 * v] as f64, n[3 * v + 1] as f64, n[3 * v + 2] as f64);
            assert!((nv.norm() - 1.0).abs() < 1e-5, "non-unit normal: {nv:?}");
        }
        for tri in idx.chunks_exact(3) {
            let pt = |k: u32| {
                let i = k as usize;
                Vec3::new(p[3 * i] as f64, p[3 * i + 1] as f64, p[3 * i + 2] as f64)
            };
            let nrm = |k: u32| {
                let i = k as usize;
                Vec3::new(n[3 * i] as f64, n[3 * i + 1] as f64, n[3 * i + 2] as f64)
            };
            let face_n = (pt(tri[1]) - pt(tri[0])).cross(pt(tri[2]) - pt(tri[0]));
            assert!(face_n.norm() > 0.0);
            for &v in tri {
                assert!(face_n.normalized().unwrap().dot(nrm(v)) > 0.9999);
            }
        }
        let mut vol = 0.0;
        sc.for_each_world_triangle(|[a, b, c]| {
            let va = Vec3::new(a[0], a[1], a[2]);
            let vb = Vec3::new(b[0], b[1], b[2]);
            let vc = Vec3::new(c[0], c[1], c[2]);
            vol += va.dot(vb.cross(vc)) / 6.0;
        });
        assert!((vol - 24.0).abs() < 1e-4, "expected world volume 24.0, got {vol}");
    }

    #[test]
    fn entity_flags_track_site_demolished_and_selected() {
        let mut sc = RenderScene::new();
        let b = make_box(2.0, 2.0, 1.0, 0.0, 0.0, 0.0, 0.0);
        let site_id = EntityId::derive("site0");
        let wall_id = EntityId::derive("wall0");
        sc.set_entity_with_material(
            site_id,
            &b,
            0,
            EntityMeta { discipline: "site".into(), kind: "Site".into(), level: None },
        );
        sc.set_entity_with_material(
            wall_id,
            &b,
            0,
            EntityMeta { discipline: "arch".into(), kind: "Wall".into(), level: Some("L0".into()) },
        );
        sc.set_entity_flags(wall_id, ENTITY_FLAG_PHASE_DEMOLISHED | ENTITY_FLAG_SELECTED);
        let dirty = sc.flush();
        assert!(dirty.iter().any(|r| r.kind == BufferKind::EntityFlags));
        assert_eq!(sc.entity_flags()[0], ENTITY_FLAG_SITE);
        assert_eq!(sc.entity_flags()[1], ENTITY_FLAG_PHASE_DEMOLISHED | ENTITY_FLAG_SELECTED);
        assert!(sc.is_site_instance(0));
        assert!(!sc.is_site_instance(1));
    }

    #[test]
    fn replace_entity_updates_canonical_ranges_minimally() {
        let rect_box = make_box(1.0, 1.0, 2.0, 0.0, 0.0, 0.0, 0.0);
        let other_box = make_box(1.0, 1.0, 2.0, 5.0, 0.0, 0.0, 0.0);
        let ell_poly = Polygon::new(vec![
            Point2::new(0.0, 0.0),
            Point2::new(2.0, 0.0),
            Point2::new(2.0, 0.5),
            Point2::new(0.5, 0.5),
            Point2::new(0.5, 2.0),
            Point2::new(0.0, 2.0),
        ]);
        let ell = Solid::extrude(&ell_poly, 0.0, 2.0);

        let mut sc = RenderScene::new();
        sc.set_entity(EntityId::derive("e0"), &rect_box);
        sc.set_entity(EntityId::derive("e1"), &other_box);
        sc.flush();
        assert!(sc.flush().is_empty());
        assert_eq!(sc.family_count(), 1);

        // Replace e0 with L-shape -> adds family 1, updates only instance 0.
        sc.set_entity(EntityId::derive("e0"), &ell);
        let ranges = sc.flush();
        assert_eq!(sc.family_count(), 2);
        assert!(ranges.iter().any(|r| r.kind == BufferKind::FamilyPositions));
        assert!(ranges.iter().any(|r| r.kind == BufferKind::FamilyRanges));
        for r in &ranges {
            if r.kind == BufferKind::Instances {
                assert!(r.start < 16 && r.end <= 16, "touched non-e0 instance: {r:?}");
            }
            if r.kind == BufferKind::InstanceMesh {
                assert_eq!((r.start, r.end), (0, 1));
            }
        }

        // Replace e0 back with rect_box -> reuses family 0, touches zero family buffers!
        sc.set_entity(EntityId::derive("e0"), &rect_box);
        let ranges = sc.flush();
        assert_eq!(sc.family_count(), 2);
        assert!(ranges.iter().all(|r| !matches!(
            r.kind,
            BufferKind::FamilyPositions
                | BufferKind::FamilyNormals
                | BufferKind::FamilyIndices
                | BufferKind::FamilyTriangleMaterial
                | BufferKind::FamilyRanges
        )));

        // No-op re-set produces empty dirty ranges.
        sc.set_entity(EntityId::derive("e0"), &rect_box);
        assert!(sc.flush().is_empty());

        // Move e0 far away -> BVH refit still finds e0.
        let far_box = make_box(1.0, 1.0, 2.0, 50.0, 0.0, 0.0, 0.0);
        sc.set_entity(EntityId::derive("e0"), &far_box);
        sc.flush();
        let frustum = Frustum::new([
            [1.0, 0.0, 0.0, -40.0],
            [-1.0, 0.0, 0.0, 60.0],
            [0.0, 1.0, 0.0, 10.0],
            [0.0, -1.0, 0.0, 10.0],
            [0.0, 0.0, 1.0, 10.0],
            [0.0, 0.0, -1.0, 10.0],
        ]);
        assert_eq!(sc.cull(&frustum), vec![0]);
    }

    #[test]
    fn empty_scene_and_empty_solid_handled() {
        let mut sc = RenderScene::new();
        assert!(sc.flush().is_empty());
        let frustum = Frustum::new([
            [1.0, 0.0, 0.0, 100.0],
            [-1.0, 0.0, 0.0, 100.0],
            [0.0, 1.0, 0.0, 100.0],
            [0.0, -1.0, 0.0, 100.0],
            [0.0, 0.0, 1.0, 100.0],
            [0.0, 0.0, -1.0, 100.0],
        ]);
        assert!(sc.cull(&frustum).is_empty());

        sc.set_entity(EntityId::derive("empty"), &Solid::new());
        let ranges = sc.flush();
        assert!(!ranges.is_empty());
        assert_eq!(sc.instance_mesh().len(), 1);
        assert!(sc.family_positions().is_empty());
        assert_eq!(sc.family_ranges(), &[0, 0, 0, 0]);
        assert!(sc.cull(&frustum).is_empty());

        let b0 = make_box(1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0);
        let b1 = make_box(1.0, 1.0, 1.0, 10.0, 0.0, 0.0, 0.0);
        sc.set_entity(EntityId::derive("other"), &b0);
        sc.flush();
        assert_eq!(sc.cull(&frustum), vec![1]);

        sc.set_entity(EntityId::derive("empty"), &b1);
        sc.flush();
        assert_eq!(sc.cull(&frustum), vec![0, 1]);

        sc.set_entity(EntityId::derive("empty"), &Solid::new());
        sc.flush();
        assert_eq!(sc.cull(&frustum), vec![1]);
        assert_eq!(sc.triangle_count(), 12);
    }

    #[test]
    fn symmetric_cubes_and_perturbed_solid_use_horn_refinement() {
        let c0 = make_box(1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0);
        let c1 = rotate_solid_3d(&c0, Vec3::new(1.0, 1.0, 1.0), 0.9, Vec3::new(5.0, -3.0, 2.0));
        let mut moved = rotate_solid_3d(&c0, Vec3::new(0.2, 0.5, 0.8), 0.65, Vec3::new(3.0, 4.0, 5.0));
        moved.vertices[0].point.x += 3e-7;
        moved.vertices[1].point.y -= 2e-7;

        let mut sc = RenderScene::new();
        sc.set_entity(EntityId::derive("c0"), &c0);
        sc.set_entity(EntityId::derive("c1"), &c1);
        sc.set_entity(EntityId::derive("moved"), &moved);
        sc.flush();
        assert_eq!(sc.family_count(), 1);
        for i in 0..3 {
            assert_proper_rigid(&sc.instances()[16 * i..16 * i + 16]);
        }
    }

    fn solid_to_indexed(s: &Solid) -> (Vec<Point3>, Vec<[u32; 3]>) {
        let pts: Vec<Point3> = s.vertices.iter().map(|v| v.point).collect();
        let mut tris = Vec::new();
        for f in &s.faces {
            for t in &f.triangles {
                tris.push([t[0] as u32, t[1] as u32, t[2] as u32]);
            }
        }
        (pts, tris)
    }

    #[test]
    fn material_palettes_separate_cleanly_with_one_instance_and_transparent_ranges() {
        let mut sc = RenderScene::new();
        let mats = vec![
            MaterialUniform::default(),
            MaterialUniform {
                base_color: [0.8, 0.2, 0.1, 1.0],
                roughness: 0.85,
                metallic: 0.0,
                transmission: 0.0,
                hatch: hatch_pattern_id("brick") as f32,
                texture_id: 1.0,
                texture_scale: 0.85,
                _pad: [0.0, 0.0],
            },
            MaterialUniform {
                base_color: [0.6, 0.8, 1.0, 1.0],
                roughness: 0.05,
                metallic: 0.0,
                transmission: 0.75,
                hatch: hatch_pattern_id("glass") as f32,
                texture_id: 0.0,
                texture_scale: 1.0,
                _pad: [0.0, 0.0],
            },
            MaterialUniform {
                base_color: [0.5, 0.55, 0.6, 1.0],
                roughness: 0.3,
                metallic: 1.0,
                transmission: 0.0,
                hatch: hatch_pattern_id("steel") as f32,
                texture_id: 0.0,
                texture_scale: 1.0,
                _pad: [0.0, 0.0],
            },
        ];
        sc.set_materials(&mats);
        assert_eq!(MaterialUniform::STRIDE, 12);
        assert_eq!(std::mem::size_of::<MaterialUniform>(), 48);
        assert_eq!(sc.materials().len(), 4 * MaterialUniform::STRIDE);
        sc.set_point_lights(&[[1.0, 2.0, 2.5, 1.0]]);
        assert_eq!(sc.point_lights(), &[[1.0, 2.0, 2.5, 1.0]]);

        let b0 = make_box(1.0, 0.2, 1.5, 0.0, 0.0, 0.0, 0.0);
        let b1 = make_box(1.0, 0.2, 1.5, 4.0, 0.0, 0.0, std::f64::consts::FRAC_PI_2);
        let b2 = make_box(1.0, 0.2, 1.5, 8.0, 0.0, 0.0, 0.0);
        let (p0, t0) = solid_to_indexed(&b0);
        let (p1, t1) = solid_to_indexed(&b1);
        let (p2, t2) = solid_to_indexed(&b2);

        let mut win_mats: Vec<u32> = vec![2; t0.len()];
        for m in &mut win_mats[t0.len() / 2..] {
            *m = 3;
        }
        let brick_mats: Vec<u32> = vec![1; t2.len()];

        sc.set_mesh_with_materials(EntityId::derive("win0"), &p0, &t0, &win_mats, EntityMeta::default());
        sc.set_mesh_with_materials(EntityId::derive("win1"), &p1, &t1, &win_mats, EntityMeta::default());
        sc.set_mesh_with_materials(EntityId::derive("brick"), &p2, &t2, &brick_mats, EntityMeta::default());
        let ranges = sc.flush();
        assert!(ranges.iter().any(|r| r.kind == BufferKind::FamilyTriangleMaterial));

        assert_eq!(sc.instance_mesh().len(), 3);
        assert_eq!(sc.instance_mesh()[0], sc.instance_mesh()[1]);
        assert_ne!(sc.instance_mesh()[0], sc.instance_mesh()[2]);

        let win_fam = sc.instance_mesh()[0];
        let brick_fam = sc.instance_mesh()[2];
        assert_eq!(sc.mesh_opaque_index_range(win_fam), 0..((t0.len() / 2) * 3) as u32);
        assert_eq!(
            sc.mesh_transparent_index_range(win_fam),
            Some(((t0.len() / 2) * 3) as u32..(t0.len() * 3) as u32)
        );
        assert_eq!(sc.mesh_transparent_index_range(brick_fam), None);
    }

    #[test]
    fn visibility_filtering_touches_only_hidden_instance_matrix() {
        let mut sc = RenderScene::new();
        let w1 = make_box(4.0, 0.2, 3.0, 0.0, 0.0, 0.0, 0.0);
        let w2 = make_box(4.0, 0.2, 3.0, 0.0, 0.0, 3.0, 0.0);
        let c1 = make_box(0.4, 0.4, 3.0, 2.0, 2.0, 0.0, 0.0);
        sc.set_entity_with_material(
            EntityId::derive("W1"),
            &w1,
            0,
            EntityMeta { discipline: "arch".into(), kind: "Wall".into(), level: Some("L1".into()) },
        );
        sc.set_entity_with_material(
            EntityId::derive("W2"),
            &w2,
            0,
            EntityMeta { discipline: "arch".into(), kind: "Wall".into(), level: Some("L2".into()) },
        );
        sc.set_entity_with_material(
            EntityId::derive("C1"),
            &c1,
            0,
            EntityMeta { discipline: "struct".into(), kind: "Column".into(), level: Some("L1".into()) },
        );
        sc.flush();

        let all_frustum = Frustum::new([
            [1.0, 0.0, 0.0, 100.0],
            [-1.0, 0.0, 0.0, 100.0],
            [0.0, 1.0, 0.0, 100.0],
            [0.0, -1.0, 0.0, 100.0],
            [0.0, 0.0, 1.0, 100.0],
            [0.0, 0.0, -1.0, 100.0],
        ]);
        assert_eq!(sc.cull(&all_frustum), vec![0, 1, 2]);

        sc.set_visibility(VisibilityFilter {
            hide_levels: ["L2".to_string()].into_iter().collect(),
            ..Default::default()
        });
        let dirty = sc.flush();
        assert!(!dirty.is_empty());
        for r in &dirty {
            assert_eq!(r.kind, BufferKind::Instances, "unexpected dirty kind: {r:?}");
            assert!(r.start >= 16 && r.end <= 32, "touched non-W2 instance: {r:?}");
        }
        assert_eq!(sc.cull(&all_frustum), vec![0, 2]);

        sc.set_visibility(VisibilityFilter {
            disciplines: Some(["struct".to_string()].into_iter().collect()),
            ..Default::default()
        });
        sc.flush();
        assert_eq!(sc.cull(&all_frustum), vec![2]);

        sc.set_visibility(VisibilityFilter::default());
        sc.flush();
        assert_eq!(sc.cull(&all_frustum), vec![0, 1, 2]);
    }

    #[test]
    fn tilted_planar_terrain_keeps_exact_bounds_and_center() {
        let pts = [
            Point3::new(-8.0, -8.0, -0.35),
            Point3::new(19.0, -8.0, -0.35),
            Point3::new(19.0, 18.0, -0.32),
            Point3::new(-8.0, 18.0, -0.32),
        ];
        let tris = [[0, 1, 2], [0, 2, 3]];
        let mut sc = RenderScene::new();
        sc.set_mesh_with_materials(
            EntityId::derive("SITE_OAKRIDGE"),
            &pts,
            &tris,
            &[0, 0],
            EntityMeta { discipline: "site".into(), kind: "Site".into(), level: None },
        );
        sc.flush();
        let b = sc.bounds().expect("non-empty terrain bounds");
        let eps = 1e-3;
        assert!((b.min[0] - (-8.0)).abs() < eps && (b.max[0] - 19.0).abs() < eps, "bad x bounds: {b:?}");
        assert!((b.min[1] - (-8.0)).abs() < eps && (b.max[1] - 18.0).abs() < eps, "bad y bounds: {b:?}");
        assert!((b.min[2] - (-0.35)).abs() < eps && (b.max[2] - (-0.32)).abs() < eps, "bad z bounds: {b:?}");
        assert!(sc.is_site_instance(0));
        let m = sc.instances();
        let (tx, ty, tz) = (m[12] as f64, m[13] as f64, m[14] as f64);
        assert!(
            (tx - 5.5).abs() < eps && (ty - 5.0).abs() < eps && (tz - (-0.335)).abs() < eps,
            "unexpected terrain instance translation: ({tx}, {ty}, {tz})"
        );
    }

    #[test]
    fn translate_entity_z_updates_transform_aabb_and_only_instances_dirty() {
        let mut sc = RenderScene::new();
        let b0 = make_box(2.0, 1.0, 3.0, 0.0, 0.0, 0.0, 0.0);
        let b1 = make_box(2.0, 1.0, 3.0, 10.0, 0.0, 0.0, 0.0);
        let id0 = EntityId::derive("e0");
        let id1 = EntityId::derive("e1");
        let missing = EntityId::derive("missing");
        sc.set_entity(id0, &b0);
        sc.set_entity(id1, &b1);
        sc.flush();

        let fam_before = sc.family_count();
        let z0_before = sc.instances()[14];
        let z1_before = sc.instances()[16 + 14];
        let b0_before = sc.instance_bounds()[0];

        assert!(!sc.translate_entity_z(missing, 2.5));
        assert!(!sc.translate_entity_z(id0, f64::NAN));
        assert!(sc.translate_entity_z(id0, 2.5));
        assert_eq!(sc.family_count(), fam_before);
        assert!((sc.instances()[14] - (z0_before + 2.5)).abs() < 1e-5);
        assert_eq!(sc.instances()[16 + 14], z1_before);
        assert!((sc.instance_bounds()[0].min[2] - (b0_before.min[2] + 2.5)).abs() < 1e-9);
        assert!((sc.instance_bounds()[0].max[2] - (b0_before.max[2] + 2.5)).abs() < 1e-9);

        let dirty = sc.flush();
        assert_eq!(dirty.len(), 1);
        assert_eq!(dirty[0].kind, BufferKind::Instances);
        assert_eq!((dirty[0].start, dirty[0].end), (14, 15));
        assert_eq!(sc.family_count(), fam_before);

        // Shifted box is found by a frustum covering only z in [2.0, 6.0].
        let hi_frustum = Frustum::new([
            [1.0, 0.0, 0.0, 100.0],
            [-1.0, 0.0, 0.0, 100.0],
            [0.0, 1.0, 0.0, 100.0],
            [0.0, -1.0, 0.0, 100.0],
            [0.0, 0.0, 1.0, -3.5],
            [0.0, 0.0, -1.0, 100.0],
        ]);
        assert_eq!(sc.cull(&hi_frustum), vec![0]);

        // Pending full geometry edit rejects fast Z translation so caller falls back to set_mesh.
        sc.set_entity(id0, &make_box(2.0, 1.0, 4.0, 0.0, 0.0, 2.5, 0.0));
        assert!(!sc.translate_entity_z(id0, 1.0));
    }
}
