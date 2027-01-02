//! Typed fluent entity builders covering all authorable core kinds and extension kinds.

use std::collections::BTreeMap;

use serde_json::{json, Value as JsonValue};

use crate::types::{
    kinds, Color, DisplayUnits, EntityRef, GridBubbles, Handle, HatchPattern, LandingSupport,
    LayerRole, MepService, PanelStyle, RailingSide, RoofFraming, SectionDir, StairStructure, Swing,
    Texture,
};

#[derive(Debug, Clone)]
pub(crate) struct EntityDraft {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) props: BTreeMap<String, JsonValue>,
}

pub(crate) fn ref_json(r: impl Into<EntityRef>) -> JsonValue {
    json!({ "ref": r.into().0 })
}

pub(crate) fn num_json(x: f64) -> JsonValue {
    serde_json::Number::from_f64(x).map_or_else(|| json!(null), JsonValue::Number)
}

pub(crate) fn pairs_json(pts: &[[f64; 2]]) -> JsonValue {
    let mut flat = Vec::with_capacity(pts.len() * 2);
    for &[x, y] in pts {
        flat.push(num_json(x));
        flat.push(num_json(y));
    }
    JsonValue::Array(flat)
}

pub(crate) fn triples_json(pts: &[[f64; 3]]) -> JsonValue {
    let mut flat = Vec::with_capacity(pts.len() * 3);
    for &[x, y, z] in pts {
        flat.push(num_json(x));
        flat.push(num_json(y));
        flat.push(num_json(z));
    }
    JsonValue::Array(flat)
}

pub(crate) fn nums_json(xs: &[f64]) -> JsonValue {
    JsonValue::Array(xs.iter().copied().map(num_json).collect())
}

pub(crate) fn color_json(c: impl Into<Color>) -> JsonValue {
    match c.into() {
        Color::Css(s) => JsonValue::String(s),
        Color::Rgb(rgb) => nums_json(&rgb),
        Color::Rgba(rgba) => nums_json(&rgba),
    }
}

/// Shared lifecycle prop setters available on every physical element builder.
macro_rules! impl_lifecycle {
    ($name:ident) => {
        impl $name<'_> {
            pub fn phase_created(&mut self, phase: &Handle<kinds::Phase>) -> &mut Self {
                self.set("phase_created", ref_json(phase))
            }
            pub fn phase_demolished(&mut self, phase: &Handle<kinds::Phase>) -> &mut Self {
                self.set("phase_demolished", ref_json(phase))
            }
            pub fn design_option(&mut self, opt: &Handle<kinds::DesignOption>) -> &mut Self {
                self.set("design_option", ref_json(opt))
            }
            pub fn wbs_task(&mut self, task: &Handle<kinds::ScheduleTask>) -> &mut Self {
                self.set("wbs_task", ref_json(task))
            }
        }
    };
}

macro_rules! define_builder {
    ($name:ident, $marker:ty) => {
        pub struct $name<'a> {
            pub(crate) draft: &'a mut EntityDraft,
        }
        impl $name<'_> {
            #[allow(dead_code)]
            fn set(&mut self, key: &str, value: JsonValue) -> &mut Self {
                self.draft.props.insert(key.to_string(), value);
                self
            }
            /// Returns the typed handle for this entity.
            pub fn id(&self) -> Handle<$marker> {
                Handle::new(self.draft.id.clone())
            }
        }
    };
    ($name:ident, $marker:ty, physical: true) => {
        define_builder!($name, $marker);
        impl_lifecycle!($name);
    };
}

