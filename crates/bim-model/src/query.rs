//! The `bim-incr` inputs and queries the building is compiled through (see [`crate::Session`]).
//!
//! **Inputs.** One [`Record`] cell per entity (its whole kind + prop map; an edit that leaves the
//! record equal changes nothing) and the [`EntitySet`] of live ids.
//!
//! **Indices.** [`Catalog`] scans every record once into the lists the builders need; the
//! projections [`KindList`], [`OpeningsOf`], [`SlabOpeningsOf`], [`DimensionsFor`],
//! [`IsDefinitionShape`], [`ElementIds`] and [`SolidIds`] cut off when their slice of it is
//! unchanged, so an edit to one wall's props never dirties another element through the indices.
//!
//! **3-stratum acyclic DAG (`spec/schema.md`).**
//! 1. **Stratum 1 (Parametric & Raw Footprints — zero cross-element booleans):**
//!    [`ResolvedParams`], [`ResolvedScalar`], [`Elevation`], [`WallPlan2D`], [`WallInput`],
//!    [`Joins`], [`WallJoinsOf`], [`MaxThickness`], [`WallOuterLeaf2D`], [`WallOuterLeafFootprint`],
//!    [`OpeningParams`], [`SlabPlan2D`], [`SlabRawFootprint`], [`RoofPlaneRawRegions2D`],
//!    [`RoofPlaneRawFootprint`], [`ChimneyFootprint`], [`StairVoidFootprint`], [`RampFootprint`],
//!    [`MepRiserFootprint`], [`FoundationFootprint`], [`SiteTerrainSurface`].
//! 2. **Stratum 2 (`HostInterfaceGraph` — reads Stratum 1 only, zero booleans):**
//!    [`PenetratorIndex`], [`SlabAutoVoids2D`], [`RoofPlaneAutoVoids2D`],
//!    [`HostInterfaceGraphQuery`].
//! 3. **Stratum 3 (Compiled Solids — reads Stratum 1 + Stratum 2 only):**
//!    [`SlabWallCutters`], [`SlabCutRegions`], [`SlabBaseMesh`], [`WallBaseSolid`],
//!    [`RoofPlaneRegions2D`], [`ElementSolid`], [`WallLayers`].
//!
//! No solid reads another solid.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bim_doc::{Entity, EntityId, Value};
use bim_incr::{Db, Input, Query};
use bim_schema::{Geometry, KindRegistry};

use crate::build::{self, Built, Cx, OpeningIn, WallIn, WallJoins};
use crate::entity_name;
use crate::poly2d::Region2D;

/// Input: the record (kind and props) of one entity; cleared when it is deleted.
pub struct Record;
impl Input for Record {
    type Key = EntityId;
    type Value = Entity;
}

/// Input: the ids of every live entity.
pub struct EntitySet;
impl Input for EntitySet {
    type Key = ();
    type Value = BTreeSet<EntityId>;
}

/// Input: geometry templates of declared extension kinds, keyed by full kind name.
pub struct ExtensionGeometries;
impl Input for ExtensionGeometries {
    type Key = ();
    type Value = BTreeMap<String, Geometry>;
}

/// Input: optional custom geometry provider hook (`bim-plugin` `geometry-provider`), shared across
/// parallel `rayon` worker threads inside one `Session`.
pub struct ExtensionProviderInput;
impl Input for ExtensionProviderInput {
    type Key = ();
    type Value = crate::extension::ProviderHandle;
}

/// Input: the Openings hosted by a wall, in name order (maintained incrementally by `Session`).
pub struct OpeningsOfInput;
impl Input for OpeningsOfInput {
    type Key = EntityId;
    type Value = Vec<EntityId>;
}

/// Input: the SlabOpenings hosted by a slab, in name order (maintained incrementally by `Session`).
pub struct SlabOpeningsOfInput;
impl Input for SlabOpeningsOfInput {
    type Key = EntityId;
    type Value = Vec<EntityId>;
}

/// Input: the RoofOpenings hosted by a Roof or RoofPlane, in name order (maintained incrementally by `Session`).
pub struct RoofOpeningsOfInput;
impl Input for RoofOpeningsOfInput {
    type Key = EntityId;
    type Value = Vec<EntityId>;
}

/// Input: the RoofPlanes belonging to a Roof, in name order (maintained incrementally by `Session`).
pub struct RoofPlanesOfInput;
impl Input for RoofPlanesOfInput {
    type Key = EntityId;
    type Value = Vec<EntityId>;
}

/// Input: the StairFlights belonging to a Stair, in name order (maintained incrementally by `Session`).
pub struct StairFlightsOfInput;
impl Input for StairFlightsOfInput {
    type Key = EntityId;
    type Value = Vec<EntityId>;
}

