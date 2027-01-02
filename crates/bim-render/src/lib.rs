//! `bim-render`: CPU render core for OpenBIM.
//!
//! * Tessellates [`bim_geom::Solid`] values into flat-shaded triangle soups with outward normals
//!   and per-triangle entity indices.
//! * Deduplicates solids congruent under a proper rigid motion (`R` orthogonal, `det(R) = +1`,
//!   within relative tolerance `1e-6`) into shared family meshes with column-major rigid instance
//!   transforms; mirror reflections do not share a family mesh.
//! * Tracks minimal [`DirtyRange`] slices on every [`RenderScene::flush`], keeping entity indices
//!   stable and reusing each entity's own buffer slots on updates.
//! * Accelerates [`RenderScene::cull`] against a 6-plane [`Frustum`] with a flat SAH BVH built
//!   over [`bim_spatial::Aabb`] instance bounds and maintained with `O(log N)` refits.

mod bvh;
mod congruence;
pub mod gpu;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use bim_doc::EntityId;
use bim_geom::{Point3, Solid, Vec3};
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

/// Metadata associated with an entity in [`RenderScene`] for visibility filtering.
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

/// Identifies which render buffer slice a [`DirtyRange`] indexes into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferKind {
    Positions,
    Normals,
    Indices,
    TriangleEntity,
    TriangleMaterial,
    Instances,
    InstanceMesh,
    InstanceEntity,
}

const ALL_KINDS: [BufferKind; 8] = [
    BufferKind::Positions,
    BufferKind::Normals,
    BufferKind::Indices,
    BufferKind::TriangleEntity,
    BufferKind::TriangleMaterial,
    BufferKind::Instances,
    BufferKind::InstanceMesh,
    BufferKind::InstanceEntity,
];