define_builder!(SiteBuilder, kinds::Site);
impl SiteBuilder<'_> {
    pub fn name(&mut self, v: &str) -> &mut Self { self.set("name", json!(v)) }
    pub fn ground_elevation(&mut self, v: f64) -> &mut Self { self.set("ground_elevation", num_json(v)) }
    pub fn true_north_angle(&mut self, v: f64) -> &mut Self { self.set("true_north_angle", num_json(v)) }
    pub fn display_units(&mut self, v: DisplayUnits) -> &mut Self { self.set("display_units", json!(v.as_str())) }
    pub fn crs(&mut self, v: &str) -> &mut Self { self.set("crs", json!(v)) }
    pub fn survey_point(&mut self, v: [f64; 3]) -> &mut Self { self.set("survey_point", nums_json(&v)) }
    pub fn project_base_point(&mut self, v: [f64; 4]) -> &mut Self { self.set("project_base_point", nums_json(&v)) }
    pub fn latitude(&mut self, v: f64) -> &mut Self { self.set("latitude", num_json(v)) }
    pub fn longitude(&mut self, v: f64) -> &mut Self { self.set("longitude", num_json(v)) }
    pub fn terrain(&mut self, vertices: &[[f64; 3]], triangles: &[[u32; 3]]) -> &mut Self {
        let tris: Vec<JsonValue> = triangles
            .iter()
            .flat_map(|t| t.iter().map(|&i| json!(i)))
            .collect();
        self.set("terrain_vertices", triples_json(vertices));
        self.set("terrain_triangles", JsonValue::Array(tris))
    }
    pub fn earth_depth(&mut self, v: f64) -> &mut Self { self.set("earth_depth", num_json(v)) }
    pub fn material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("material", ref_json(m)) }
}

define_builder!(GradingPadBuilder, kinds::GradingPad, physical: true);
impl GradingPadBuilder<'_> {
    pub fn batter_slope(&mut self, v: f64) -> &mut Self { self.set("batter_slope", num_json(v)) }
}

define_builder!(LevelBuilder, kinds::Level);
impl LevelBuilder<'_> {
    pub fn name(&mut self, v: &str) -> &mut Self { self.set("name", json!(v)) }
}

define_builder!(MaterialBuilder, kinds::Material);
impl MaterialBuilder<'_> {
    pub fn density(&mut self, v: f64) -> &mut Self { self.set("density", num_json(v)) }
    pub fn conductivity(&mut self, v: f64) -> &mut Self { self.set("conductivity", num_json(v)) }
    pub fn elastic_modulus(&mut self, v: f64) -> &mut Self { self.set("E", num_json(v)) }
    pub fn shear_modulus(&mut self, v: f64) -> &mut Self { self.set("G", num_json(v)) }
    pub fn fy(&mut self, v: f64) -> &mut Self { self.set("fy", num_json(v)) }
    pub fn fc(&mut self, v: f64) -> &mut Self { self.set("fc", num_json(v)) }
    pub fn bearing_capacity(&mut self, v: f64) -> &mut Self { self.set("bearing_capacity", num_json(v)) }
    pub fn embodied_carbon(&mut self, v: f64) -> &mut Self { self.set("embodied_carbon", num_json(v)) }
    pub fn cost_rate(&mut self, v: f64) -> &mut Self { self.set("cost_rate", num_json(v)) }
    pub fn acoustic_rw(&mut self, v: f64) -> &mut Self { self.set("acoustic_rw", num_json(v)) }
    pub fn solar_absorptance(&mut self, v: f64) -> &mut Self { self.set("solar_absorptance", num_json(v)) }
    pub fn shgc(&mut self, v: f64) -> &mut Self { self.set("shgc", num_json(v)) }
    pub fn join_priority(&mut self, v: f64) -> &mut Self { self.set("join_priority", num_json(v)) }
    pub fn base_color(&mut self, c: impl Into<Color>) -> &mut Self { self.set("base_color", color_json(c)) }
    pub fn roughness(&mut self, v: f64) -> &mut Self { self.set("roughness", num_json(v)) }
    pub fn metallic(&mut self, v: f64) -> &mut Self { self.set("metallic", num_json(v)) }
    pub fn transmission(&mut self, v: f64) -> &mut Self { self.set("transmission", num_json(v)) }
    pub fn texture(&mut self, t: Texture) -> &mut Self { self.set("texture", json!(t.as_str())) }
    pub fn texture_scale(&mut self, v: f64) -> &mut Self { self.set("texture_scale", num_json(v)) }
    pub fn hatch_pattern(&mut self, h: HatchPattern) -> &mut Self { self.set("hatch_pattern", json!(h.as_str())) }
    pub fn cut_color(&mut self, c: impl Into<Color>) -> &mut Self { self.set("cut_color", color_json(c)) }
}

