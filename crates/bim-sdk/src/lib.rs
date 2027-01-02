//! `bim-sdk`: typed fluent authoring SDK for OpenBIM schema-4 documents.
//!
//! Emits validated `"schema": 4` JSON op batches (`to_ops_json`), constructs [`bim_doc::Document`]
//! instances directly (`to_document`), and applies them atomically to project directories via the
//! `bim` CLI (`apply_to_project`). Every kind, prop name, type, range, enum, required prop, and
//! cross-prop invariant is strictly validated via `bim-schema`.

#![forbid(unsafe_code)]

pub mod builders;
pub mod types;

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::Path;

use bim_doc::{Document, EntityId, Op, Value};
use bim_schema::KindRegistry;
use serde_json::{Map, Value as JsonValue};

use builders::*;
pub use types::{
    kinds, Color, ConstraintKind, DisplayUnits, EntityRef, FoundationKind, GridBubbles, Handle,
    HatchPattern, LandingSupport, LayerRole, MepMedium, MepService, OpeningKind, PanelStyle,
    PortKind, RailingSide, RoofFraming, SectionDir, SegmentShape, StairStructure, Swing, Texture,
    identity_mat4, rect_boundary, translation_mat4,
};

/// Errors produced during SDK validation, serialization, or project application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdkError {
    DuplicateId(String),
    EmptyId,
    Schema(String),
    Doc(String),
    Io(String),
    Cli(String),
}

