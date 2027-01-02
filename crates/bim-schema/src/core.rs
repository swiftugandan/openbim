//! Built-in strict typed schema registry covering all 55 core entity kinds (spec/schema.md,
//! spec/sketch.md, spec/catalogs.md).
//!
//! 54 core kinds have strictly closed prop schemas; `Product` validates its declared props
//! strictly and additionally accepts an open typed manufacturer extension bag (`Num | Text | Bool |
//! List[Num]`, finite-checked), while rejecting material-only optical/physical/drafting props so
//! `Material` remains their single source of truth.

use bim_doc::{Document, Entity, EntityId, Value};

use crate::{PropType, SchemaError};

/// Kinds that are materialized solely by the kernel and may never be authored by users.
pub const KERNEL_ONLY_KINDS: [&str; 2] = ["ConflictDiagnostic", "GeometryDiagnostic"];

/// True if `kind` is kernel-materialized (`ConflictDiagnostic` or `GeometryDiagnostic`).
pub fn is_kernel_only(kind: &str) -> bool {
    KERNEL_ONLY_KINDS.contains(&kind)
}

/// Optical, procedural PBR, drafting, sustainability, cost, join, and physical props that live
/// exclusively on `Material` entities (never directly on `Product`).
pub const MATERIAL_ONLY_PROPS: [&str; 23] = [
    "E",
    "G",
    "acoustic_rw",
    "base_color",
    "bearing_capacity",
    "color",
    "colour",
    "conductivity",
    "cost_rate",
    "cut_color",
    "density",
    "embodied_carbon",
    "fc",
    "fy",
    "hatch_pattern",
    "join_priority",
    "metallic",
    "roughness",
    "shgc",
    "solar_absorptance",
    "texture",
    "texture_scale",
    "transmission",
];

/// Detailed type and constraint specification for a core entity prop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldType {
    /// Finite `Num`, with optional lower/upper bounds and integer restriction.
    Num {
        min: Option<f64>,
        max: Option<f64>,
        min_exclusive: bool,
        integer: bool,
    },
    /// Finite `Num` restricted to an explicit set of discrete numbers (e.g. `1` or `3` phases).
    NumEnum { allowed: &'static [f64] },
    /// `Text`, with optional allowed enum values and non-empty check.
    Text {
        allowed: Option<&'static [&'static str]>,
        non_empty: bool,
    },
    /// `Bool`.
    Bool,
    /// `Ref` whose target kind (when present in the document) must be in `targets` (empty = any).
    Ref { targets: &'static [&'static str] },
    /// `List[Num]` of finite numbers with optional length, modulo, and per-element bounds.
    ListNum {
        min_len: Option<usize>,
        max_len: Option<usize>,
        modulo: Option<usize>,
        min: Option<f64>,
        max: Option<f64>,
        integer: bool,
    },
    /// `List[Text]` with optional allowed enum values per element.
    ListText { allowed: Option<&'static [&'static str]> },
    /// `List[Ref]` whose target kinds (when present) must be in `targets` (empty = any).
    ListRef { targets: &'static [&'static str] },
    /// Colour value: CSS string (`Text`) or linear `[r, g, b]` / `[r, g, b, a]` in `0..=1`.
    Color,
    /// `Shape.faces`: nested `List[List[List[Num]]]` of finite non-negative integer vertex indices.
    ShapeFaces,
    /// Structured list whose elements may be nested lists/scalars/refs (finite-checked for numbers).
    AnyList,
}

impl FieldType {
    /// Coarse [`PropType`] corresponding to this field type (for display/error reporting).
    pub fn prop_type(self) -> PropType {
        match self {
            FieldType::Num { .. } | FieldType::NumEnum { .. } => PropType::Num,
            FieldType::Text { .. } | FieldType::Color => PropType::Text,
            FieldType::Bool => PropType::Bool,
            FieldType::Ref { .. } => PropType::Ref,
            FieldType::ListNum { .. }
            | FieldType::ListText { .. }
            | FieldType::ListRef { .. }
            | FieldType::ShapeFaces
            | FieldType::AnyList => PropType::List,
        }
    }

    /// Allowed `Ref` target kinds if this is a `Ref` or `ListRef` field (empty slice means any).
    pub fn ref_targets(self) -> Option<&'static [&'static str]> {
        match self {
            FieldType::Ref { targets } | FieldType::ListRef { targets } => Some(targets),
            _ => None,
        }
    }
}

/// Declaration of one prop on a core entity kind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PropSpec {
    pub name: &'static str,
    pub field: FieldType,
    pub required: bool,
}

/// Complete typed schema definition for one core entity kind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoreKindSpec {
    pub name: &'static str,
    pub closed: bool,
    pub physical: bool,
    pub kernel_only: bool,
    pub props: &'static [PropSpec],
}

const fn req(name: &'static str, field: FieldType) -> PropSpec {
    PropSpec { name, field, required: true }
}

const fn opt(name: &'static str, field: FieldType) -> PropSpec {
    PropSpec { name, field, required: false }
}

const NUM: FieldType = FieldType::Num { min: None, max: None, min_exclusive: false, integer: false };
const NUM_GE0: FieldType = FieldType::Num { min: Some(0.0), max: None, min_exclusive: false, integer: false };
const NUM_GT0: FieldType = FieldType::Num { min: Some(0.0), max: None, min_exclusive: true, integer: false };
const NUM_UNIT: FieldType = FieldType::Num { min: Some(0.0), max: Some(1.0), min_exclusive: false, integer: false };
const NUM_INT_GE0: FieldType = FieldType::Num { min: Some(0.0), max: None, min_exclusive: false, integer: true };
const NUM_INT_GE1: FieldType = FieldType::Num { min: Some(1.0), max: None, min_exclusive: false, integer: true };
const TEXT: FieldType = FieldType::Text { allowed: None, non_empty: false };
const TEXT_NE: FieldType = FieldType::Text { allowed: None, non_empty: true };
const BOOL: FieldType = FieldType::Bool;
const REF_ANY: FieldType = FieldType::Ref { targets: &[] };
const LIST_REF_ANY: FieldType = FieldType::ListRef { targets: &[] };
const LIST_NUM: FieldType = FieldType::ListNum { min_len: None, max_len: None, modulo: None, min: None, max: None, integer: false };
const LIST_NUM_VEC3: FieldType = FieldType::ListNum { min_len: Some(3), max_len: Some(3), modulo: None, min: None, max: None, integer: false };
const LIST_NUM_VEC4: FieldType = FieldType::ListNum { min_len: Some(4), max_len: Some(4), modulo: None, min: None, max: None, integer: false };
const LIST_NUM_MAT4: FieldType = FieldType::ListNum { min_len: Some(16), max_len: Some(16), modulo: None, min: None, max: None, integer: false };
const LIST_NUM_BOUNDARY: FieldType = FieldType::ListNum { min_len: Some(6), max_len: None, modulo: Some(2), min: None, max: None, integer: false };
const LIST_NUM_PAIRS: FieldType = FieldType::ListNum { min_len: None, max_len: None, modulo: Some(2), min: None, max: None, integer: false };
const LIST_NUM_TRIPLES: FieldType = FieldType::ListNum { min_len: None, max_len: None, modulo: Some(3), min: None, max: None, integer: false };
const LIST_TEXT: FieldType = FieldType::ListText { allowed: None };