define_builder!(WallTypeBuilder, kinds::WallType);
impl WallTypeBuilder<'_> {
    /// Appends one parallel `(thickness, material, role)` layer (interior → exterior, left-to-right along wall direction).
    pub fn layer(&mut self, thickness: f64, material: &Handle<kinds::Material>, role: LayerRole) -> &mut Self {
        let lt = self.draft.props.entry("layer_thickness".to_string()).or_insert_with(|| json!([]));
        if let JsonValue::Array(arr) = lt {
            arr.push(num_json(thickness));
        }
        let lm = self.draft.props.entry("layer_material".to_string()).or_insert_with(|| json!([]));
        if let JsonValue::Array(arr) = lm {
            arr.push(ref_json(material));
        }
        let lr = self.draft.props.entry("layer_role".to_string()).or_insert_with(|| json!([]));
        if let JsonValue::Array(arr) = lr {
            arr.push(json!(role.as_str()));
        }
        self
    }
}

define_builder!(WallBuilder, kinds::Wall, physical: true);
impl WallBuilder<'_> {
    pub fn base_offset(&mut self, v: f64) -> &mut Self { self.set("base_offset", num_json(v)) }
    pub fn arc_bulge(&mut self, v: f64) -> &mut Self { self.set("arc_bulge", num_json(v)) }
    pub fn slant_angle(&mut self, v: f64) -> &mut Self { self.set("slant_angle", num_json(v)) }
    pub fn top_profile(&mut self, pts: &[[f64; 2]]) -> &mut Self { self.set("top_profile", pairs_json(pts)) }
    pub fn top_attach(&mut self, roofs: &[&Handle<kinds::Roof>]) -> &mut Self {
        self.set("top_attach", JsonValue::Array(roofs.iter().map(|r| ref_json(*r)).collect()))
    }
    pub fn grid_a(&mut self, g: &Handle<kinds::Grid>) -> &mut Self { self.set("grid_a", ref_json(g)) }
    pub fn grid_b(&mut self, g: &Handle<kinds::Grid>) -> &mut Self { self.set("grid_b", ref_json(g)) }
    pub fn fire_rating(&mut self, v: &str) -> &mut Self { self.set("fire_rating", json!(v)) }
    pub fn finish_left(&mut self, p: &Handle<kinds::Product>) -> &mut Self { self.set("finish_left", ref_json(p)) }
    pub fn finish_right(&mut self, p: &Handle<kinds::Product>) -> &mut Self { self.set("finish_right", ref_json(p)) }
}

define_builder!(OpeningBuilder, kinds::Opening, physical: true);
impl OpeningBuilder<'_> {
    pub fn tag(&mut self, v: &str) -> &mut Self { self.set("tag", json!(v)) }
    pub fn product(&mut self, p: &Handle<kinds::Product>) -> &mut Self { self.set("product", ref_json(p)) }
    pub fn swing(&mut self, v: Swing) -> &mut Self { self.set("swing", json!(v.as_str())) }
    pub fn open_angle(&mut self, v: f64) -> &mut Self { self.set("open_angle", num_json(v)) }
    pub fn panel_style(&mut self, v: PanelStyle) -> &mut Self { self.set("panel_style", json!(v.as_str())) }
    pub fn glazing_ratio(&mut self, v: f64) -> &mut Self { self.set("glazing_ratio", num_json(v)) }
    pub fn casement_sash(&mut self, v: bool) -> &mut Self { self.set("casement_sash", json!(v)) }
    pub fn mullions(&mut self, x: u32, y: u32) -> &mut Self {
        self.set("mullions_x", json!(x));
        self.set("mullions_y", json!(y))
    }
    pub fn frame_width(&mut self, v: f64) -> &mut Self { self.set("frame_width", num_json(v)) }
    pub fn frame_depth(&mut self, v: f64) -> &mut Self { self.set("frame_depth", num_json(v)) }
    pub fn sill_projection(&mut self, v: f64) -> &mut Self { self.set("sill_projection", num_json(v)) }
    pub fn sill_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("sill_material", ref_json(m)) }
    pub fn lintel(&mut self, v: bool) -> &mut Self { self.set("lintel", json!(v)) }
    pub fn lintel_height(&mut self, v: f64) -> &mut Self { self.set("lintel_height", num_json(v)) }
    pub fn lintel_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("lintel_material", ref_json(m)) }
    pub fn frame_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("frame_material", ref_json(m)) }
    pub fn leaf_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("leaf_material", ref_json(m)) }
    pub fn glass_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("glass_material", ref_json(m)) }
    pub fn fire_rating(&mut self, v: &str) -> &mut Self { self.set("fire_rating", json!(v)) }
}