/// Input: the StairLandings belonging to a Stair, in name order (maintained incrementally by `Session`).
pub struct StairLandingsOfInput;
impl Input for StairLandingsOfInput {
    type Key = EntityId;
    type Value = Vec<EntityId>;
}

/// Input: the GradingPads referencing a Site, in name order (maintained incrementally by `Session`).
pub struct GradingPadsOfInput;
impl Input for GradingPadsOfInput {
    type Key = EntityId;
    type Value = Vec<EntityId>;
}

/// Input: the Dimensions whose `view` prop equals a view string, in name order.
pub struct DimensionsForInput;
impl Input for DimensionsForInput {
    type Key = String;
    type Value = Vec<EntityId>;
}

/// Input: whether a Shape is referenced by a ComponentDefinition.
pub struct IsDefinitionShapeInput;
impl Input for IsDefinitionShapeInput {
    type Key = EntityId;
    type Value = bool;
}

/// Input: `(name, id)` of every drawable element, sorted by name then id.
pub struct ElementIdsInput;
impl Input for ElementIdsInput {
    type Key = ();
    type Value = Vec<(String, EntityId)>;
}

/// Input: `(name, id)` of every entity with a solid query (elements + Openings), sorted by name then id.
pub struct SolidIdsInput;
impl Input for SolidIdsInput {
    type Key = ();
    type Value = Vec<(String, EntityId)>;
}

/// Input: one wall's joins (maintained incrementally by `Session`'s spatial join index).
pub struct WallJoinsOfInput;
impl Input for WallJoinsOfInput {
    type Key = EntityId;
    type Value = Arc<WallJoins>;
}

/// Input: `(name, id)` of entities of `kind` associated with `level_id`, sorted by name then id.
pub struct KindOnLevelInput;
impl Input for KindOnLevelInput {
    type Key = (String, EntityId);
    type Value = Vec<(String, EntityId)>;
}

/// Input: `(name, id)` of entities of a kind, maintained incrementally by `Session`.
pub struct GlobalKindInput;
impl Input for GlobalKindInput {
    type Key = String;
    type Value = Vec<(String, EntityId)>;
}

/// Input: `true` when `Session` keeps `GlobalKindInput` populated for every entity kind so
/// `KindList` avoids scanning `Catalog`.
pub struct HasIndexedKindsInput;
impl Input for HasIndexedKindsInput {
    type Key = ();
    type Value = bool;
}

/// Input: sorted `Slab` ids whose 3D AABB strictly overlaps a `Wall`'s 3D AABB (maintained
/// incrementally by `Session`'s `WallSlabIndex`).
pub struct IntersectingSlabsInput;
impl Input for IntersectingSlabsInput {
    type Key = EntityId;
    type Value = Arc<Vec<EntityId>>;
}

/// Input: sorted `Wall` ids whose 3D AABB strictly overlaps a `Slab`'s 3D AABB (maintained
/// incrementally by `Session`'s `WallSlabIndex`).
pub struct IntersectingWallsInput;
impl Input for IntersectingWallsInput {
    type Key = EntityId;
    type Value = Arc<Vec<EntityId>>;
}

/// Input: `true` iff any live `Constraint` or `Wall` with `grid_a`/`grid_b` exists.
/// Allows unconstrained models to bypass Stratum 1 solver lookups with zero overhead.
pub struct HasParametricInput;
impl Input for HasParametricInput {
    type Key = ();
    type Value = bool;
}

/// Input: sorted `Wall` ids that declare `grid_a` or `grid_b` (maintained incrementally by `Session`).
pub struct GridAnchoredWallsInput;
impl Input for GridAnchoredWallsInput {
    type Key = ();
    type Value = Arc<Vec<EntityId>>;
}

/// Stratum 1 query: live `bim-solver` parametric resolution over all active `Constraint`s and
/// `Wall.grid_a`/`grid_b` anchors. Zero cross-element booleans, strictly deterministic, `Send + Sync`.
pub struct ResolvedParams;
impl Query for ResolvedParams {
    type Key = ();
    type Value = Arc<crate::parametric::ResolvedParamsData>;
    fn execute(db: &Db, _: &()) -> Self::Value {
        Arc::new(crate::parametric::resolve(db))
    }
}

/// Per-`(entity, prop)` early-cutoff projection of [`ResolvedParams`], so edits that only move
/// one constrained element never invalidate unrelated elements' geometry queries.
pub struct ResolvedScalar;
impl Query for ResolvedScalar {
    type Key = (EntityId, String);
    type Value = Option<f64>;
    fn execute(db: &Db, key: &(EntityId, String)) -> Option<f64> {
        db.get::<ResolvedParams>(&()).get(key.0, &key.1)
    }
}

/// Extracts the geometry templates of all extension kinds from `kinds`.
pub(crate) fn extension_geometries(kinds: &KindRegistry) -> BTreeMap<String, Geometry> {
    kinds
        .kinds()
        .into_iter()
        .filter_map(|name| {
            let def = kinds.kind(&name)?;
            def.package.as_ref()?;
            def.geometry.clone().map(|geom| (name, geom))
        })
        .collect()
}