#[inline]
fn kind_slot(kind: BufferKind) -> usize {
    match kind {
        BufferKind::Positions => 0,
        BufferKind::Normals => 1,
        BufferKind::Indices => 2,
        BufferKind::TriangleEntity => 3,
        BufferKind::TriangleMaterial => 4,
        BufferKind::Instances => 5,
        BufferKind::InstanceMesh => 6,
        BufferKind::InstanceEntity => 7,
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
    visible: bool,
    geom_state: Option<(u32, Mat3, Vec3)>,
    /// Owned contiguous vertex index runs (`(start_vert, end_vert)`).
    vert_runs: Vec<(usize, usize)>,
    /// Owned contiguous triangle index runs (`(start_tri, end_tri)`).
    tri_runs: Vec<(usize, usize)>,
    /// Number of triangles currently populated (active + zeroed excess kept on shrink).
    allocated_tris_written: usize,
}

impl EntitySlot {
    fn new(id: EntityId, instance: usize) -> Self {
        Self {
            id,
            instance,
            meta: EntityMeta::default(),
            visible: true,
            geom_state: None,
            vert_runs: Vec::new(),
            tri_runs: Vec::new(),
            allocated_tris_written: 0,
        }
    }

    fn append_vert_run(&mut self, start: usize, end: usize) {
        if let Some(last) = self.vert_runs.last_mut() {
            if last.1 == start {
                last.1 = end;
                return;
            }
        }
        self.vert_runs.push((start, end));
    }

    fn append_tri_run(&mut self, start: usize, end: usize) {
        if let Some(last) = self.tri_runs.last_mut() {
            if last.1 == start {
                last.1 = end;
                return;
            }
        }
        self.tri_runs.push((start, end));
    }
}

#[derive(Default)]
struct DirtyCollector {
    runs: [Vec<(usize, usize)>; 8],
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

/// CPU scene holding tessellated world buffers, per-triangle material indices, PBR material
/// uniform table, visibility masking, proper-rigid family instancing buffers, and a BVH over
/// per-instance world AABBs.
#[derive(Debug, Clone)]
pub struct RenderScene {
    id_to_index: HashMap<EntityId, u32>,
    entities: Vec<EntitySlot>,
    pending: BTreeMap<u32, PendingGeom>,
    pending_vis: BTreeSet<u32>,
    visibility: VisibilityFilter,
    materials: Vec<MaterialUniform>,
    cut_colors: Vec<[f32; 4]>,
    wall_layer_caps: BTreeMap<EntityId, Vec<WallLayerCap>>,
    layer_caps_gen: u64,
    point_lights: Vec<[f32; 4]>,
    families: FamilyRegistry,

    positions: Vec<f32>,
    normals: Vec<f32>,
    indices: Vec<u32>,
    triangle_entity: Vec<u32>,
    triangle_material: Vec<u32>,

    instances: Vec<f32>,
    instance_mesh: Vec<u32>,
    instance_entity: Vec<u32>,
    instance_bounds: Vec<Aabb>,

    bvh: InstanceBvh,
}

impl Default for RenderScene {
    fn default() -> Self {
        Self {
            id_to_index: HashMap::new(),
            entities: Vec::new(),
            pending: BTreeMap::new(),
            pending_vis: BTreeSet::new(),
            visibility: VisibilityFilter::default(),
            materials: vec![MaterialUniform::default()],
            cut_colors: vec![[0.0, 0.0, 0.0, 1.0]],
            wall_layer_caps: BTreeMap::new(),
            layer_caps_gen: 0,
            point_lights: Vec::new(),
            families: FamilyRegistry::default(),
            positions: Vec::new(),
            normals: Vec::new(),
            indices: Vec::new(),
            triangle_entity: Vec::new(),
            triangle_material: Vec::new(),
            instances: Vec::new(),
            instance_mesh: Vec::new(),
            instance_entity: Vec::new(),
            instance_bounds: Vec::new(),
            bvh: InstanceBvh::default(),
        }
    }
}

impl RenderScene {
    /// Creates an empty render scene initialized with the default material at index `0`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pre-allocates buffer capacity for bulk scene ingestion.
    pub fn reserve(&mut self, entities: usize, verts: usize, tris: usize) {
        self.id_to_index.reserve(entities);
        self.entities.reserve(entities);
        self.positions.reserve(verts * 3);
        self.normals.reserve(verts * 3);
        self.indices.reserve(tris * 3);
        self.triangle_entity.reserve(tris);
        self.triangle_material.reserve(tris);
        self.instances.reserve(entities * 16);
        self.instance_mesh.reserve(entities);
        self.instance_entity.reserve(entities);
        self.instance_bounds.reserve(entities);
    }

    /// Replaces the scene's PBR material uniform table (keeping `[MaterialUniform::default()]` if
    /// `materials` is empty so material index `0` is always valid) and resets `cut_colors` to the
    /// unset default `[0.0, 0.0, 0.0, 1.0]`. Call [`RenderScene::set_cut_colors`] afterwards to
    /// supply explicit `Material.cut_color` overrides.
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

    /// Replaces the scene's warm interior fill point lights (`[x, y, z, intensity]`), used in
    /// `RenderQuality::Presentation` (sorted by distance to camera target and capped on the GPU).
    pub fn set_point_lights(&mut self, lights: &[[f32; 4]]) {
        self.point_lights.clear();
        self.point_lights.extend_from_slice(lights);
    }

    /// Returns the scene's interior fill point lights (`[x, y, z, intensity]`).
    pub fn point_lights(&self) -> &[[f32; 4]] {
        &self.point_lights
    }

    /// Updates the active visibility filter, staging minimal buffer updates for any entity whose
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
                i
            }
        }
    }

    /// Updates visibility metadata (`discipline`, `kind`, `level`) for `id`.
    pub fn set_entity_meta(&mut self, id: EntityId, meta: EntityMeta) {
        let idx = self.ensure_slot(id);
        let slot = &mut self.entities[idx as usize];
        if slot.meta != meta {
            slot.meta = meta;
            let want = self.visibility.is_visible(&slot.meta);
            if want != slot.visible {
                self.pending_vis.insert(idx);
            }
        }
    }

    /// Inserts a new entity (appending the next stable entity index) or stages a replacement for
    /// an existing entity with default material `0`. Call [`RenderScene::flush`] to apply staged
    /// updates to the buffers.
    pub fn set_entity(&mut self, id: EntityId, solid: &Solid) {
        self.set_entity_with_material(id, solid, 0, EntityMeta::default());
    }

    /// Inserts or replaces an entity from a [`Solid`] with uniform `material_id` and visibility `meta`.
    pub fn set_entity_with_material(
        &mut self,
        id: EntityId,
        solid: &Solid,
        material_id: u32,
        meta: EntityMeta,
    ) {
        let idx = self.ensure_slot(id);
        self.entities[idx as usize].meta = meta;
        let is_trans = self
            .materials
            .get(material_id as usize)
            .is_some_and(|m| m.is_transmissive());
        let prepared = PreparedSolid::from_solid_with_material(solid, material_id, is_trans);
        self.pending.insert(idx, PendingGeom::Prepared(prepared));
    }

    /// Fast path inserting or replacing an entity directly from an indexed triangle mesh without
    /// constructing an intermediate half-edge [`Solid`].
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

    /// Fast path inserting or replacing a multi-material entity directly from an indexed triangle
    /// mesh, per-triangle `material_ids`, and visibility `meta`.
    pub fn set_mesh_with_materials(
        &mut self,
        id: EntityId,
        positions: &[Point3],
        triangles: &[[u32; 3]],
        material_ids: &[u32],
        meta: EntityMeta,
    ) {
        let idx = self.ensure_slot(id);
        self.entities[idx as usize].meta = meta;
        self.pending.insert(
            idx,
            PendingGeom::Mesh {
                positions: positions.to_vec(),
                triangles: triangles.to_vec(),
                material_ids: material_ids.to_vec(),
            },
        );
    }

    /// Applies all staged entity and visibility changes, updates the BVH, and returns minimal
    /// dirty ranges covering every modified element (and no elements belonging to unchanged entities).
    pub fn flush(&mut self) -> Vec<DirtyRange> {
        if self.pending.is_empty() && self.pending_vis.is_empty() {
            return Vec::new();
        }
        let mut pending = std::mem::take(&mut self.pending);
        let pending_vis = std::mem::take(&mut self.pending_vis);

        let mut work_ids: Vec<u32> = pending.keys().copied().collect();
        if !pending_vis.is_empty() {
            for idx in pending_vis {
                if !pending.contains_key(&idx) {
                    work_ids.push(idx);
                }
            }
            work_ids.sort_unstable();
        }

        let mut dirty = DirtyCollector::default();
        let mut changed_instances = Vec::with_capacity(work_ids.len());
        let mut vert_map: Vec<u32> = Vec::new();
        let mut tri_slots: Vec<usize> = Vec::new();

        for ent_idx in work_ids {
            let geom_opt = pending.remove(&ent_idx);
            let inst_existing = self.entities[ent_idx as usize].instance;

            let resolved = if let Some(geom) = geom_opt {
                let state: (u32, Mat3, Vec3) = match geom {
                    PendingGeom::Prepared(prepared) => self.families.find_or_insert(prepared),
                    PendingGeom::Mesh {
                        positions,
                        triangles,
                        material_ids,
                    } => {
                        let fast = if inst_existing < self.instance_mesh.len() {
                            let old_fam = self.instance_mesh[inst_existing];
                            let (rot_opt, _) = self.entities[ent_idx as usize]
                                .geom_state
                                .filter(|&(f, _, _)| f == old_fam)
                                .map(|(_, r, t)| (Some(r), t))
                                .unwrap_or_else(|| {
                                    let mb = inst_existing * 16;
                                    let m = &self.instances[mb..mb + 16];
                                    (
                                        Some([
                                            [m[0] as f64, m[4] as f64, m[8] as f64],
                                            [m[1] as f64, m[5] as f64, m[9] as f64],
                                            [m[2] as f64, m[6] as f64, m[10] as f64],
                                        ]),
                                        Vec3::ZERO,
                                    )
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
            let mesh = self.families.get_mesh(fam_id);
            let (nv, nt) = if want_vis {
                (mesh.positions_f64.len(), mesh.indices.len() / 3)
            } else {
                (0, 0)
            };

            let slot = &mut self.entities[ent_idx as usize];
            slot.visible = want_vis;
            let inst = slot.instance;

            // Gather existing owned vertex slots up to `nv`.
            vert_map.clear();
            for &(s, e) in &slot.vert_runs {
                if vert_map.len() >= nv {
                    break;
                }
                let take = (e - s).min(nv - vert_map.len());
                vert_map.extend((s..s + take).map(|v| v as u32));
            }
            let reused_verts = vert_map.len();
            let old_vcount = self.positions.len() / 3;
            if nv > reused_verts {
                let extra = nv - reused_verts;
                let new_vcount = old_vcount + extra;
                slot.append_vert_run(old_vcount, new_vcount);
                vert_map.extend((old_vcount..new_vcount).map(|v| v as u32));
                self.positions.resize(new_vcount * 3, 0.0);
                self.normals.resize(new_vcount * 3, 0.0);
                dirty.push(BufferKind::Positions, old_vcount * 3, new_vcount * 3);
                dirty.push(BufferKind::Normals, old_vcount * 3, new_vcount * 3);
            }

            // Write world positions and outward normals, diffing reused slots bit-for-bit.
            let mut bounds = Aabb::EMPTY;
            for lv in 0..nv {
                let wp = mul_mat3_vec(rot, mesh.positions_f64[lv]) + trans;
                let wn = mul_mat3_vec(rot, mesh.normals_f64[lv]);
                let p_f32 = [wp.x as f32, wp.y as f32, wp.z as f32];
                let n_f32 = [wn.x as f32, wn.y as f32, wn.z as f32];
                bounds.add_point([p_f32[0] as f64, p_f32[1] as f64, p_f32[2] as f64]);

                let v = vert_map[lv] as usize;
                let base = v * 3;
                if lv < reused_verts {
                    for c in 0..3 {
                        if self.positions[base + c].to_bits() != p_f32[c].to_bits() {
                            self.positions[base + c] = p_f32[c];
                            dirty.push(BufferKind::Positions, base + c, base + c + 1);
                        }
                        if self.normals[base + c].to_bits() != n_f32[c].to_bits() {
                            self.normals[base + c] = n_f32[c];
                            dirty.push(BufferKind::Normals, base + c, base + c + 1);
                        }
                    }
                } else {
                    self.positions[base] = p_f32[0];
                    self.positions[base + 1] = p_f32[1];
                    self.positions[base + 2] = p_f32[2];
                    self.normals[base] = n_f32[0];
                    self.normals[base + 1] = n_f32[1];
                    self.normals[base + 2] = n_f32[2];
                }
            }

            // Gather existing owned triangle slots for active + any previously written excess slots.
            let need_tris = nt.max(slot.allocated_tris_written);
            tri_slots.clear();
            for &(s, e) in &slot.tri_runs {
                if tri_slots.len() >= need_tris {
                    break;
                }
                let take = (e - s).min(need_tris - tri_slots.len());
                tri_slots.extend(s..s + take);
            }
            let reused_tris = tri_slots.len();
            let old_tcount = self.triangle_entity.len();
            if nt > reused_tris {
                let extra = nt - reused_tris;
                let new_tcount = old_tcount + extra;
                slot.append_tri_run(old_tcount, new_tcount);
                tri_slots.extend(old_tcount..new_tcount);
                self.indices.resize(new_tcount * 3, 0);
                self.triangle_entity.resize(new_tcount, ent_idx);
                self.triangle_material.resize(new_tcount, 0);
                dirty.push(BufferKind::Indices, old_tcount * 3, new_tcount * 3);
                dirty.push(BufferKind::TriangleEntity, old_tcount, new_tcount);
                dirty.push(BufferKind::TriangleMaterial, old_tcount, new_tcount);
            }

            // Write active triangles and per-triangle materials.
            for lt in 0..nt {
                let t = tri_slots[lt];
                let base = t * 3;
                let idx = [
                    vert_map[mesh.indices[lt * 3] as usize],
                    vert_map[mesh.indices[lt * 3 + 1] as usize],
                    vert_map[mesh.indices[lt * 3 + 2] as usize],
                ];
                let mat_id = mesh.triangle_materials[lt];
                if lt < reused_tris {
                    for c in 0..3 {
                        if self.indices[base + c] != idx[c] {
                            self.indices[base + c] = idx[c];
                            dirty.push(BufferKind::Indices, base + c, base + c + 1);
                        }
                    }
                    if self.triangle_entity[t] != ent_idx {
                        self.triangle_entity[t] = ent_idx;
                        dirty.push(BufferKind::TriangleEntity, t, t + 1);
                    }
                    if self.triangle_material[t] != mat_id {
                        self.triangle_material[t] = mat_id;
                        dirty.push(BufferKind::TriangleMaterial, t, t + 1);
                    }
                } else {
                    self.indices[base] = idx[0];
                    self.indices[base + 1] = idx[1];
                    self.indices[base + 2] = idx[2];
                    self.triangle_material[t] = mat_id;
                }
            }

            // On shrink or hide, collapse leftover owned triangles to a degenerate triangle on one
            // of the entity's own vertices so buffer lengths never shrink and no other entity shifts.
            if nt < slot.allocated_tris_written {
                let deg = if nv > 0 {
                    vert_map[0]
                } else {
                    slot.vert_runs.first().map_or(0, |&(s, _)| s as u32)
                };
                for &t in &tri_slots[nt..slot.allocated_tris_written] {
                    let base = t * 3;
                    for c in 0..3 {
                        if self.indices[base + c] != deg {
                            self.indices[base + c] = deg;
                            dirty.push(BufferKind::Indices, base + c, base + c + 1);
                        }
                    }
                    if self.triangle_entity[t] != ent_idx {
                        self.triangle_entity[t] = ent_idx;
                        dirty.push(BufferKind::TriangleEntity, t, t + 1);
                    }
                }
            }
            if nt > slot.allocated_tris_written {
                slot.allocated_tris_written = nt;
            }

            // Update instance buffers (`[0.0; 16]` + `Aabb::EMPTY` when hidden).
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

    /// World-space vertex positions (`xyz` triples).
    pub fn positions(&self) -> &[f32] {
        &self.positions
    }

    /// World-space outward unit vertex normals (`xyz` triples, aligned with `positions`).
    pub fn normals(&self) -> &[f32] {
        &self.normals
    }

    /// Triangle vertex indices into `positions()` / `normals()`.
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    /// Entity index owning each triangle (`len() == indices().len() / 3`).
    pub fn triangle_entity(&self) -> &[u32] {
        &self.triangle_entity
    }

    /// Material index (`0..material_uniforms().len()`) for each triangle (`len() == indices().len() / 3`).
    pub fn triangle_material(&self) -> &[u32] {
        &self.triangle_material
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

    /// Whether instance `inst` is currently visible and non-empty.
    pub fn is_instance_visible(&self, inst: usize) -> bool {
        self.instance_bounds
            .get(inst)
            .is_some_and(|b| !b.is_empty())
    }

    /// Whether instance `inst` belongs to a `Site` terrain entity.
    pub fn is_site_instance(&self, inst: usize) -> bool {
        self.instance_entity
            .get(inst)
            .and_then(|&ei| self.entities.get(ei as usize))
            .is_some_and(|slot| slot.meta.kind == "Site")
    }

    /// Canonical local-space vertex positions (`xyz` triples) for family `mesh`.
    pub fn mesh_positions(&self, mesh: u32) -> &[f32] {
        &self.families.get_mesh(mesh).positions_f32
    }

    /// Triangle indices into `mesh_positions(mesh)` for family `mesh`.
    pub fn mesh_indices(&self, mesh: u32) -> &[u32] {
        &self.families.get_mesh(mesh).indices
    }

    /// Per-triangle material indices into `material_uniforms()` for family `mesh`.
    pub fn mesh_triangle_materials(&self, mesh: u32) -> &[u32] {
        &self.families.get_mesh(mesh).triangle_materials
    }

    /// Contiguous index sub-range `0..opaque_end` in `mesh_indices(mesh)` belonging to opaque materials.
    pub fn mesh_opaque_index_range(&self, mesh: u32) -> Range<u32> {
        0..(self.families.get_mesh(mesh).opaque_tris * 3)
    }

    /// Optional contiguous index sub-range `start..end` in `mesh_indices(mesh)` belonging to
    /// transmissive/alpha materials (`transmission > 0` or `alpha < 1`).
    pub fn mesh_transparent_index_range(&self, mesh: u32) -> Option<Range<u32>> {
        let m = self.families.get_mesh(mesh);
        let start = m.opaque_tris * 3;
        let end = m.indices.len() as u32;
        if start < end {
            Some(start..end)
        } else {
            None
        }
    }

    /// Number of unique proper-rigid family meshes currently stored.
    pub fn family_count(&self) -> usize {
        self.instance_mesh.iter().copied().max().map_or(0, |m| (m as usize) + 1)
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
    use std::collections::BTreeSet;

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
    fn reflection_of_chiral_solid_does_not_share_family() {
        // Asymmetric tetrahedron is chiral in 3D.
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
        assert!(a.volume() > 0.0);
        let b = reflect_x_outward(&a);
        assert!(b.volume() > 0.0);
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
        // Inside 1e-6 relative tolerance (box scale ~ 1.54, half delta = 2.5e-7).
        let near = make_box(0.4, 0.6, 3.0 + 5e-7, 2.0, 0.0, 0.0, 0.0);
        // Outside 1e-6 relative tolerance (half delta = 2.5e-5).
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
    fn normals_are_unit_and_outward() {
        let s = make_box(2.0, 3.0, 4.0, 5.0, -1.0, 2.0, 0.4);
        let mut sc = RenderScene::new();
        sc.set_entity(EntityId::derive("b"), &s);
        sc.flush();

        let p = sc.positions();
        let n = sc.normals();
        let idx = sc.indices();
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
    }

    #[test]
    fn replace_entity_growing_and_shrinking_keeps_dirty_ranges_minimal() {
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

        let snapshot = |sc: &RenderScene| {
            (
                sc.positions().iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                sc.normals().iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                sc.indices().to_vec(),
                sc.triangle_entity().to_vec(),
                sc.triangle_material().to_vec(),
                sc.instances().iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                sc.instance_mesh().to_vec(),
                sc.instance_entity().to_vec(),
            )
        };
        let check_only = |before: &(Vec<u32>, Vec<u32>, Vec<u32>, Vec<u32>, Vec<u32>, Vec<u32>, Vec<u32>, Vec<u32>), sc: &RenderScene, ranges: &[DirtyRange], ent: u32| {
            let after = snapshot(sc);
            let tris: Vec<usize> = sc.triangle_entity().iter().enumerate().filter(|(_, &e)| e == ent).map(|(t, _)| t).collect();
            let allowed = |k: BufferKind| -> BTreeSet<usize> {
                match k {
                    BufferKind::Positions | BufferKind::Normals => tris
                        .iter()
                        .flat_map(|&t| [3 * t, 3 * t + 1, 3 * t + 2])
                        .flat_map(|idx| {
                            let v = sc.indices()[idx] as usize;
                            [3 * v, 3 * v + 1, 3 * v + 2]
                        })
                        .collect(),
                    BufferKind::Indices => tris.iter().flat_map(|&t| [3 * t, 3 * t + 1, 3 * t + 2]).collect(),
                    BufferKind::TriangleEntity | BufferKind::TriangleMaterial => tris.iter().copied().collect(),
                    BufferKind::Instances => (16 * ent as usize..16 * ent as usize + 16).collect(),
                    BufferKind::InstanceMesh | BufferKind::InstanceEntity => [ent as usize].into_iter().collect(),
                }
            };
            let pairs = [
                (BufferKind::Positions, &before.0, &after.0),
                (BufferKind::Normals, &before.1, &after.1),
                (BufferKind::Indices, &before.2, &after.2),
                (BufferKind::TriangleEntity, &before.3, &after.3),
                (BufferKind::TriangleMaterial, &before.4, &after.4),
                (BufferKind::Instances, &before.5, &after.5),
                (BufferKind::InstanceMesh, &before.6, &after.6),
                (BufferKind::InstanceEntity, &before.7, &after.7),
            ];
            for (kind, old, new) in pairs {
                let mine: Vec<&DirtyRange> = ranges.iter().filter(|r| r.kind == kind).collect();
                let ok = allowed(kind);
                for r in &mine {
                    assert!(r.start < r.end && r.end <= new.len());
                    for i in r.start..r.end {
                        assert!(ok.contains(&i), "{kind:?} dirty index {i} outside entity {ent}");
                    }
                }
                for i in 0..old.len().max(new.len()) {
                    if old.get(i) != new.get(i) {
                        assert!(i < new.len(), "{kind:?} shrank");
                        assert!(mine.iter().any(|r| r.start <= i && i < r.end), "{kind:?} index {i} changed without dirty range");
                    }
                }
            }
        };

        // Grow e0 from box (12 tris) to L-shape (20 tris).
        let before = snapshot(&sc);
        sc.set_entity(EntityId::derive("e0"), &ell);
        let ranges = sc.flush();
        check_only(&before, &sc, &ranges, 0);

        // Shrink e0 back to a box (12 tris).
        let before = snapshot(&sc);
        sc.set_entity(EntityId::derive("e0"), &rect_box);
        let ranges = sc.flush();
        check_only(&before, &sc, &ranges, 0);
        // Volume of e0's triangles must still equal 2.0 (degenerate excess contributes 0).
        let vol: f64 = sc
            .triangle_entity()
            .iter()
            .enumerate()
            .filter(|(_, &e)| e == 0)
            .map(|(t, _)| {
                let p = |c: usize| {
                    let v = sc.indices()[3 * t + c] as usize;
                    Vec3::new(sc.positions()[3 * v] as f64, sc.positions()[3 * v + 1] as f64, sc.positions()[3 * v + 2] as f64)
                };
                p(0).dot(p(1).cross(p(2))) / 6.0
            })
            .sum();
        assert!((vol - 2.0).abs() < 1e-5, "got vol {vol}");

        // No-op re-set produces empty dirty ranges.
        sc.set_entity(EntityId::derive("e0"), &rect_box);
        assert!(sc.flush().is_empty());

        // Bvh refit still finds e0 after moving far away.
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
        assert!(sc.positions().is_empty());
        assert!(sc.cull(&frustum).is_empty());

        // Transition empty -> solid -> empty -> solid alongside another entity.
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
        // Degenerate triangles owned by entity 0 must not reference entity 1's vertices.
        let e0_verts: BTreeSet<u32> = sc
            .triangle_entity()
            .iter()
            .enumerate()
            .filter(|(_, &e)| e == 0)
            .flat_map(|(t, _)| [sc.indices()[3 * t], sc.indices()[3 * t + 1], sc.indices()[3 * t + 2]])
            .collect();
        let e1_verts: BTreeSet<u32> = sc
            .triangle_entity()
            .iter()
            .enumerate()
            .filter(|(_, &e)| e == 1)
            .flat_map(|(t, _)| [sc.indices()[3 * t], sc.indices()[3 * t + 1], sc.indices()[3 * t + 2]])
            .collect();
        assert!(e0_verts.is_disjoint(&e1_verts));

        sc.set_entity(EntityId::derive("empty"), &b1);
        sc.flush();
        assert_eq!(sc.cull(&frustum), vec![0, 1]);
    }

    #[test]
    fn symmetric_cubes_and_chiral_stepped_solids() {
        let c0 = make_box(1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0);
        let c1 = rotate_solid_3d(&c0, Vec3::new(1.0, 1.0, 1.0), 0.9, Vec3::new(5.0, -3.0, 2.0));
        let c2 = rotate_solid_3d(&c0, Vec3::new(0.0, 1.0, 0.0), std::f64::consts::FRAC_PI_4, Vec3::new(-4.0, 6.0, 0.0));
        let mut sc = RenderScene::new();
        sc.set_entity(EntityId::derive("c0"), &c0);
        sc.set_entity(EntityId::derive("c1"), &c1);
        sc.set_entity(EntityId::derive("c2"), &c2);
        sc.flush();
        assert_eq!(sc.instance_mesh()[0], sc.instance_mesh()[1]);
        assert_eq!(sc.instance_mesh()[0], sc.instance_mesh()[2]);
        for i in 0..3 {
            assert_proper_rigid(&sc.instances()[16 * i..16 * i + 16]);
        }
    }

    #[test]
    fn perturbed_solid_within_tolerance_uses_horn_refinement() {
        let base = make_box(1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0);
        // Rotate by 37 deg and nudge one vertex by 3e-7 (well within 1e-6).
        let mut moved = rotate_solid_3d(&base, Vec3::new(0.2, 0.5, 0.8), 0.65, Vec3::new(3.0, 4.0, 5.0));
        moved.vertices[0].point.x += 3e-7;
        moved.vertices[1].point.y -= 2e-7;

        let mut sc = RenderScene::new();
        sc.set_entity(EntityId::derive("a"), &base);
        sc.set_entity(EntityId::derive("b"), &moved);
        sc.flush();
        assert_eq!(sc.instance_mesh()[0], sc.instance_mesh()[1]);
        assert_proper_rigid(&sc.instances()[0..16]);
        assert_proper_rigid(&sc.instances()[16..32]);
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
        assert_eq!(sc.materials()[12 + 8], 1.0);
        assert_eq!(sc.materials()[12 + 9], 0.85);
        assert_eq!(sc.materials()[12 + 10], 0.0);
        assert_eq!(sc.materials()[12 + 11], 0.0);
        sc.set_point_lights(&[[1.0, 2.0, 2.5, 1.0]]);
        assert_eq!(sc.point_lights(), &[[1.0, 2.0, 2.5, 1.0]]);

        let b0 = make_box(1.0, 0.2, 1.5, 0.0, 0.0, 0.0, 0.0);
        let b1 = make_box(1.0, 0.2, 1.5, 4.0, 0.0, 0.0, std::f64::consts::FRAC_PI_2);
        let b2 = make_box(1.0, 0.2, 1.5, 8.0, 0.0, 0.0, 0.0);
        let (p0, t0) = solid_to_indexed(&b0);
        let (p1, t1) = solid_to_indexed(&b1);
        let (p2, t2) = solid_to_indexed(&b2);

        // First half glass (2, transmissive), second half steel frame (3, opaque).
        let mut win_mats: Vec<u32> = vec![2; t0.len()];
        for m in &mut win_mats[t0.len() / 2..] {
            *m = 3;
        }
        let brick_mats: Vec<u32> = vec![1; t2.len()];

        sc.set_mesh_with_materials(EntityId::derive("win0"), &p0, &t0, &win_mats, EntityMeta::default());
        sc.set_mesh_with_materials(EntityId::derive("win1"), &p1, &t1, &win_mats, EntityMeta::default());
        sc.set_mesh_with_materials(EntityId::derive("brick"), &p2, &t2, &brick_mats, EntityMeta::default());
        let ranges = sc.flush();
        assert!(ranges.iter().any(|r| r.kind == BufferKind::TriangleMaterial));

        // 1 opaque GPU instance per element; win0 & rotated win1 share one family, brick has its own.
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
    fn visibility_filtering_emits_minimal_dirty_ranges_and_restores_cleanly() {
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

        // Hide level L2 -> only entity 1 (W2) should be dirtied.
        sc.set_visibility(VisibilityFilter {
            hide_levels: ["L2".to_string()].into_iter().collect(),
            ..Default::default()
        });
        let dirty = sc.flush();
        assert!(!dirty.is_empty());
        for r in &dirty {
            match r.kind {
                BufferKind::Instances => assert!(r.start >= 16 && r.end <= 32, "touched non-W2 instance: {r:?}"),
                BufferKind::Indices => {
                    for idx in r.start..r.end {
                        assert_eq!(sc.triangle_entity()[idx / 3], 1, "touched non-W2 triangle");
                    }
                }
                _ => panic!("unexpected dirty buffer kind on visibility toggle: {r:?}"),
            }
        }
        assert_eq!(sc.cull(&all_frustum), vec![0, 2]);

        // Filter to struct discipline -> only C1 remains visible.
        sc.set_visibility(VisibilityFilter {
            disciplines: Some(["struct".to_string()].into_iter().collect()),
            ..Default::default()
        });
        sc.flush();
        assert_eq!(sc.cull(&all_frustum), vec![2]);

        // Restore all -> W1, W2, C1 visible again.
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
        let m = sc.instances();
        let (tx, ty, tz) = (m[12] as f64, m[13] as f64, m[14] as f64);
        assert!(
            (tx - 5.5).abs() < eps && (ty - 5.0).abs() < eps && (tz - (-0.335)).abs() < eps,
            "unexpected terrain instance translation: ({tx}, {ty}, {tz})"
        );
    }
}