const fn ref_to(targets: &'static [&'static str]) -> FieldType {
    FieldType::Ref { targets }
}

const fn list_ref_to(targets: &'static [&'static str]) -> FieldType {
    FieldType::ListRef { targets }
}

const fn text_enum(allowed: &'static [&'static str]) -> FieldType {
    FieldType::Text { allowed: Some(allowed), non_empty: true }
}

const fn list_text_enum(allowed: &'static [&'static str]) -> FieldType {
    FieldType::ListText { allowed: Some(allowed) }
}

const DISPLAY_UNITS: &[&str] = &["mm", "m", "ft-in"];
const TEXTURES: &[&str] = &["none", "brick", "slate", "wood", "concrete", "plaster", "grass", "tile"];
const HATCH_PATTERNS: &[&str] = &["ansi31", "brick", "concrete", "insulation", "wood", "glass", "steel", "solid"];
const LAYER_ROLES: &[&str] = &["cladding", "cavity", "insulation", "core", "finish_int"];
const OPENING_KINDS: &[&str] = &["door", "window"];
const SWINGS: &[&str] = &["left_in", "right_in", "left_out", "right_out", "double", "sliding", "fixed"];
const PANEL_STYLES: &[&str] = &["solid", "half_glazed", "full_glazed", "french"];
const STAIR_STRUCTURES: &[&str] = &["waist_slab", "open_riser", "solid"];
const LANDING_SUPPORTS: &[&str] = &["cantilever", "wall_enclosure", "columns"];
const RAILING_SIDES: &[&str] = &["left", "right", "both"];
const ROOF_FRAMING: &[&str] = &["none", "rafters", "trusses"];
const FOUNDATION_KINDS: &[&str] = &["strip", "pad"];
const GRID_BUBBLES: &[&str] = &["both", "start", "end"];
const MEP_SERVICES: &[&str] = &["cold_water", "hot_water", "drainage", "supply_air", "return_air", "heating", "electrical"];
const MEP_MEDIA: &[&str] = &["water", "air", "electricity"];
const PORT_KINDS: &[&str] = &["source", "sink", "junction"];
const SEGMENT_SHAPES: &[&str] = &["round", "rect"];
const PHASES_ENUM: &[f64] = &[1.0, 3.0];
const CONSTRAINT_KINDS: &[&str] = &["coincident", "parallel", "perpendicular", "distance", "angle", "datum", "align_grid", "expr"];
const SECTION_DIRS: &[&str] = &["left", "right"];

const T_SITE: &[&str] = &["Site"];
const T_LEVEL: &[&str] = &["Level"];
const T_MATERIAL: &[&str] = &["Material"];
const T_WALL_TYPE: &[&str] = &["WallType"];
const T_WALL: &[&str] = &["Wall"];
const T_SLAB: &[&str] = &["Slab"];
const T_STAIR: &[&str] = &["Stair"];
const T_ROOF: &[&str] = &["Roof"];
const T_ROOF_OR_PLANE: &[&str] = &["Roof", "RoofPlane"];
const T_WALL_OR_COL: &[&str] = &["Wall", "Column"];
const T_BEAM_COL_WALL: &[&str] = &["Beam", "Column", "Wall"];
const T_BEAM_OR_WALL: &[&str] = &["Beam", "Wall"];
const T_PRODUCT: &[&str] = &["Product"];
const T_GRID: &[&str] = &["Grid"];
const T_POINT: &[&str] = &["Point"];
const T_MEP_SYSTEM: &[&str] = &["MepSystem"];
const T_PORT: &[&str] = &["Port"];
const T_PANELBOARD: &[&str] = &["Panelboard"];
const T_SHAPE: &[&str] = &["Shape"];
const T_COMP_DEF: &[&str] = &["ComponentDefinition"];
const T_ASM_DEF: &[&str] = &["AssemblyDefinition"];
const T_PHASE: &[&str] = &["Phase"];
const T_DESIGN_OPTION: &[&str] = &["DesignOption"];
const T_SCHEDULE_TASK: &[&str] = &["ScheduleTask"];

/// Common optional lifecycle props accepted on every physical element kind (spec/schema.md).
const LIFECYCLE_PROPS: [PropSpec; 4] = [
    opt("phase_created", ref_to(T_PHASE)),
    opt("phase_demolished", ref_to(T_PHASE)),
    opt("design_option", ref_to(T_DESIGN_OPTION)),
    opt("wbs_task", ref_to(T_SCHEDULE_TASK)),
];

const SITE_PROPS: &[PropSpec] = &[
    opt("name", TEXT),
    opt("ground_elevation", NUM),
    opt("true_north_angle", NUM),
    opt("display_units", text_enum(DISPLAY_UNITS)),
    opt("crs", TEXT),
    opt("survey_point", LIST_NUM_VEC3),
    opt("project_base_point", LIST_NUM_VEC4),
    opt("latitude", FieldType::Num { min: Some(-90.0), max: Some(90.0), min_exclusive: false, integer: false }),
    opt("longitude", FieldType::Num { min: Some(-180.0), max: Some(180.0), min_exclusive: false, integer: false }),
    opt("terrain_vertices", LIST_NUM_TRIPLES),
    opt("terrain_triangles", FieldType::ListNum { min_len: None, max_len: None, modulo: Some(3), min: Some(0.0), max: None, integer: true }),
    opt("earth_depth", NUM_GE0),
    opt("material", ref_to(T_MATERIAL)),
];

const GRADING_PAD_PROPS: &[PropSpec] = &[
    req("site", ref_to(T_SITE)),
    req("elevation", NUM),
    req("boundary", LIST_NUM_BOUNDARY),
    opt("batter_slope", NUM_GT0),
];

const LEVEL_PROPS: &[PropSpec] = &[
    req("elevation", NUM),
    opt("name", TEXT),
];

const MATERIAL_PROPS: &[PropSpec] = &[
    req("name", TEXT),
    opt("density", NUM_GE0),
    opt("conductivity", NUM_GT0),
    opt("E", NUM_GT0),
    opt("G", NUM_GT0),
    opt("fy", NUM_GT0),
    opt("fc", NUM_GT0),
    opt("bearing_capacity", NUM_GT0),
    opt("embodied_carbon", NUM_GE0),
    opt("cost_rate", NUM_GE0),
    opt("acoustic_rw", NUM_GE0),
    opt("solar_absorptance", NUM_UNIT),
    opt("shgc", NUM_UNIT),
    opt("join_priority", FieldType::Num { min: Some(0.0), max: Some(1000.0), min_exclusive: false, integer: false }),
    opt("base_color", FieldType::Color),
    opt("roughness", NUM_UNIT),
    opt("metallic", NUM_UNIT),
    opt("transmission", NUM_UNIT),
    opt("texture", text_enum(TEXTURES)),
    opt("texture_scale", NUM_GT0),
    opt("hatch_pattern", text_enum(HATCH_PATTERNS)),
    opt("cut_color", FieldType::Color),
];