/// The core kinds compiled to drawable elements (everything [`crate::Model::compile`] lists).
pub const ELEMENT_KINDS: [&str; 20] = [
    "Wall",
    "Slab",
    "Column",
    "Beam",
    "CurtainWall",
    "Stair",
    "StairFlight",
    "StairLanding",
    "Railing",
    "Ramp",
    "Roof",
    "RoofPlane",
    "Chimney",
    "Furniture",
    "Foundation",
    "Site",
    "Segment",
    "Shape",
    "ComponentInstance",
    "Opening",
];

/// The element kinds whose solids are drawn in 2D views: [`ELEMENT_KINDS`] minus `Opening` (an
/// opening's void is already cut from its host; its own symbology is T11.2's) and `Site`.
pub const DRAWN_KINDS: [&str; 18] = [
    "Wall",
    "Slab",
    "Column",
    "Beam",
    "CurtainWall",
    "Stair",
    "StairFlight",
    "StairLanding",
    "Railing",
    "Ramp",
    "Roof",
    "RoofPlane",
    "Chimney",
    "Furniture",
    "Foundation",
    "Segment",
    "Shape",
    "ComponentInstance",
];

/// What one scan of every record yields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CatalogData {
    /// Per kind: `(name, id)` of every entity of that kind, sorted by name then id.
    pub by_kind: BTreeMap<String, Vec<(String, EntityId)>>,
    /// Openings by host, in name order.
    pub openings: BTreeMap<EntityId, Vec<EntityId>>,
    /// SlabOpenings by host, in name order.
    pub slab_openings: BTreeMap<EntityId, Vec<EntityId>>,
    /// RoofOpenings by host (`Roof` or `RoofPlane`), in name order.
    pub roof_openings: BTreeMap<EntityId, Vec<EntityId>>,
    /// RoofPlanes by parent Roof, in name order.
    pub roof_planes: BTreeMap<EntityId, Vec<EntityId>>,
    /// StairFlights by parent Stair, in name order.
    pub stair_flights: BTreeMap<EntityId, Vec<EntityId>>,
    /// StairLandings by parent Stair, in name order.
    pub stair_landings: BTreeMap<EntityId, Vec<EntityId>>,
    /// GradingPads by target Site, in name order.
    pub grading_pads: BTreeMap<EntityId, Vec<EntityId>>,
    /// Dimensions by `view` prop, in name order.
    pub dimensions: BTreeMap<String, Vec<EntityId>>,
    /// Shapes referenced by a ComponentDefinition (not placed themselves).
    pub definition_shapes: BTreeSet<EntityId>,
}

/// The index of every entity by kind, host and view (reads every record; projections below).
pub struct Catalog;
impl Query for Catalog {
    type Key = ();
    type Value = Arc<CatalogData>;
    fn execute(db: &Db, _: &()) -> Arc<CatalogData> {
        let cx = Cx { db };
        let ids = db.input::<EntitySet>(&());
        let mut ents: Vec<Arc<Entity>> = ids.iter().flat_map(|s| s.iter()).filter_map(|id| cx.get(*id)).collect();
        let mut named: Vec<(String, Arc<Entity>)> = ents.drain(..).map(|e| (entity_name(&e), e)).collect();
        named.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
        let mut data = CatalogData::default();
        for (name, e) in &named {
            data.by_kind.entry(e.kind.clone()).or_default().push((name.clone(), e.id));
            if let Some(Value::Ref(host)) = e.props.get("host") {
                match e.kind.as_str() {
                    "Opening" => data.openings.entry(*host).or_default().push(e.id),
                    "SlabOpening" => data.slab_openings.entry(*host).or_default().push(e.id),
                    "RoofOpening" => data.roof_openings.entry(*host).or_default().push(e.id),
                    _ => {}
                }
            }
            if e.kind == "RoofPlane" {
                if let Some(Value::Ref(roof)) = e.props.get("roof") {
                    data.roof_planes.entry(*roof).or_default().push(e.id);
                }
            }
            if let Some(Value::Ref(stair)) = e.props.get("stair") {
                match e.kind.as_str() {
                    "StairFlight" => data.stair_flights.entry(*stair).or_default().push(e.id),
                    "StairLanding" => data.stair_landings.entry(*stair).or_default().push(e.id),
                    _ => {}
                }
            }
            if e.kind == "GradingPad" {
                if let Some(Value::Ref(site)) = e.props.get("site") {
                    data.grading_pads.entry(*site).or_default().push(e.id);
                }
            }
            if e.kind == "Dimension" {
                if let Some(Value::Text(view)) = e.props.get("view") {
                    data.dimensions.entry(view.clone()).or_default().push(e.id);
                }
            }
            if e.kind == "ComponentDefinition" {
                if let Some(Value::Ref(shape)) = e.props.get("shape") {
                    data.definition_shapes.insert(*shape);
                }
            }
        }
        Arc::new(data)
    }
}