define_builder!(SlabBuilder, kinds::Slab, physical: true);
impl SlabBuilder<'_> {
    pub fn slope(&mut self, v: f64) -> &mut Self { self.set("slope", num_json(v)) }
    pub fn slope_angle(&mut self, v: f64) -> &mut Self { self.set("slope_angle", num_json(v)) }
    pub fn vertex_z_offsets(&mut self, v: &[f64]) -> &mut Self { self.set("vertex_z_offsets", nums_json(v)) }
    pub fn material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("material", ref_json(m)) }
    pub fn fire_rating(&mut self, v: &str) -> &mut Self { self.set("fire_rating", json!(v)) }
    pub fn finish_top(&mut self, p: &Handle<kinds::Product>) -> &mut Self { self.set("finish_top", ref_json(p)) }
    pub fn finish_bottom(&mut self, p: &Handle<kinds::Product>) -> &mut Self { self.set("finish_bottom", ref_json(p)) }
}

define_builder!(SlabOpeningBuilder, kinds::SlabOpening, physical: true);

define_builder!(CurtainWallBuilder, kinds::CurtainWall, physical: true);
impl CurtainWallBuilder<'_> {
    pub fn mullion_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("mullion_material", ref_json(m)) }
    pub fn glass_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("glass_material", ref_json(m)) }
}

define_builder!(StairBuilder, kinds::Stair, physical: true);
impl StairBuilder<'_> {
    pub fn structure(&mut self, v: StairStructure) -> &mut Self { self.set("structure", json!(v.as_str())) }
    pub fn waist_thickness(&mut self, v: f64) -> &mut Self { self.set("waist_thickness", num_json(v)) }
    pub fn material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("material", ref_json(m)) }
}

define_builder!(StairFlightBuilder, kinds::StairFlight, physical: true);
impl StairFlightBuilder<'_> {
    pub fn z(&mut self, v: f64) -> &mut Self { self.set("z", num_json(v)) }
    pub fn riser_height(&mut self, v: f64) -> &mut Self { self.set("riser_height", num_json(v)) }
}

define_builder!(StairLandingBuilder, kinds::StairLanding, physical: true);
impl StairLandingBuilder<'_> {
    pub fn support(&mut self, v: LandingSupport) -> &mut Self { self.set("support", json!(v.as_str())) }
}

define_builder!(RailingBuilder, kinds::Railing, physical: true);
impl RailingBuilder<'_> {
    pub fn level(&mut self, l: &Handle<kinds::Level>) -> &mut Self { self.set("level", ref_json(l)) }
    pub fn path(&mut self, pts: &[[f64; 3]]) -> &mut Self { self.set("path", triples_json(pts)) }
    pub fn stair(&mut self, s: &Handle<kinds::Stair>) -> &mut Self { self.set("stair", ref_json(s)) }
    pub fn side(&mut self, v: RailingSide) -> &mut Self { self.set("side", json!(v.as_str())) }
    pub fn post_spacing(&mut self, v: f64) -> &mut Self { self.set("post_spacing", num_json(v)) }
    pub fn rail_radius(&mut self, v: f64) -> &mut Self { self.set("rail_radius", num_json(v)) }
    pub fn material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("material", ref_json(m)) }
}