const WALL_TYPE_PROPS: &[PropSpec] = &[
    req("layer_thickness", FieldType::ListNum { min_len: Some(1), max_len: None, modulo: None, min: Some(0.0), max: None, integer: false }),
    req("layer_material", list_ref_to(T_MATERIAL)),
    req("layer_role", list_text_enum(LAYER_ROLES)),
];

const WALL_PROPS: &[PropSpec] = &[
    req("level", ref_to(T_LEVEL)),
    req("x1", NUM),
    req("y1", NUM),
    req("x2", NUM),
    req("y2", NUM),
    req("height", NUM_GT0),
    req("type", ref_to(T_WALL_TYPE)),
    opt("base_offset", NUM),
    opt("arc_bulge", NUM),
    opt("slant_angle", NUM),
    opt("top_profile", LIST_NUM_PAIRS),
    opt("top_attach", list_ref_to(T_ROOF)),
    opt("grid_a", ref_to(T_GRID)),
    opt("grid_b", ref_to(T_GRID)),
    opt("fire_rating", TEXT),
    opt("finish_left", ref_to(T_PRODUCT)),
    opt("finish_right", ref_to(T_PRODUCT)),
];

const OPENING_PROPS: &[PropSpec] = &[
    req("host", ref_to(T_WALL)),
    req("kind", text_enum(OPENING_KINDS)),
    opt("tag", TEXT),
    req("offset", NUM_GE0),
    req("sill", NUM_GE0),
    req("width", NUM_GT0),
    req("height", NUM_GT0),
    opt("product", ref_to(T_PRODUCT)),
    opt("swing", text_enum(SWINGS)),
    opt("open_angle", NUM),
    opt("panel_style", text_enum(PANEL_STYLES)),
    opt("glazing_ratio", NUM_UNIT),
    opt("casement_sash", BOOL),
    opt("mullions_x", NUM_INT_GE0),
    opt("mullions_y", NUM_INT_GE0),
    opt("frame_width", NUM_GT0),
    opt("frame_depth", NUM_GT0),
    opt("sill_projection", NUM_GE0),
    opt("sill_material", ref_to(T_MATERIAL)),
    opt("lintel", BOOL),
    opt("lintel_height", NUM_GT0),
    opt("lintel_material", ref_to(T_MATERIAL)),
    opt("frame_material", ref_to(T_MATERIAL)),
    opt("leaf_material", ref_to(T_MATERIAL)),
    opt("glass_material", ref_to(T_MATERIAL)),
    opt("fire_rating", TEXT),
];

const SLAB_PROPS: &[PropSpec] = &[
    req("level", ref_to(T_LEVEL)),
    req("boundary", LIST_NUM_BOUNDARY),
    req("thickness", NUM_GT0),
    opt("slope", NUM),
    opt("slope_angle", NUM),
    opt("vertex_z_offsets", LIST_NUM),
    opt("material", ref_to(T_MATERIAL)),
    opt("fire_rating", TEXT),
    opt("finish_top", ref_to(T_PRODUCT)),
    opt("finish_bottom", ref_to(T_PRODUCT)),
];

const SLAB_OPENING_PROPS: &[PropSpec] = &[
    req("host", ref_to(T_SLAB)),
    req("boundary", LIST_NUM_BOUNDARY),
];

const CURTAIN_WALL_PROPS: &[PropSpec] = &[
    req("level", ref_to(T_LEVEL)),
    req("x1", NUM),
    req("y1", NUM),
    req("x2", NUM),
    req("y2", NUM),
    req("height", NUM_GT0),
    req("u_spacing", NUM_GT0),
    req("v_spacing", NUM_GT0),
    req("mullion_width", NUM_GT0),
    req("mullion_depth", NUM_GT0),
    req("panel_thickness", NUM_GT0),
    opt("mullion_material", ref_to(T_MATERIAL)),
    opt("glass_material", ref_to(T_MATERIAL)),
];

const STAIR_PROPS: &[PropSpec] = &[
    req("base", ref_to(T_LEVEL)),
    req("top", ref_to(T_LEVEL)),
    opt("structure", text_enum(STAIR_STRUCTURES)),
    opt("waist_thickness", NUM_GT0),
    opt("material", ref_to(T_MATERIAL)),
];

const STAIR_FLIGHT_PROPS: &[PropSpec] = &[
    req("stair", ref_to(T_STAIR)),
    req("x", NUM),
    req("y", NUM),
    opt("z", NUM),
    req("angle", NUM),
    req("width", NUM_GT0),
    req("riser_count", NUM_INT_GE1),
    opt("riser_height", NUM_GT0),
    req("tread", NUM_GT0),
];

const STAIR_LANDING_PROPS: &[PropSpec] = &[
    req("stair", ref_to(T_STAIR)),
    req("boundary", LIST_NUM_BOUNDARY),
    req("elevation", NUM),
    req("thickness", NUM_GT0),
    opt("support", text_enum(LANDING_SUPPORTS)),
];

const RAILING_PROPS: &[PropSpec] = &[
    opt("level", ref_to(T_LEVEL)),
    opt("path", FieldType::ListNum { min_len: Some(6), max_len: None, modulo: Some(3), min: None, max: None, integer: false }),
    opt("stair", ref_to(T_STAIR)),
    opt("side", text_enum(RAILING_SIDES)),
    req("height", NUM_GT0),
    opt("post_spacing", NUM_GT0),
    opt("rail_radius", NUM_GT0),
    opt("material", ref_to(T_MATERIAL)),
];

const RAMP_PROPS: &[PropSpec] = &[
    req("base", ref_to(T_LEVEL)),
    req("top", ref_to(T_LEVEL)),
    req("x", NUM),
    req("y", NUM),
    req("angle", NUM),
    req("width", NUM_GT0),
    req("length", NUM_GT0),
    opt("material", ref_to(T_MATERIAL)),
];

const ROOF_PROPS: &[PropSpec] = &[
    req("level", ref_to(T_LEVEL)),
    opt("covering", ref_to(T_PRODUCT)),
    opt("material", ref_to(T_MATERIAL)),
    opt("fascia_depth", NUM_GE0),
    opt("soffit_width", NUM_GE0),
    opt("bargeboard_depth", NUM_GE0),
    opt("gutter", BOOL),
    opt("ridge_cap", BOOL),
    opt("downpipe", BOOL),
    opt("fascia_material", ref_to(T_MATERIAL)),
    opt("soffit_material", ref_to(T_MATERIAL)),
    opt("gutter_material", ref_to(T_MATERIAL)),
    opt("framing", text_enum(ROOF_FRAMING)),
    opt("rafter_spacing", NUM_GT0),
    opt("rafter_depth", NUM_GT0),
    opt("framing_material", ref_to(T_MATERIAL)),
];

const ROOF_PLANE_PROPS: &[PropSpec] = &[
    req("roof", ref_to(T_ROOF)),
    req("boundary", LIST_NUM_BOUNDARY),
    req("slope", NUM_GE0),
    req("angle", NUM),
    req("thickness", NUM_GT0),
    opt("eave_elevation", NUM),
    opt("ridge_elevation", NUM),
    opt("anchor_edge", NUM_INT_GE0),
    opt("vault_radius", NUM_GT0),
];