/// `(name, id)` of every entity of a kind, sorted by name then id.
pub struct KindList;
impl Query for KindList {
    type Key = String;
    type Value = Vec<(String, EntityId)>;
    fn execute(db: &Db, kind: &String) -> Self::Value {
        if db.input::<HasIndexedKindsInput>(&()).as_deref() == Some(&true) {
            return db.input::<GlobalKindInput>(kind).map(|v| (*v).clone()).unwrap_or_default();
        }
        db.get::<Catalog>(&()).by_kind.get(kind).cloned().unwrap_or_default()
    }
}

/// The Openings hosted by a wall, in name order.
pub struct OpeningsOf;
impl Query for OpeningsOf {
    type Key = EntityId;
    type Value = Vec<EntityId>;
    fn execute(db: &Db, host: &EntityId) -> Self::Value {
        db.get::<Catalog>(&()).openings.get(host).cloned().unwrap_or_default()
    }
}

/// The SlabOpenings hosted by a slab, in name order.
pub struct SlabOpeningsOf;
impl Query for SlabOpeningsOf {
    type Key = EntityId;
    type Value = Vec<EntityId>;
    fn execute(db: &Db, host: &EntityId) -> Self::Value {
        db.get::<Catalog>(&()).slab_openings.get(host).cloned().unwrap_or_default()
    }
}

/// The RoofOpenings hosted by a Roof or RoofPlane, in name order.
pub struct RoofOpeningsOf;
impl Query for RoofOpeningsOf {
    type Key = EntityId;
    type Value = Vec<EntityId>;
    fn execute(db: &Db, host: &EntityId) -> Self::Value {
        db.get::<Catalog>(&()).roof_openings.get(host).cloned().unwrap_or_default()
    }
}

/// The RoofPlanes belonging to a Roof, in name order.
pub struct RoofPlanesOf;
impl Query for RoofPlanesOf {
    type Key = EntityId;
    type Value = Vec<EntityId>;
    fn execute(db: &Db, roof: &EntityId) -> Self::Value {
        db.get::<Catalog>(&()).roof_planes.get(roof).cloned().unwrap_or_default()
    }
}

/// The StairFlights belonging to a Stair, in name order.
pub struct StairFlightsOf;
impl Query for StairFlightsOf {
    type Key = EntityId;
    type Value = Vec<EntityId>;
    fn execute(db: &Db, stair: &EntityId) -> Self::Value {
        db.get::<Catalog>(&()).stair_flights.get(stair).cloned().unwrap_or_default()
    }
}

/// The StairLandings belonging to a Stair, in name order.
pub struct StairLandingsOf;
impl Query for StairLandingsOf {
    type Key = EntityId;
    type Value = Vec<EntityId>;
    fn execute(db: &Db, stair: &EntityId) -> Self::Value {
        db.get::<Catalog>(&()).stair_landings.get(stair).cloned().unwrap_or_default()
    }
}

/// The GradingPads referencing a Site, in name order.
pub struct GradingPadsOf;
impl Query for GradingPadsOf {
    type Key = EntityId;
    type Value = Vec<EntityId>;
    fn execute(db: &Db, site: &EntityId) -> Self::Value {
        db.get::<Catalog>(&()).grading_pads.get(site).cloned().unwrap_or_default()
    }
}

/// The Dimensions whose `view` prop equals a view string, in name order.
pub struct DimensionsFor;
impl Query for DimensionsFor {
    type Key = String;
    type Value = Vec<EntityId>;
    fn execute(db: &Db, view: &String) -> Self::Value {
        db.get::<Catalog>(&()).dimensions.get(view).cloned().unwrap_or_default()
    }
}

/// Whether a Shape is referenced by a ComponentDefinition (and so not placed itself).
pub struct IsDefinitionShape;
impl Query for IsDefinitionShape {
    type Key = EntityId;
    type Value = bool;
    fn execute(db: &Db, id: &EntityId) -> bool {
        db.get::<Catalog>(&()).definition_shapes.contains(id)
    }
}

/// The geometry template of an extension kind (`None` for core kinds or kinds without geometry).
pub struct KindGeometry;
impl Query for KindGeometry {
    type Key = String;
    type Value = Option<Geometry>;
    fn execute(db: &Db, kind: &String) -> Option<Geometry> {
        db.input::<ExtensionGeometries>(&())?.get(kind).cloned()
    }
}