define_builder!(RampBuilder, kinds::Ramp, physical: true);
impl RampBuilder<'_> {
    pub fn material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("material", ref_json(m)) }
}

define_builder!(RoofBuilder, kinds::Roof, physical: true);
impl RoofBuilder<'_> {
    pub fn covering(&mut self, p: &Handle<kinds::Product>) -> &mut Self { self.set("covering", ref_json(p)) }
    pub fn material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("material", ref_json(m)) }
    pub fn fascia_depth(&mut self, v: f64) -> &mut Self { self.set("fascia_depth", num_json(v)) }
    pub fn soffit_width(&mut self, v: f64) -> &mut Self { self.set("soffit_width", num_json(v)) }
    pub fn bargeboard_depth(&mut self, v: f64) -> &mut Self { self.set("bargeboard_depth", num_json(v)) }
    pub fn gutter(&mut self, v: bool) -> &mut Self { self.set("gutter", json!(v)) }
    pub fn ridge_cap(&mut self, v: bool) -> &mut Self { self.set("ridge_cap", json!(v)) }
    pub fn downpipe(&mut self, v: bool) -> &mut Self { self.set("downpipe", json!(v)) }
    pub fn fascia_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("fascia_material", ref_json(m)) }
    pub fn soffit_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("soffit_material", ref_json(m)) }
    pub fn gutter_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("gutter_material", ref_json(m)) }
    pub fn framing(&mut self, v: RoofFraming) -> &mut Self { self.set("framing", json!(v.as_str())) }
    pub fn rafter_spacing(&mut self, v: f64) -> &mut Self { self.set("rafter_spacing", num_json(v)) }
    pub fn rafter_depth(&mut self, v: f64) -> &mut Self { self.set("rafter_depth", num_json(v)) }
    pub fn framing_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("framing_material", ref_json(m)) }
}

define_builder!(RoofPlaneBuilder, kinds::RoofPlane, physical: true);
impl RoofPlaneBuilder<'_> {
    pub fn eave_elevation(&mut self, v: f64) -> &mut Self { self.set("eave_elevation", num_json(v)) }
    pub fn ridge_elevation(&mut self, v: f64) -> &mut Self { self.set("ridge_elevation", num_json(v)) }
    pub fn anchor_edge(&mut self, v: u32) -> &mut Self { self.set("anchor_edge", json!(v)) }
    pub fn vault_radius(&mut self, v: f64) -> &mut Self { self.set("vault_radius", num_json(v)) }
}

define_builder!(RoofOpeningBuilder, kinds::RoofOpening, physical: true);

define_builder!(ChimneyBuilder, kinds::Chimney, physical: true);
impl ChimneyBuilder<'_> {
    pub fn top(&mut self, l: &Handle<kinds::Level>) -> &mut Self { self.set("top", ref_json(l)) }
    pub fn height(&mut self, v: f64) -> &mut Self { self.set("height", num_json(v)) }
    pub fn coping_overhang(&mut self, v: f64) -> &mut Self { self.set("coping_overhang", num_json(v)) }
    pub fn flue_count(&mut self, v: u32) -> &mut Self { self.set("flue_count", json!(v)) }
    pub fn flashing(&mut self, v: bool) -> &mut Self { self.set("flashing", json!(v)) }
    pub fn coping_material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("coping_material", ref_json(m)) }
}

define_builder!(FoundationBuilder, kinds::Foundation, physical: true);
impl FoundationBuilder<'_> {
    pub fn stepped(&mut self, v: bool) -> &mut Self { self.set("stepped", json!(v)) }
    pub fn material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("material", ref_json(m)) }
}

define_builder!(ColumnBuilder, kinds::Column, physical: true);

define_builder!(BeamBuilder, kinds::Beam, physical: true);
impl BeamBuilder<'_> {
    pub fn z_offset(&mut self, v: f64) -> &mut Self { self.set("z_offset", num_json(v)) }
}