const ROOF_OPENING_PROPS: &[PropSpec] = &[
    req("host", ref_to(T_ROOF_OR_PLANE)),
    req("boundary", LIST_NUM_BOUNDARY),
];

const CHIMNEY_PROPS: &[PropSpec] = &[
    req("level", ref_to(T_LEVEL)),
    opt("top", ref_to(T_LEVEL)),
    opt("height", NUM_GT0),
    req("x", NUM),
    req("y", NUM),
    req("width", NUM_GT0),
    req("depth", NUM_GT0),
    opt("coping_overhang", NUM_GE0),
    opt("flue_count", NUM_INT_GE0),
    opt("flashing", BOOL),
    req("material", ref_to(T_MATERIAL)),
    opt("coping_material", ref_to(T_MATERIAL)),
];

const FURNITURE_PROPS: &[PropSpec] = &[
    req("level", ref_to(T_LEVEL)),
    req("x", NUM),
    req("y", NUM),
    req("angle", NUM),
    req("product", ref_to(T_PRODUCT)),
    opt("z_offset", NUM),
    opt("size", FieldType::ListNum { min_len: Some(3), max_len: Some(3), modulo: None, min: Some(0.0), max: None, integer: false }),
];

const PRODUCT_PROPS: &[PropSpec] = &[
    req("catalog", TEXT),
    req("catalog_version", TEXT),
    req("sku", TEXT),
    req("category", TEXT),
    req("name", TEXT),
    req("manufacturer", TEXT),
    opt("material", ref_to(T_MATERIAL)),
    opt("geometry_template", TEXT),
    opt("geometry_params", TEXT),
    opt("geometry_parts", TEXT),
    opt("plan_symbol", TEXT),
];

const SPACE_PROPS: &[PropSpec] = &[
    req("level", ref_to(T_LEVEL)),
    req("x", NUM),
    req("y", NUM),
    req("name", TEXT),
    opt("use", TEXT),
];

const FOUNDATION_PROPS: &[PropSpec] = &[
    req("kind", text_enum(FOUNDATION_KINDS)),
    req("host", ref_to(T_WALL_OR_COL)),
    req("width", NUM_GT0),
    req("depth", NUM_GE0),
    req("thickness", NUM_GT0),
    opt("stepped", BOOL),
    opt("material", ref_to(T_MATERIAL)),
];

const GRID_PROPS: &[PropSpec] = &[
    req("label", TEXT),
    req("x1", NUM),
    req("y1", NUM),
    req("x2", NUM),
    req("y2", NUM),
    opt("bubbles", text_enum(GRID_BUBBLES)),
];

const POINT_PROPS: &[PropSpec] = &[
    req("x", NUM),
    req("y", NUM),
    opt("z", NUM),
];

const COLUMN_PROPS: &[PropSpec] = &[
    req("x", NUM),
    req("y", NUM),
    req("base", ref_to(T_LEVEL)),
    req("top", ref_to(T_LEVEL)),
    req("section_b", NUM_GT0),
    req("section_h", NUM_GT0),
    req("material", ref_to(T_MATERIAL)),
];

const BEAM_PROPS: &[PropSpec] = &[
    req("level", ref_to(T_LEVEL)),
    req("x1", NUM),
    req("y1", NUM),
    req("x2", NUM),
    req("y2", NUM),
    req("section_b", NUM_GT0),
    req("section_h", NUM_GT0),
    req("material", ref_to(T_MATERIAL)),
    opt("z_offset", NUM),
];

const SUPPORT_PROPS: &[PropSpec] = &[
    req("x", NUM),
    req("y", NUM),
    req("z", NUM),
    req("ux", BOOL),
    req("uy", BOOL),
    req("uz", BOOL),
    req("rx", BOOL),
    req("ry", BOOL),
    req("rz", BOOL),
];

const POINT_LOAD_PROPS: &[PropSpec] = &[
    opt("x", NUM),
    opt("y", NUM),
    opt("z", NUM),
    opt("snap_to", ref_to(T_BEAM_COL_WALL)),
    opt("t", NUM_UNIT),
    req("fx", NUM),
    req("fy", NUM),
    req("fz", NUM),
    req("mx", NUM),
    req("my", NUM),
    req("mz", NUM),
    req("case", TEXT),
];

const LINE_LOAD_PROPS: &[PropSpec] = &[
    opt("host", ref_to(T_BEAM_OR_WALL)),
    opt("x1", NUM),
    opt("y1", NUM),
    opt("z1", NUM),
    opt("x2", NUM),
    opt("y2", NUM),
    opt("z2", NUM),
    req("fx", NUM),
    req("fy", NUM),
    req("fz", NUM),
    req("case", TEXT),
];

const AREA_LOAD_PROPS: &[PropSpec] = &[
    req("host", ref_to(T_SLAB)),
    req("pressure", NUM),
    req("case", TEXT),
];

const LOAD_COMBINATION_PROPS: &[PropSpec] = &[
    req("name", TEXT),
    req("cases", LIST_TEXT),
    req("factors", LIST_NUM),
];

const MEP_SYSTEM_PROPS: &[PropSpec] = &[
    req("name", TEXT),
    req("service", text_enum(MEP_SERVICES)),
    req("medium", text_enum(MEP_MEDIA)),
    opt("density", NUM_GT0),
    opt("viscosity", NUM_GT0),
];

const PORT_PROPS: &[PropSpec] = &[
    req("system", ref_to(T_MEP_SYSTEM)),
    opt("x", NUM),
    opt("y", NUM),
    opt("z", NUM),
    req("kind", text_enum(PORT_KINDS)),
    opt("flow", NUM),
    opt("pressure", NUM),
];

const SEGMENT_PROPS: &[PropSpec] = &[
    req("from", ref_to(T_PORT)),
    req("to", ref_to(T_PORT)),
    req("shape", text_enum(SEGMENT_SHAPES)),
    opt("diameter", NUM_GT0),
    opt("width", NUM_GT0),
    opt("height", NUM_GT0),
    opt("waypoints", LIST_NUM_TRIPLES),
    opt("slope", NUM_GE0),
    opt("invert_start", NUM),
    opt("invert_end", NUM),
    opt("fittings", LIST_TEXT),
    req("roughness", NUM_GE0),
    opt("minor_k", NUM_GE0),
    opt("service", text_enum(MEP_SERVICES)),
    opt("material", ref_to(T_MATERIAL)),
];

const CIRCUIT_PROPS: &[PropSpec] = &[
    req("panel", ref_to(T_PANELBOARD)),
    req("voltage", NUM_GT0),
    req("loads", list_ref_to(T_PORT)),
    req("load_watts", FieldType::ListNum { min_len: None, max_len: None, modulo: None, min: Some(0.0), max: None, integer: false }),
    req("conductor_area", NUM_GT0),
    req("resistivity", NUM_GT0),
    req("length", NUM_GE0),
];

const PANELBOARD_PROPS: &[PropSpec] = &[
    req("system", ref_to(T_MEP_SYSTEM)),
    req("level", ref_to(T_LEVEL)),
    req("x", NUM),
    req("y", NUM),
    req("z", NUM),
    req("voltage", NUM_GT0),
    req("max_amps", NUM_GT0),
    opt("demand_factor", NUM_UNIT),
    opt("phases", FieldType::NumEnum { allowed: PHASES_ENUM }),
    opt("circuit_breaker_amps", NUM_GT0),
];