fn merged_kinds(db: &Db, kinds: &[&str]) -> Vec<(String, EntityId)> {
    let catalog = db.get::<Catalog>(&());
    let ext = db.input::<ExtensionGeometries>(&());
    let mut out: Vec<(String, EntityId)> = kinds
        .iter()
        .filter_map(|k| catalog.by_kind.get(*k))
        .chain(ext.iter().flat_map(|m| m.keys()).filter(|k| !kinds.contains(&k.as_str())).filter_map(|k| catalog.by_kind.get(k)))
        .flatten()
        .cloned()
        .collect();
    out.sort();
    out
}

/// `(name, id)` of every entity of a drawn element kind ([`DRAWN_KINDS`] plus extension kinds with a
/// geometry template), sorted by name then id: the order of the solids fed to a drawing.
pub struct ElementIds;
impl Query for ElementIds {
    type Key = ();
    type Value = Vec<(String, EntityId)>;
    fn execute(db: &Db, _: &()) -> Self::Value {
        merged_kinds(db, &DRAWN_KINDS)
    }
}

/// `(name, id)` of every entity with a solid query: the element kinds (Openings included) and
/// extension kinds with a geometry template; the order of [`crate::Model::elements`].
pub struct SolidIds;
impl Query for SolidIds {
    type Key = ();
    type Value = Vec<(String, EntityId)>;
    fn execute(db: &Db, _: &()) -> Self::Value {
        merged_kinds(db, &ELEMENT_KINDS)
    }
}

/// The elevation of a Level (`None` when the entity is not a Level with a numeric elevation).
pub struct Elevation;
impl Query for Elevation {
    type Key = EntityId;
    type Value = Option<f64>;
    fn execute(db: &Db, id: &EntityId) -> Option<f64> {
        build::level_elevation(&Cx { db }, *id)
    }
}

/// Elevation-independent parsed inputs of a Wall (plan line, layers, thickness, height).
/// Does NOT depend on [`Elevation`], so pure `Level.elevation` edits leave it clean.
pub struct WallPlan2D;
impl Query for WallPlan2D {
    type Key = EntityId;
    type Value = Option<Arc<build::WallPlan2DData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        let cx = Cx { db };
        let e = cx.get(*id).filter(|e| e.kind == "Wall")?;
        build::wall_plan_2d(&cx, &e).map(Arc::new)
    }
}

/// The parsed inputs of a Wall (`None` when it cannot be built).
pub struct WallInput;
impl Query for WallInput {
    type Key = EntityId;
    type Value = Option<Arc<WallIn>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        let cx = Cx { db };
        let e = cx.get(*id).filter(|e| e.kind == "Wall")?;
        build::wall_in(&cx, &e).map(Arc::new)
    }
}

/// The parsed props of an Opening (`None` when it cannot cut anything).
pub struct OpeningParams;
impl Query for OpeningParams {
    type Key = EntityId;
    type Value = Option<Arc<OpeningIn>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        let cx = Cx { db };
        let e = cx.get(*id).filter(|e| e.kind == "Opening")?;
        build::opening_in(&cx, &e).map(Arc::new)
    }
}

/// The joins of every valid wall, found over walls with overlapping vertical ranges in name order (spec/schema.md).
/// The value holds ids only, so edits that leave every wall's plan line and vertical overlap unchanged cut off here.
pub struct Joins;
impl Query for Joins {
    type Key = ();
    type Value = Arc<BTreeMap<EntityId, WallJoins>>;
    fn execute(db: &Db, _: &()) -> Self::Value {
        let walls: Vec<Arc<WallIn>> =
            db.get::<KindList>(&"Wall".to_string()).iter().filter_map(|(_, id)| db.get::<WallInput>(id).as_ref().clone()).collect();
        let found = build::find_joins(&walls);
        let mut out: BTreeMap<EntityId, WallJoins> = walls.iter().map(|w| (w.id, WallJoins::default())).collect();
        for (wi, ends) in found.iter().enumerate() {
            for (k, j) in ends.iter().enumerate() {
                let t = j.t.map(|o| walls[o].id);
                let l: Vec<(EntityId, usize)> = j.l.iter().map(|&(o, ko)| (walls[o].id, ko)).collect();
                if let Some(wj) = out.get_mut(&walls[wi].id) {
                    wj.ends[k] = (t, l);
                }
                if let Some(t) = t {
                    if let Some(through) = out.get_mut(&t) {
                        through.abutters.push(walls[wi].id);
                    }
                }
            }
        }
        Arc::new(out)
    }
}

/// One wall's joins (`None` for an entity that is not a valid wall).
pub struct WallJoinsOf;
impl Query for WallJoinsOf {
    type Key = EntityId;
    type Value = Option<Arc<WallJoins>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        db.get::<Joins>(&()).get(id).cloned().map(Arc::new)
    }
}