define_builder!(SupportBuilder, kinds::Support, physical: true);

define_builder!(PointLoadBuilder, kinds::PointLoad);
impl PointLoadBuilder<'_> {
    pub fn at(&mut self, x: f64, y: f64, z: f64) -> &mut Self {
        self.set("x", num_json(x));
        self.set("y", num_json(y));
        self.set("z", num_json(z))
    }
    pub fn snap_to(&mut self, target: impl Into<EntityRef>, t: f64) -> &mut Self {
        self.set("snap_to", ref_json(target));
        self.set("t", num_json(t))
    }
}

define_builder!(LineLoadBuilder, kinds::LineLoad);
impl LineLoadBuilder<'_> {
    pub fn host(&mut self, target: impl Into<EntityRef>) -> &mut Self { self.set("host", ref_json(target)) }
    pub fn endpoints(&mut self, a: [f64; 3], b: [f64; 3]) -> &mut Self {
        self.set("x1", num_json(a[0]));
        self.set("y1", num_json(a[1]));
        self.set("z1", num_json(a[2]));
        self.set("x2", num_json(b[0]));
        self.set("y2", num_json(b[1]));
        self.set("z2", num_json(b[2]))
    }
}

define_builder!(AreaLoadBuilder, kinds::AreaLoad);
define_builder!(LoadCombinationBuilder, kinds::LoadCombination);

define_builder!(SpaceBuilder, kinds::Space, physical: true);
impl SpaceBuilder<'_> {
    pub fn use_kind(&mut self, v: &str) -> &mut Self { self.set("use", json!(v)) }
}

define_builder!(FurnitureBuilder, kinds::Furniture, physical: true);
impl FurnitureBuilder<'_> {
    pub fn z_offset(&mut self, v: f64) -> &mut Self { self.set("z_offset", num_json(v)) }
    pub fn size(&mut self, s: [f64; 3]) -> &mut Self { self.set("size", nums_json(&s)) }
}

define_builder!(ProductBuilder, kinds::Product);
impl ProductBuilder<'_> {
    pub fn material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("material", ref_json(m)) }
    pub fn geometry_template(&mut self, v: &str) -> &mut Self { self.set("geometry_template", json!(v)) }
    pub fn geometry_params(&mut self, v: &str) -> &mut Self { self.set("geometry_params", json!(v)) }
    pub fn geometry_parts(&mut self, v: &str) -> &mut Self { self.set("geometry_parts", json!(v)) }
    pub fn plan_symbol(&mut self, v: &str) -> &mut Self { self.set("plan_symbol", json!(v)) }
    pub fn ext_num(&mut self, key: &str, v: f64) -> &mut Self { self.set(key, num_json(v)) }
    pub fn ext_text(&mut self, key: &str, v: &str) -> &mut Self { self.set(key, json!(v)) }
    pub fn ext_bool(&mut self, key: &str, v: bool) -> &mut Self { self.set(key, json!(v)) }
    pub fn ext_list_num(&mut self, key: &str, v: &[f64]) -> &mut Self { self.set(key, nums_json(v)) }
}

define_builder!(GridBuilder, kinds::Grid);
impl GridBuilder<'_> {
    pub fn bubbles(&mut self, v: GridBubbles) -> &mut Self { self.set("bubbles", json!(v.as_str())) }
}

define_builder!(PointBuilder, kinds::Point);
impl PointBuilder<'_> {
    pub fn z(&mut self, v: f64) -> &mut Self { self.set("z", num_json(v)) }
}

define_builder!(ConstraintBuilder, kinds::Constraint);
impl ConstraintBuilder<'_> {
    pub fn b(&mut self, target: impl Into<EntityRef>) -> &mut Self { self.set("b", ref_json(target)) }
    pub fn value(&mut self, v: f64) -> &mut Self { self.set("value", num_json(v)) }
    pub fn expr(&mut self, v: &str) -> &mut Self { self.set("expr", json!(v)) }
}

