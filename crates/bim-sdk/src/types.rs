//! Typed handles, enums, and geometry helpers for `bim-sdk`.

use std::fmt;
use std::marker::PhantomData;

/// Typed reference handle pointing at an entity authored in a [`crate::ProjectBuilder`].
pub struct Handle<T> {
    id: String,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Handle<T> {
    /// Creates a typed handle from an entity id string.
    pub fn new(id: impl Into<String>) -> Self {
        Handle { id: id.into(), _marker: PhantomData }
    }

    /// Returns the entity id string.
    pub fn id(&self) -> &str {
        &self.id
    }
}

impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        Handle { id: self.id.clone(), _marker: PhantomData }
    }
}

impl<T> fmt::Debug for Handle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Handle").field(&self.id).finish()
    }
}

impl<T> PartialEq for Handle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl<T> Eq for Handle<T> {}

/// Untyped entity reference string convertible from any typed [`Handle<T>`] or `&str`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntityRef(pub String);

impl EntityRef {
    /// Returns the referenced entity id string.
    pub fn id(&self) -> &str {
        &self.0
    }
}

impl<T> From<Handle<T>> for EntityRef {
    fn from(h: Handle<T>) -> Self {
        EntityRef(h.id)
    }
}

impl<T> From<&Handle<T>> for EntityRef {
    fn from(h: &Handle<T>) -> Self {
        EntityRef(h.id.clone())
    }
}

impl From<&str> for EntityRef {
    fn from(s: &str) -> Self {
        EntityRef(s.to_string())
    }
}

impl From<String> for EntityRef {
    fn from(s: String) -> Self {
        EntityRef(s)
    }
}

impl From<&EntityRef> for EntityRef {
    fn from(r: &EntityRef) -> Self {
        r.clone()
    }
}

/// Marker types for compile-time typed [`Handle<T>`] references.
pub mod kinds {
    pub struct Site;
    pub struct GradingPad;
    pub struct Level;
    pub struct Material;
    pub struct WallType;
    pub struct Wall;
    pub struct Opening;
    pub struct Slab;
    pub struct SlabOpening;
    pub struct CurtainWall;
    pub struct Stair;
    pub struct StairFlight;
    pub struct StairLanding;
    pub struct Railing;
    pub struct Ramp;
    pub struct Roof;
    pub struct RoofPlane;
    pub struct RoofOpening;
    pub struct Chimney;
    pub struct Foundation;
    pub struct Column;
    pub struct Beam;
    pub struct Support;
    pub struct PointLoad;
    pub struct LineLoad;
    pub struct AreaLoad;
    pub struct LoadCombination;
    pub struct Space;
    pub struct Furniture;
    pub struct Product;
    pub struct Grid;
    pub struct Point;
    pub struct Constraint;
    pub struct Dimension;
    pub struct SectionMarker;
    pub struct DetailMarker;
    pub struct MepSystem;
    pub struct Port;
    pub struct Segment;
    pub struct Panelboard;
    pub struct Circuit;
    pub struct Phase;
    pub struct DesignOption;
    pub struct ScheduleTask;
    pub struct ModelLink;
    pub struct AssemblyDefinition;
    pub struct AssemblyInstance;
    pub struct Issue;
    pub struct Shape;
    pub struct Extension;
}

macro_rules! str_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $str:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant,)+
        }
        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $str,)+
                }
            }
        }
    };
}

str_enum!(/// `Site.display_units`.
    DisplayUnits { Mm => "mm", M => "m", FtIn => "ft-in" });
str_enum!(/// `Material.texture`.
    Texture {
        None => "none",
        Brick => "brick",
        Slate => "slate",
        Wood => "wood",
        Concrete => "concrete",
        Plaster => "plaster",
        Grass => "grass",
        Tile => "tile",
    });
str_enum!(/// `Material.hatch_pattern`.
    HatchPattern {
        Ansi31 => "ansi31",
        Brick => "brick",
        Concrete => "concrete",
        Insulation => "insulation",
        Wood => "wood",
        Glass => "glass",
        Steel => "steel",
        Solid => "solid",
    });