/// The largest thickness of any valid wall (sizes the strip extension before end cuts).
pub struct MaxThickness;
impl Query for MaxThickness {
    type Key = ();
    type Value = f64;
    fn execute(db: &Db, _: &()) -> f64 {
        db.get::<KindList>(&"Wall".to_string())
            .iter()
            .filter_map(|(_, id)| db.get::<WallPlan2D>(id).as_ref().as_ref().map(|w| w.t))
            .fold(0.0, f64::max)
    }
}

/// Elevation-independent 2D footprint of a `Slab` (`boundary` minus `SlabOpening`s), thickness,
/// and join priority. Does NOT depend on [`Elevation`], so `Level.elevation` edits never re-run
/// opening boolean subtraction.
pub struct SlabPlan2D;
impl Query for SlabPlan2D {
    type Key = EntityId;
    type Value = Option<Arc<build::SlabPlan2DData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        build::slab_plan_2d(&Cx { db }, *id).map(Arc::new)
    }
}

/// Raw 2D footprint (`boundary` minus `SlabOpening`s), vertical span, and join priority of a `Slab`.
/// Has ZERO dependency on walls, keeping `bim-incr` strictly acyclic.
pub struct SlabRawFootprint;
impl Query for SlabRawFootprint {
    type Key = EntityId;
    type Value = Option<Arc<build::SlabRawFootprintData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        build::slab_raw_footprint(&Cx { db }, *id).map(Arc::new)
    }
}

/// 2D outer-leaf wall polygons actively subtracting a `Slab` (early-cutoff barrier so pure Z
/// shifts that keep the same overlapping cutter polygons never re-run [`SlabCutRegions`]).
pub struct SlabWallCutters;
impl Query for SlabWallCutters {
    type Key = EntityId;
    type Value = Arc<Vec<Vec<[f64; 2]>>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        Arc::new(build::slab_wall_cutters(&Cx { db }, *id))
    }
}

/// Final 2D cut regions and area of a `Slab` (`SlabPlan2D` minus [`SlabWallCutters`]).
/// Does NOT depend directly on [`Elevation`].
pub struct SlabCutRegions;
impl Query for SlabCutRegions {
    type Key = EntityId;
    type Value = Option<Arc<build::SlabCutRegionsData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        build::slab_cut_regions(&Cx { db }, *id).map(Arc::new)
    }
}

/// Elevation-independent triangulated slab mesh (bottom marked `z = 0.0`, top `z = 1.0`).
/// Pure `Level.elevation` shifts reuse this mesh verbatim with exact Z placement.
pub struct SlabBaseMesh;
impl Query for SlabBaseMesh {
    type Key = EntityId;
    type Value = Option<Arc<build::SlabBaseMeshData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        build::slab_base_mesh(&Cx { db }, *id).map(Arc::new)
    }
}

/// Elevation-independent continuous outer-leaf 2D polygons of a `Wall`.
/// Has ZERO dependency on slabs or [`Elevation`].
pub struct WallOuterLeaf2D;
impl Query for WallOuterLeaf2D {
    type Key = EntityId;
    type Value = Option<Arc<Vec<build::WallOuterLeafLayer>>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        build::wall_outer_leaf_2d(&Cx { db }, *id).map(Arc::new)
    }
}

/// Continuous outer-leaf 2D polygons (`layer_role` in `cladding`/`cavity`/`insulation`, or
/// `join_priority > 600.0` when omitted) and vertical span of a `Wall` from `Wall` + `WallJoins`.
/// Has ZERO dependency on slabs, keeping `bim-incr` strictly acyclic.
pub struct WallOuterLeafFootprint;
impl Query for WallOuterLeafFootprint {
    type Key = EntityId;
    type Value = Option<Arc<build::WallOuterLeafData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        build::wall_outer_leaf_footprint(&Cx { db }, *id).map(Arc::new)
    }
}