define_builder!(DimensionBuilder, kinds::Dimension);
impl DimensionBuilder<'_> {
    pub fn between(&mut self, a: impl Into<EntityRef>, b: impl Into<EntityRef>) -> &mut Self {
        self.set("a", ref_json(a));
        self.set("b", ref_json(b))
    }
    pub fn offset(&mut self, v: f64) -> &mut Self { self.set("offset", num_json(v)) }
    pub fn chain(&mut self, pts: &[&Handle<kinds::Point>]) -> &mut Self {
        self.set("chain", JsonValue::Array(pts.iter().map(|p| ref_json(*p)).collect()))
    }
}

define_builder!(SectionMarkerBuilder, kinds::SectionMarker);
impl SectionMarkerBuilder<'_> {
    pub fn direction(&mut self, v: SectionDir) -> &mut Self { self.set("direction", json!(v.as_str())) }
    pub fn sheet_ref(&mut self, v: &str) -> &mut Self { self.set("sheet_ref", json!(v)) }
    pub fn view(&mut self, v: &str) -> &mut Self { self.set("view", json!(v)) }
}

define_builder!(DetailMarkerBuilder, kinds::DetailMarker);
impl DetailMarkerBuilder<'_> {
    pub fn scale(&mut self, v: f64) -> &mut Self { self.set("scale", num_json(v)) }
    pub fn sheet_ref(&mut self, v: &str) -> &mut Self { self.set("sheet_ref", json!(v)) }
}

define_builder!(MepSystemBuilder, kinds::MepSystem);
impl MepSystemBuilder<'_> {
    pub fn density(&mut self, v: f64) -> &mut Self { self.set("density", num_json(v)) }
    pub fn viscosity(&mut self, v: f64) -> &mut Self { self.set("viscosity", num_json(v)) }
}

define_builder!(PortBuilder, kinds::Port, physical: true);
impl PortBuilder<'_> {
    pub fn at(&mut self, x: f64, y: f64, z: f64) -> &mut Self {
        self.set("x", num_json(x));
        self.set("y", num_json(y));
        self.set("z", num_json(z))
    }
    pub fn flow(&mut self, v: f64) -> &mut Self { self.set("flow", num_json(v)) }
    pub fn pressure(&mut self, v: f64) -> &mut Self { self.set("pressure", num_json(v)) }
}

define_builder!(SegmentBuilder, kinds::Segment, physical: true);
impl SegmentBuilder<'_> {
    pub fn diameter(&mut self, v: f64) -> &mut Self { self.set("diameter", num_json(v)) }
    pub fn rect_size(&mut self, width: f64, height: f64) -> &mut Self {
        self.set("width", num_json(width));
        self.set("height", num_json(height))
    }
    pub fn waypoints(&mut self, pts: &[[f64; 3]]) -> &mut Self { self.set("waypoints", triples_json(pts)) }
    pub fn slope(&mut self, v: f64) -> &mut Self { self.set("slope", num_json(v)) }
    pub fn inverts(&mut self, start: f64, end: f64) -> &mut Self {
        self.set("invert_start", num_json(start));
        self.set("invert_end", num_json(end))
    }
    pub fn fittings(&mut self, list: &[&str]) -> &mut Self { self.set("fittings", json!(list)) }
    pub fn minor_k(&mut self, v: f64) -> &mut Self { self.set("minor_k", num_json(v)) }
    pub fn service(&mut self, s: MepService) -> &mut Self { self.set("service", json!(s.as_str())) }
    pub fn material(&mut self, m: &Handle<kinds::Material>) -> &mut Self { self.set("material", ref_json(m)) }
}

define_builder!(PanelboardBuilder, kinds::Panelboard, physical: true);
impl PanelboardBuilder<'_> {
    pub fn demand_factor(&mut self, v: f64) -> &mut Self { self.set("demand_factor", num_json(v)) }
    pub fn phases(&mut self, v: u8) -> &mut Self { self.set("phases", json!(v)) }
    pub fn circuit_breaker_amps(&mut self, v: f64) -> &mut Self { self.set("circuit_breaker_amps", num_json(v)) }
}