const CONSTRAINT_PROPS: &[PropSpec] = &[
    req("kind", text_enum(CONSTRAINT_KINDS)),
    req("a", REF_ANY),
    opt("b", REF_ANY),
    opt("value", NUM),
    opt("expr", TEXT),
];

const DIMENSION_PROPS: &[PropSpec] = &[
    opt("a", REF_ANY),
    opt("b", REF_ANY),
    req("view", TEXT),
    opt("offset", NUM),
    opt("chain", list_ref_to(T_POINT)),
];

const SECTION_MARKER_PROPS: &[PropSpec] = &[
    req("label", TEXT),
    req("x1", NUM),
    req("y1", NUM),
    req("x2", NUM),
    req("y2", NUM),
    opt("direction", text_enum(SECTION_DIRS)),
    opt("sheet_ref", TEXT),
    opt("view", TEXT),
];

const DETAIL_MARKER_PROPS: &[PropSpec] = &[
    req("label", TEXT),
    req("view", TEXT),
    req("x", NUM),
    req("y", NUM),
    req("w", NUM_GT0),
    req("h", NUM_GT0),
    opt("scale", NUM_GT0),
    opt("sheet_ref", TEXT),
];

const PHASE_PROPS: &[PropSpec] = &[
    req("name", TEXT),
    req("order", NUM),
];

const DESIGN_OPTION_PROPS: &[PropSpec] = &[
    req("name", TEXT),
    req("set", TEXT),
    opt("is_primary", BOOL),
];

const SCHEDULE_TASK_PROPS: &[PropSpec] = &[
    req("wbs", TEXT),
    req("name", TEXT),
    req("start_day", NUM),
    req("duration_days", NUM_GE0),
    opt("predecessors", list_ref_to(T_SCHEDULE_TASK)),
];

const MODEL_LINK_PROPS: &[PropSpec] = &[
    req("path", TEXT_NE),
    req("discipline", TEXT),
    opt("transform", LIST_NUM_MAT4),
    opt("active", BOOL),
];

const ASSEMBLY_DEFINITION_PROPS: &[PropSpec] = &[
    req("name", TEXT),
    req("members", LIST_REF_ANY),
];

const ASSEMBLY_INSTANCE_PROPS: &[PropSpec] = &[
    req("definition", ref_to(T_ASM_DEF)),
    opt("level", ref_to(T_LEVEL)),
    req("transform", LIST_NUM_MAT4),
    opt("overrides", LIST_TEXT),
];

const ISSUE_PROPS: &[PropSpec] = &[
    req("title", TEXT),
    req("status", TEXT),
    req("entities", LIST_REF_ANY),
    opt("bcf_type", TEXT),
    opt("bcf_date", TEXT),
    opt("bcf_author", TEXT),
    opt("bcf_description", TEXT),
    opt("bcf_labels", LIST_TEXT),
    opt("bcf_comments", FieldType::AnyList),
    opt("bcf_viewpoints", FieldType::AnyList),
];

const SHAPE_PROPS: &[PropSpec] = &[
    req("vertices", LIST_NUM_TRIPLES),
    req("faces", FieldType::ShapeFaces),
    req("face_ids", FieldType::ListNum { min_len: None, max_len: None, modulo: None, min: Some(0.0), max: None, integer: true }),
    req("edges", FieldType::ListNum { min_len: None, max_len: None, modulo: Some(2), min: Some(0.0), max: None, integer: true }),
    opt("transform", LIST_NUM_MAT4),
    opt("level", ref_to(T_LEVEL)),
    opt("face_materials", list_ref_to(T_MATERIAL)),
    opt("classification", TEXT),
];

const COMPONENT_DEFINITION_PROPS: &[PropSpec] = &[
    req("name", TEXT),
    req("shape", ref_to(T_SHAPE)),
];

const COMPONENT_INSTANCE_PROPS: &[PropSpec] = &[
    req("definition", ref_to(T_COMP_DEF)),
    req("transform", LIST_NUM_MAT4),
    opt("level", ref_to(T_LEVEL)),
];

const GUIDE_PROPS: &[PropSpec] = &[
    req("point", LIST_NUM_VEC3),
    opt("direction", LIST_NUM_VEC3),
];

const SCENE_PROPS: &[PropSpec] = &[
    req("name", TEXT),
    req("eye", LIST_NUM_VEC3),
    req("target", LIST_NUM_VEC3),
    req("fov", FieldType::Num { min: Some(0.0), max: Some(std::f64::consts::PI), min_exclusive: true, integer: false }),
];

const CONFLICT_DIAGNOSTIC_PROPS: &[PropSpec] = &[
    req("entity", REF_ANY),
    req("key", TEXT),
    opt("target", REF_ANY),
    req("reason", TEXT),
];

const GEOMETRY_DIAGNOSTIC_PROPS: &[PropSpec] = &[
    req("entity", REF_ANY),
    req("code", TEXT),
    opt("prop", TEXT),
    req("message", TEXT),
];