/// Elevation-independent cached solid data of a `Wall` without roof clips or slab trims.
/// Stores exact per-vertex `(a, b)` Z expressions so rigid `Level.elevation` edits evaluate
/// `p.z = (z0 + a) + b` bit-for-bit without re-running `cut_prism` or half-plane clips.
pub struct WallBaseSolid;
impl Query for WallBaseSolid {
    type Key = EntityId;
    type Value = Option<Arc<build::WallBaseSolidData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        build::wall_base_solid(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 1: elevation-independent clipped 2D rings and authored `RoofOpening` holes of a
/// `RoofPlane` or standalone `Roof`. Zero cross-element booleans, zero `Elevation` dependency.
pub struct RoofPlaneRawRegions2D;
impl Query for RoofPlaneRawRegions2D {
    type Key = EntityId;
    type Value = Option<Arc<crate::roof_stair::RoofPlaneRaw2DData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        crate::roof_stair::roof_plane_raw_regions_2d(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 1: raw world-XY rings, slope coefficients, and Z bounds of a `RoofPlane` or standalone
/// `Roof` (minus `RoofOpening`s only; zero chimney/stair/riser dependencies).
pub struct RoofPlaneRawFootprint;
impl Query for RoofPlaneRawFootprint {
    type Key = EntityId;
    type Value = Option<Arc<crate::host_graph::RoofPlaneRawFootprintData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        crate::roof_stair::roof_plane_raw_footprint(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 1: raw world-XY footprint and Z span of a `Chimney`.
pub struct ChimneyFootprint;
impl Query for ChimneyFootprint {
    type Key = EntityId;
    type Value = Option<Arc<crate::host_graph::ChimneyFootprintData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        crate::host_graph::chimney_footprint(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 1: raw world-XY footprint and Z span of a standalone `Stair`, `StairFlight`, or `StairLanding`.
pub struct StairVoidFootprint;
impl Query for StairVoidFootprint {
    type Key = EntityId;
    type Value = Option<Arc<crate::host_graph::StairVoidFootprintData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        crate::host_graph::stair_void_footprint(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 1: raw world-XY footprint and Z span of a `Ramp`.
pub struct RampFootprint;
impl Query for RampFootprint {
    type Key = EntityId;
    type Value = Option<Arc<crate::host_graph::RampFootprintData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        crate::host_graph::ramp_footprint(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 1: vertical riser leg footprint(s) of a `Segment` with significant Z span.
pub struct MepRiserFootprint;
impl Query for MepRiserFootprint {
    type Key = EntityId;
    type Value = Option<Arc<crate::host_graph::MepRiserFootprintData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        crate::host_graph::mep_riser_footprint(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 1: raw XY bbox and Z span of a `Foundation`.
pub struct FoundationFootprint;
impl Query for FoundationFootprint {
    type Key = EntityId;
    type Value = Option<Arc<crate::host_graph::FoundationFootprintData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        crate::host_graph::foundation_footprint(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 1: terrain XY bounds, elevations, and solid earth skirt depth of a `Site`.
pub struct SiteTerrainSurface;
impl Query for SiteTerrainSurface {
    type Key = EntityId;
    type Value = Option<Arc<crate::host_graph::SiteTerrainSurfaceData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        crate::host_graph::site_terrain_surface(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 1: graded terrain TIN surface, sampling index, and cut/fill earthworks volumes of a
/// `Site` with all referencing `GradingPad`s applied deterministically.
pub struct GradedSite;
impl Query for GradedSite {
    type Key = EntityId;
    type Value = Option<Arc<crate::site::GradedSiteData>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        crate::site::graded_site(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 2: spatial index of all penetrating footprints (`Chimney`, `Stair`/`StairFlight`/
/// `StairLanding`, `Ramp`, vertical `Segment` risers). Zero dependency on walls, slabs, or roofs.
pub struct PenetratorIndex;
impl Query for PenetratorIndex {
    type Key = ();
    type Value = Arc<crate::host_graph::PenetratorIndexData>;
    fn execute(db: &Db, _: &()) -> Self::Value {
        Arc::new(crate::host_graph::build_penetrator_index(&Cx { db }))
    }
}

/// Stratum 2 early-cutoff projection: auto-void 2D polygons penetrating `Slab` `id`.
/// Returns an equal `Vec` on rigid Z-shifts so [`SlabCutRegions`] never re-runs booleans.
pub struct SlabAutoVoids2D;
impl Query for SlabAutoVoids2D {
    type Key = EntityId;
    type Value = Arc<Vec<Vec<[f64; 2]>>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        let Some(sr) = db.get::<SlabRawFootprint>(id).as_ref().clone() else {
            return Arc::new(Vec::new());
        };
        let index = db.get::<PenetratorIndex>(&());
        let outers: Vec<Vec<[f64; 2]>> = if sr.regions.is_empty() {
            vec![sr.outer.clone()]
        } else {
            sr.regions.iter().map(|r| r.outer.clone()).collect()
        };
        let voids = crate::host_graph::auto_voids_for_slab(
            &index,
            &crate::host_graph::SlabRawFootprintDataLike {
                bbox: sr.bbox,
                outers: &outers,
                z_bottom: sr.z_bottom,
                z_top: sr.z_top,
            },
        );
        Arc::new(voids.into_iter().map(|v| v.polygon).collect())
    }
}

/// Stratum 2 early-cutoff projection: auto-void 2D polygons penetrating `RoofPlane` (or
/// standalone `Roof`) `id`. Returns an equal `Vec` on rigid Z-shifts so [`RoofPlaneRegions2D`]
/// never re-runs booleans.
pub struct RoofPlaneAutoVoids2D;
impl Query for RoofPlaneAutoVoids2D {
    type Key = EntityId;
    type Value = Arc<Vec<Vec<[f64; 2]>>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        let Some(rp) = db.get::<RoofPlaneRawFootprint>(id).as_ref().clone() else {
            return Arc::new(Vec::new());
        };
        let index = db.get::<PenetratorIndex>(&());
        let voids = crate::host_graph::auto_voids_for_roof_plane(&index, &rp);
        Arc::new(voids.into_iter().map(|v| v.polygon).collect())
    }
}

/// Stratum 2: complete relational [`crate::host_graph::HostInterfaceGraph`] computed strictly
/// from Stratum 1 queries and [`PenetratorIndex`] (zero Stratum 3 deps, zero polygon booleans).
pub struct HostInterfaceGraphQuery;
impl Query for HostInterfaceGraphQuery {
    type Key = ();
    type Value = Arc<crate::host_graph::HostInterfaceGraph>;
    fn execute(db: &Db, _: &()) -> Self::Value {
        Arc::new(crate::host_graph::build_host_interface_graph(&Cx { db }))
    }
}

/// Stratum 3: final 2D regions (clipped rings minus `RoofOpening`s and Stratum 2
/// [`RoofPlaneAutoVoids2D`]) of a `RoofPlane` or standalone `Roof`. Pure `Level.elevation` shifts
/// hit early-cutoff on [`RoofPlaneAutoVoids2D`] and never re-run roof polygon booleans.
pub struct RoofPlaneRegions2D;
impl Query for RoofPlaneRegions2D {
    type Key = EntityId;
    type Value = Option<Arc<Vec<Region2D>>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        crate::roof_stair::roof_plane_regions_2d(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 3: the solid of one entity (the per-element builder); `None` when it has none.
pub struct ElementSolid;
impl Query for ElementSolid {
    type Key = EntityId;
    type Value = Option<Arc<Built>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        build::element(&Cx { db }, *id).map(Arc::new)
    }
}

/// Stratum 3: the lazily built, memoized per-layer solids of a Wall ([`build::LayerSolid`]): `None`
/// for an entity that is not a buildable wall. Demanded only by section cuts, BOQ volumes, IFC
/// export and [`crate::Session::wall_layers`], never by interactive rendering.
pub struct WallLayers;
impl Query for WallLayers {
    type Key = EntityId;
    type Value = Option<Arc<Vec<build::LayerSolid>>>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        build::wall_layers(&Cx { db }, *id).map(Arc::new)
    }
}

/// Canonical stratum assignment (`1`, `2`, or `3`) for every compilation query type name,
/// used by DAG stratification verification tests.
pub const QUERY_STRATA: &[(&str, u8)] = &[
    // Stratum 1: parametric, indices & raw footprints
    ("ResolvedParams", 1),
    ("ResolvedScalar", 1),
    ("Catalog", 1),
    ("KindList", 1),
    ("OpeningsOf", 1),
    ("SlabOpeningsOf", 1),
    ("RoofOpeningsOf", 1),
    ("RoofPlanesOf", 1),
    ("StairFlightsOf", 1),
    ("StairLandingsOf", 1),
    ("DimensionsFor", 1),
    ("IsDefinitionShape", 1),
    ("KindGeometry", 1),
    ("ElementIds", 1),
    ("SolidIds", 1),
    ("Elevation", 1),
    ("WallPlan2D", 1),
    ("WallInput", 1),
    ("OpeningParams", 1),
    ("Joins", 1),
    ("WallJoinsOf", 1),
    ("MaxThickness", 1),
    ("SlabPlan2D", 1),
    ("SlabRawFootprint", 1),
    ("WallOuterLeaf2D", 1),
    ("WallOuterLeafFootprint", 1),
    ("RoofPlaneRawRegions2D", 1),
    ("RoofPlaneRawFootprint", 1),
    ("ChimneyFootprint", 1),
    ("StairVoidFootprint", 1),
    ("RampFootprint", 1),
    ("MepRiserFootprint", 1),
    ("FoundationFootprint", 1),
    ("GradingPadsOf", 1),
    ("GradedSite", 1),
    ("SiteTerrainSurface", 1),
    // Stratum 2: HostInterfaceGraph & penetrator index
    ("PenetratorIndex", 2),
    ("SlabAutoVoids2D", 2),
    ("RoofPlaneAutoVoids2D", 2),
    ("HostInterfaceGraphQuery", 2),
    // Stratum 3: compiled solids & cut regions
    ("SlabWallCutters", 3),
    ("SlabCutRegions", 3),
    ("SlabBaseMesh", 3),
    ("WallBaseSolid", 3),
    ("RoofPlaneRegions2D", 3),
    ("ElementSolid", 3),
    ("WallLayers", 3),
];

/// Looks up the stratum (`1`, `2`, or `3`) for a `bim-incr` `Executed::query_name()` string.
pub fn stratum_of_query_name(full_name: &str) -> Option<u8> {
    let short = full_name.rsplit("::").next().unwrap_or(full_name);
    QUERY_STRATA.iter().find_map(|&(name, s)| (name == short).then_some(s))
}
