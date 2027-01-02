//! `bim-model`: the building geometry compiler. [`Model::compile`] turns a [`Document`] into one
//! closed, outward-oriented triangle [`Mesh`] per building element, following the "Derived
//! geometry rules" of spec/schema.md, plus the quantities `bim solve --trade arch` reports.
//! [`Session`] does the same incrementally: it keeps a document, compiles it through the
//! `bim-incr` queries of [`query`] (one memoized solid query per entity, one drawing query per
//! registered view, see [`drawing`]) and after each batch of ops recomputes only what the edit
//! reaches, reporting exactly what re-executed ([`RecomputeStats`]). `Model::compile` is a
//! from-scratch session, so both paths are one implementation.
//!
//! | Kind | Solid |
//! |---|---|
//! | `Wall` | centreline offset ±t/2 (t = Σ `layer_thickness`), from `level.elevation + base_offset` up by `height`; ends square, mitred at L-joins (plane through the intersections of the outer faces and of the inner faces), stopped at the through wall's facing face at T-joins; minus its Openings. Layers left first. |
//! | `Opening` | box over `[offset, offset + width]` along the host centreline from (x1,y1), through the full thickness, from the wall base + `sill` up by `height` (a cutter, not a `Model` element; it has its own solid query, so `Session::solid` returns the box and `Session::apply` reports it) |
//! | `Slab` | `boundary` minus SlabOpenings, from the level elevation down by `thickness` |
//! | `Column` | `section_b` (x) × `section_h` (y) centred on (x,y), base to top elevation |
//! | `Beam` | `section_b` wide centred on the axis × `section_h` deep, top at elevation − `z_offset` |
//! | `CurtainWall` | the union of its mullions and panels: grid lines every `u_spacing` along the centreline and `v_spacing` up it, the last bay taking the remainder; a `mullion_width` × `mullion_depth` mullion on every grid line (vertical ones level to level + `height`, horizontal ones the full length), a `panel_thickness` panel between the mullion faces of each bay |
//! | `Stair` | the union of `riser_count` blocks, block `k` spanning `[(k−1)·tread, k·tread]` along the run from (x, y) in direction `angle`, `width` across (centred), from the base level up by `k` risers of (top − base) / `riser_count` |
//! | `Ramp` | the wedge over the `length` × `width` rectangle from (x, y) in direction `angle` (centred): underside at the base level, top rising linearly to the top level at the far end; none when the top is not above the base |
//! | `Segment` | the prism from its `from` Port's `x y z` to its `to` Port's ([`segment`]): `round` a 16-gon with every vertex at radius `diameter / 2`, `rect` `width` horizontal and perpendicular to the axis by `height` vertical |
//!
//! Direct-modelling `Shape`s and `ComponentInstance`s (spec/sketch.md) are compiled by [`shape`]:
//! one element each, the Shape's faces triangulated and placed by its `transform`; closed Shapes
//! give closed meshes with their exact volume, open surfaces single-sided open meshes.
//!
//! [`clash`] finds the hard and soft clashes between the compiled elements (`bim clash`).
//!
//! Joins are found in plan only: an L-join is two wall endpoints within 1e-6, a T-join a wall
//! endpoint within 1e-6 of the interior of another wall's centreline. Walls are visited in order of
//! their names (`_name`). An end on a through wall's interior is T-joined (the first such wall) and
//! stops at its facing face even when other walls end there too (a cross junction), and is also
//! mitred with each of those on the same side of the through wall, so they never overlap. Any other
//! end with L candidates is mitred with the last one. An end reports its T-join if any, else its
//! last L partner.
//!
//! **Construction.** Walls are never combined with each other by booleans. Each wall (and each of
//! its layers) is its plan strip clipped by the half-planes of its end cuts — a convex polygon —
//! extruded, minus the opening boxes; [`mesh::cut_prism`] builds that as a cell complex, so the
//! volume is exact and the mesh closed by construction. Slabs whose openings lie strictly inside
//! the boundary and apart from each other are extruded polygons with holes; other slabs fall back
//! to `bim_geom::boolean` of prisms. Curtain walls and stairs are unions of boxes meshed by
//! [`mesh::box_union`] on the grid of all their box faces (no booleans either, so the pieces never
//! overlap in the mesh), ramps a six-vertex wedge. Elements whose props are missing, non-finite,
//! of the wrong type or degenerate (zero length, non-positive size) or whose refs dangle get no
//! solid.
//!
//! **Curtain walls, stairs and ramps.** A curtain wall of length L (from (x1,y1) to (x2,y2)) has
//! grid lines along it at `0, u, 2u, …` and L and up it at `0, v, 2v, …` and `height` (a last bay
//! shorter than a billionth of the spacing is not created); `panels` = bays along × bays up and
//! `mullion_length` = (bays along + 1)·`height` + (bays up + 1)·L. Vertical mullions span the
//! level up by `height` and horizontal ones `0..L`, each centred on its grid line, so the bottom
//! and top horizontals stick out half a `mullion_width` below and above, and the end verticals
//! beyond the ends; a bay no wider than a mullion has no panel (it still counts in `panels`).
//! A stair's `riser` is (top − base) / `riser_count`, `tread` its prop; the stair's plan is
//! `riser_count`·`tread` long. Not built (no quantities, no solid): a stair with a `riser_count`
//! that is not a whole number in 1..=1000, a curtain wall with more than 65 536 panels, a stair
//! or ramp whose top level is not above its base. Dimensions are snapped together within 1e-7
//! (boxes of at most that in any direction vanish); a curtain wall whose pieces would then touch
//! only along an edge or at a vertex (mullions 0.1–0.2 µm wide) keeps its quantities but gets no
//! solid, so every mesh is a closed 2-manifold.