/// Complete specifications for all 55 core kinds, sorted byte-wise by kind name.
pub const CORE_SPECS: [CoreKindSpec; 55] = [
    CoreKindSpec { name: "AreaLoad", closed: true, physical: false, kernel_only: false, props: AREA_LOAD_PROPS },
    CoreKindSpec { name: "AssemblyDefinition", closed: true, physical: false, kernel_only: false, props: ASSEMBLY_DEFINITION_PROPS },
    CoreKindSpec { name: "AssemblyInstance", closed: true, physical: true, kernel_only: false, props: ASSEMBLY_INSTANCE_PROPS },
    CoreKindSpec { name: "Beam", closed: true, physical: true, kernel_only: false, props: BEAM_PROPS },
    CoreKindSpec { name: "Chimney", closed: true, physical: true, kernel_only: false, props: CHIMNEY_PROPS },
    CoreKindSpec { name: "Circuit", closed: true, physical: false, kernel_only: false, props: CIRCUIT_PROPS },
    CoreKindSpec { name: "Column", closed: true, physical: true, kernel_only: false, props: COLUMN_PROPS },
    CoreKindSpec { name: "ComponentDefinition", closed: true, physical: false, kernel_only: false, props: COMPONENT_DEFINITION_PROPS },
    CoreKindSpec { name: "ComponentInstance", closed: true, physical: true, kernel_only: false, props: COMPONENT_INSTANCE_PROPS },
    CoreKindSpec { name: "ConflictDiagnostic", closed: true, physical: false, kernel_only: true, props: CONFLICT_DIAGNOSTIC_PROPS },
    CoreKindSpec { name: "Constraint", closed: true, physical: false, kernel_only: false, props: CONSTRAINT_PROPS },
    CoreKindSpec { name: "CurtainWall", closed: true, physical: true, kernel_only: false, props: CURTAIN_WALL_PROPS },
    CoreKindSpec { name: "DesignOption", closed: true, physical: false, kernel_only: false, props: DESIGN_OPTION_PROPS },
    CoreKindSpec { name: "DetailMarker", closed: true, physical: false, kernel_only: false, props: DETAIL_MARKER_PROPS },
    CoreKindSpec { name: "Dimension", closed: true, physical: false, kernel_only: false, props: DIMENSION_PROPS },
    CoreKindSpec { name: "Foundation", closed: true, physical: true, kernel_only: false, props: FOUNDATION_PROPS },
    CoreKindSpec { name: "Furniture", closed: true, physical: true, kernel_only: false, props: FURNITURE_PROPS },
    CoreKindSpec { name: "GeometryDiagnostic", closed: true, physical: false, kernel_only: true, props: GEOMETRY_DIAGNOSTIC_PROPS },
    CoreKindSpec { name: "GradingPad", closed: true, physical: true, kernel_only: false, props: GRADING_PAD_PROPS },
    CoreKindSpec { name: "Grid", closed: true, physical: false, kernel_only: false, props: GRID_PROPS },
    CoreKindSpec { name: "Guide", closed: true, physical: false, kernel_only: false, props: GUIDE_PROPS },
    CoreKindSpec { name: "Issue", closed: true, physical: false, kernel_only: false, props: ISSUE_PROPS },
    CoreKindSpec { name: "Level", closed: true, physical: false, kernel_only: false, props: LEVEL_PROPS },
    CoreKindSpec { name: "LineLoad", closed: true, physical: false, kernel_only: false, props: LINE_LOAD_PROPS },
    CoreKindSpec { name: "LoadCombination", closed: true, physical: false, kernel_only: false, props: LOAD_COMBINATION_PROPS },
    CoreKindSpec { name: "Material", closed: true, physical: false, kernel_only: false, props: MATERIAL_PROPS },
    CoreKindSpec { name: "MepSystem", closed: true, physical: false, kernel_only: false, props: MEP_SYSTEM_PROPS },
    CoreKindSpec { name: "ModelLink", closed: true, physical: true, kernel_only: false, props: MODEL_LINK_PROPS },
    CoreKindSpec { name: "Opening", closed: true, physical: true, kernel_only: false, props: OPENING_PROPS },
    CoreKindSpec { name: "Panelboard", closed: true, physical: true, kernel_only: false, props: PANELBOARD_PROPS },
    CoreKindSpec { name: "Phase", closed: true, physical: false, kernel_only: false, props: PHASE_PROPS },
    CoreKindSpec { name: "Point", closed: true, physical: false, kernel_only: false, props: POINT_PROPS },
    CoreKindSpec { name: "PointLoad", closed: true, physical: false, kernel_only: false, props: POINT_LOAD_PROPS },
    CoreKindSpec { name: "Port", closed: true, physical: true, kernel_only: false, props: PORT_PROPS },
    CoreKindSpec { name: "Product", closed: false, physical: false, kernel_only: false, props: PRODUCT_PROPS },
    CoreKindSpec { name: "Railing", closed: true, physical: true, kernel_only: false, props: RAILING_PROPS },
    CoreKindSpec { name: "Ramp", closed: true, physical: true, kernel_only: false, props: RAMP_PROPS },
    CoreKindSpec { name: "Roof", closed: true, physical: true, kernel_only: false, props: ROOF_PROPS },
    CoreKindSpec { name: "RoofOpening", closed: true, physical: true, kernel_only: false, props: ROOF_OPENING_PROPS },
    CoreKindSpec { name: "RoofPlane", closed: true, physical: true, kernel_only: false, props: ROOF_PLANE_PROPS },
    CoreKindSpec { name: "Scene", closed: true, physical: false, kernel_only: false, props: SCENE_PROPS },
    CoreKindSpec { name: "ScheduleTask", closed: true, physical: false, kernel_only: false, props: SCHEDULE_TASK_PROPS },
    CoreKindSpec { name: "SectionMarker", closed: true, physical: false, kernel_only: false, props: SECTION_MARKER_PROPS },
    CoreKindSpec { name: "Segment", closed: true, physical: true, kernel_only: false, props: SEGMENT_PROPS },
    CoreKindSpec { name: "Shape", closed: true, physical: true, kernel_only: false, props: SHAPE_PROPS },
    CoreKindSpec { name: "Site", closed: true, physical: true, kernel_only: false, props: SITE_PROPS },
    CoreKindSpec { name: "Slab", closed: true, physical: true, kernel_only: false, props: SLAB_PROPS },
    CoreKindSpec { name: "SlabOpening", closed: true, physical: true, kernel_only: false, props: SLAB_OPENING_PROPS },
    CoreKindSpec { name: "Space", closed: true, physical: true, kernel_only: false, props: SPACE_PROPS },
    CoreKindSpec { name: "Stair", closed: true, physical: true, kernel_only: false, props: STAIR_PROPS },
    CoreKindSpec { name: "StairFlight", closed: true, physical: true, kernel_only: false, props: STAIR_FLIGHT_PROPS },
    CoreKindSpec { name: "StairLanding", closed: true, physical: true, kernel_only: false, props: STAIR_LANDING_PROPS },
    CoreKindSpec { name: "Support", closed: true, physical: true, kernel_only: false, props: SUPPORT_PROPS },
    CoreKindSpec { name: "Wall", closed: true, physical: true, kernel_only: false, props: WALL_PROPS },
    CoreKindSpec { name: "WallType", closed: true, physical: false, kernel_only: false, props: WALL_TYPE_PROPS },
];

/// Looks up the built-in specification for core kind `name`.
pub fn core_spec(name: &str) -> Option<&'static CoreKindSpec> {
    CORE_SPECS
        .binary_search_by(|s| s.name.cmp(name))
        .ok()
        .map(|idx| &CORE_SPECS[idx])
}

/// Looks up the [`PropSpec`] for `key` on `spec`, including common optional lifecycle props on
/// physical element kinds.
pub fn prop_spec(spec: &CoreKindSpec, key: &str) -> Option<&'static PropSpec> {
    spec.props.iter().find(|p| p.name == key).or_else(|| {
        if spec.physical {
            LIFECYCLE_PROPS.iter().find(|p| p.name == key)
        } else {
            None
        }
    })
}

/// Validates a single `(key, value)` against a core kind's typed schema (including `Product`'s
/// open typed manufacturer extension bag).
pub fn check_core_prop(spec: &CoreKindSpec, key: &str, value: &Value) -> Result<(), SchemaError> {
    if key.starts_with('_') {
        return Ok(());
    }
    if let Some(ps) = prop_spec(spec, key) {
        return check_field(spec.name, key, ps.field, value);
    }
    if !spec.closed {
        // `Product`: reject material-only optical/physical/drafting props; permit open typed bag
        // (`Num | Text | Bool | List[Num]`, finite-checked).
        if spec.name == "Product" {
            if MATERIAL_ONLY_PROPS.contains(&key) {
                return Err(SchemaError::InvalidValue {
                    kind: spec.name.to_string(),
                    key: key.to_string(),
                    reason: "optical, physical, and drafting props belong exclusively on `Material` (link via `Product.material`)".to_string(),
                });
            }
            return check_product_bag(key, value);
        }
    }
    Err(SchemaError::UndeclaredProp { kind: spec.name.to_string(), key: key.to_string() })
}