impl fmt::Display for SdkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SdkError::DuplicateId(id) => write!(f, "duplicate entity id `{id}`"),
            SdkError::EmptyId => write!(f, "entity id must not be empty"),
            SdkError::Schema(m) | SdkError::Doc(m) | SdkError::Io(m) | SdkError::Cli(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for SdkError {}

/// Fluent typed builder producing strictly validated OpenBIM `"schema": 4` documents and op batches.
#[derive(Debug, Default, Clone)]
pub struct ProjectBuilder {
    drafts: Vec<EntityDraft>,
}

impl ProjectBuilder {
    /// Creates an empty builder.
    pub fn new() -> Self {
        Self::default()
    }

    fn push(&mut self, id: &str, kind: &str, props: BTreeMap<String, JsonValue>) -> &mut EntityDraft {
        self.drafts.push(EntityDraft {
            id: id.to_string(),
            kind: kind.to_string(),
            props,
        });
        self.drafts.last_mut().expect("just pushed")
    }

    pub fn site(&mut self, id: &str) -> SiteBuilder<'_> {
        SiteBuilder { draft: self.push(id, "Site", BTreeMap::new()) }
    }

    pub fn grading_pad(&mut self, id: &str, site: &Handle<kinds::Site>, elevation: f64, boundary: &[[f64; 2]]) -> GradingPadBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("site".into(), ref_json(site));
        p.insert("elevation".into(), num_json(elevation));
        p.insert("boundary".into(), pairs_json(boundary));
        GradingPadBuilder { draft: self.push(id, "GradingPad", p) }
    }

    pub fn level(&mut self, id: &str, elevation: f64) -> LevelBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("elevation".into(), num_json(elevation));
        LevelBuilder { draft: self.push(id, "Level", p) }
    }

    pub fn material(&mut self, id: &str, name: &str) -> MaterialBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("name".into(), JsonValue::String(name.to_string()));
        MaterialBuilder { draft: self.push(id, "Material", p) }
    }

    pub fn wall_type(&mut self, id: &str) -> WallTypeBuilder<'_> {
        WallTypeBuilder { draft: self.push(id, "WallType", BTreeMap::new()) }
    }

    /// Creates an exterior `WallType` with layers ordered interior → exterior
    /// (`core` → optional `insulation` → exterior `cladding`) matching CCW perimeter walls.
    #[allow(clippy::too_many_arguments)]
    pub fn wall_type_exterior(
        &mut self,
        id: &str,
        core: (f64, &Handle<kinds::Material>),
        insulation: Option<(f64, &Handle<kinds::Material>)>,
        cladding: (f64, &Handle<kinds::Material>),
    ) -> WallTypeBuilder<'_> {
        let mut b = self.wall_type(id);
        b.layer(core.0, core.1, LayerRole::Core);
        if let Some((t, m)) = insulation {
            b.layer(t, m, LayerRole::Insulation);
        }
        b.layer(cladding.0, cladding.1, LayerRole::Cladding);
        b
    }

    pub fn wall(
        &mut self,
        id: &str,
        level: &Handle<kinds::Level>,
        start: [f64; 2],
        end: [f64; 2],
        height: f64,
        wall_type: &Handle<kinds::WallType>,
    ) -> WallBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("level".into(), ref_json(level));
        p.insert("x1".into(), num_json(start[0]));
        p.insert("y1".into(), num_json(start[1]));
        p.insert("x2".into(), num_json(end[0]));
        p.insert("y2".into(), num_json(end[1]));
        p.insert("height".into(), num_json(height));
        p.insert("type".into(), ref_json(wall_type));
        WallBuilder { draft: self.push(id, "Wall", p) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn opening(
        &mut self,
        id: &str,
        host: &Handle<kinds::Wall>,
        kind: OpeningKind,
        offset: f64,
        sill: f64,
        width: f64,
        height: f64,
    ) -> OpeningBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("host".into(), ref_json(host));
        p.insert("kind".into(), JsonValue::String(kind.as_str().to_string()));
        p.insert("offset".into(), num_json(offset));
        p.insert("sill".into(), num_json(sill));
        p.insert("width".into(), num_json(width));
        p.insert("height".into(), num_json(height));
        OpeningBuilder { draft: self.push(id, "Opening", p) }
    }

    pub fn slab(&mut self, id: &str, level: &Handle<kinds::Level>, boundary: &[[f64; 2]], thickness: f64) -> SlabBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("level".into(), ref_json(level));
        p.insert("boundary".into(), pairs_json(boundary));
        p.insert("thickness".into(), num_json(thickness));
        SlabBuilder { draft: self.push(id, "Slab", p) }
    }

    pub fn slab_opening(&mut self, id: &str, host: &Handle<kinds::Slab>, boundary: &[[f64; 2]]) -> SlabOpeningBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("host".into(), ref_json(host));
        p.insert("boundary".into(), pairs_json(boundary));
        SlabOpeningBuilder { draft: self.push(id, "SlabOpening", p) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn curtain_wall(
        &mut self,
        id: &str,
        level: &Handle<kinds::Level>,
        start: [f64; 2],
        end: [f64; 2],
        height: f64,
        u_spacing: f64,
        v_spacing: f64,
        mullion_width: f64,
        mullion_depth: f64,
        panel_thickness: f64,
    ) -> CurtainWallBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("level".into(), ref_json(level));
        p.insert("x1".into(), num_json(start[0]));
        p.insert("y1".into(), num_json(start[1]));
        p.insert("x2".into(), num_json(end[0]));
        p.insert("y2".into(), num_json(end[1]));
        p.insert("height".into(), num_json(height));
        p.insert("u_spacing".into(), num_json(u_spacing));
        p.insert("v_spacing".into(), num_json(v_spacing));
        p.insert("mullion_width".into(), num_json(mullion_width));
        p.insert("mullion_depth".into(), num_json(mullion_depth));
        p.insert("panel_thickness".into(), num_json(panel_thickness));
        CurtainWallBuilder { draft: self.push(id, "CurtainWall", p) }
    }

    pub fn stair(&mut self, id: &str, base: &Handle<kinds::Level>, top: &Handle<kinds::Level>) -> StairBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("base".into(), ref_json(base));
        p.insert("top".into(), ref_json(top));
        StairBuilder { draft: self.push(id, "Stair", p) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stair_flight(
        &mut self,
        id: &str,
        stair: &Handle<kinds::Stair>,
        origin: [f64; 2],
        angle: f64,
        width: f64,
        riser_count: u32,
        tread: f64,
    ) -> StairFlightBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("stair".into(), ref_json(stair));
        p.insert("x".into(), num_json(origin[0]));
        p.insert("y".into(), num_json(origin[1]));
        p.insert("angle".into(), num_json(angle));
        p.insert("width".into(), num_json(width));
        p.insert("riser_count".into(), serde_json::json!(riser_count));
        p.insert("tread".into(), num_json(tread));
        StairFlightBuilder { draft: self.push(id, "StairFlight", p) }
    }

    pub fn stair_landing(
        &mut self,
        id: &str,
        stair: &Handle<kinds::Stair>,
        boundary: &[[f64; 2]],
        elevation: f64,
        thickness: f64,
    ) -> StairLandingBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("stair".into(), ref_json(stair));
        p.insert("boundary".into(), pairs_json(boundary));
        p.insert("elevation".into(), num_json(elevation));
        p.insert("thickness".into(), num_json(thickness));
        StairLandingBuilder { draft: self.push(id, "StairLanding", p) }
    }

    pub fn railing(&mut self, id: &str, height: f64) -> RailingBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("height".into(), num_json(height));
        RailingBuilder { draft: self.push(id, "Railing", p) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ramp(
        &mut self,
        id: &str,
        base: &Handle<kinds::Level>,
        top: &Handle<kinds::Level>,
        origin: [f64; 2],
        angle: f64,
        width: f64,
        length: f64,
    ) -> RampBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("base".into(), ref_json(base));
        p.insert("top".into(), ref_json(top));
        p.insert("x".into(), num_json(origin[0]));
        p.insert("y".into(), num_json(origin[1]));
        p.insert("angle".into(), num_json(angle));
        p.insert("width".into(), num_json(width));
        p.insert("length".into(), num_json(length));
        RampBuilder { draft: self.push(id, "Ramp", p) }
    }

    pub fn roof(&mut self, id: &str, level: &Handle<kinds::Level>) -> RoofBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("level".into(), ref_json(level));
        RoofBuilder { draft: self.push(id, "Roof", p) }
    }

    pub fn roof_plane(
        &mut self,
        id: &str,
        roof: &Handle<kinds::Roof>,
        boundary: &[[f64; 2]],
        slope: f64,
        angle: f64,
        thickness: f64,
    ) -> RoofPlaneBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("roof".into(), ref_json(roof));
        p.insert("boundary".into(), pairs_json(boundary));
        p.insert("slope".into(), num_json(slope));
        p.insert("angle".into(), num_json(angle));
        p.insert("thickness".into(), num_json(thickness));
        RoofPlaneBuilder { draft: self.push(id, "RoofPlane", p) }
    }

    /// Creates a `RoofPlane` anchored at its lowest eave edge by rotating `boundary` so the
    /// lowest edge along `angle` starts at index `0` (`anchor_edge = 0`), preventing inverted slopes.
    #[allow(clippy::too_many_arguments)]
    pub fn roof_plane_from_eave(
        &mut self,
        id: &str,
        roof: &Handle<kinds::Roof>,
        boundary: &[[f64; 2]],
        eave_elevation: f64,
        slope: f64,
        angle: f64,
        thickness: f64,
    ) -> RoofPlaneBuilder<'_> {
        let mut rotated = boundary.to_vec();
        if rotated.len() >= 3 && slope > 0.0 {
            let (ca, sa) = (angle.cos(), angle.sin());
            let n = rotated.len();
            let projs: Vec<f64> = rotated.iter().map(|p| p[0] * ca + p[1] * sa).collect();
            let best = (0..n)
                .min_by(|&i, &j| {
                    let mi = projs[i].max(projs[(i + 1) % n]);
                    let mj = projs[j].max(projs[(j + 1) % n]);
                    mi.total_cmp(&mj).then_with(|| i.cmp(&j))
                })
                .unwrap_or(0);
            rotated.rotate_left(best);
        }
        let mut b = self.roof_plane(id, roof, &rotated, slope, angle, thickness);
        b.eave_elevation(eave_elevation).anchor_edge(0);
        b
    }

    pub fn roof_opening(&mut self, id: &str, host: impl Into<EntityRef>, boundary: &[[f64; 2]]) -> RoofOpeningBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("host".into(), ref_json(host));
        p.insert("boundary".into(), pairs_json(boundary));
        RoofOpeningBuilder { draft: self.push(id, "RoofOpening", p) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn chimney(
        &mut self,
        id: &str,
        level: &Handle<kinds::Level>,
        pos: [f64; 2],
        width: f64,
        depth: f64,
        material: &Handle<kinds::Material>,
    ) -> ChimneyBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("level".into(), ref_json(level));
        p.insert("x".into(), num_json(pos[0]));
        p.insert("y".into(), num_json(pos[1]));
        p.insert("width".into(), num_json(width));
        p.insert("depth".into(), num_json(depth));
        p.insert("material".into(), ref_json(material));
        ChimneyBuilder { draft: self.push(id, "Chimney", p) }
    }

    pub fn foundation(
        &mut self,
        id: &str,
        kind: FoundationKind,
        host: impl Into<EntityRef>,
        width: f64,
        depth: f64,
        thickness: f64,
    ) -> FoundationBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("kind".into(), JsonValue::String(kind.as_str().to_string()));
        p.insert("host".into(), ref_json(host));
        p.insert("width".into(), num_json(width));
        p.insert("depth".into(), num_json(depth));
        p.insert("thickness".into(), num_json(thickness));
        FoundationBuilder { draft: self.push(id, "Foundation", p) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn column(
        &mut self,
        id: &str,
        pos: [f64; 2],
        base: &Handle<kinds::Level>,
        top: &Handle<kinds::Level>,
        section_b: f64,
        section_h: f64,
        material: &Handle<kinds::Material>,
    ) -> ColumnBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("x".into(), num_json(pos[0]));
        p.insert("y".into(), num_json(pos[1]));
        p.insert("base".into(), ref_json(base));
        p.insert("top".into(), ref_json(top));
        p.insert("section_b".into(), num_json(section_b));
        p.insert("section_h".into(), num_json(section_h));
        p.insert("material".into(), ref_json(material));
        ColumnBuilder { draft: self.push(id, "Column", p) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn beam(
        &mut self,
        id: &str,
        level: &Handle<kinds::Level>,
        start: [f64; 2],
        end: [f64; 2],
        section_b: f64,
        section_h: f64,
        material: &Handle<kinds::Material>,
    ) -> BeamBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("level".into(), ref_json(level));
        p.insert("x1".into(), num_json(start[0]));
        p.insert("y1".into(), num_json(start[1]));
        p.insert("x2".into(), num_json(end[0]));
        p.insert("y2".into(), num_json(end[1]));
        p.insert("section_b".into(), num_json(section_b));
        p.insert("section_h".into(), num_json(section_h));
        p.insert("material".into(), ref_json(material));
        BeamBuilder { draft: self.push(id, "Beam", p) }
    }

    pub fn support(&mut self, id: &str, pos: [f64; 3], trans: [bool; 3], rot: [bool; 3]) -> SupportBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("x".into(), num_json(pos[0]));
        p.insert("y".into(), num_json(pos[1]));
        p.insert("z".into(), num_json(pos[2]));
        p.insert("ux".into(), JsonValue::Bool(trans[0]));
        p.insert("uy".into(), JsonValue::Bool(trans[1]));
        p.insert("uz".into(), JsonValue::Bool(trans[2]));
        p.insert("rx".into(), JsonValue::Bool(rot[0]));
        p.insert("ry".into(), JsonValue::Bool(rot[1]));
        p.insert("rz".into(), JsonValue::Bool(rot[2]));
        SupportBuilder { draft: self.push(id, "Support", p) }
    }

    pub fn point_load(&mut self, id: &str, force: [f64; 3], moment: [f64; 3], case_name: &str) -> PointLoadBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("fx".into(), num_json(force[0]));
        p.insert("fy".into(), num_json(force[1]));
        p.insert("fz".into(), num_json(force[2]));
        p.insert("mx".into(), num_json(moment[0]));
        p.insert("my".into(), num_json(moment[1]));
        p.insert("mz".into(), num_json(moment[2]));
        p.insert("case".into(), JsonValue::String(case_name.to_string()));
        PointLoadBuilder { draft: self.push(id, "PointLoad", p) }
    }

    pub fn line_load(&mut self, id: &str, force: [f64; 3], case_name: &str) -> LineLoadBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("fx".into(), num_json(force[0]));
        p.insert("fy".into(), num_json(force[1]));
        p.insert("fz".into(), num_json(force[2]));
        p.insert("case".into(), JsonValue::String(case_name.to_string()));
        LineLoadBuilder { draft: self.push(id, "LineLoad", p) }
    }

    pub fn area_load(&mut self, id: &str, host: &Handle<kinds::Slab>, pressure: f64, case_name: &str) -> AreaLoadBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("host".into(), ref_json(host));
        p.insert("pressure".into(), num_json(pressure));
        p.insert("case".into(), JsonValue::String(case_name.to_string()));
        AreaLoadBuilder { draft: self.push(id, "AreaLoad", p) }
    }

    pub fn load_combination(&mut self, id: &str, name: &str, cases: &[&str], factors: &[f64]) -> LoadCombinationBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("name".into(), JsonValue::String(name.to_string()));
        p.insert("cases".into(), serde_json::json!(cases));
        p.insert("factors".into(), nums_json(factors));
        LoadCombinationBuilder { draft: self.push(id, "LoadCombination", p) }
    }

    pub fn space(&mut self, id: &str, level: &Handle<kinds::Level>, pos: [f64; 2], name: &str) -> SpaceBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("level".into(), ref_json(level));
        p.insert("x".into(), num_json(pos[0]));
        p.insert("y".into(), num_json(pos[1]));
        p.insert("name".into(), JsonValue::String(name.to_string()));
        SpaceBuilder { draft: self.push(id, "Space", p) }
    }

    pub fn furniture(&mut self, id: &str, level: &Handle<kinds::Level>, pos: [f64; 2], angle: f64, product: &Handle<kinds::Product>) -> FurnitureBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("level".into(), ref_json(level));
        p.insert("x".into(), num_json(pos[0]));
        p.insert("y".into(), num_json(pos[1]));
        p.insert("angle".into(), num_json(angle));
        p.insert("product".into(), ref_json(product));
        FurnitureBuilder { draft: self.push(id, "Furniture", p) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn product(
        &mut self,
        id: &str,
        catalog: &str,
        catalog_version: &str,
        sku: &str,
        category: &str,
        name: &str,
        manufacturer: &str,
    ) -> ProductBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("catalog".into(), JsonValue::String(catalog.to_string()));
        p.insert("catalog_version".into(), JsonValue::String(catalog_version.to_string()));
        p.insert("sku".into(), JsonValue::String(sku.to_string()));
        p.insert("category".into(), JsonValue::String(category.to_string()));
        p.insert("name".into(), JsonValue::String(name.to_string()));
        p.insert("manufacturer".into(), JsonValue::String(manufacturer.to_string()));
        ProductBuilder { draft: self.push(id, "Product", p) }
    }

    pub fn grid(&mut self, id: &str, label: &str, start: [f64; 2], end: [f64; 2]) -> GridBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("label".into(), JsonValue::String(label.to_string()));
        p.insert("x1".into(), num_json(start[0]));
        p.insert("y1".into(), num_json(start[1]));
        p.insert("x2".into(), num_json(end[0]));
        p.insert("y2".into(), num_json(end[1]));
        GridBuilder { draft: self.push(id, "Grid", p) }
    }

    pub fn point(&mut self, id: &str, x: f64, y: f64) -> PointBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("x".into(), num_json(x));
        p.insert("y".into(), num_json(y));
        PointBuilder { draft: self.push(id, "Point", p) }
    }

    pub fn constraint(&mut self, id: &str, kind: ConstraintKind, a: impl Into<EntityRef>) -> ConstraintBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("kind".into(), JsonValue::String(kind.as_str().to_string()));
        p.insert("a".into(), ref_json(a));
        ConstraintBuilder { draft: self.push(id, "Constraint", p) }
    }

    pub fn dimension(&mut self, id: &str, view: &str) -> DimensionBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("view".into(), JsonValue::String(view.to_string()));
        DimensionBuilder { draft: self.push(id, "Dimension", p) }
    }

    pub fn section_marker(&mut self, id: &str, label: &str, start: [f64; 2], end: [f64; 2]) -> SectionMarkerBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("label".into(), JsonValue::String(label.to_string()));
        p.insert("x1".into(), num_json(start[0]));
        p.insert("y1".into(), num_json(start[1]));
        p.insert("x2".into(), num_json(end[0]));
        p.insert("y2".into(), num_json(end[1]));
        SectionMarkerBuilder { draft: self.push(id, "SectionMarker", p) }
    }

    pub fn detail_marker(&mut self, id: &str, label: &str, view: &str, origin: [f64; 2], w: f64, h: f64) -> DetailMarkerBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("label".into(), JsonValue::String(label.to_string()));
        p.insert("view".into(), JsonValue::String(view.to_string()));
        p.insert("x".into(), num_json(origin[0]));
        p.insert("y".into(), num_json(origin[1]));
        p.insert("w".into(), num_json(w));
        p.insert("h".into(), num_json(h));
        DetailMarkerBuilder { draft: self.push(id, "DetailMarker", p) }
    }

    pub fn mep_system(&mut self, id: &str, name: &str, service: MepService, medium: MepMedium) -> MepSystemBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("name".into(), JsonValue::String(name.to_string()));
        p.insert("service".into(), JsonValue::String(service.as_str().to_string()));
        p.insert("medium".into(), JsonValue::String(medium.as_str().to_string()));
        MepSystemBuilder { draft: self.push(id, "MepSystem", p) }
    }

    pub fn port(&mut self, id: &str, system: &Handle<kinds::MepSystem>, kind: PortKind) -> PortBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("system".into(), ref_json(system));
        p.insert("kind".into(), JsonValue::String(kind.as_str().to_string()));
        PortBuilder { draft: self.push(id, "Port", p) }
    }

    pub fn segment(
        &mut self,
        id: &str,
        from: &Handle<kinds::Port>,
        to: &Handle<kinds::Port>,
        shape: SegmentShape,
        roughness: f64,
    ) -> SegmentBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("from".into(), ref_json(from));
        p.insert("to".into(), ref_json(to));
        p.insert("shape".into(), JsonValue::String(shape.as_str().to_string()));
        p.insert("roughness".into(), num_json(roughness));
        SegmentBuilder { draft: self.push(id, "Segment", p) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn panelboard(
        &mut self,
        id: &str,
        system: &Handle<kinds::MepSystem>,
        level: &Handle<kinds::Level>,
        pos: [f64; 3],
        voltage: f64,
        max_amps: f64,
    ) -> PanelboardBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("system".into(), ref_json(system));
        p.insert("level".into(), ref_json(level));
        p.insert("x".into(), num_json(pos[0]));
        p.insert("y".into(), num_json(pos[1]));
        p.insert("z".into(), num_json(pos[2]));
        p.insert("voltage".into(), num_json(voltage));
        p.insert("max_amps".into(), num_json(max_amps));
        PanelboardBuilder { draft: self.push(id, "Panelboard", p) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn circuit(
        &mut self,
        id: &str,
        panel: &Handle<kinds::Panelboard>,
        voltage: f64,
        loads: &[&Handle<kinds::Port>],
        load_watts: &[f64],
        conductor_area: f64,
        resistivity: f64,
        length: f64,
    ) -> CircuitBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("panel".into(), ref_json(panel));
        p.insert("voltage".into(), num_json(voltage));
        p.insert("loads".into(), JsonValue::Array(loads.iter().map(|l| ref_json(*l)).collect()));
        p.insert("load_watts".into(), nums_json(load_watts));
        p.insert("conductor_area".into(), num_json(conductor_area));
        p.insert("resistivity".into(), num_json(resistivity));
        p.insert("length".into(), num_json(length));
        CircuitBuilder { draft: self.push(id, "Circuit", p) }
    }

    pub fn phase(&mut self, id: &str, name: &str, order: f64) -> PhaseBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("name".into(), JsonValue::String(name.to_string()));
        p.insert("order".into(), num_json(order));
        PhaseBuilder { draft: self.push(id, "Phase", p) }
    }

    pub fn design_option(&mut self, id: &str, name: &str, set: &str) -> DesignOptionBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("name".into(), JsonValue::String(name.to_string()));
        p.insert("set".into(), JsonValue::String(set.to_string()));
        DesignOptionBuilder { draft: self.push(id, "DesignOption", p) }
    }

    pub fn schedule_task(&mut self, id: &str, wbs: &str, name: &str, start_day: f64, duration_days: f64) -> ScheduleTaskBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("wbs".into(), JsonValue::String(wbs.to_string()));
        p.insert("name".into(), JsonValue::String(name.to_string()));
        p.insert("start_day".into(), num_json(start_day));
        p.insert("duration_days".into(), num_json(duration_days));
        ScheduleTaskBuilder { draft: self.push(id, "ScheduleTask", p) }
    }

    pub fn model_link(&mut self, id: &str, path: &str, discipline: &str) -> ModelLinkBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("path".into(), JsonValue::String(path.to_string()));
        p.insert("discipline".into(), JsonValue::String(discipline.to_string()));
        ModelLinkBuilder { draft: self.push(id, "ModelLink", p) }
    }

    pub fn assembly_definition(&mut self, id: &str, name: &str, members: &[impl Into<EntityRef> + Clone]) -> AssemblyDefinitionBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("name".into(), JsonValue::String(name.to_string()));
        p.insert("members".into(), JsonValue::Array(members.iter().cloned().map(ref_json).collect()));
        AssemblyDefinitionBuilder { draft: self.push(id, "AssemblyDefinition", p) }
    }

    pub fn assembly_instance(&mut self, id: &str, definition: &Handle<kinds::AssemblyDefinition>, transform: [f64; 16]) -> AssemblyInstanceBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("definition".into(), ref_json(definition));
        p.insert("transform".into(), nums_json(&transform));
        AssemblyInstanceBuilder { draft: self.push(id, "AssemblyInstance", p) }
    }

    pub fn issue(&mut self, id: &str, title: &str, status: &str, entities: &[impl Into<EntityRef> + Clone]) -> IssueBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("title".into(), JsonValue::String(title.to_string()));
        p.insert("status".into(), JsonValue::String(status.to_string()));
        p.insert("entities".into(), JsonValue::Array(entities.iter().cloned().map(ref_json).collect()));
        IssueBuilder { draft: self.push(id, "Issue", p) }
    }

    pub fn shape(&mut self, id: &str, vertices: &[[f64; 3]], faces: JsonValue, face_ids: &[u32], edges: &[[u32; 2]]) -> ShapeBuilder<'_> {
        let mut p = BTreeMap::new();
        p.insert("vertices".into(), triples_json(vertices));
        p.insert("faces".into(), faces);
        p.insert("face_ids".into(), serde_json::json!(face_ids));
        let flat_edges: Vec<JsonValue> = edges.iter().flat_map(|e| [serde_json::json!(e[0]), serde_json::json!(e[1])]).collect();
        p.insert("edges".into(), JsonValue::Array(flat_edges));
        ShapeBuilder { draft: self.push(id, "Shape", p) }
    }

    /// Authors a trade-package extension entity (validated via `to_document_with_kinds` / `to_ops_json_with_kinds`).
    pub fn extension(&mut self, id: &str, kind: &str) -> ExtensionBuilder<'_> {
        ExtensionBuilder { draft: self.push(id, kind, BTreeMap::new()) }
    }

    /// Validates all drafts strictly against core kinds and builds a [`Document`].
    pub fn to_document(&self) -> Result<Document, SdkError> {
        self.to_document_with_kinds(&KindRegistry::core())
    }

    /// Validates all drafts strictly against `kinds` (core + trade packages) and builds a [`Document`].
    pub fn to_document_with_kinds(&self, kinds: &KindRegistry) -> Result<Document, SdkError> {
        let mut seen = HashSet::new();
        let mut doc = Document::new();
        let mut ids = Vec::with_capacity(self.drafts.len());

        for draft in &self.drafts {
            if draft.id.is_empty() {
                return Err(SdkError::EmptyId);
            }
            if !seen.insert(draft.id.as_str()) {
                return Err(SdkError::DuplicateId(draft.id.clone()));
            }
            kinds
                .check_author_create(&draft.kind, &[])
                .map_err(|e| SdkError::Schema(format!("{}: {e}", draft.id)))?;
            let id = EntityId::parse(&draft.id);
            doc.apply(Op::Create { id, kind: draft.kind.clone() })
                .map_err(|e| SdkError::Doc(format!("{}: {e}", draft.id)))?;
            doc.apply(Op::Set { id, key: "_name".into(), value: Value::Text(draft.id.clone()) })
                .map_err(|e| SdkError::Doc(format!("{}: {e}", draft.id)))?;
            doc.apply(Op::Set { id, key: "_schema".into(), value: Value::Num(4.0) })
                .map_err(|e| SdkError::Doc(format!("{}: {e}", draft.id)))?;
            for (k, jv) in &draft.props {
                if k.starts_with('_') {
                    return Err(SdkError::Schema(format!("{}: key `{k}` is reserved", draft.id)));
                }
                let val = json_to_value(jv).map_err(|e| SdkError::Schema(format!("{}.{k}: {e}", draft.id)))?;
                kinds
                    .check_author_set(&draft.kind, k, &val)
                    .map_err(|e| SdkError::Schema(format!("{}.{k}: {e}", draft.id)))?;
                doc.apply(Op::Set { id, key: k.clone(), value: val })
                    .map_err(|e| SdkError::Doc(format!("{}.{k}: {e}", draft.id)))?;
            }
            ids.push((draft.id.as_str(), id));
        }

        for (name, id) in ids {
            let ent = doc.get(id).expect("live entity");
            bim_schema::check_required_props(ent)
                .map_err(|e| SdkError::Schema(format!("{name}: {e}")))?;
            kinds
                .check_entity(&doc, ent)
                .map_err(|e| SdkError::Schema(format!("{name}: {e}")))?;
        }

        Ok(doc)
    }

    /// Validates all drafts strictly against core kinds and emits `"schema": 4` JSON ops.
    pub fn to_ops_json(&self) -> Result<String, SdkError> {
        self.to_ops_json_with_kinds(&KindRegistry::core())
    }

    /// Validates all drafts strictly against `kinds` and emits `"schema": 4` JSON ops.
    pub fn to_ops_json_with_kinds(&self, kinds: &KindRegistry) -> Result<String, SdkError> {
        let _ = self.to_document_with_kinds(kinds)?;
        let mut ops = Vec::with_capacity(self.drafts.len());
        for draft in &self.drafts {
            let mut props = Map::new();
            for (k, v) in &draft.props {
                props.insert(k.clone(), v.clone());
            }
            ops.push(serde_json::json!({
                "op": "create",
                "id": draft.id,
                "kind": draft.kind,
                "props": props,
            }));
        }
        let doc = serde_json::json!({
            "schema": 4,
            "ops": ops,
        });
        serde_json::to_string_pretty(&doc).map_err(|e| SdkError::Schema(e.to_string()))
    }

    /// Validates and applies this builder atomically to project directory `dir` using `BIM_BIN`
    /// (or `"bim"` on `PATH`). Initializes `dir` if `<dir>/doc.oplog` does not exist yet.
    pub fn apply_to_project(&self, dir: &Path) -> Result<(), SdkError> {
        let bin = std::env::var_os("BIM_BIN")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("bim"));
        self.apply_to_project_with_bin(dir, &bin)
    }

    /// Validates (using `<dir>/plugins/` if present) and applies atomically via `bim_bin`.
    pub fn apply_to_project_with_bin(&self, dir: &Path, bim_bin: &Path) -> Result<(), SdkError> {
        let kinds = KindRegistry::load(dir).map_err(|e| SdkError::Schema(e.to_string()))?;
        let ops_json = self.to_ops_json_with_kinds(&kinds)?;
        if !dir.join("doc.oplog").exists() {
            let status = std::process::Command::new(bim_bin)
                .arg("init")
                .arg(dir)
                .output()
                .map_err(|e| SdkError::Cli(format!("failed to invoke `{}`: {e}", bim_bin.display())))?;
            if !status.status.success() {
                return Err(SdkError::Cli(String::from_utf8_lossy(&status.stderr).trim().to_string()));
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!("bim-sdk-{}-{stamp}.json", std::process::id()));
        std::fs::write(&tmp, ops_json).map_err(|e| SdkError::Io(e.to_string()))?;
        let out = std::process::Command::new(bim_bin)
            .arg("apply")
            .arg(dir)
            .arg(&tmp)
            .output();
        let _ = std::fs::remove_file(&tmp);
        let output = out.map_err(|e| SdkError::Cli(format!("failed to invoke `{}`: {e}", bim_bin.display())))?;
        if !output.status.success() {
            return Err(SdkError::Cli(String::from_utf8_lossy(&output.stderr).trim().to_string()));
        }
        Ok(())
    }
}