str_enum!(/// `WallType.layer_role`.
    LayerRole {
        Cladding => "cladding",
        Cavity => "cavity",
        Insulation => "insulation",
        Core => "core",
        FinishInt => "finish_int",
    });
str_enum!(/// `Opening.kind`.
    OpeningKind { Door => "door", Window => "window" });
str_enum!(/// `Opening.swing`.
    Swing {
        LeftIn => "left_in",
        RightIn => "right_in",
        LeftOut => "left_out",
        RightOut => "right_out",
        Double => "double",
        Sliding => "sliding",
        Fixed => "fixed",
    });
str_enum!(/// `Opening.panel_style`.
    PanelStyle {
        Solid => "solid",
        HalfGlazed => "half_glazed",
        FullGlazed => "full_glazed",
        French => "french",
    });
str_enum!(/// `Stair.structure`.
    StairStructure {
        WaistSlab => "waist_slab",
        OpenRiser => "open_riser",
        Solid => "solid",
    });
str_enum!(/// `StairLanding.support`.
    LandingSupport {
        Cantilever => "cantilever",
        WallEnclosure => "wall_enclosure",
        Columns => "columns",
    });
str_enum!(/// `Railing.side`.
    RailingSide { Left => "left", Right => "right", Both => "both" });
str_enum!(/// `Roof.framing`.
    RoofFraming { None => "none", Rafters => "rafters", Trusses => "trusses" });
str_enum!(/// `Foundation.kind`.
    FoundationKind { Strip => "strip", Pad => "pad" });
str_enum!(/// `Grid.bubbles`.
    GridBubbles { Both => "both", Start => "start", End => "end" });
str_enum!(/// `MepSystem.service` / `Segment.service`.
    MepService {
        ColdWater => "cold_water",
        HotWater => "hot_water",
        Drainage => "drainage",
        SupplyAir => "supply_air",
        ReturnAir => "return_air",
        Heating => "heating",
        Electrical => "electrical",
    });
str_enum!(/// `MepSystem.medium`.
    MepMedium { Water => "water", Air => "air", Electricity => "electricity" });
str_enum!(/// `Port.kind`.
    PortKind { Source => "source", Sink => "sink", Junction => "junction" });
str_enum!(/// `Segment.shape`.
    SegmentShape { Round => "round", Rect => "rect" });
str_enum!(/// `Constraint.kind`.
    ConstraintKind {
        Coincident => "coincident",
        Parallel => "parallel",
        Perpendicular => "perpendicular",
        Distance => "distance",
        Angle => "angle",
        Datum => "datum",
        AlignGrid => "align_grid",
        Expr => "expr",
    });
str_enum!(/// `SectionMarker.direction`.
    SectionDir { Left => "left", Right => "right" });

/// Colour value accepted on `Material.base_color` / `Material.cut_color`.
#[derive(Debug, Clone, PartialEq)]
pub enum Color {
    Css(String),
    Rgb([f64; 3]),
    Rgba([f64; 4]),
}

impl From<&str> for Color {
    fn from(s: &str) -> Self {
        Color::Css(s.to_string())
    }
}

impl From<String> for Color {
    fn from(s: String) -> Self {
        Color::Css(s)
    }
}

impl From<[f64; 3]> for Color {
    fn from(c: [f64; 3]) -> Self {
        Color::Rgb(c)
    }
}

impl From<[f64; 4]> for Color {
    fn from(c: [f64; 4]) -> Self {
        Color::Rgba(c)
    }
}

/// Returns the 4-corner CCW flat boundary `[x0,y0, x1,y0, x1,y1, x0,y1]` for an axis-aligned rectangle.
pub fn rect_boundary(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

/// Column-major 4×4 identity matrix.
pub fn identity_mat4() -> [f64; 16] {
    [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ]
}

/// Column-major 4×4 translation matrix.
pub fn translation_mat4(tx: f64, ty: f64, tz: f64) -> [f64; 16] {
    [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        tx, ty, tz, 1.0,
    ]
}