fn check_product_bag(key: &str, value: &Value) -> Result<(), SchemaError> {
    match value {
        Value::Num(x) => {
            if x.is_finite() {
                Ok(())
            } else {
                Err(SchemaError::NonFinite { kind: "Product".to_string(), key: key.to_string() })
            }
        }
        Value::Text(_) | Value::Bool(_) => Ok(()),
        Value::Ref(_) => Err(SchemaError::InvalidValue {
            kind: "Product".to_string(),
            key: key.to_string(),
            reason: "Product extension bag permits only Num, Text, Bool, or List[Num] (not Ref)".to_string(),
        }),
        Value::List(items) => {
            for item in items {
                match item {
                    Value::Num(x) if x.is_finite() => {}
                    Value::Num(_) => {
                        return Err(SchemaError::NonFinite { kind: "Product".to_string(), key: key.to_string() });
                    }
                    other => {
                        return Err(SchemaError::InvalidValue {
                            kind: "Product".to_string(),
                            key: key.to_string(),
                            reason: format!(
                                "Product extension bag lists must contain only finite numbers, got {}",
                                PropType::of(other).name()
                            ),
                        });
                    }
                }
            }
            Ok(())
        }
    }
}

fn check_num(kind: &str, key: &str, x: f64, min: Option<f64>, max: Option<f64>, min_exclusive: bool, integer: bool) -> Result<(), SchemaError> {
    if !x.is_finite() {
        return Err(SchemaError::NonFinite { kind: kind.to_string(), key: key.to_string() });
    }
    if integer && (x.fract() != 0.0 || x < -9_007_199_254_740_992.0 || x > 9_007_199_254_740_992.0) {
        return Err(SchemaError::InvalidValue {
            kind: kind.to_string(),
            key: key.to_string(),
            reason: format!("expected an integer, got {x}"),
        });
    }
    if let Some(lo) = min {
        let ok = if min_exclusive { x > lo } else { x >= lo };
        if !ok {
            let op = if min_exclusive { ">" } else { ">=" };
            return Err(SchemaError::OutOfRange {
                kind: kind.to_string(),
                key: key.to_string(),
                value: x.to_string(),
                constraint: format!("{op} {lo}"),
            });
        }
    }
    if let Some(hi) = max {
        let ok = if min_exclusive && kind == "Scene" && key == "fov" { x < hi } else { x <= hi };
        if !ok {
            let op = if min_exclusive && kind == "Scene" && key == "fov" { "<" } else { "<=" };
            return Err(SchemaError::OutOfRange {
                kind: kind.to_string(),
                key: key.to_string(),
                value: x.to_string(),
                constraint: format!("{op} {hi}"),
            });
        }
    }
    Ok(())
}

fn check_field(kind: &str, key: &str, field: FieldType, value: &Value) -> Result<(), SchemaError> {
    let wrong = |found| SchemaError::WrongType {
        kind: kind.to_string(),
        key: key.to_string(),
        expected: field.prop_type(),
        found,
    };
    match field {
        FieldType::Num { min, max, min_exclusive, integer } => match value {
            Value::Num(x) => check_num(kind, key, *x, min, max, min_exclusive, integer),
            other => Err(wrong(PropType::of(other))),
        },
        FieldType::NumEnum { allowed } => match value {
            Value::Num(x) if !x.is_finite() => {
                Err(SchemaError::NonFinite { kind: kind.to_string(), key: key.to_string() })
            }
            Value::Num(x) if allowed.iter().any(|&a| (*x - a).abs() == 0.0) => Ok(()),
            Value::Num(x) => Err(SchemaError::InvalidEnum {
                kind: kind.to_string(),
                key: key.to_string(),
                value: x.to_string(),
                allowed: allowed.iter().map(|a| a.to_string()).collect(),
            }),
            other => Err(wrong(PropType::of(other))),
        },
        FieldType::Text { allowed, non_empty } => match value {
            Value::Text(s) => {
                if non_empty && s.is_empty() {
                    return Err(SchemaError::InvalidValue {
                        kind: kind.to_string(),
                        key: key.to_string(),
                        reason: "must not be empty".to_string(),
                    });
                }
                if let Some(opts) = allowed {
                    if !opts.contains(&s.as_str()) {
                        return Err(SchemaError::InvalidEnum {
                            kind: kind.to_string(),
                            key: key.to_string(),
                            value: s.clone(),
                            allowed: opts.iter().map(|o| (*o).to_string()).collect(),
                        });
                    }
                }
                Ok(())
            }
            other => Err(wrong(PropType::of(other))),
        },
        FieldType::Bool => match value {
            Value::Bool(_) => Ok(()),
            other => Err(wrong(PropType::of(other))),
        },
        FieldType::Ref { .. } => match value {
            Value::Ref(_) => Ok(()),
            other => Err(wrong(PropType::of(other))),
        },
        FieldType::ListNum { min_len, max_len, modulo, min, max, integer } => match value {
            Value::List(items) => {
                if let Some(lo) = min_len {
                    if items.len() < lo {
                        return Err(SchemaError::InvalidValue {
                            kind: kind.to_string(),
                            key: key.to_string(),
                            reason: format!("expected at least {lo} entries, got {}", items.len()),
                        });
                    }
                }
                if let Some(hi) = max_len {
                    if items.len() > hi {
                        return Err(SchemaError::InvalidValue {
                            kind: kind.to_string(),
                            key: key.to_string(),
                            reason: format!("expected at most {hi} entries, got {}", items.len()),
                        });
                    }
                }
                if let Some(m) = modulo {
                    if items.len() % m != 0 {
                        return Err(SchemaError::InvalidValue {
                            kind: kind.to_string(),
                            key: key.to_string(),
                            reason: format!("list length {} must be a multiple of {m}", items.len()),
                        });
                    }
                }
                for item in items {
                    match item {
                        Value::Num(x) => check_num(kind, key, *x, min, max, false, integer)?,
                        other => {
                            return Err(SchemaError::InvalidValue {
                                kind: kind.to_string(),
                                key: key.to_string(),
                                reason: format!("list elements must be num, got {}", PropType::of(other).name()),
                            });
                        }
                    }
                }
                Ok(())
            }
            other => Err(wrong(PropType::of(other))),
        },
        FieldType::ListText { allowed } => match value {
            Value::List(items) => {
                for item in items {
                    match item {
                        Value::Text(s) => {
                            if let Some(opts) = allowed {
                                if !opts.contains(&s.as_str()) {
                                    return Err(SchemaError::InvalidEnum {
                                        kind: kind.to_string(),
                                        key: key.to_string(),
                                        value: s.clone(),
                                        allowed: opts.iter().map(|o| (*o).to_string()).collect(),
                                    });
                                }
                            }
                        }
                        other => {
                            return Err(SchemaError::InvalidValue {
                                kind: kind.to_string(),
                                key: key.to_string(),
                                reason: format!("list elements must be text, got {}", PropType::of(other).name()),
                            });
                        }
                    }
                }
                Ok(())
            }
            other => Err(wrong(PropType::of(other))),
        },
        FieldType::ListRef { .. } => match value {
            Value::List(items) => {
                for item in items {
                    if !matches!(item, Value::Ref(_)) {
                        return Err(SchemaError::InvalidValue {
                            kind: kind.to_string(),
                            key: key.to_string(),
                            reason: format!("list elements must be ref, got {}", PropType::of(item).name()),
                        });
                    }
                }
                Ok(())
            }
            other => Err(wrong(PropType::of(other))),
        },
        FieldType::Color => match value {
            Value::Text(s) if !s.is_empty() => Ok(()),
            Value::Text(_) => Err(SchemaError::InvalidValue {
                kind: kind.to_string(),
                key: key.to_string(),
                reason: "colour string must not be empty".to_string(),
            }),
            Value::List(items) => {
                if items.len() != 3 && items.len() != 4 {
                    return Err(SchemaError::InvalidValue {
                        kind: kind.to_string(),
                        key: key.to_string(),
                        reason: format!("colour list must have 3 or 4 numbers, got {}", items.len()),
                    });
                }
                for item in items {
                    match item {
                        Value::Num(x) => check_num(kind, key, *x, Some(0.0), Some(1.0), false, false)?,
                        other => {
                            return Err(SchemaError::InvalidValue {
                                kind: kind.to_string(),
                                key: key.to_string(),
                                reason: format!("colour list elements must be num, got {}", PropType::of(other).name()),
                            });
                        }
                    }
                }
                Ok(())
            }
            other => Err(wrong(PropType::of(other))),
        },
        FieldType::ShapeFaces => match value {
            Value::List(faces) => {
                for face in faces {
                    let Value::List(loops) = face else {
                        return Err(SchemaError::InvalidValue {
                            kind: kind.to_string(),
                            key: key.to_string(),
                            reason: "each face entry must be a list of loops".to_string(),
                        });
                    };
                    for lp in loops {
                        let Value::List(indices) = lp else {
                            return Err(SchemaError::InvalidValue {
                                kind: kind.to_string(),
                                key: key.to_string(),
                                reason: "each loop must be a list of vertex indices".to_string(),
                            });
                        };
                        for idx in indices {
                            match idx {
                                Value::Num(x) => check_num(kind, key, *x, Some(0.0), None, false, true)?,
                                other => {
                                    return Err(SchemaError::InvalidValue {
                                        kind: kind.to_string(),
                                        key: key.to_string(),
                                        reason: format!(
                                            "loop vertex index must be a non-negative integer, got {}",
                                            PropType::of(other).name()
                                        ),
                                    });
                                }
                            }
                        }
                    }
                }
                Ok(())
            }
            other => Err(wrong(PropType::of(other))),
        },
        FieldType::AnyList => match value {
            Value::List(_) => crate::check_finite_recursive(kind, key, value),
            other => Err(wrong(PropType::of(other))),
        },
    }
}