#![forbid(unsafe_code)]

mod arch;
pub mod assembly;
mod build;
mod catalog_geom;
pub mod clash;
mod diagnose;
pub mod drawing;
pub mod extension;
mod fenestration;
pub mod gltf;
pub mod host_graph;
pub mod links;
pub mod lint;
pub mod material;
pub mod mesh;
pub mod parametric;
pub mod phase;
pub mod poly2d;
pub mod query;
mod roof_stair;
pub mod segment;
mod session;
pub mod shape;
mod site;
mod struct_geom;

use std::collections::{BTreeMap, HashSet};
use bim_doc::{Document, Entity, EntityId, Value};

pub use build::{
    Built, LayerSolid, OpeningIn, Quantities, SlabBaseMeshData, SlabCutRegionsData, SlabPlan2DData,
    SlabRawFootprintData, WallBaseSolidData, WallIn, WallJoins, WallOuterLeafData,
    WallOuterLeafLayer, WallPlan2DData,
};
pub use host_graph::{
    AutoVoid, ChimneyFootprintData, FoundationFootprintData, HostInterfaceEdge, HostInterfaceGraph,
    InterfaceKind, MepRiserFootprintData, MepRiserLeg, PenetratorEntry, PenetratorIndexData,
    RampFootprintData, RoofPlaneRawFootprintData, SiteTerrainSurfaceData, StairVoidFootprintData,
};
#[doc(hidden)]
pub use poly2d::poly_bool_calls;
pub use material::{MaterialDef, MaterialTable, PartRange, PartRole};
pub use mesh::{box_union, cut_prism, cut_prism_clipped, cut_prism_clipped_trimmed, Aabb, LayerTrimSpec, Mesh, RoofClip, RoofPlaneClip, SlabTrimZone, Slot};
pub use parametric::{ConflictDiagnostic, ResolvedParamsData};
pub use phase::{EntityLifecycle, LifecycleData};
pub use roof_stair::RoofPlaneRaw2DData;
pub use session::{RecomputeStats, Session};
pub use site::SiteEarthworks;

/// Endpoint coincidence tolerance for wall joins (spec/schema.md).
pub const JOIN_TOL: f64 = 1e-6;

/// A structured geometry diagnostic emitted during compilation (spec/schema.md): covers both
/// non-fatal degradation (e.g. an `Opening` exceeding a roof-clipped wall top) and entities that
/// could not compile (missing refs, degenerate boundaries, invalid dimensions).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct GeometryDiagnostic {
    /// `_name` (else id) of the entity.
    pub entity: String,
    /// Stable diagnostic code (e.g. `"arch.opening.roof_pierce"`, `"geom.degenerate_boundary"`).
    pub code: String,
    /// Optional offending prop name.
    pub prop: Option<String>,
    /// Human-readable message.
    pub message: String,
}