fn json_to_value(v: &JsonValue) -> Result<Value, String> {
    match v {
        JsonValue::Null => Err("null is not a valid prop value (check for NaN/Inf)".to_string()),
        JsonValue::Bool(b) => Ok(Value::Bool(*b)),
        JsonValue::Number(n) => {
            let f = n.as_f64().ok_or_else(|| "number out of f64 range".to_string())?;
            if !f.is_finite() {
                return Err("number must be finite".to_string());
            }
            Ok(Value::Num(f))
        }
        JsonValue::String(s) => Ok(Value::Text(s.clone())),
        JsonValue::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(json_to_value(item)?);
            }
            Ok(Value::List(out))
        }
        JsonValue::Object(map) => {
            if map.len() == 1 {
                if let Some(JsonValue::String(r)) = map.get("ref") {
                    if !r.is_empty() {
                        return Ok(Value::Ref(EntityId::parse(r)));
                    }
                }
            }
            Err("object prop must be {\"ref\": \"<id>\"}".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_full_multi_element_building_and_validates() {
        let mut b = ProjectBuilder::new();
        b.site("S1").name("Oakridge").display_units(DisplayUnits::M).latitude(51.5).longitude(-0.1).earth_depth(2.0);
        let site = Handle::<kinds::Site>::new("S1");
        b.grading_pad("GP1", &site, 0.0, &rect_boundary(-2.0, -2.0, 10.0, 8.0)).batter_slope(1.5);
        let l0 = b.level("L0", 0.0).name("Ground").id();
        let l1 = b.level("L1", 3.0).name("First").id();
        let brick = b.material("M_BRICK", "Brick").density(1800.0).texture(Texture::Brick).base_color("#a5523b").cost_rate(120.0).id();
        let conc = b.material("M_CONC", "Concrete").density(2400.0).texture(Texture::Concrete).hatch_pattern(HatchPattern::Concrete).id();
        let timber = b.material("M_TIMBER", "Timber").density(600.0).texture(Texture::Wood).id();
        let wt = b.wall_type("WT_EXT").layer(0.1, &brick, LayerRole::Cladding).layer(0.15, &conc, LayerRole::Core).id();
        let p1 = b.phase("PH1", "Phase 1", 1.0).id();
        let t1 = b.schedule_task("T1", "1.1", "Superstructure", 0.0, 20.0).id();

        let w1 = b.wall("W1", &l0, [0.0, 0.0], [8.0, 0.0], 3.0, &wt).phase_created(&p1).wbs_task(&t1).id();
        b.wall("W2", &l0, [8.0, 0.0], [8.0, 6.0], 3.0, &wt).phase_created(&p1);
        b.wall("W3", &l0, [8.0, 6.0], [0.0, 6.0], 3.0, &wt).phase_created(&p1);
        b.wall("W4", &l0, [0.0, 6.0], [0.0, 0.0], 3.0, &wt).phase_created(&p1);
        b.opening("D1", &w1, OpeningKind::Door, 1.0, 0.0, 0.9, 2.1).swing(Swing::LeftIn).panel_style(PanelStyle::Solid).tag("D1");
        b.opening("WIN1", &w1, OpeningKind::Window, 4.0, 0.9, 1.4, 1.2).mullions(2, 1).lintel(true).tag("W1");
        b.slab("SL0", &l0, &rect_boundary(0.0, 0.0, 8.0, 6.0), 0.2).material(&conc);
        let roof = b.roof("R1", &l1).framing(RoofFraming::Rafters).gutter(true).ridge_cap(true).id();
        b.roof_plane("RP1", &roof, &rect_boundary(-0.3, -0.3, 8.3, 3.0), 0.5, std::f64::consts::FRAC_PI_2, 0.2).eave_elevation(0.0);
        b.chimney("CH1", &l0, [7.2, 5.2], 0.6, 0.6, &brick).height(5.0).flue_count(1).flashing(true);
        let st = b.stair("ST1", &l0, &l1).structure(StairStructure::WaistSlab).material(&timber).id();
        b.stair_flight("SF1", &st, [1.5, 2.0], 0.0, 1.0, 16, 0.26);
        let sys = b.mep_system("ELEC", "Power", MepService::Electrical, MepMedium::Electricity).id();
        let pnl = b.panelboard("PNL1", &sys, &l0, [0.5, 5.5, 1.5], 230.0, 100.0).phases(1).circuit_breaker_amps(100.0).id();
        let ld = b.port("LD1", &sys, PortKind::Sink).at(4.0, 5.0, 2.4).id();
        b.circuit("C1", &pnl, 230.0, &[&ld], &[1500.0], 2.5e-6, 1.68e-8, 12.0);
        b.space("SP1", &l0, [4.0, 3.0], "Living");

        let json_str = b.to_ops_json().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed["schema"], 4);
        assert!(parsed["ops"].as_array().unwrap().len() >= 18);
        let doc = b.to_document().unwrap();
        assert_eq!(doc.len(), parsed["ops"].as_array().unwrap().len());
    }

    #[test]
    fn rejects_invalid_inputs_strictly() {
        let mut bad_enum = ProjectBuilder::new();
        let l = bad_enum.level("L", 0.0).id();
        let m = bad_enum.material("M", "Brick").id();
        bad_enum.wall_type("WT").layer(0.2, &m, LayerRole::Core);
        let wt = Handle::<kinds::WallType>::new("WT");
        bad_enum.wall("W", &l, [0.0, 0.0], [3.0, 0.0], -1.0, &wt);
        assert!(bad_enum.to_ops_json().is_err());

        let mut bad_ref = ProjectBuilder::new();
        let l2 = bad_ref.level("L2", 0.0).id();
        let bogus_wt = Handle::<kinds::WallType>::new("L2");
        bad_ref.wall("W2", &l2, [0.0, 0.0], [3.0, 0.0], 3.0, &bogus_wt);
        assert!(bad_ref.to_ops_json().is_err());

        let mut bad_nan = ProjectBuilder::new();
        bad_nan.level("LN", f64::NAN);
        assert!(bad_nan.to_ops_json().is_err());
    }
}