define_builder!(CircuitBuilder, kinds::Circuit);
define_builder!(PhaseBuilder, kinds::Phase);

define_builder!(DesignOptionBuilder, kinds::DesignOption);
impl DesignOptionBuilder<'_> {
    pub fn is_primary(&mut self, v: bool) -> &mut Self { self.set("is_primary", json!(v)) }
}

define_builder!(ScheduleTaskBuilder, kinds::ScheduleTask);
impl ScheduleTaskBuilder<'_> {
    pub fn predecessors(&mut self, preds: &[&Handle<kinds::ScheduleTask>]) -> &mut Self {
        self.set("predecessors", JsonValue::Array(preds.iter().map(|p| ref_json(*p)).collect()))
    }
}

define_builder!(ModelLinkBuilder, kinds::ModelLink, physical: true);
impl ModelLinkBuilder<'_> {
    pub fn transform(&mut self, m: [f64; 16]) -> &mut Self { self.set("transform", nums_json(&m)) }
    pub fn active(&mut self, v: bool) -> &mut Self { self.set("active", json!(v)) }
}

define_builder!(AssemblyDefinitionBuilder, kinds::AssemblyDefinition);
define_builder!(AssemblyInstanceBuilder, kinds::AssemblyInstance, physical: true);
impl AssemblyInstanceBuilder<'_> {
    pub fn level(&mut self, l: &Handle<kinds::Level>) -> &mut Self { self.set("level", ref_json(l)) }
    pub fn overrides(&mut self, list: &[&str]) -> &mut Self { self.set("overrides", json!(list)) }
}

define_builder!(IssueBuilder, kinds::Issue);
impl IssueBuilder<'_> {
    pub fn bcf_type(&mut self, v: &str) -> &mut Self { self.set("bcf_type", json!(v)) }
    pub fn bcf_date(&mut self, v: &str) -> &mut Self { self.set("bcf_date", json!(v)) }
    pub fn bcf_author(&mut self, v: &str) -> &mut Self { self.set("bcf_author", json!(v)) }
    pub fn bcf_description(&mut self, v: &str) -> &mut Self { self.set("bcf_description", json!(v)) }
    pub fn bcf_labels(&mut self, list: &[&str]) -> &mut Self { self.set("bcf_labels", json!(list)) }
    pub fn bcf_comments(&mut self, list: JsonValue) -> &mut Self { self.set("bcf_comments", list) }
    pub fn bcf_viewpoints(&mut self, list: JsonValue) -> &mut Self { self.set("bcf_viewpoints", list) }
}

define_builder!(ShapeBuilder, kinds::Shape, physical: true);
impl ShapeBuilder<'_> {
    pub fn transform(&mut self, m: [f64; 16]) -> &mut Self { self.set("transform", nums_json(&m)) }
    pub fn level(&mut self, l: &Handle<kinds::Level>) -> &mut Self { self.set("level", ref_json(l)) }
    pub fn face_materials(&mut self, mats: &[&Handle<kinds::Material>]) -> &mut Self {
        self.set("face_materials", JsonValue::Array(mats.iter().map(|m| ref_json(*m)).collect()))
    }
    pub fn classification(&mut self, v: &str) -> &mut Self { self.set("classification", json!(v)) }
}

define_builder!(ExtensionBuilder, kinds::Extension);
impl ExtensionBuilder<'_> {
    pub fn num(&mut self, key: &str, v: f64) -> &mut Self { self.set(key, num_json(v)) }
    pub fn text(&mut self, key: &str, v: &str) -> &mut Self { self.set(key, json!(v)) }
    pub fn flag(&mut self, key: &str, v: bool) -> &mut Self { self.set(key, json!(v)) }
    pub fn reference(&mut self, key: &str, target: impl Into<EntityRef>) -> &mut Self {
        self.set(key, ref_json(target))
    }
    pub fn list(&mut self, key: &str, values: JsonValue) -> &mut Self { self.set(key, values) }
}