/// Backward-compatible alias for [`GeometryDiagnostic`].
pub type ModelDiagnostic = GeometryDiagnostic;

/// One building element's solid.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// The entity id.
    pub id: EntityId,
    /// The id the entity was created with (its `_name`, else the id's string form).
    pub name: String,
    /// The entity kind (`Wall`, `Opening`, `Slab`, `Column`, `Beam`, `CurtainWall`, `Stair`, `Ramp`,
    /// `Roof`, `Furniture`, `Foundation`, `Site`, `Segment`, `Shape`, `ComponentInstance`, …).
    pub kind: String,
    /// Combined indexed boundary mesh in the model frame (metres, z up) carrying per-triangle
    /// `material_ids` (into [`Model::materials`]) and `parts`: closed and outward-oriented for every
    /// solid building element and every closed Shape; an open-surface Shape or Site terrain is open.
    pub mesh: Mesh,
}

/// How one end of a wall is joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// L-join with the given wall (endpoints coincide).
    L(EntityId),
    /// T-join: this end abuts the interior of the given wall.
    T(EntityId),
}

/// One wall layer's quantities.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerGeom {
    /// Referenced `Material.name` (empty when unset or dangling).
    pub material: String,
    /// Referenced `Material` entity id (`None` when unset or dangling).
    pub material_id: Option<EntityId>,
    /// `layer_thickness` entry.
    pub thickness: f64,
    /// Volume of the layer after end cuts and openings.
    pub volume: f64,
}

/// One wall's quantities.
#[derive(Debug, Clone, PartialEq)]
pub struct WallGeom {
    pub id: EntityId,
    pub name: String,
    /// Volume after end cuts and openings.
    pub volume: f64,
    /// Total thickness.
    pub thickness: f64,
    /// Area of the section by the vertical plane through the centreline (= volume / thickness).
    pub side_area: f64,
    /// Thermal transmittance `1 / (0.13 + Σ tᵢ/λᵢ + 0.04)` when every layer has `λᵢ > 0`.
    pub u_value: Option<f64>,
    /// Layers in WallType order (left side first, looking from (x1,y1) to (x2,y2)).
    pub layers: Vec<LayerGeom>,
    /// Joins at the (x1,y1) end and the (x2,y2) end.
    pub joins: [Option<Join>; 2],
}

/// One slab's quantities.
#[derive(Debug, Clone, PartialEq)]
pub struct SlabGeom {
    pub id: EntityId,
    pub name: String,
    /// Volume after SlabOpenings.
    pub volume: f64,
    /// Net plan area (boundary minus SlabOpenings).
    pub area: f64,
}

/// One stair's quantities.
#[derive(Debug, Clone, PartialEq)]
pub struct StairGeom {
    pub id: EntityId,
    pub name: String,
    /// Height of one riser: (top − base elevation) / `riser_count`.
    pub riser: f64,
    /// Depth of one tread (the `tread` prop).
    pub tread: f64,
    /// Number of risers (the `riser_count` prop).
    pub risers: u64,
    /// Volume of the stepped solid (0 when no solid could be built).
    pub volume: f64,
}

/// One curtain wall's quantities.
#[derive(Debug, Clone, PartialEq)]
pub struct CurtainWallGeom {
    pub id: EntityId,
    pub name: String,
    /// Bays along the wall × bays up it.
    pub panels: u64,
    /// Total mullion length: (bays along + 1) · height + (bays up + 1) · length of the wall.
    pub mullion_length: f64,
    /// Volume of the union of mullions and panels (0 when no solid could be built).
    pub volume: f64,
}

/// One roof's quantities.
#[derive(Debug, Clone, PartialEq)]
pub struct RoofGeom {
    pub id: EntityId,
    pub name: String,
    /// Sloped top area: `plan_area * sqrt(1 + slope^2)`.
    pub area: f64,
    /// Volume: `plan_area * thickness`.
    pub volume: f64,
}