/// Validates target entity kinds for `Ref` / `List[Ref]` props on `entity` (when the target exists
/// in `doc`) and enforces key cross-prop invariants (`WallType.layer_role` required and parallel,
/// `Circuit.panel` strictly `Ref Panelboard`, `RoofPlane.eave_elevation` vs `ridge_elevation`).
pub fn check_entity_invariants(doc: &Document, entity: &Entity) -> Result<(), SchemaError> {
    let Some(spec) = core_spec(&entity.kind) else {
        return Ok(());
    };
    // Target kind checks for every Ref / List[Ref] prop present on the entity.
    for (key, value) in &entity.props {
        if key.starts_with('_') {
            continue;
        }
        let Some(ps) = prop_spec(spec, key) else {
            continue;
        };
        let Some(targets) = ps.field.ref_targets() else {
            continue;
        };
        if targets.is_empty() {
            continue;
        }
        let check_one = |tid: EntityId| -> Result<(), SchemaError> {
            if let Some(target_ent) = doc.get(tid) {
                if !targets.contains(&target_ent.kind.as_str()) {
                    return Err(SchemaError::WrongRefKind {
                        kind: entity.kind.clone(),
                        key: key.clone(),
                        expected: targets.iter().map(|s| (*s).to_string()).collect(),
                        found: target_ent.kind.clone(),
                    });
                }
            }
            Ok(())
        };
        match value {
            Value::Ref(tid) => check_one(*tid)?,
            Value::List(items) => {
                for item in items {
                    if let Value::Ref(tid) = item {
                        check_one(*tid)?;
                    }
                }
            }
            _ => {}
        }
    }

    match entity.kind.as_str() {
        "WallType" => {
            let has_lt = entity.props.get("layer_thickness");
            let has_lm = entity.props.get("layer_material");
            let has_lr = entity.props.get("layer_role");
            let lt_len = match has_lt {
                Some(Value::List(v)) => v.len(),
                None => {
                    return Err(SchemaError::MissingRequiredProp {
                        kind: "WallType".to_string(),
                        key: "layer_thickness".to_string(),
                    });
                }
                _ => return Ok(()),
            };
            let lm_len = match has_lm {
                Some(Value::List(v)) => v.len(),
                None => {
                    return Err(SchemaError::MissingRequiredProp {
                        kind: "WallType".to_string(),
                        key: "layer_material".to_string(),
                    });
                }
                _ => return Ok(()),
            };
            let lr_len = match has_lr {
                Some(Value::List(v)) => v.len(),
                None => {
                    return Err(SchemaError::MissingRequiredProp {
                        kind: "WallType".to_string(),
                        key: "layer_role".to_string(),
                    });
                }
                _ => return Ok(()),
            };
            if lm_len != lt_len {
                return Err(SchemaError::InvalidValue {
                    kind: "WallType".to_string(),
                    key: "layer_material".to_string(),
                    reason: format!("length {lm_len} must match layer_thickness length {lt_len}"),
                });
            }
            if lr_len != lt_len {
                return Err(SchemaError::InvalidValue {
                    kind: "WallType".to_string(),
                    key: "layer_role".to_string(),
                    reason: format!("length {lr_len} must match layer_thickness length {lt_len}"),
                });
            }
        }
        "Circuit" => {
            if !entity.props.contains_key("panel") {
                return Err(SchemaError::MissingRequiredProp {
                    kind: "Circuit".to_string(),
                    key: "panel".to_string(),
                });
            }
        }
        "RoofPlane" => {
            if entity.props.contains_key("eave_elevation") && entity.props.contains_key("ridge_elevation") {
                return Err(SchemaError::InvalidValue {
                    kind: "RoofPlane".to_string(),
                    key: "ridge_elevation".to_string(),
                    reason: "`eave_elevation` and `ridge_elevation` are mutually exclusive".to_string(),
                });
            }
        }
        _ => {}
    }
    Ok(())
}

/// Checks that every `required: true` prop declared on `entity`'s core kind is present.
pub fn check_required_props(entity: &Entity) -> Result<(), SchemaError> {
    let Some(spec) = core_spec(&entity.kind) else {
        return Ok(());
    };
    for ps in spec.props {
        if ps.required && !entity.props.contains_key(ps.name) {
            return Err(SchemaError::MissingRequiredProp {
                kind: entity.kind.clone(),
                key: ps.name.to_string(),
            });
        }
    }
    Ok(())
}