/// The compiled building.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    /// Every element with a solid, sorted by name.
    pub elements: Vec<Element>,
    /// Deterministic material palette indexed by `Element.mesh.material_ids` (index 0 is always
    /// [`MaterialDef::default`]).
    pub materials: Vec<MaterialDef>,
    /// Every valid wall, sorted by name.
    pub walls: Vec<WallGeom>,
    /// Every valid slab, sorted by name.
    pub slabs: Vec<SlabGeom>,
    /// Every valid stair, sorted by name.
    pub stairs: Vec<StairGeom>,
    /// Every valid curtain wall, sorted by name.
    pub curtain_walls: Vec<CurtainWallGeom>,
    /// Every valid roof, sorted by name.
    pub roofs: Vec<RoofGeom>,
    /// Non-fatal compilation diagnostics (e.g. an Opening piercing an attached Roof plane).
    pub diagnostics: Vec<ModelDiagnostic>,
    /// Deterministic solver conflict diagnostics materialized during Stratum 1 parametric resolution.
    pub conflicts: Vec<ConflictDiagnostic>,
    /// Stratum 1 resolved numeric parameter overrides produced by `bim-solver`.
    pub resolved_params: std::sync::Arc<ResolvedParamsData>,
    /// Stratum 2 relational graph of intentional contacts, penetrations, and auto-void 2D polygons.
    pub host_interface_graph: std::sync::Arc<HostInterfaceGraph>,
    /// Aggregate cut/fill earthworks volumes across all `Site` entities (cubic metres).
    pub site: SiteEarthworks,
    /// Maps derived element ids (from `AssemblyInstance` expansion or mounted `ModelLink`s)
    /// back to their owning host entity id for metadata/origin lookup.
    pub element_origins: BTreeMap<EntityId, EntityId>,
    /// Self-contained lifecycle metadata powering [`Model::filter_phase_option`].
    pub lifecycle: LifecycleData,
}

impl Default for Model {
    fn default() -> Self {
        Model {
            elements: Vec::new(),
            materials: vec![MaterialDef::default()],
            walls: Vec::new(),
            slabs: Vec::new(),
            stairs: Vec::new(),
            curtain_walls: Vec::new(),
            roofs: Vec::new(),
            diagnostics: Vec::new(),
            conflicts: Vec::new(),
            resolved_params: std::sync::Arc::new(ResolvedParamsData::default()),
            host_interface_graph: std::sync::Arc::new(HostInterfaceGraph::default()),
            site: SiteEarthworks::default(),
            element_origins: BTreeMap::new(),
            lifecycle: LifecycleData::default(),
        }
    }
}

// ------------------------------------------------------------------ prop access

/// The name an entity was created with.
pub fn entity_name(e: &Entity) -> String {
    match e.props.get("_name") {
        Some(Value::Text(s)) => s.clone(),
        _ => e.id.to_string(),
    }
}

/// Every unordered pair of joined walls, as `(min, max)` of their ids: at each wall end, all the
/// walls with an endpoint there (L-joins) and the through wall of a T-join. (A wall's [`WallGeom`]
/// reports only the primary join per end; at a cross junction there are more.) Walls are taken as
/// [`Model::compile`] takes them, so a wall without a solid description is not in any pair.
#[allow(dead_code)]
pub(crate) fn joined_wall_pairs(doc: &Document) -> HashSet<(EntityId, EntityId)> {
    Session::from_document(doc).joined_wall_pairs()
}

// ------------------------------------------------------------------ compile

impl Model {
    /// Compiles every Wall, Slab, Column, Beam, CurtainWall, Stair, Ramp and Segment of `doc`, and
    /// every placed Shape and ComponentInstance ([`shape::shape_elements`]). Never panics on bad
    /// input: an element that cannot be built is left out. Equivalent to [`Session::from_document`]
    /// followed by [`Session::model`].
    pub fn compile(doc: &Document) -> Model {
        Session::from_document(doc).model()
    }

    /// Like [`Model::compile`], also compiling extension entities whose kind declares a geometry
    /// template in `kinds` (spec/schema.md, "Extension kinds").
    pub fn compile_with_kinds(doc: &Document, kinds: &bim_schema::KindRegistry) -> Model {
        Session::from_document_with_kinds(doc, kinds).model()
    }

    /// The element of entity `id`, if it has a solid.
    pub fn element(&self, id: EntityId) -> Option<&Element> {
        self.elements.iter().find(|e| e.id == id)
    }

    /// Returns the Stratum 1 solver override for `(id, key)`, if any.
    pub fn resolved_num(&self, id: EntityId, key: &str) -> Option<f64> {
        self.resolved_params.get(id, key)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod session_tests;
