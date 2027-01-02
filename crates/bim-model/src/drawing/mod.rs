//! 2D drawings of the compiled building (spec/cli.md, "Export, import, drawings"); the `bim-draw`
//! crate re-exports this module.
//!
//! [`View::parse`] reads a `--view` string, [`draw`] builds the [`Drawing`] of that view from the
//! document and its compiled [`Model`], and [`svg::to_svg`] writes it as SVG (`bim_draw::dxf` and
//! `bim_draw::pdf` write the same drawing, on the same [`paper`] frame, as DXF and PDF).
//!
//! # Views
//!
//! Each view is an orthographic projection with a viewing direction `f` (from the eye into the
//! scene) and paper axes `(u, v)` = `(p·r, p·v)` of [`bim_geom::OrthoView`] (`r = f × up`,
//! `v = r × f`):
//!
//! | View | `f` | `u` | `v` | Cut plane |
//! |---|---|---|---|---|
//! | `plan:<level>@<h>` | −z | x | y | z = level elevation + h |
//! | `section:x0,y0,x1,y1` | left of `d = (x1−x0, y1−y0)` | along `d` | z | the vertical plane through the line (unbounded) |
//! | `elevation:s` / `n` / `e` / `w` | +y / −y / −x / +x | x / −x / y / −y | z | none |
//!
//! # Content
//!
//! * **CUT** — in a plan or section, every element solid's section by the cut plane
//!   ([`bim_geom::section()`]): one region per entity whose rings are the outer loops and holes
//!   (even-odd).
//! * **HATCH** — 45° lines clipped to each cut region (every hatch point lies inside its region);
//!   every cut entity gets at least one hatch line.
//! * **PROJECTION / HIDDEN** — the visible and hidden feature edges of [`bim_geom::hlr()`]. In a
//!   plan or section only what lies beyond the cut plane is drawn: every solid is clipped to the
//!   far half-space (solids entirely on the viewer's side are dropped) and capped with its
//!   section, and the cap's own edges (which coincide with the CUT outline) are not repeated on
//!   these layers. In an elevation the whole model is projected.
//! * **Faces in the cut plane.** When a solid has a vertex on the cut plane (a plan cut exactly at
//!   a wall top or at a slab top), that solid is cut a micrometre on the viewer's side of the
//!   plane instead: faces lying in the plane count as beyond the cut, not as cut.
//! * **DIMENSION** — every `Dimension` entity whose `view` prop equals the view string: a line
//!   between the projections of its two referenced points and a text equal to their 3D distance in
//!   millimetres, rounded half up to an integer (`floor(d·1000 + 0.5)`). The value is derived from
//!   the document at drawing time, so it follows every edit (associativity). A Dimension whose
//!   references do not name entities with numeric `x` and `y` is not drawn.
//!
//! Every item carries the id (`_name`) of the entity it shows. Coordinates of a [`Drawing`] are
//! model metres in the view's `(u, v)` frame; [`svg::to_svg`] scales them to paper millimetres at
//! 1:100.

mod auto_dim;
mod clip;
pub mod ir;
mod layout;
pub mod paper;
mod rooms;
pub use rooms::space_rooms;
pub mod svg;
mod symbology;
pub use symbology::opening_tags;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bim_doc::{Document, Entity, EntityId, Value};
use bim_geom::{hlr, section, OrthoView, Plane3, Point3, Polygon3, Solid, Vec3};
use bim_incr::{Db, Query};
use bim_schema::{kind_discipline, Discipline, PlanRepr};

pub use ir::{
    format_area, format_datum_elevation, format_elevation, format_length, LayerDef, LineStyle,
    PathSegment, SymbolText, VectorDimensionSegment, VectorDrawing, VectorPrimitive,
};

use crate::build::Cx;
use crate::material::{MaterialDef, PartRole, TextureKind};
use crate::query::{
    DimensionsForInput, ElementIdsInput, ElementSolid, GlobalKindInput, KindOnLevelInput,
    OpeningsOfInput, Record, SlabOpeningsOfInput, SolidIdsInput, StairFlightsOfInput, WallLayers,
};
use crate::{entity_name, Mesh, Model, Session};

/// Paper millimetres per model metre at the default scale 1:100.
pub const SCALE: f64 = 10.0;

/// A drawing layer of spec/cli.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Layer {
    Cut,
    Projection,
    Hidden,
    Hatch,
    Dimension,
    Annotation,
    Grid,
    Symbol,
}

impl Layer {
    /// Every layer, in drawing order.
    pub const ALL: [Layer; 8] = [
        Layer::Hatch,
        Layer::Grid,
        Layer::Hidden,
        Layer::Projection,
        Layer::Symbol,
        Layer::Cut,
        Layer::Dimension,
        Layer::Annotation,
    ];

    /// The layer name (SVG `<g id>`, DXF layer, PDF OCG).
    pub fn name(self) -> &'static str {
        match self {
            Layer::Cut => "CUT",
            Layer::Projection => "PROJECTION",
            Layer::Hidden => "HIDDEN",
            Layer::Hatch => "HATCH",
            Layer::Dimension => "DIMENSION",
            Layer::Annotation => "ANNOTATION",
            Layer::Grid => "GRID",
            Layer::Symbol => "SYMBOL",
        }
    }

    /// The lineweight in paper millimetres.
    pub fn width(self) -> f64 {
        match self {
            Layer::Cut => 0.50,
            Layer::Projection => 0.25,
            Layer::Hidden | Layer::Dimension | Layer::Annotation | Layer::Symbol => 0.18,
            Layer::Hatch | Layer::Grid => 0.13,
        }
    }

    /// Whether strokes on this layer are dashed (ISO 128 dashed line).
    pub fn dashed(self) -> bool {
        self == Layer::Hidden
    }

    /// Whether strokes on this layer are dash-dot (ISO 128 dash-dot grid line).
    pub fn dash_dot(self) -> bool {
        self == Layer::Grid
    }
}

/// A point of the drawing: `(u, v)` in model metres.
pub type P2 = [f64; 2];

/// Horizontal text alignment anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextAnchor {
    Left,
    Center,
    Right,
}

impl TextAnchor {
    pub fn as_str(self) -> &'static str {
        match self {
            TextAnchor::Left => "left",
            TextAnchor::Center => "center",
            TextAnchor::Right => "right",
        }
    }
}

/// One primitive inside a [`Shape::Symbol`].
#[derive(Debug, Clone, PartialEq)]
pub enum SymbolPrim {
    Line([P2; 2]),
    Arc {
        center: P2,
        radius: f64,
        start_angle: f64,
        end_angle: f64,
        dashed: bool,
    },
    Circle {
        center: P2,
        radius: f64,
        fill: Option<String>,
    },
    Polygon {
        pts: Vec<P2>,
        filled: bool,
    },
    Text {
        at: P2,
        text: String,
        height_mm: f64,
        anchor: TextAnchor,
        rotation: f64,
    },
}

/// The geometry of one drawing item.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// A region bounded by closed rings under the even-odd rule (outer loops and holes).
    Region(Vec<Vec<P2>>),
    /// Separate straight segments.
    Lines(Vec<[P2; 2]>),
    /// A circular arc in model `(u, v)` metres (CCW angles in radians).
    Arc {
        center: P2,
        radius: f64,
        start_angle: f64,
        end_angle: f64,
        dashed: bool,
    },
    /// A circle in model `(u, v)` metres with optional fill colour.
    Circle {
        center: P2,
        radius: f64,
        fill: Option<String>,
    },
    /// A closed filled or patterned region.
    Fill {
        rings: Vec<Vec<P2>>,
        pattern: String,
        color: Option<String>,
    },
    /// A Unicode text annotation positioned at `at` (model metres), sized in paper mm.
    Text {
        at: P2,
        text: String,
        height_mm: f64,
        anchor: TextAnchor,
        rotation: f64,
    },
    /// A dimension directly between two points, labelled `text`.
    Dimension { a: P2, b: P2, text: String },
    /// A dimension with witness lines shifted perpendicular to `a -> b` by `offset` metres.
    OffsetDimension { a: P2, b: P2, offset: f64, text: String },
    /// A grouped architectural symbol (door, window, stair, catalogue fixture, datum, callout).
    Symbol {
        symbol_type: String,
        origin: P2,
        rotation: f64,
        primitives: Vec<SymbolPrim>,
    },
}

/// One item: geometry on a layer, showing one entity.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub layer: Layer,
    /// The id (`_name`) of the entity shown.
    pub entity: String,
    pub shape: Shape,
}

/// One closed cut region carrying a named material hatch pattern (e.g. one layer of a cut wall).
#[derive(Debug, Clone, PartialEq)]
pub struct HatchRegion {
    /// The id (`_name`) of the entity shown.
    pub entity: String,
    /// Normalized hatch pattern name (`brick`, `insulation`, `concrete`, `wood`, `glass`, `steel`, `solid`, `ansi31`).
    pub pattern: String,
    /// Closed rings in model `(u, v)` metres (outer loop + optional holes, even-odd).
    pub rings: Vec<Vec<P2>>,
}

/// A drawing of one view.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawing {
    /// The view string it was drawn for.
    pub view: String,
    pub items: Vec<Item>,
    /// Legacy optional 2D plan symbols: `(entity_name, model_space_line_segments)`.
    pub symbols: Vec<(String, Vec<[P2; 2]>)>,
    /// Per-region / per-layer hatch fills carrying material hatch pattern names.
    pub hatch_regions: Vec<HatchRegion>,
    /// Paper millimetres per model metre (default [`SCALE`] = 10.0 for 1:100).
    pub scale: f64,
    /// Active project display units (`"mm"`, `"m"`, `"ft-in"`).
    pub display_units: String,
    /// Optional layout-solver overrides `(model_pos, rotation_rad)` for `Layer::Dimension` items keyed by `items` index.
    pub dim_label_overrides: BTreeMap<usize, (P2, f64)>,
    /// Optional model-space crop rectangle `[x, y, w, h]` for `detail:` views.
    pub crop: Option<[f64; 4]>,
}

impl Default for Drawing {
    fn default() -> Self {
        Self {
            view: String::new(),
            items: Vec::new(),
            symbols: Vec::new(),
            hatch_regions: Vec::new(),
            scale: SCALE,
            display_units: "mm".into(),
            dim_label_overrides: BTreeMap::new(),
            crop: None,
        }
    }
}

/// The kind of a view, with its resolved parameters.
#[derive(Debug, Clone, PartialEq)]
pub enum ViewKind {
    /// Plan of a level, cut at absolute height `z` (level datum at `level_z`).
    Plan { level: EntityId, z: f64, level_z: f64 },
    /// Vertical section through the line from `p0` along the unit direction `d`.
    Section { p0: P2, d: P2 },
    /// Elevation looking from the side `side` (`'n'`, `'s'`, `'e'` or `'w'`).
    Elevation { side: char },
}

/// A parsed `--view` specification (with optional depth, hidden-line, discipline, underlay, overhead, auto_dims, scale).
#[derive(Debug, Clone, PartialEq)]
pub struct ViewSpec {
    /// The base view string (`plan:<level>@<h>`, `section:...`, `elevation:...`) for Dimension matching.
    pub text: String,
    pub kind: ViewKind,
    /// Optional far clip depth in metres beyond the cut plane (or front-most model point for elevations).
    pub depth: Option<f64>,
    /// Explicit hidden-line override (`Some(true)` = on, `Some(false)` = off, `None` = spec default).
    pub hidden: Option<bool>,
    /// Optional discipline filter (`None` or empty = all disciplines).
    pub disciplines: Option<Vec<Discipline>>,
    /// Optional underlay level for plan views (`underlay=<level>`): `(level_id, elevation)`.
    pub underlay: Option<(EntityId, f64)>,
    /// Optional overhead projection toggle for plan views (`overhead=on`).
    pub overhead: bool,
    /// Automatic exterior/vertical dimension chains (`auto_dims=on|off`, default `false`).
    pub auto_dims: bool,
    /// Optional drawing scale denominator (default 100.0 for 1:100).
    pub scale_denom: Option<f64>,
    /// Optional model-space crop rectangle `[x, y, w, h]` for enlarged `detail:<view>@x,y,w,h` views.
    pub crop: Option<[f64; 4]>,
}

/// Alias for [`ViewSpec`] preserving existing callers.
pub type View = ViewSpec;

/// Why a view string is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewError(pub String);

impl std::fmt::Display for ViewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ViewError {}

/// A finite number written exactly as `s` (no surrounding whitespace is accepted).
fn finite(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|x| x.is_finite())
}

/// How a plan view's level resolved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LevelLookup {
    /// Not a live `Level` entity.
    Missing,
    /// A Level without a finite numeric `elevation` prop.
    NoElevation,
    /// A Level at this elevation.
    Elevation(f64),
}

impl LevelLookup {
    /// The lookup of `id` in `doc` (the Level's own `elevation` prop).
    pub fn in_document(doc: &Document, id: EntityId) -> LevelLookup {
        LevelLookup::of(doc.get(id))
    }

    fn of(e: Option<&Entity>) -> LevelLookup {
        match e {
            Some(e) if e.kind == "Level" => match e.props.get("elevation") {
                Some(Value::Num(z)) if z.is_finite() => LevelLookup::Elevation(*z),
                _ => LevelLookup::NoElevation,
            },
            _ => LevelLookup::Missing,
        }
    }
}

impl ViewSpec {
    /// Parses `plan:<level>@<h>`, `section:<x0>,<y0>,<x1>,<y1>` or `elevation:<n|s|e|w>`, with
    /// optional inline parameters separated by `;` (or trailing `,key=val`): `depth=<m>`,
    /// `hidden=on|off`, `discipline=<list>`, `underlay=<level>`, `overhead=on|off`, `scale=<n>`.
    pub fn parse(doc: &Document, text: &str) -> Result<ViewSpec, ViewError> {
        ViewSpec::parse_with(text, |id| LevelLookup::in_document(doc, id))
    }

    /// [`ViewSpec::parse`] with the level looked up by `level` (the id is the level name as written,
    /// [`EntityId::parse`]).
    pub fn parse_with(text: &str, level: impl Fn(EntityId) -> LevelLookup) -> Result<ViewSpec, ViewError> {
        Self::parse_with_dyn(text, &level)
    }

    fn parse_with_dyn(text: &str, level: &dyn Fn(EntityId) -> LevelLookup) -> Result<ViewSpec, ViewError> {
        let err = |m: String| Err(ViewError(format!("invalid view `{text}`: {m}")));
        let (base_part, inline_opts) = split_view_options(text);
        let Some((kind_str, arg)) = base_part.split_once(':') else {
            return err("expected plan:<level>@<h>, section:<x0>,<y0>,<x1>,<y1> or elevation:<n|s|e|w>".into());
        };
        let mut opts: Vec<&str> = inline_opts;
        let (base_arg, kind) = match kind_str {
            "plan" => {
                let (head, extra) = split_comma_options(arg);
                opts.extend(extra);
                let Some((name, h)) = head.rsplit_once('@') else {
                    return err("a plan view is plan:<level>@<cut height>".into());
                };
                let Some(h) = finite(h) else {
                    return err(format!("cut height `{h}` is not a finite number"));
                };
                let level_id = EntityId::parse(name);
                let elevation = match level(level_id) {
                    LevelLookup::Elevation(z) => z,
                    LevelLookup::NoElevation => return err(format!("level `{name}` has no numeric elevation")),
                    LevelLookup::Missing => return err(format!("`{name}` is not a Level of the document")),
                };
                (head, ViewKind::Plan { level: level_id, z: elevation + h, level_z: elevation })
            }
            "section" => {
                let (head, extra) = split_comma_options(arg);
                opts.extend(extra);
                let parts: Vec<&str> = head.split(',').collect();
                let nums: Option<Vec<f64>> = parts.iter().map(|s| finite(s)).collect();
                let Some(n) = nums.filter(|n| n.len() == 4) else {
                    return err("a section view is section:<x0>,<y0>,<x1>,<y1> (four finite numbers)".into());
                };
                let (dx, dy) = (n[2] - n[0], n[3] - n[1]);
                let len = dx.hypot(dy);
                if !len.is_finite() {
                    return err("the section line's length is out of range (not a finite number)".into());
                }
                if !(len > 0.0) {
                    return err("the section line has zero length".into());
                }
                (head, ViewKind::Section { p0: [n[0], n[1]], d: [dx / len, dy / len] })
            }
            "elevation" => {
                let (head, extra) = split_comma_options(arg);
                opts.extend(extra);
                let vk = match head {
                    "n" | "s" | "e" | "w" => ViewKind::Elevation { side: head.chars().next().unwrap_or('s') },
                    _ => return err("an elevation view is elevation:<n|s|e|w>".into()),
                };
                (head, vk)
            }
            "detail" => {
                let Some((parent_str, crop_and_opts)) = arg.rsplit_once('@') else {
                    return err("a detail view is detail:<view>@<x>,<y>,<w>,<h>".into());
                };
                let (crop_head, extra) = split_comma_options(crop_and_opts);
                let crop_parts: Vec<&str> = crop_head.split(',').collect();
                let nums: Option<Vec<f64>> = crop_parts.iter().map(|s| finite(s)).collect();
                let Some(n) = nums.filter(|n| n.len() == 4) else {
                    return err("detail crop must be x,y,w,h (four finite numbers)".into());
                };
                if !(n[2] > 0.0 && n[3] > 0.0) {
                    return err("detail crop width and height must be positive".into());
                }
                let mut parent = Self::parse_with_dyn(parent_str, level)?;
                if parent.crop.is_some() {
                    return err("nested detail: views are not supported".into());
                }
                parent.crop = Some([n[0], n[1], n[2], n[3]]);
                parent.text = format!(
                    "detail:{}@{},{},{},{}",
                    parent.text,
                    paper::num(n[0]),
                    paper::num(n[1]),
                    paper::num(n[2]),
                    paper::num(n[3]),
                );
                let mut all_opts = extra;
                all_opts.extend(opts);
                for opt in all_opts {
                    let Some((k, v)) = opt.split_once('=') else {
                        return err(format!("expected `key=value` option, got `{opt}`"));
                    };
                    apply_view_option(&mut parent, k, v, text, level, &err)?;
                }
                return Ok(parent);
            }
            _ => return err(format!("unknown view kind `{kind_str}`")),
        };

        let mut spec = ViewSpec {
            text: format!("{kind_str}:{base_arg}"),
            kind,
            depth: None,
            hidden: None,
            disciplines: None,
            underlay: None,
            overhead: false,
            auto_dims: false,
            scale_denom: None,
            crop: None,
        };

        for opt in opts {
            let Some((k, v)) = opt.split_once('=') else {
                return err(format!("expected `key=value` option, got `{opt}`"));
            };
            apply_view_option(&mut spec, k, v, text, level, &err)?;
        }
        Ok(spec)
    }

    /// The orthographic view (direction into the scene and up hint).
    pub fn ortho(&self) -> OrthoView {
        match self.kind {
            ViewKind::Plan { .. } => OrthoView::new(Vec3::new(0.0, 0.0, -1.0), Vec3::Y),
            ViewKind::Section { d, .. } => OrthoView::new(Vec3::new(-d[1], d[0], 0.0), Vec3::Z),
            ViewKind::Elevation { side } => {
                let f = match side {
                    'n' => Vec3::new(0.0, -1.0, 0.0),
                    'e' => Vec3::new(-1.0, 0.0, 0.0),
                    'w' => Vec3::new(1.0, 0.0, 0.0),
                    _ => Vec3::new(0.0, 1.0, 0.0),
                };
                OrthoView::new(f, Vec3::Z)
            }
        }
    }

    /// The depth `c` of the cut plane `p·f = c` (`f` the unit viewing direction), if the view cuts.
    pub fn cut_depth(&self) -> Option<f64> {
        match self.kind {
            ViewKind::Plan { z, .. } => Some(-z),
            ViewKind::Section { p0, d } => Some(-d[1] * p0[0] + d[0] * p0[1]),
            ViewKind::Elevation { .. } => None,
        }
    }

    /// The far clip depth `c_far` (`p·f ≤ c_far`), if bounded.
    /// For plans, defaults to `[level.elevation - 0.05, cut]` unless `depth` is explicitly set.
    /// For elevations, `depth` is measured from `model_min_depth` along `f`.
    pub fn far_depth(&self, model_min_depth: Option<f64>) -> Option<f64> {
        match self.kind {
            ViewKind::Plan { z, level_z, .. } => {
                if let Some(d) = self.depth {
                    Some(-z + d)
                } else {
                    let z_min = (level_z - 0.05).min(z);
                    Some(-z_min)
                }
            }
            ViewKind::Section { p0, d } => self.depth.map(|dep| (-d[1] * p0[0] + d[0] * p0[1]) + dep),
            ViewKind::Elevation { .. } => self.depth.and_then(|dep| model_min_depth.map(|m| m + dep)),
        }
    }

    /// Whether `HIDDEN` lines are emitted for this view (spec/cli.md: default `off` for
    /// architectural elevations, `on` for structural/MEP coordination elevations and plans/sections).
    pub fn effective_hidden(&self) -> bool {
        if let Some(h) = self.hidden {
            return h;
        }
        match self.kind {
            ViewKind::Elevation { .. } => match &self.disciplines {
                Some(ds)
                    if !ds.is_empty()
                        && !ds.contains(&Discipline::Arch)
                        && (ds.contains(&Discipline::Struct) || ds.contains(&Discipline::Mep)) =>
                {
                    true
                }
                _ => false,
            },
            ViewKind::Plan { .. } | ViewKind::Section { .. } => true,
        }
    }

    /// Whether an entity of `kind` passes this view's discipline filter.
    pub fn allows_kind(&self, kind: &str) -> bool {
        match &self.disciplines {
            None => true,
            Some(ds) if ds.is_empty() => true,
            Some(ds) => ds.contains(&kind_discipline(kind)),
        }
    }

    /// Paper millimetres per model metre (default `10.0` for 1:100).
    pub fn paper_scale(&self) -> f64 {
        match self.scale_denom {
            Some(s) if s > 0.0 && s.is_finite() => 1000.0 / s,
            _ => SCALE,
        }
    }

    /// Whether an element with vertical span `[lo_z, hi_z]` belongs to a plan view's default depth
    /// range `[level.elevation - 0.05, cut]`. Excludes downstairs vertical elements whose top
    /// terminates at or below `level.elevation` (while retaining floor slabs/landings/foundations/beams
    /// belonging to the level itself).
    pub fn in_plan_range(&self, kind: &str, lo_z: f64, hi_z: f64) -> bool {
        let ViewKind::Plan { z, level_z, .. } = self.kind else {
            return true;
        };
        if let Some(d) = self.depth {
            let z_min = z - d;
            return hi_z >= z_min - 1e-6 && lo_z <= z + 1e-6;
        }
        let z_min = (level_z - 0.05).min(z);
        if hi_z < z_min - 1e-6 || lo_z > z + 1e-6 {
            return false;
        }
        if hi_z <= level_z + 1e-6 && z >= level_z - 1e-6 {
            return matches!(kind, "Slab" | "StairLanding" | "Foundation" | "Beam" | "Site");
        }
        true
    }

    /// The paper coordinates `(u, v)` of a model point, in metres.
    pub fn project(&self, p: Point3) -> P2 {
        let [_, r, v] = frame(&self.ortho());
        [p.to_vec().dot(r), p.to_vec().dot(v)]
    }

    /// Parent view string (`plan:...`, `section:...`, `elevation:...`) stripped of `detail:...` wrapper.
    pub fn parent_view_text(&self) -> &str {
        if self.crop.is_some() {
            if let Some(rest) = self.text.strip_prefix("detail:") {
                if let Some((parent, _)) = rest.rsplit_once('@') {
                    return parent;
                }
            }
        }
        &self.text
    }
}

fn apply_view_option(
    spec: &mut ViewSpec,
    k: &str,
    v: &str,
    text: &str,
    level: &dyn Fn(EntityId) -> LevelLookup,
    err: &impl Fn(String) -> Result<ViewSpec, ViewError>,
) -> Result<(), ViewError> {
    let fail = |m: String| -> Result<(), ViewError> { Err(err(m).unwrap_err()) };
    match k {
        "depth" => {
            let Some(d) = finite(v).filter(|d| *d > 0.0) else {
                return fail(format!("depth `{v}` must be a positive finite number"));
            };
            spec.depth = Some(d);
        }
        "hidden" => {
            spec.hidden = Some(match v {
                "on" => true,
                "off" => false,
                _ => return fail(format!("hidden `{v}` must be `on` or `off`")),
            });
        }
        "auto_dims" => {
            spec.auto_dims = match v {
                "on" => true,
                "off" => false,
                _ => return fail(format!("auto_dims `{v}` must be `on` or `off`")),
            };
        }
        "discipline" => {
            let ds = parse_disciplines(v).map_err(|m| ViewError(format!("invalid view `{text}`: {m}")))?;
            spec.disciplines = Some(ds);
        }
        "underlay" => {
            if !matches!(spec.kind, ViewKind::Plan { .. }) {
                return fail("`underlay` applies to plan views only".into());
            }
            let uid = EntityId::parse(v);
            let uelev = match level(uid) {
                LevelLookup::Elevation(z) => z,
                LevelLookup::NoElevation => return fail(format!("underlay level `{v}` has no numeric elevation")),
                LevelLookup::Missing => return fail(format!("underlay `{v}` is not a Level of the document")),
            };
            spec.underlay = Some((uid, uelev));
        }
        "overhead" => {
            if !matches!(spec.kind, ViewKind::Plan { .. }) {
                return fail("`overhead` applies to plan views only".into());
            }
            spec.overhead = match v {
                "on" => true,
                "off" => false,
                _ => return fail(format!("overhead `{v}` must be `on` or `off`")),
            };
        }
        "scale" => {
            let s = parse_scale_denom(v).map_err(|m| ViewError(format!("invalid view `{text}`: {m}")))?;
            spec.scale_denom = Some(s);
        }
        _ => return fail(format!("unknown view option `{k}`")),
    }
    Ok(())
}

/// Resolves the active `Site.display_units` (`"mm"`, `"m"`, `"ft-in"`, default `"mm"`).
pub fn project_display_units(doc: &Document) -> String {
    let sites: Vec<Arc<Entity>> = doc.entities().filter(|e| e.kind == "Site").cloned().map(Arc::new).collect();
    symbology::display_units_from(&sites)
}

/// Pass 1 pure model-space bounds `(lo, hi)` of `view` in `(u, v)` metres, computed without
/// drafting text, hatches, tags, halos, or dimensions at a guessed scale.
pub fn view_bounds(doc: &Document, model: &Model, view: &View) -> (P2, P2) {
    if let Some([cx, cy, cw, ch]) = view.crop {
        return ([cx, cy], [cx + cw.max(1e-6), cy + ch.max(1e-6)]);
    }
    let is_plan = matches!(view.kind, ViewKind::Plan { .. });
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let mut grow = |p: P2| {
        if p[0].is_finite() && p[1].is_finite() {
            lo[0] = lo[0].min(p[0]);
            lo[1] = lo[1].min(p[1]);
            hi[0] = hi[0].max(p[0]);
            hi[1] = hi[1].max(p[1]);
        }
    };
    let get = |id: EntityId| doc.get(id).cloned().map(Arc::new);
    let [f, r, v] = frame(&view.ortho());
    let proj = |p: Point3| -> P2 { [p.to_vec().dot(r), p.to_vec().dot(v)] };
    let far_depth = if matches!(view.kind, ViewKind::Elevation { .. }) && view.depth.is_some() {
        let mut min_d = f64::INFINITY;
        for e in &model.elements {
            if e.kind == "Site" || !view.allows_kind(&e.kind) {
                continue;
            }
            for p in &e.mesh.positions {
                min_d = min_d.min(p.to_vec().dot(f));
            }
        }
        view.far_depth(min_d.is_finite().then_some(min_d))
    } else {
        view.far_depth(None)
    };
    let cut_d = view.cut_depth();

    for e in &model.elements {
        if e.kind == "Site" || (is_plan && e.kind == "Opening") || !view.allows_kind(&e.kind) {
            continue;
        }
        let Some((elo, ehi)) = e.mesh.bounds() else { continue };
        if is_plan && !view.in_plan_range(&e.kind, elo.z, ehi.z) {
            continue;
        }
        if is_plan && symbology::effective_plan_repr(&e.kind, doc.get(e.id), &get) == PlanRepr::Symbolic2D {
            // Symbolic 2D fixtures/doors still contribute their footprint corners to bounds.
        }
        let corners = [
            Point3::new(elo.x, elo.y, elo.z),
            Point3::new(ehi.x, elo.y, elo.z),
            Point3::new(elo.x, ehi.y, elo.z),
            Point3::new(ehi.x, ehi.y, elo.z),
            Point3::new(elo.x, elo.y, ehi.z),
            Point3::new(ehi.x, elo.y, ehi.z),
            Point3::new(elo.x, ehi.y, ehi.z),
            Point3::new(ehi.x, ehi.y, ehi.z),
        ];
        if let Some(cd) = cut_d {
            let mut min_d = f64::INFINITY;
            let mut max_d = f64::NEG_INFINITY;
            for c in &corners {
                let d = c.to_vec().dot(f);
                min_d = min_d.min(d);
                max_d = max_d.max(d);
            }
            if max_d < cd - 1e-6 {
                continue;
            }
            if let Some(fd) = far_depth {
                if min_d > fd + 1e-6 {
                    continue;
                }
            }
        }
        // For section/elevation/plan with exact mesh vertices, project element vertices within clip depth.
        let mut any_in = false;
        for &p in &e.mesh.positions {
            let d = p.to_vec().dot(f);
            if let Some(cd) = cut_d {
                if d < cd - 1e-4 {
                    continue;
                }
            }
            if let Some(fd) = far_depth {
                if d > fd + 1e-4 {
                    continue;
                }
            }
            grow(proj(p));
            any_in = true;
        }
        if !any_in {
            for c in &corners {
                grow(proj(*c));
            }
        }
    }

    // Include authored Dimension endpoints belonging to this view.
    let dim_view = view.parent_view_text();
    for e in doc.entities() {
        if e.kind == "Dimension" && matches!(e.props.get("view"), Some(Value::Text(t)) if t == dim_view) {
            let add_ref = |id: EntityId, grow: &mut dyn FnMut(P2)| {
                if let Some(pe) = doc.get(id) {
                    if let (Some(Value::Num(x)), Some(Value::Num(y))) = (pe.props.get("x"), pe.props.get("y")) {
                        let z = match pe.props.get("z") {
                            Some(Value::Num(z)) if z.is_finite() => *z,
                            _ => 0.0,
                        };
                        grow(proj(Point3::new(*x, *y, z)));
                    }
                }
            };
            if let Some(Value::Ref(a)) = e.props.get("a") {
                add_ref(*a, &mut grow);
            }
            if let Some(Value::Ref(b)) = e.props.get("b") {
                add_ref(*b, &mut grow);
            }
            if let Some(Value::List(chain)) = e.props.get("chain") {
                for item in chain {
                    if let Value::Ref(id) = item {
                        add_ref(*id, &mut grow);
                    }
                }
            }
        }
    }

    // Include Site earth cut vertical extent when visible in elevations/sections.
    if !is_plan && view.allows_kind("Site") && lo[0].is_finite() {
        for s in doc.entities().filter(|e| e.kind == "Site") {
            let earth_depth = match s.props.get("earth_depth") {
                Some(Value::Num(x)) if x.is_finite() => (*x).max(0.0),
                _ => 1.5,
            };
            let ground_z = match s.props.get("ground_elevation") {
                Some(Value::Num(x)) if x.is_finite() => *x,
                _ => 0.0,
            };
            if earth_depth > 0.0 {
                lo[1] = lo[1].min(ground_z - earth_depth);
            }
        }
    }

    if !(lo[0].is_finite() && hi[0].is_finite()) {
        ([0.0, 0.0], [1.0, 1.0])
    } else {
        (lo, hi)
    }
}

/// Parses a comma-separated list of disciplines (`arch`, `struct`, `mep`, `site`, `annotation`).
pub fn parse_disciplines(s: &str) -> Result<Vec<Discipline>, String> {
    let mut out = Vec::new();
    for part in s.split(',') {
        let Some(d) = Discipline::parse(part) else {
            return Err(format!("unknown discipline `{part}` (expected arch, struct, mep, site, annotation)"));
        };
        if !out.contains(&d) {
            out.push(d);
        }
    }
    if out.is_empty() {
        return Err("discipline list must not be empty".into());
    }
    Ok(out)
}

/// Parses a scale denominator (`"100"` or `"1:100"` -> `100.0`).
pub fn parse_scale_denom(s: &str) -> Result<f64, String> {
    let raw = s.strip_prefix("1:").unwrap_or(s);
    finite(raw)
        .filter(|x| *x > 0.0)
        .ok_or_else(|| format!("scale `{s}` must be a positive finite number (e.g. 100 or 1:100)"))
}

fn split_view_options(text: &str) -> (&str, Vec<&str>) {
    let mut parts = text.split(';');
    let base = parts.next().unwrap_or(text);
    let opts: Vec<&str> = parts.collect();
    (base, opts)
}

fn split_comma_options(arg: &str) -> (&str, Vec<&str>) {
    let mut first_opt = None;
    for (idx, part) in arg.split(',').enumerate() {
        if part.contains('=') {
            first_opt = Some(idx);
            break;
        }
    }
    let Some(idx) = first_opt else {
        return (arg, Vec::new());
    };
    let mut split_byte = 0;
    for (i, part) in arg.split(',').enumerate() {
        if i == idx {
            let head = if split_byte > 0 { &arg[..split_byte - 1] } else { "" };
            let opts: Vec<&str> = arg[split_byte..].split(',').collect();
            return (head, opts);
        }
        split_byte += part.len() + 1;
    }
    (arg, Vec::new())
}

fn frame(o: &OrthoView) -> [Vec3; 3] {
    // Every view built by `View::ortho` has a unit direction perpendicular to its up hint.
    o.frame().unwrap_or([Vec3::Y, Vec3::X, Vec3::Z])
}

/// Hatch line spacing in model metres (1.5 mm on paper at 1:100).
pub const HATCH_SPACING: f64 = 0.15;

/// Resolves a normalized hatch pattern name (`brick`, `insulation`, `concrete`, `wood`, `glass`,
/// `steel`, `solid`, `ansi31`) from a material's `hatch_pattern` or `name`.
pub fn normalize_hatch_pattern(s: &str) -> &'static str {
    let lower = s.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return "ansi31";
    }
    if lower == "solid" || lower.contains("solid") {
        "solid"
    } else if lower.contains("brick") || lower.contains("masonry") {
        "brick"
    } else if lower.contains("insul") {
        "insulation"
    } else if lower.contains("conc") {
        "concrete"
    } else if lower.contains("wood") || lower.contains("timber") {
        "wood"
    } else if lower.contains("glass") || lower.contains("glaz") {
        "glass"
    } else if lower.contains("steel") || lower.contains("metal") {
        "steel"
    } else if lower == "ansi31" {
        "ansi31"
    } else {
        "ansi31"
    }
}

fn material_hatch_from_entity(mat: Option<&Entity>, fallback_name: &str) -> String {
    if let Some(m) = mat.filter(|m| m.kind == "Material") {
        if let Some(Value::Text(hp)) = m.props.get("hatch_pattern") {
            if !hp.trim().is_empty() {
                return normalize_hatch_pattern(hp).to_string();
            }
        }
        if let Some(Value::Text(name)) = m.props.get("name") {
            if !name.trim().is_empty() {
                return normalize_hatch_pattern(name).to_string();
            }
        }
    }
    normalize_hatch_pattern(fallback_name).to_string()
}

fn element_default_hatch(e: Option<&Entity>, get: impl Fn(EntityId) -> Option<Arc<Entity>>) -> String {
    let Some(e) = e else { return "ansi31".into() };
    if let Some(Value::Ref(mid)) = e.props.get("material") {
        return material_hatch_from_entity(get(*mid).as_deref(), "");
    }
    "ansi31".into()
}

/// Builds the drawing of `view` from `doc` and its compiled `model` (see the module docs).
/// If a thread-local [`crate::extension::GeometryProvider`] is active, invokes `draw_2d` for
/// visible extension entities.
pub fn draw(doc: &Document, model: &Model, view: &View) -> Drawing {
    let provider = crate::extension::active_geometry_provider();
    draw_inner(doc, model, view, provider.as_deref())
}

/// Like [`draw`], invoking `provider` explicitly for visible extension entities' 2D symbology.
pub fn draw_with_provider(
    doc: &Document,
    model: &Model,
    view: &View,
    provider: &dyn crate::extension::GeometryProvider,
) -> Drawing {
    draw_inner(doc, model, view, Some(provider))
}

/// Invokes `provider.draw_2d` for every visible extension entity in `doc` and appends the parsed
/// typed `bim-draw` vector IR primitives to `drawing`.
pub fn apply_provider_2d(
    doc: &Document,
    view: &View,
    drawing: &mut Drawing,
    provider: &dyn crate::extension::GeometryProvider,
) {
    let view_kind = match view.kind {
        ViewKind::Plan { .. } => "plan",
        ViewKind::Section { .. } => "section",
        ViewKind::Elevation { .. } => "elevation",
    };
    let mut exts: Vec<(String, &Entity)> = doc
        .entities()
        .filter(|e| e.kind.contains(':') && view.allows_kind(&e.kind) && provider.supports_kind(&e.kind))
        .map(|e| (entity_name(e), e))
        .collect();
    exts.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    for (name, e) in exts {
        let props_json = crate::extension::entity_props_json_in_doc(doc, e);
        if let Some(Ok(ir_json)) = provider.draw_2d(&name, e, &props_json, view_kind) {
            if let Ok(prims) = ir::parse_primitives_json(&ir_json) {
                let (items, hatches) = ir::primitives_to_drawing_items(&prims, &name);
                drawing.items.extend(items);
                drawing.hatch_regions.extend(hatches);
            }
        }
    }
}

fn draw_inner(
    doc: &Document,
    model: &Model,
    view: &View,
    provider: Option<&dyn crate::extension::GeometryProvider>,
) -> Drawing {
    let get = |id: EntityId| doc.get(id).cloned().map(Arc::new);
    let mut all_ents: Vec<Arc<Entity>> = doc.entities().cloned().map(Arc::new).collect();
    all_ents.sort_by(|a, b| entity_name(a).cmp(&entity_name(b)).then_with(|| a.id.cmp(&b.id)));
    let display_units = symbology::display_units_from(&all_ents);
    let is_plan = matches!(view.kind, ViewKind::Plan { .. });

    let [f, _, _] = frame(&view.ortho());
    // Compute front-most model depth along `f` when an elevation has explicit `depth`.
    let model_min_depth = if matches!(view.kind, ViewKind::Elevation { .. }) && view.depth.is_some() {
        let mut min_d = f64::INFINITY;
        for e in &model.elements {
            if e.kind == "Site" || !view.allows_kind(&e.kind) {
                continue;
            }
            for p in &e.mesh.positions {
                min_d = min_d.min(p.to_vec().dot(f));
            }
        }
        min_d.is_finite().then_some(min_d)
    } else {
        None
    };
    let far_depth = view.far_depth(model_min_depth);

    // Lazily construct a Session only if this view cuts and there is at least one visible Wall,
    // so per-layer wall hatches use `Session::wall_layers_by_id` without eager overhead.
    let mut layer_session: Option<Session> = None;
    let mut parts_with_ids: Vec<(EntityId, Arc<Cut>)> = model
        .elements
        .iter()
        .filter(|e| {
            if e.kind == "Site" || (is_plan && e.kind == "Opening") || !view.allows_kind(&e.kind) {
                return false;
            }
            if is_plan && symbology::effective_plan_repr(&e.kind, doc.get(e.id), &get) == PlanRepr::Symbolic2D {
                return false;
            }
            true
        })
        .filter_map(|e| {
            let default_pat = element_default_hatch(doc.get(e.id), get);
            let wall_layers_data = if view.cut_depth().is_some() && e.kind == "Wall" {
                let sess = layer_session.get_or_insert_with(|| Session::from_document(doc));
                sess.wall_layers_by_id(e.id)
            } else {
                None
            };
            let layer_refs: Option<Vec<(String, &Mesh)>> = wall_layers_data.as_ref().map(|ls| {
                ls.iter()
                    .map(|l| {
                        let pat = if !l.material.hatch_pattern.trim().is_empty() && l.material.hatch_pattern != "ansi31" {
                            normalize_hatch_pattern(&l.material.hatch_pattern).to_string()
                        } else {
                            material_hatch_from_entity(l.material_id.and_then(|id| doc.get(id)), &l.material.name)
                        };
                        (pat, &l.mesh)
                    })
                    .collect()
            });
            element_cut_with_layers(
                view,
                &e.name,
                &e.kind,
                &e.mesh,
                &e.mesh.to_solid(),
                far_depth,
                layer_refs.as_deref(),
                &default_pat,
            )
            .map(|c| (e.id, Arc::new(c)))
        })
        .collect();
    let mut parts: Vec<Arc<Cut>> = parts_with_ids.iter().map(|(_, c)| Arc::clone(c)).collect();
    if !is_plan && !view.effective_hidden() {
        for (id, _) in &parts_with_ids {
            if let Some(occl) = double_door_astragal_cut(view, *id, far_depth, &get) {
                parts.push(Arc::new(occl));
            }
        }
    }

    let dim_view_key = view.parent_view_text();
    let mut dims: Vec<(String, EntityId)> = doc
        .entities()
        .filter(|e| e.kind == "Dimension" && matches!(e.props.get("view"), Some(Value::Text(t)) if *t == dim_view_key))
        .map(|e| (entity_name(e), e.id))
        .collect();
    dims.sort();
    let items = symbology::dimension_items_with_units(view, dims.iter().map(|(_, id)| *id), &display_units, get);
    let mut drawing = compose(view, &parts, items);
    drawing.display_units = display_units.clone();

    // Plan extras: overhead/underlay dashed outlines + 2D symbology & annotations + auto_dims + layout solver.
    if let ViewKind::Plan { level, z, level_z } = view.kind {
        if view.overhead {
            add_plan_dashed_band(
                view,
                &mut drawing,
                model.elements.iter().filter(|e| e.kind != "Opening" && e.kind != "Site" && view.allows_kind(&e.kind)).map(|e| (e.name.as_str(), &e.mesh)),
                z + 1e-4,
                f64::INFINITY,
            );
        }
        if let Some((_, underlay_z)) = view.underlay {
            add_plan_dashed_band(
                view,
                &mut drawing,
                model.elements.iter().filter(|e| e.kind != "Opening" && e.kind != "Site" && view.allows_kind(&e.kind)).map(|e| (e.name.as_str(), &e.mesh)),
                underlay_z - 0.05,
                level_z - 1e-4,
            );
        }
        let tags = symbology::opening_tags(doc);
        let auto_env = if view.auto_dims {
            auto_dim::plan_envelope(level, level_z, z, &all_ents, &drawing, &get)
        } else {
            None
        };
        let auto_grid_ext = auto_env.map(|e| auto_dim::plan_grid_extent(&e, drawing.scale));
        let (plan_items, hints) = symbology::collect_plan_items(
            view,
            &all_ents,
            &display_units,
            &tags,
            auto_grid_ext,
            drawing.items.len(),
            &get,
        );
        drawing.items.extend(plan_items);
        if let Some(env) = auto_env {
            drawing.items.extend(auto_dim::emit_plan_auto_dims(
                level,
                &env,
                &all_ents,
                &display_units,
                drawing.scale,
                &get,
            ));
        }
        layout::solve(&mut drawing, view, &hints);
    } else {
        let active_ids: BTreeSet<EntityId> = parts_with_ids.iter().map(|&(id, _)| id).collect();
        let elem_mats: Vec<(&str, &str, &Mesh, &[MaterialDef])> = model
            .elements
            .iter()
            .filter(|e| active_ids.contains(&e.id))
            .map(|e| (e.name.as_str(), e.kind.as_str(), &e.mesh, model.materials.as_slice()))
            .collect();
        if !view.effective_hidden() {
            suppress_seam_occluded_projection(view, &mut drawing, &elem_mats, far_depth);
        }
        drawing.items.extend(elevation_surface_details(view, &elem_mats, far_depth));

        let geom_bounds = drawing_geom_uv_bounds(&drawing);
        if let Some((u_bounds, z_bounds)) = geom_bounds {
            let ref_levels = collect_referenced_levels(parts_with_ids.drain(..).map(|(id, _)| id), &get);
            let mut ents: Vec<Arc<Entity>> = Vec::new();
            for lid in ref_levels {
                if let Some(e) = get(lid).filter(|e| e.kind == "Level") {
                    ents.push(e);
                }
            }
            for e in &all_ents {
                if e.kind == "Grid" || e.kind == "DetailMarker" {
                    ents.push(Arc::clone(e));
                }
            }
            ents.sort_by(|a, b| entity_name(a).cmp(&entity_name(b)).then_with(|| a.id.cmp(&b.id)));
            drawing.items.extend(symbology::collect_vertical_annotations(
                view,
                &ents,
                Some(u_bounds),
                Some(z_bounds),
                &display_units,
            ));
            if view.auto_dims {
                drawing.items.extend(auto_dim::emit_vertical_auto_dims(
                    view,
                    &all_ents,
                    u_bounds,
                    z_bounds,
                    &display_units,
                    &get,
                ));
            }
        }

        let sites: Vec<Arc<Entity>> = all_ents.iter().filter(|e| e.kind == "Site").cloned().collect();
        if view.allows_kind("Site") && !sites.is_empty() {
            let (earth_items, earth_hatches) = emit_site_earth_cut(
                view,
                &sites,
                geom_bounds.map(|(u, _)| u),
                &drawing,
            );
            drawing.items.extend(earth_items);
            drawing.hatch_regions.extend(earth_hatches);
        }
        layout::solve(&mut drawing, view, &layout::LayoutHints::default());
    }
    if let Some(provider) = provider {
        apply_provider_2d(doc, view, &mut drawing, provider);
    }
    if let Some(crop) = view.crop {
        clip::clip_drawing_to_crop(&mut drawing, crop);
    }
    drawing
}

fn collect_referenced_levels(
    ids: impl IntoIterator<Item = EntityId>,
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
) -> BTreeSet<EntityId> {
    let mut levels = BTreeSet::new();
    let add_level_refs = |e: &Entity, levels: &mut BTreeSet<EntityId>| {
        for key in ["level", "base", "top"] {
            if let Some(Value::Ref(lid)) = e.props.get(key) {
                levels.insert(*lid);
            }
        }
    };
    for id in ids {
        let Some(e) = get(id) else { continue };
        add_level_refs(&e, &mut levels);
        for key in ["stair", "roof", "host"] {
            if let Some(Value::Ref(pid)) = e.props.get(key) {
                if let Some(parent) = get(*pid) {
                    add_level_refs(&parent, &mut levels);
                }
            }
        }
    }
    levels
}

fn drawing_geom_uv_bounds(drawing: &Drawing) -> Option<((f64, f64), (f64, f64))> {
    let (mut umin, mut umax) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut vmin, mut vmax) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut grow = |p: P2| {
        if p[0].is_finite() && p[1].is_finite() {
            umin = umin.min(p[0]);
            umax = umax.max(p[0]);
            vmin = vmin.min(p[1]);
            vmax = vmax.max(p[1]);
        }
    };
    for it in &drawing.items {
        if matches!(it.layer, Layer::Cut | Layer::Projection | Layer::Hidden) {
            match &it.shape {
                Shape::Region(rings) => rings.iter().flatten().for_each(|&p| grow(p)),
                Shape::Lines(segs) => segs.iter().flatten().for_each(|&p| grow(p)),
                _ => {}
            }
        }
    }
    (umin.is_finite() && umax.is_finite() && vmin.is_finite() && vmax.is_finite())
        .then_some(((umin, umax), (vmin, vmax)))
}

fn add_plan_dashed_band<'a>(
    view: &ViewSpec,
    drawing: &mut Drawing,
    elements: impl Iterator<Item = (&'a str, &'a Mesh)>,
    z_lo: f64,
    z_hi: f64,
) {
    let ortho = view.ortho();
    let [f, _, _] = frame(&ortho);
    let c_near = if z_hi.is_finite() { Some(-z_hi) } else { None };
    let c_far = if z_lo.is_finite() { Some(-z_lo) } else { None };
    let mut scene: Vec<(&str, Solid)> = Vec::new();
    for (name, mesh) in elements {
        let Some((lo, hi)) = mesh.bounds() else { continue };
        if hi.z < z_lo - 1e-6 || lo.z > z_hi + 1e-6 {
            continue;
        }
        let solid = mesh.to_solid();
        let near_cap = c_near.map(|cn| section(&solid, &Plane3 { normal: -f, offset: -cn })).unwrap_or_default();
        let far_cap = c_far.map(|cf| section(&solid, &Plane3 { normal: f, offset: cf })).unwrap_or_default();
        if let Some(clipped) = clip::clip_slab(mesh, f, c_near, c_far, &near_cap, &far_cap) {
            scene.push((name, clipped));
        }
    }
    if scene.is_empty() {
        return;
    }
    let bodies: Vec<Solid> = scene.iter().map(|(_, s)| s.clone()).collect();
    let res = hlr(&bodies, &ortho);
    let mut per: Vec<Vec<[P2; 2]>> = vec![Vec::new(); scene.len()];
    let mut seen = std::collections::HashSet::new();
    for s in &res.visible {
        let seg = [[s.a.x, s.a.y], [s.b.x, s.b.y]];
        let key = |p: P2| [(p[0] * 1e7).round() as i64, (p[1] * 1e7).round() as i64];
        let (ka, kb) = (key(seg[0]), key(seg[1]));
        let edge_key = if ka <= kb { (s.solid, ka, kb) } else { (s.solid, kb, ka) };
        if !seen.insert(edge_key) {
            continue;
        }
        if let Some(list) = per.get_mut(s.solid) {
            list.push(seg);
        }
    }
    for (k, lines) in per.into_iter().enumerate() {
        if !lines.is_empty() {
            drawing.items.push(Item {
                layer: Layer::Hidden,
                entity: scene[k].0.to_string(),
                shape: Shape::Lines(lines),
            });
        }
    }
}

pub(super) fn template_symbol(tpl: &str, w: f64, d: f64, xform: impl Fn(f64, f64) -> P2, out: &mut Vec<[P2; 2]>) {
    let (hw, hd) = (w * 0.5, d * 0.5);
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64, out: &mut Vec<[P2; 2]>| {
        let (p0, p1, p2, p3) = (xform(x0, y0), xform(x1, y0), xform(x1, y1), xform(x0, y1));
        out.push([p0, p1]);
        out.push([p1, p2]);
        out.push([p2, p3]);
        out.push([p3, p0]);
    };
    rect(-hw, -hd, hw, hd, out);
    match tpl {
        "sofa" | "armchair" => {
            let back_d = (d * 0.22).min(0.24);
            let arm_w = (w * if tpl == "sofa" { 0.10 } else { 0.16 }).min(0.20);
            out.push([xform(-hw, hd - back_d), xform(hw, hd - back_d)]);
            out.push([xform(-hw + arm_w, -hd), xform(-hw + arm_w, hd - back_d)]);
            out.push([xform(hw - arm_w, -hd), xform(hw - arm_w, hd - back_d)]);
        }
        "bed" => {
            let pw = (w - 0.16) * 0.45;
            let pd = (d * 0.22).min(0.45);
            let py1 = hd - 0.08;
            let py0 = py1 - pd;
            rect(-pw - 0.02, py0, -0.02, py1, out);
            rect(0.02, py0, pw + 0.02, py1, out);
        }
        "wardrobe" | "shower" => {
            out.push([xform(-hw, -hd), xform(hw, hd)]);
            out.push([xform(-hw, hd), xform(hw, -hd)]);
        }
        "bathtub" => {
            let wt = (d.min(w) * 0.10).clamp(0.04, 0.09);
            rect(-hw + wt, -hd + wt, hw - wt, hd - wt, out);
        }
        "wc" => {
            let cd = (d * 0.28).min(0.22);
            out.push([xform(-hw, hd - cd), xform(hw, hd - cd)]);
        }
        "basin" => {
            rect(-hw * 0.7, -hd * 0.65, hw * 0.7, hd * 0.65, out);
        }
        "radiator" => {
            out.push([xform(-hw, 0.0), xform(hw, 0.0)]);
        }
        _ => {}
    }
}

/// One cut region of an element (e.g. a single `WallType` layer) with its hatch lines and pattern.
#[derive(Debug, Clone, PartialEq)]
pub struct CutRegion {
    pub rings: Vec<Vec<P2>>,
    pub hatch: Vec<[P2; 2]>,
    pub pattern: String,
}

/// What one element contributes to a view: in a plan or section its cut regions (one per wall
/// layer for multi-layer walls) and hatches, the rings of its section (slivers included, they still
/// hide coincident projected edges) and the part within the depth slab beyond the cut plane; in an
/// elevation the solid clipped to the optional depth slab.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    /// The id (`_name`) of the element.
    pub entity: String,
    /// The CUT regions and their HATCH lines & patterns, when the section has area.
    pub regions: Vec<CutRegion>,
    /// Every ring of the section, projected (the CUT outlines PROJECTION/HIDDEN edges must not
    /// repeat).
    pub rings: Vec<Vec<P2>>,
    /// The part of the solid within the view depth slab beyond the cut plane, capped.
    pub far: Option<Solid>,
}

/// The contribution of one element's solid to `view`; `None` when it has none (an empty mesh, or
/// a solid entirely outside the view's depth slab).
pub fn element_cut(view: &View, entity: &str, mesh: &Mesh, solid: &Solid) -> Option<Cut> {
    element_cut_with_layers(view, entity, "", mesh, solid, view.far_depth(None), None, "ansi31")
}

/// Full element cut computation with discipline filtering, bounded far depth, and optional
/// per-layer solids (for cut walls).
#[allow(clippy::too_many_arguments)]
pub fn element_cut_with_layers(
    view: &ViewSpec,
    entity: &str,
    kind: &str,
    mesh: &Mesh,
    solid: &Solid,
    far_depth: Option<f64>,
    layers: Option<&[(String, &Mesh)]>,
    default_pattern: &str,
) -> Option<Cut> {
    if mesh.triangles.is_empty() {
        return None;
    }
    if !kind.is_empty() && !view.allows_kind(kind) {
        return None;
    }
    if let Some((lo, hi)) = mesh.bounds() {
        if !view.in_plan_range(kind, lo.z, hi.z) {
            return None;
        }
    }
    let ortho = view.ortho();
    let [f, r, v] = frame(&ortho);
    let proj = |p: Point3| -> P2 { [p.to_vec().dot(r), p.to_vec().dot(v)] };
    let mesh_depth_range = |m: &Mesh| -> (f64, f64) {
        let (mut mn, mut mx) = (f64::INFINITY, f64::NEG_INFINITY);
        for p in &m.positions {
            let d = p.to_vec().dot(f);
            mn = mn.min(d);
            mx = mx.max(d);
        }
        (mn, mx)
    };
    let (min_d, max_d) = mesh_depth_range(mesh);
    if let Some(cf) = far_depth {
        if min_d > cf + 1e-6 {
            return None;
        }
    }

    let Some(c) = view.cut_depth() else {
        // Elevation: no cut plane, optional far clip plane.
        let far = if let Some(cf) = far_depth {
            let far_cap = if max_d > cf + 1e-6 {
                section(solid, &Plane3 { normal: f, offset: cf })
            } else {
                Vec::new()
            };
            clip::clip_slab(mesh, f, None, Some(cf), &[], &far_cap)
        } else {
            Some(solid.clone())
        };
        return far.map(|far| Cut { entity: entity.to_string(), regions: Vec::new(), rings: Vec::new(), far: Some(far) });
    };

    // The plane with its normal towards the viewer: section outer loops are then
    // counter-clockwise about the outward normal of the far part's cap.
    let (c, shift) = cut_depth_for(mesh, f, c);
    let plane = Plane3 { normal: -f, offset: -c };
    let polys = section(solid, &plane);
    let to_rings = |p: &Polygon3| -> Vec<Vec<P2>> {
        std::iter::once(&p.outer).chain(p.holes.iter()).filter(|r| r.len() >= 3).map(|r| r.iter().map(|&q| proj(q)).collect()).collect()
    };
    let mut all_rings: Vec<Vec<P2>> = Vec::new();
    let mut rings: Vec<Vec<P2>> = Vec::new();
    let mut area = 0.0;
    for p in &polys {
        let rs = to_rings(p);
        let a = p.area(-f).abs();
        let perimeter: f64 = rs.iter().map(|r| ring_length(r)).sum();
        // After a shift, regions only a few shifts thick are slivers of faces or
        // edges touching the plane, which vanish in the limit: not cut.
        if shift > 0.0 && a < 10.0 * shift * perimeter {
            all_rings.extend(rs);
            continue;
        }
        area += a;
        rings.extend(rs);
    }

    let mut regions: Vec<CutRegion> = Vec::new();
    if area > 1e-12 && !rings.is_empty() {
        if let Some(wall_layers) = layers.filter(|ls| !ls.is_empty()) {
            for (pat, lmesh) in wall_layers {
                if lmesh.triangles.is_empty() {
                    continue;
                }
                let lsolid = lmesh.to_solid();
                let lpolys = section(&lsolid, &plane);
                let mut lrings: Vec<Vec<P2>> = Vec::new();
                let mut larea = 0.0;
                for lp in &lpolys {
                    let rs = to_rings(lp);
                    let a = lp.area(-f).abs();
                    let perimeter: f64 = rs.iter().map(|r| ring_length(r)).sum();
                    if shift > 0.0 && a < 10.0 * shift * perimeter {
                        continue;
                    }
                    larea += a;
                    lrings.extend(rs);
                }
                if larea > 1e-12 && !lrings.is_empty() {
                    let hatch = hatch_lines_for_pattern(&lrings, HATCH_SPACING, pat);
                    all_rings.extend(lrings.iter().cloned());
                    regions.push(CutRegion { rings: lrings, hatch, pattern: pat.clone() });
                }
            }
        }
        if regions.is_empty() {
            let hatch = hatch_lines_for_pattern(&rings, HATCH_SPACING, default_pattern);
            regions.push(CutRegion { rings: rings.clone(), hatch, pattern: default_pattern.to_string() });
        }
    }
    all_rings.extend(rings);

    let far_cap = match far_depth {
        Some(cf) if max_d > cf + 1e-6 && min_d <= cf + 1e-6 => section(solid, &Plane3 { normal: f, offset: cf }),
        _ => Vec::new(),
    };
    let far = clip::clip_slab(mesh, f, Some(c), far_depth, &polys, &far_cap);
    if regions.is_empty() && all_rings.is_empty() && far.is_none() {
        return None;
    }
    Some(Cut { entity: entity.to_string(), regions, rings: all_rings, far })
}

/// Assembles the drawing of `view` from its elements' contributions (in element order: by name
/// then id) and its dimension items: CUT and HATCH per part, then the visible (and optionally
/// hidden) edges of the hidden-line removal over the far parts, then the dimensions.
pub fn compose(view: &View, parts: &[Arc<Cut>], dims: Vec<Item>) -> Drawing {
    let ortho = view.ortho();
    let mut drawing = Drawing {
        view: view.text.clone(),
        items: Vec::new(),
        symbols: Vec::new(),
        hatch_regions: Vec::new(),
        scale: view.paper_scale(),
        display_units: "mm".into(),
        dim_label_overrides: BTreeMap::new(),
        crop: None,
    };
    let mut scene: Vec<(&str, &Solid)> = Vec::new();
    let mut cut_rings: Vec<&Vec<P2>> = Vec::new();
    for part in parts {
        for reg in &part.regions {
            drawing.items.push(Item {
                layer: Layer::Cut,
                entity: part.entity.clone(),
                shape: Shape::Region(reg.rings.clone()),
            });
            if !reg.hatch.is_empty() {
                drawing.items.push(Item {
                    layer: Layer::Hatch,
                    entity: part.entity.clone(),
                    shape: Shape::Lines(reg.hatch.clone()),
                });
            }
            drawing.hatch_regions.push(HatchRegion {
                entity: part.entity.clone(),
                pattern: reg.pattern.clone(),
                rings: reg.rings.clone(),
            });
        }
        cut_rings.extend(part.rings.iter());
        if let Some(s) = &part.far {
            scene.push((&part.entity, s));
        }
    }

    let bodies: Vec<Solid> = scene.iter().map(|(_, s)| (*s).clone()).collect();
    let res = hlr(&bodies, &ortho);
    let include_hidden = view.effective_hidden();
    let passes = if include_hidden {
        vec![(Layer::Projection, &res.visible), (Layer::Hidden, &res.hidden)]
    } else {
        vec![(Layer::Projection, &res.visible)]
    };
    for (layer, segs) in passes {
        let mut per: Vec<Vec<[P2; 2]>> = vec![Vec::new(); scene.len()];
        // Edges at different depths can project onto the same segment: drawn once per layer.
        let mut seen = std::collections::HashSet::new();
        for s in segs {
            let seg = [[s.a.x, s.a.y], [s.b.x, s.b.y]];
            let key = |p: P2| [(p[0] * 1e7).round() as i64, (p[1] * 1e7).round() as i64];
            let (ka, kb) = (key(seg[0]), key(seg[1]));
            if !seen.insert(if ka <= kb { (ka, kb) } else { (kb, ka) }) || on_rings(seg, &cut_rings) {
                continue;
            }
            if let Some(list) = per.get_mut(s.solid) {
                list.push(seg);
            }
        }
        for (k, lines) in per.into_iter().enumerate() {
            if !lines.is_empty() && !scene[k].0.is_empty() {
                drawing.items.push(Item { layer, entity: scene[k].0.to_string(), shape: Shape::Lines(lines) });
            }
        }
    }
    drawing.items.extend(dims);
    drawing
}

/// The DIMENSION items of the Dimension entities `dims` (in drawing order), with `get` resolving
/// the entities they reference. A Dimension whose references do not name entities with numeric
/// `x` and `y` is not drawn; the text is the 3D distance in millimetres, rounded half up.
pub fn dimension_items(view: &View, dims: impl Iterator<Item = EntityId>, get: impl Fn(EntityId) -> Option<Arc<Entity>>) -> Vec<Item> {
    symbology::dimension_items_with_units(view, dims, "mm", get)
}

// ------------------------------------------------------------------ incremental queries

/// The parsed view of a view string (`None` when invalid); a plan view's cut height follows its
/// level's record.
pub struct ViewGeometry;
impl Query for ViewGeometry {
    type Key = String;
    type Value = Option<View>;
    fn execute(db: &Db, text: &String) -> Option<View> {
        View::parse_with(text, |id| LevelLookup::of(db.input::<Record>(&id).as_deref())).ok()
    }
}

/// What one element contributes to one view ([`element_cut_with_layers`]); reads the view's
/// geometry and that element's solid (plus lazy [`WallLayers`] for cut walls) only, so an edit
/// elsewhere never reaches it, and an edit to the element that leaves its contribution unchanged
/// stops here.
pub struct ElementCut;
impl Query for ElementCut {
    type Key = (String, EntityId);
    type Value = Option<Arc<Cut>>;
    fn execute(db: &Db, (view_str, id): &(String, EntityId)) -> Self::Value {
        let view = db.get::<ViewGeometry>(view_str).as_ref().clone()?;
        let built = db.get::<ElementSolid>(id).as_ref().clone()?;
        let cx = Cx { db };
        let rec = cx.get(*id);
        let kind = rec.as_ref().map(|e| e.kind.as_str()).unwrap_or(&built.kind);
        let is_plan = matches!(view.kind, ViewKind::Plan { .. });
        if kind == "Site" || (is_plan && kind == "Opening") || !view.allows_kind(kind) {
            return None;
        }
        if is_plan
            && symbology::effective_plan_repr(kind, rec.as_deref(), &|rid| cx.get(rid)) == PlanRepr::Symbolic2D
        {
            return None;
        }
        let default_pat = element_default_hatch(rec.as_deref(), |rid| cx.get(rid));
        let wall_layers_data = if view.cut_depth().is_some() && kind == "Wall" {
            db.get::<WallLayers>(id).as_ref().clone()
        } else {
            None
        };
        let layer_refs: Option<Vec<(String, &Mesh)>> = wall_layers_data.as_ref().map(|ls| {
            ls.iter()
                .map(|l| {
                    let pat = if !l.material.hatch_pattern.trim().is_empty() && l.material.hatch_pattern != "ansi31" {
                        normalize_hatch_pattern(&l.material.hatch_pattern).to_string()
                    } else {
                        material_hatch_from_entity(l.material_id.and_then(|mid| cx.get(mid)).as_deref(), &l.material.name)
                    };
                    (pat, &l.mesh)
                })
                .collect()
        });
        element_cut_with_layers(
            &view,
            &built.name,
            kind,
            &built.mesh,
            built.solid(),
            view.far_depth(None),
            layer_refs.as_deref(),
            &default_pat,
        )
        .map(Arc::new)
    }
}

/// Global deterministic opening tag map (`D01`/`W01`, matching `bim_arch::opening_tags`) memoized
/// with `bim-incr` early cutoff.
pub struct OpeningTagsQuery;
impl Query for OpeningTagsQuery {
    type Key = ();
    type Value = Arc<BTreeMap<EntityId, String>>;
    fn execute(db: &Db, _key: &()) -> Self::Value {
        let cx = Cx { db };
        let solid_ids = db.input::<SolidIdsInput>(&()).unwrap_or_default();
        let openings: Vec<Arc<Entity>> = solid_ids
            .iter()
            .filter_map(|(_, id)| cx.get(*id))
            .filter(|e| e.kind == "Opening")
            .collect();
        Arc::new(symbology::opening_tags_from(&openings, &|id| cx.get(id)))
    }
}

/// Per-opening tag lookup with `bim-incr` early cutoff so adding or editing an opening on another
/// level never dirties this level's plan view when this opening's assigned tag is unchanged.
pub struct OpeningTagOf;
impl Query for OpeningTagOf {
    type Key = EntityId;
    type Value = Option<String>;
    fn execute(db: &Db, id: &EntityId) -> Self::Value {
        db.get::<OpeningTagsQuery>(&()).get(id).cloned()
    }
}

/// The list of `(EntityId, Cut)` contributions for a view string, isolating `ViewQuery` from
/// `ElementIdsInput` / `SolidIdsInput` membership changes behind the view plane via early cutoff.
pub struct ViewPartsQuery;
impl Query for ViewPartsQuery {
    type Key = String;
    type Value = Arc<Vec<(EntityId, Arc<Cut>)>>;
    fn execute(db: &Db, text: &String) -> Self::Value {
        let Some(view) = db.get::<ViewGeometry>(text).as_ref().clone() else {
            return Arc::new(Vec::new());
        };
        let is_plan = matches!(view.kind, ViewKind::Plan { .. });
        let elem_ids = if is_plan {
            db.input::<ElementIdsInput>(&()).unwrap_or_default()
        } else {
            db.input::<SolidIdsInput>(&()).unwrap_or_default()
        };
        let parts = elem_ids
            .iter()
            .filter_map(|(_, id)| {
                db.get::<ElementCut>(&(text.clone(), *id))
                    .as_ref()
                    .clone()
                    .map(|c| (*id, c))
            })
            .collect();
        Arc::new(parts)
    }
}

/// The drawing of a view string over the session's current solids (`None` when the view is
/// invalid): [`compose`] over the [`ElementCut`] of every element, in element order, plus the
/// Dimensions, symbology, annotations, optional `auto_dims`, and layout solver.
pub struct ViewQuery;
impl Query for ViewQuery {
    type Key = String;
    type Value = Option<Arc<Drawing>>;
    fn execute(db: &Db, text: &String) -> Self::Value {
        let view = db.get::<ViewGeometry>(text).as_ref().clone()?;
        let is_plan = matches!(view.kind, ViewKind::Plan { .. });
        let parts_rc = db.get::<ViewPartsQuery>(text);
        let parts_with_ids: &[(EntityId, Arc<Cut>)] = parts_rc.as_ref().as_ref();
        let mut parts: Vec<Arc<Cut>> = parts_with_ids.iter().map(|(_, c)| Arc::clone(c)).collect();
        let cx = Cx { db };
        let far_depth = view.far_depth(None);
        if !is_plan && !view.effective_hidden() {
            for (id, _) in parts_with_ids {
                if let Some(occl) = double_door_astragal_cut(&view, *id, far_depth, &|rid| cx.get(rid)) {
                    parts.push(Arc::new(occl));
                }
            }
        }
        let dim_ids = db.input::<DimensionsForInput>(&view.parent_view_text().to_string()).unwrap_or_default();
        let site_ids = db.input::<GlobalKindInput>(&"Site".to_string()).unwrap_or_default();
        let sites: Vec<Arc<Entity>> = site_ids.iter().filter_map(|(_, id)| cx.get(*id)).collect();
        let display_units = symbology::display_units_from(&sites);
        let dims = symbology::dimension_items_with_units(&view, dim_ids.iter().copied(), &display_units, |id| cx.get(id));
        let mut drawing = compose(&view, &parts, dims);
        drawing.display_units = display_units.clone();

        if let ViewKind::Plan { level, z, level_z } = view.kind {
            let mut target_levels = vec![level];
            if let Some((ul, _)) = view.underlay {
                if ul != level {
                    target_levels.push(ul);
                }
            }
            let mut wall_ids: BTreeSet<EntityId> = BTreeSet::new();
            let mut stair_ids: BTreeSet<EntityId> = BTreeSet::new();
            let mut cand_ids: BTreeSet<EntityId> = BTreeSet::new();

            for &lvl in &target_levels {
                for (_, id) in db.input::<KindOnLevelInput>(&("Wall".to_string(), lvl)).unwrap_or_default().iter() {
                    wall_ids.insert(*id);
                }
                for (_, id) in db.input::<KindOnLevelInput>(&("Stair".to_string(), lvl)).unwrap_or_default().iter() {
                    stair_ids.insert(*id);
                }
                for (_, id) in db.input::<KindOnLevelInput>(&("Furniture".to_string(), lvl)).unwrap_or_default().iter() {
                    cand_ids.insert(*id);
                }
                for (_, sid) in db.input::<KindOnLevelInput>(&("Slab".to_string(), lvl)).unwrap_or_default().iter() {
                    cand_ids.insert(*sid);
                    for &soid in db.input::<SlabOpeningsOfInput>(sid).unwrap_or_default().iter() {
                        cand_ids.insert(soid);
                    }
                }
            }
            for &(id, _) in parts_with_ids {
                if let Some(e) = cx.get(id) {
                    match e.kind.as_str() {
                        "Wall" => {
                            wall_ids.insert(id);
                        }
                        "Stair" => {
                            stair_ids.insert(id);
                        }
                        _ => {}
                    }
                }
            }
            for &wid in &wall_ids {
                for &oid in db.input::<OpeningsOfInput>(&wid).unwrap_or_default().iter() {
                    cand_ids.insert(oid);
                }
            }
            for &sid in &stair_ids {
                cand_ids.insert(sid);
                for &fid in db.input::<StairFlightsOfInput>(&sid).unwrap_or_default().iter() {
                    cand_ids.insert(fid);
                }
            }
            let mut has_spaces = false;
            for &lvl in &target_levels {
                let sp = db.input::<KindOnLevelInput>(&("Space".to_string(), lvl)).unwrap_or_default();
                if !sp.is_empty() {
                    has_spaces = true;
                    for (_, id) in sp.iter() {
                        cand_ids.insert(*id);
                    }
                }
            }
            if has_spaces {
                for &wid in &wall_ids {
                    cand_ids.insert(wid);
                }
            }
            for k in ["Grid", "Scene", "SectionMarker", "DetailMarker"] {
                for (_, id) in db.input::<GlobalKindInput>(&k.to_string()).unwrap_or_default().iter() {
                    cand_ids.insert(*id);
                }
            }
            let mut ents: Vec<Arc<Entity>> = cand_ids.into_iter().filter_map(|id| cx.get(id)).collect();
            ents.sort_by(|a, b| entity_name(a).cmp(&entity_name(b)).then_with(|| a.id.cmp(&b.id)));
            let mut plan_tags = BTreeMap::new();
            for e in &ents {
                if e.kind == "Opening" {
                    if let Some(tag) = db.get::<OpeningTagOf>(&e.id).as_ref().clone() {
                        plan_tags.insert(e.id, tag);
                    }
                }
            }
            let tags_ref = &plan_tags;
            let all_for_auto: Option<Vec<Arc<Entity>>> = if view.auto_dims {
                let mut v: Vec<Arc<Entity>> = db
                    .input::<crate::query::EntitySet>(&())
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|id| cx.get(*id))
                    .collect();
                v.sort_by(|a, b| entity_name(a).cmp(&entity_name(b)).then_with(|| a.id.cmp(&b.id)));
                Some(v)
            } else {
                None
            };
            let auto_env = all_for_auto
                .as_deref()
                .and_then(|all| auto_dim::plan_envelope(level, level_z, z, all, &drawing, &|id| cx.get(id)));
            let auto_grid_ext = auto_env.map(|e| auto_dim::plan_grid_extent(&e, drawing.scale));
            let (plan_items, hints) = symbology::collect_plan_items(
                &view,
                &ents,
                &display_units,
                tags_ref,
                auto_grid_ext,
                drawing.items.len(),
                &|id| cx.get(id),
            );
            drawing.items.extend(plan_items);
            if let (Some(env), Some(all)) = (auto_env, all_for_auto.as_deref()) {
                drawing.items.extend(auto_dim::emit_plan_auto_dims(
                    level,
                    &env,
                    all,
                    &display_units,
                    drawing.scale,
                    &|id| cx.get(id),
                ));
            }
            layout::solve(&mut drawing, &view, &hints);
        } else {
            let built_elems: Vec<Arc<crate::build::Built>> = parts_with_ids
                .iter()
                .filter_map(|&(id, _)| db.get::<ElementSolid>(&id).as_ref().clone())
                .collect();
            let elem_mats: Vec<(&str, &str, &Mesh, &[MaterialDef])> = built_elems
                .iter()
                .map(|b| (b.name.as_str(), b.kind.as_str(), &b.mesh, b.materials.as_slice()))
                .collect();
            if !view.effective_hidden() {
                suppress_seam_occluded_projection(&view, &mut drawing, &elem_mats, far_depth);
            }
            drawing.items.extend(elevation_surface_details(&view, &elem_mats, far_depth));

            let geom_bounds = drawing_geom_uv_bounds(&drawing);
            if let Some((u_bounds, z_bounds)) = geom_bounds {
                let ref_levels = collect_referenced_levels(parts_with_ids.iter().map(|&(id, _)| id), &|id| cx.get(id));
                let mut ents: Vec<Arc<Entity>> = Vec::new();
                for lid in ref_levels {
                    if let Some(e) = cx.get(lid).filter(|e| e.kind == "Level") {
                        ents.push(e);
                    }
                }
                for k in ["Grid", "DetailMarker"] {
                    for (_, gid) in db.input::<GlobalKindInput>(&k.to_string()).unwrap_or_default().iter() {
                        if let Some(e) = cx.get(*gid) {
                            ents.push(e);
                        }
                    }
                }
                ents.sort_by(|a, b| entity_name(a).cmp(&entity_name(b)).then_with(|| a.id.cmp(&b.id)));
                drawing.items.extend(symbology::collect_vertical_annotations(
                    &view,
                    &ents,
                    Some(u_bounds),
                    Some(z_bounds),
                    &display_units,
                ));
                if view.auto_dims {
                    let mut all_ents: Vec<Arc<Entity>> = db
                        .input::<crate::query::EntitySet>(&())
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|id| cx.get(*id))
                        .collect();
                    all_ents.sort_by(|a, b| entity_name(a).cmp(&entity_name(b)).then_with(|| a.id.cmp(&b.id)));
                    drawing.items.extend(auto_dim::emit_vertical_auto_dims(
                        &view,
                        &all_ents,
                        u_bounds,
                        z_bounds,
                        &display_units,
                        &|id| cx.get(id),
                    ));
                }
            }
            if view.allows_kind("Site") && !sites.is_empty() {
                let (earth_items, earth_hatches) = emit_site_earth_cut(
                    &view,
                    &sites,
                    geom_bounds.map(|(u, _)| u),
                    &drawing,
                );
                drawing.items.extend(earth_items);
                drawing.hatch_regions.extend(earth_hatches);
            }
            layout::solve(&mut drawing, &view, &layout::LayoutHints::default());
        }
        if let Some(crop) = view.crop {
            clip::clip_drawing_to_crop(&mut drawing, crop);
        }
        Some(Arc::new(drawing))
    }
}

/// The depth at which `mesh` is cut: `c` itself, unless a vertex of the mesh lies on that plane
/// (a face or edge in the plane, e.g. a plan cut exactly at a wall top or a level). Then the cut is
/// moved towards the viewer by a micrometre (or more on large meshes), so the cut is always the
/// limit of sections taken just on the viewer's side: a face in the plane is beyond the cut (drawn
/// on PROJECTION if visible) rather than cut, and a solid lying entirely beyond, touching the
/// plane, is not cut.
/// Returns the depth and the shift (0 when unshifted). Regions of such a shifted section that are
/// only a few shifts thick (area < 10 · shift · perimeter) are slivers of edges touching the
/// plane: they are not drawn as cut.
fn cut_depth_for(mesh: &Mesh, f: Vec3, c: f64) -> (f64, f64) {
    let Some((lo, hi)) = mesh.bounds() else { return (c, 0.0) };
    let extent = (hi - lo).norm();
    let tol = 1e-9 * (extent + c.abs()).max(1e-3);
    // The shift is ten times the window that triggers it, so the shifted plane is always well
    // clear of the vertices that fired it (and of `clip_far`'s on-plane tolerance).
    let window = 100.0 * tol;
    let on = mesh.positions.iter().any(|p| (p.to_vec().dot(f) - c).abs() <= window);
    if on {
        let shift = (1e-6f64).max(10.0 * window);
        (c - shift, shift)
    } else {
        (c, 0.0)
    }
}

fn ring_length(r: &[P2]) -> f64 {
    (0..r.len())
        .map(|i| {
            let (a, b) = (r[i], r[(i + 1) % r.len()]);
            (b[0] - a[0]).hypot(b[1] - a[1])
        })
        .sum()
}

/// Whether a segment lies on an edge of one of the rings (its midpoint within a small distance of
/// a parallel ring edge).
fn on_rings(seg: [P2; 2], rings: &[&Vec<P2>]) -> bool {
    const EPS: f64 = 1e-6;
    let (a, b) = (seg[0], seg[1]);
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy);
    if !(len > 0.0) {
        return true;
    }
    let m = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    for r in rings {
        for i in 0..r.len() {
            let (p, q) = (r[i], r[(i + 1) % r.len()]);
            let (ex, ey) = (q[0] - p[0], q[1] - p[1]);
            let el = ex.hypot(ey);
            if !(el > 0.0) {
                continue;
            }
            if ((dx * ey - dy * ex) / (len * el)).abs() > 1e-6 {
                continue;
            }
            if dist_to_segment(m, p, q) <= EPS && dist_to_segment(a, p, q) <= EPS && dist_to_segment(b, p, q) <= EPS {
                return true;
            }
        }
    }
    false
}

fn dist_to_segment(x: P2, p: P2, q: P2) -> f64 {
    let (ex, ey) = (q[0] - p[0], q[1] - p[1]);
    let l2 = ex * ex + ey * ey;
    let t = if l2 > 0.0 { (((x[0] - p[0]) * ex + (x[1] - p[1]) * ey) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (x[0] - p[0] - t * ex).hypot(x[1] - p[1] - t * ey)
}

/// Even-odd point containment in a set of rings.
pub fn inside(rings: &[Vec<P2>], p: P2) -> bool {
    let mut odd = false;
    for r in rings {
        let n = r.len();
        for i in 0..n {
            let (a, b) = (r[i], r[(i + 1) % n]);
            if (a[1] > p[1]) != (b[1] > p[1]) {
                let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                if p[0] < x {
                    odd = !odd;
                }
            }
        }
    }
    odd
}

/// 45° hatch lines clipped to the even-odd region of `rings`, `spacing` apart (anchored at the
/// origin so neighbouring regions line up). A region too small for one line at that spacing gets
/// lines at a quarter of its own width instead, so every region with area is hatched.
pub fn hatch_lines(rings: &[Vec<P2>], spacing: f64) -> Vec<[P2; 2]> {
    hatch_lines_at_angle(rings, spacing, std::f64::consts::FRAC_PI_4, 0.0)
}

/// Hatch lines at `angle_rad` clipped to the even-odd region of `rings`, `spacing` apart,
/// shifted by `anchor`.
fn hatch_lines_at_angle(rings: &[Vec<P2>], spacing: f64, angle_rad: f64, anchor: f64) -> Vec<[P2; 2]> {
    let (s, c) = angle_rad.sin_cos();
    let n = [-s, c];
    let t = [c, s];
    let dot = |a: P2, b: P2| a[0] * b[0] + a[1] * b[1];
    let (mut smin, mut smax) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in rings.iter().flatten() {
        let proj = dot(*p, n);
        smin = smin.min(proj);
        smax = smax.max(proj);
    }
    if !(smax > smin) {
        return Vec::new();
    }
    let lines = |anch: f64, sp: f64| -> Vec<[P2; 2]> {
        let mut out = Vec::new();
        let mut k = ((smin - anch) / sp).ceil();
        loop {
            let v = anch + k * sp;
            if v >= smax {
                break;
            }
            if v > smin {
                out.extend(clip_line(rings, n, t, v));
            }
            k += 1.0;
        }
        out
    };
    let out = if (smax - smin) / spacing < 1e5 { lines(anchor, spacing) } else { Vec::new() };
    if !out.is_empty() {
        return out;
    }
    let sp = (smax - smin) / 4.0;
    lines(smin + sp / 2.0, sp)
}

/// Pattern-aware hatch lines clipped strictly inside `rings`.
pub fn hatch_lines_for_pattern(rings: &[Vec<P2>], spacing: f64, pattern: &str) -> Vec<[P2; 2]> {
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_3, FRAC_PI_4};
    match normalize_hatch_pattern(pattern) {
        "concrete" => {
            let mut out = hatch_lines_at_angle(rings, spacing, FRAC_PI_4, 0.0);
            out.extend(hatch_lines_at_angle(rings, spacing * 1.5, -FRAC_PI_4, 0.0));
            out
        }
        "insulation" => {
            let mut out = hatch_lines_at_angle(rings, spacing, 0.0, 0.0);
            out.extend(hatch_lines_at_angle(rings, spacing, FRAC_PI_2, 0.0));
            out
        }
        "brick" | "steel" => {
            let mut out = hatch_lines_at_angle(rings, spacing, FRAC_PI_4, 0.0);
            out.extend(hatch_lines_at_angle(rings, spacing, FRAC_PI_4, spacing * 0.25));
            out
        }
        "wood" => hatch_lines_at_angle(rings, spacing * 0.75, 0.0, 0.0),
        "glass" => hatch_lines_at_angle(rings, spacing, FRAC_PI_3, 0.0),
        "solid" => hatch_lines_at_angle(rings, spacing * 0.5, FRAC_PI_4, 0.0),
        _ => hatch_lines(rings, spacing),
    }
}

/// The pieces of the line `n·p = s` (direction `t`) inside the even-odd region of `rings`.
fn clip_line(rings: &[Vec<P2>], n: P2, t: P2, s: f64) -> Vec<[P2; 2]> {
    let dot = |a: P2, b: P2| a[0] * b[0] + a[1] * b[1];
    let mut taus = Vec::new();
    for r in rings {
        let m = r.len();
        for i in 0..m {
            let (a, b) = (r[i], r[(i + 1) % m]);
            let (da, db) = (dot(a, n) - s, dot(b, n) - s);
            if (da > 0.0) != (db > 0.0) {
                let k = da / (da - db);
                let p = [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k];
                taus.push(dot(p, t));
            }
        }
    }
    taus.sort_by(f64::total_cmp);
    let at = |tau: f64| [n[0] * s + t[0] * tau, n[1] * s + t[1] * tau];
    let mut out = Vec::new();
    for pair in taus.chunks(2) {
        if let [t0, t1] = *pair {
            if t1 - t0 > 1e-9 && inside(rings, at(0.5 * (t0 + t1))) {
                out.push([at(t0), at(t1)]);
            }
        }
    }
    out
}

// ------------------------------------------------------------------ v3 elevation/section detailing

fn double_door_astragal_cut(
    view: &ViewSpec,
    id: EntityId,
    far_depth: Option<f64>,
    get: &impl Fn(EntityId) -> Option<Arc<Entity>>,
) -> Option<Cut> {
    let e = get(id)?;
    if e.kind != "Opening" {
        return None;
    }
    let is_window = matches!(e.props.get("kind"), Some(Value::Text(k)) if k == "window");
    if is_window {
        return None;
    }
    let eff_num = |k: &str| -> Option<f64> {
        match e.props.get(k) {
            Some(Value::Num(x)) if x.is_finite() => Some(*x),
            None => match e.props.get("product") {
                Some(Value::Ref(pid)) => match get(*pid)?.props.get(k) {
                    Some(Value::Num(x)) if x.is_finite() => Some(*x),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    };
    let open_angle = eff_num("open_angle").unwrap_or(0.0);
    if open_angle.abs() > 1e-4 {
        return None;
    }
    let swing = match e.props.get("swing") {
        Some(Value::Text(s)) => s.as_str(),
        _ => "left_in",
    };
    let panel_style = match e.props.get("panel_style") {
        Some(Value::Text(s)) => s.as_str(),
        _ => "solid",
    };
    let Some(Value::Ref(host_id)) = e.props.get("host") else { return None };
    let host = get(*host_id).filter(|h| h.kind == "Wall")?;
    let (Some(x1), Some(y1), Some(x2), Some(y2)) = (
        match host.props.get("x1") { Some(Value::Num(x)) => Some(*x), _ => None },
        match host.props.get("y1") { Some(Value::Num(x)) => Some(*x), _ => None },
        match host.props.get("x2") { Some(Value::Num(x)) => Some(*x), _ => None },
        match host.props.get("y2") { Some(Value::Num(x)) => Some(*x), _ => None },
    ) else {
        return None;
    };
    let w_len = (x2 - x1).hypot(y2 - y1);
    if !(w_len > 1e-6) {
        return None;
    }
    let (offset, width, sill, height) = (eff_num("offset")?, eff_num("width")?, eff_num("sill")?, eff_num("height")?);
    let fw = eff_num("frame_width").filter(|&x| x > 0.0).unwrap_or(0.05).min(width / 4.0).min(height / 4.0);
    let clear_w = (width - 2.0 * fw).max(0.0);
    let is_double = swing == "double" || (panel_style == "french" && clear_w >= 1.15 && swing != "sliding" && swing != "fixed");
    if !is_double || clear_w <= 1e-4 {
        return None;
    }
    let Some(Value::Ref(lvl_id)) = host.props.get("level") else { return None };
    let lvl = get(*lvl_id).filter(|l| l.kind == "Level")?;
    let z_lvl = match lvl.props.get("elevation") { Some(Value::Num(x)) if x.is_finite() => *x, _ => return None };
    let base_off = match host.props.get("base_offset") { Some(Value::Num(x)) if x.is_finite() => *x, _ => 0.0 };
    let z0 = z_lvl + base_off + sill;
    let z1 = z0 + height;
    let th = 0.02f64.min(height / 8.0).min((z1 - fw - z0) / 4.0).max(0.0);
    let leaf_z0 = z0 + th;
    let clear_z1 = z1 - fw;
    if clear_z1 <= leaf_z0 + 1e-4 {
        return None;
    }
    let mid = offset + width * 0.5;
    let gap = 0.004f64.min(clear_w * 0.02);
    if gap <= 1e-6 {
        return None;
    }
    let fd = eff_num("frame_depth").filter(|&x| x > 0.0).unwrap_or(0.10);
    let lt = 0.04f64.min(fd);
    let (ux, uy) = ((x2 - x1) / w_len, (y2 - y1) / w_len);
    let (lx, ly) = (-uy, ux);
    let (_, mut local) = crate::mesh::box_union(&[crate::mesh::Aabb {
        lo: [mid - gap * 0.5, -lt * 0.5, leaf_z0],
        hi: [mid + gap * 0.5, lt * 0.5, clear_z1],
    }]);
    for p in &mut local.positions {
        let s = p.x;
        let l = p.y;
        *p = Point3::new(x1 + ux * s + lx * l, y1 + uy * s + ly * l, p.z);
    }
    let solid = local.to_solid();
    element_cut_with_layers(view, "", "Opening", &local, &solid, far_depth, None, "solid")
}

#[derive(Clone, Copy)]
struct TriRec<'a> {
    entity: &'a str,
    q: [P2; 3],
    d: [f64; 3],
    det: f64,
    bb: [f64; 4], // u_min, v_min, u_max, v_max
    d_min: f64,
}

impl<'a> TriRec<'a> {
    fn from_pts(entity: &'a str, p0: Point3, p1: Point3, p2: Point3, f: Vec3, r: Vec3, v: Vec3, min_nf: f64) -> Option<Self> {
        let e1 = p1 - p0;
        let e2 = p2 - p0;
        let n = e1.cross(e2);
        let nlen = n.norm();
        if !(nlen > 1e-12) {
            return None;
        }
        let nf = n.dot(f) / nlen;
        if nf >= -min_nf {
            return None;
        }
        let proj = |p: Point3| -> (P2, f64) {
            let pv = p.to_vec();
            ([pv.dot(r), pv.dot(v)], pv.dot(f))
        };
        let (q0, d0) = proj(p0);
        let (q1, d1) = proj(p1);
        let (q2, d2) = proj(p2);
        let det = (q1[0] - q0[0]) * (q2[1] - q0[1]) - (q2[0] - q0[0]) * (q1[1] - q0[1]);
        if det.abs() <= 1e-10 {
            return None;
        }
        let u_min = q0[0].min(q1[0]).min(q2[0]);
        let u_max = q0[0].max(q1[0]).max(q2[0]);
        let v_min = q0[1].min(q1[1]).min(q2[1]);
        let v_max = q0[1].max(q1[1]).max(q2[1]);
        let d_min = d0.min(d1).min(d2);
        Some(TriRec { entity, q: [q0, q1, q2], d: [d0, d1, d2], det, bb: [u_min, v_min, u_max, v_max], d_min })
    }

    fn depth_at(&self, p: P2) -> f64 {
        let (q0, q1, q2) = (self.q[0], self.q[1], self.q[2]);
        let w1 = ((p[0] - q0[0]) * (q2[1] - q0[1]) - (q2[0] - q0[0]) * (p[1] - q0[1])) / self.det;
        let w2 = ((q1[0] - q0[0]) * (p[1] - q0[1]) - (p[0] - q0[0]) * (q1[1] - q0[1])) / self.det;
        self.d[0] + w1 * (self.d[1] - self.d[0]) + w2 * (self.d[2] - self.d[0])
    }

    /// Clips the segment `a + t * (b - a)` (`t in [0, 1]`) to this triangle in 2D.
    fn clip_seg(&self, a: P2, b: P2) -> Option<(f64, f64)> {
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let sgn = self.det.signum();
        for i in 0..3 {
            let e0 = self.q[i];
            let e1 = self.q[(i + 1) % 3];
            let (ex, ey) = (e1[0] - e0[0], e1[1] - e0[1]);
            let val_a = sgn * (ex * (a[1] - e0[1]) - ey * (a[0] - e0[0]));
            let dval = sgn * (ex * dy - ey * dx);
            if dval.abs() <= 1e-14 {
                if val_a < -1e-9 {
                    return None;
                }
                continue;
            }
            let t_hit = -val_a / dval;
            if dval > 0.0 {
                t0 = t0.max(t_hit);
            } else {
                t1 = t1.min(t_hit);
            }
            if t1 <= t0 + 1e-9 {
                return None;
            }
        }
        (t1 > t0 + 1e-9).then_some((t0, t1))
    }
}

fn subtract_interval(list: &mut Vec<(f64, f64)>, rem: (f64, f64)) {
    if rem.1 <= rem.0 + 1e-9 {
        return;
    }
    let mut next = Vec::with_capacity(list.len() + 1);
    for &(a, b) in list.iter() {
        if rem.1 <= a + 1e-9 || rem.0 >= b - 1e-9 {
            next.push((a, b));
        } else {
            if rem.0 > a + 1e-9 {
                next.push((a, rem.0));
            }
            if rem.1 < b - 1e-9 {
                next.push((rem.1, b));
            }
        }
    }
    *list = next;
}

/// Uniform 2D spatial grid over projected occluder triangles with a `big` overflow list for
/// oversized triangles (e.g. terrain skirts) so cell insertion stays bounded.
struct OccGrid<'a> {
    tris: Vec<TriRec<'a>>,
    x0: f64,
    y0: f64,
    inv: f64,
    nx: usize,
    ny: usize,
    cells: Vec<Vec<u32>>,
    big: Vec<u32>,
}

impl<'a> OccGrid<'a> {
    fn new(tris: Vec<TriRec<'a>>) -> Self {
        if tris.is_empty() {
            return OccGrid { tris, x0: 0.0, y0: 0.0, inv: 0.0, nx: 1, ny: 1, cells: vec![Vec::new()], big: Vec::new() };
        }
        let mut bb = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for t in &tris {
            bb = [bb[0].min(t.bb[0]), bb[1].min(t.bb[1]), bb[2].max(t.bb[2]), bb[3].max(t.bb[3])];
        }
        let (w, h) = ((bb[2] - bb[0]).max(1e-3), (bb[3] - bb[1]).max(1e-3));
        let k = ((tris.len() as f64).sqrt().ceil() as usize).clamp(1, 64) as f64;
        let cell = (w.max(h) / k).max(1e-3);
        let nx = ((w / cell).ceil() as usize).clamp(1, 64);
        let ny = ((h / cell).ceil() as usize).clamp(1, 64);
        let mut grid = OccGrid {
            tris,
            x0: bb[0],
            y0: bb[1],
            inv: 1.0 / cell,
            nx,
            ny,
            cells: vec![Vec::new(); nx * ny],
            big: Vec::new(),
        };
        for i in 0..grid.tris.len() {
            let tbb = grid.tris[i].bb;
            let (cx0, cy0) = grid.cell(tbb[0], tbb[1]);
            let (cx1, cy1) = grid.cell(tbb[2], tbb[3]);
            let span = (cx1 - cx0 + 1) * (cy1 - cy0 + 1);
            if span > 64 {
                grid.big.push(i as u32);
            } else {
                for cy in cy0..=cy1 {
                    for cx in cx0..=cx1 {
                        grid.cells[cy * nx + cx].push(i as u32);
                    }
                }
            }
        }
        grid
    }

    fn cell(&self, x: f64, y: f64) -> (usize, usize) {
        let cx = (((x - self.x0) * self.inv).floor().max(0.0) as usize).min(self.nx - 1);
        let cy = (((y - self.y0) * self.inv).floor().max(0.0) as usize).min(self.ny - 1);
        (cx, cy)
    }

    /// Visits every triangle whose 2D bounding box overlaps `bb` at most once, stopping early when
    /// `f` returns `true`.
    fn query_aabb(&self, bb: [f64; 4], stamp: &mut [u32], cur: &mut u32, mut f: impl FnMut(&TriRec<'a>) -> bool) -> bool {
        if self.tris.is_empty() {
            return false;
        }
        *cur = cur.wrapping_add(1);
        if *cur == 0 {
            stamp.fill(0);
            *cur = 1;
        }
        let s = *cur;
        for &idx in &self.big {
            let i = idx as usize;
            let t = &self.tris[i];
            if t.bb[2] < bb[0] || t.bb[0] > bb[2] || t.bb[3] < bb[1] || t.bb[1] > bb[3] {
                continue;
            }
            if f(t) {
                return true;
            }
        }
        let (cx0, cy0) = self.cell(bb[0], bb[1]);
        let (cx1, cy1) = self.cell(bb[2], bb[3]);
        for cy in cy0..=cy1 {
            let row = cy * self.nx;
            for cx in cx0..=cx1 {
                for &idx in &self.cells[row + cx] {
                    let i = idx as usize;
                    if stamp[i] == s {
                        continue;
                    }
                    stamp[i] = s;
                    let t = &self.tris[i];
                    if t.bb[2] < bb[0] || t.bb[0] > bb[2] || t.bb[3] < bb[1] || t.bb[1] > bb[3] {
                        continue;
                    }
                    if f(t) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// Clips the segment `[a, b]` (lying on depth varying linearly from `da` to `db`) against all
/// strictly closer triangles in `grid` (`skip_entity` excluded when `Some`).
#[allow(clippy::too_many_arguments)]
fn visible_subsegments(
    a: P2,
    da: f64,
    b: P2,
    db: f64,
    grid: &OccGrid<'_>,
    stamp: &mut [u32],
    cur_stamp: &mut u32,
    skip_entity: Option<&str>,
    tol: f64,
) -> Vec<[P2; 2]> {
    let mut vis = vec![(0.0f64, 1.0f64)];
    let sbb = [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])];
    let d_max = da.max(db);
    let at = |t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
    let d_at = |t: f64| da + t * (db - da);
    grid.query_aabb(sbb, stamp, cur_stamp, |tri| {
        if skip_entity == Some(tri.entity) || tri.d_min > d_max - tol {
            return false;
        }
        let Some((t0, t1)) = tri.clip_seg(a, b) else { return false };
        let f0 = tri.depth_at(at(t0)) - d_at(t0) + tol;
        let f1 = tri.depth_at(at(t1)) - d_at(t1) + tol;
        if f0 < 0.0 && f1 < 0.0 {
            subtract_interval(&mut vis, (t0, t1));
        } else if f0 < 0.0 {
            let s = f0 / (f0 - f1);
            subtract_interval(&mut vis, (t0, t0 + s * (t1 - t0)));
        } else if f1 < 0.0 {
            let s = f0 / (f0 - f1);
            subtract_interval(&mut vis, (t0 + s * (t1 - t0), t1));
        }
        vis.is_empty()
    });
    vis.into_iter().map(|(t0, t1)| [at(t0), at(t1)]).collect()
}

fn clip_tri_to_slab(tri: [Point3; 3], f: Vec3, c_near: Option<f64>, c_far: Option<f64>) -> Vec<[Point3; 3]> {
    let mut poly = vec![tri[0], tri[1], tri[2]];
    let clip_half = |pts: Vec<Point3>, n: Vec3, off: f64| -> Vec<Point3> {
        let len = pts.len();
        let mut out = Vec::with_capacity(len + 1);
        for i in 0..len {
            let a = pts[i];
            let b = pts[(i + 1) % len];
            let da = a.to_vec().dot(n) - off;
            let db = b.to_vec().dot(n) - off;
            if da >= -1e-9 {
                out.push(a);
            }
            if (da >= -1e-9) != (db >= -1e-9) {
                let denom = da - db;
                if denom.abs() > 1e-18 {
                    let t = (da / denom).clamp(0.0, 1.0);
                    out.push(a + (b - a) * t);
                }
            }
        }
        out
    };
    if let Some(cn) = c_near {
        poly = clip_half(poly, f, cn);
        if poly.len() < 3 {
            return Vec::new();
        }
    }
    if let Some(cf) = c_far {
        poly = clip_half(poly, -f, -cf);
        if poly.len() < 3 {
            return Vec::new();
        }
    }
    (1..poly.len() - 1).map(|i| [poly[0], poly[i], poly[i + 1]]).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ElevMatPattern {
    Brick,
    Slate,
    Tile,
    Wood,
    Concrete,
}

fn elev_material_pattern(mat: &MaterialDef) -> Option<ElevMatPattern> {
    if mat.is_transmissive() {
        return None;
    }
    match mat.texture {
        TextureKind::Brick => return Some(ElevMatPattern::Brick),
        TextureKind::Slate => return Some(ElevMatPattern::Slate),
        TextureKind::Tile => return Some(ElevMatPattern::Tile),
        TextureKind::Wood => return Some(ElevMatPattern::Wood),
        TextureKind::Concrete => return Some(ElevMatPattern::Concrete),
        TextureKind::Plaster | TextureKind::Grass => return None,
        TextureKind::None => {}
    }
    let hp = mat.hatch_pattern.trim().to_ascii_lowercase();
    let lower = mat.name.to_ascii_lowercase();
    if hp == "brick" || lower.contains("brick") {
        Some(ElevMatPattern::Brick)
    } else if lower.contains("slate") || lower.contains("shingle") {
        Some(ElevMatPattern::Slate)
    } else if lower.contains("tile") || lower.contains("terracotta") {
        Some(ElevMatPattern::Tile)
    } else if hp == "wood" || lower.contains("wood") || lower.contains("timber") {
        Some(ElevMatPattern::Wood)
    } else if hp == "concrete" {
        Some(ElevMatPattern::Concrete)
    } else {
        None
    }
}

fn part_role_of_tri(mesh: &Mesh, ti: usize) -> Option<PartRole> {
    let t = ti as u32;
    mesh.parts.iter().find(|p| t >= p.tri_start && t < p.tri_end).map(|p| p.role)
}

/// Emits crisp diagonal glazing reflection ticks on visible `Opening` panes (elevations & sections)
/// and subtle material-driven facade/roof hatching (elevations) clipped strictly to visible faces.
fn elevation_surface_details(
    view: &ViewSpec,
    elems: &[(&str, &str, &Mesh, &[MaterialDef])],
    far_depth: Option<f64>,
) -> Vec<Item> {
    let is_elev = matches!(view.kind, ViewKind::Elevation { .. });
    let is_sec = matches!(view.kind, ViewKind::Section { .. });
    if !is_elev && !is_sec {
        return Vec::new();
    }
    let [f, r, v] = frame(&view.ortho());
    let c_near = view.cut_depth();

    let mut occluders: Vec<TriRec<'_>> = Vec::new();
    for &(name, _kind, mesh, _pal) in elems {
        for tri in &mesh.triangles {
            let p0 = mesh.positions[tri[0] as usize];
            let p1 = mesh.positions[tri[1] as usize];
            let p2 = mesh.positions[tri[2] as usize];
            if c_near.is_some() || far_depth.is_some() {
                for st in clip_tri_to_slab([p0, p1, p2], f, c_near, far_depth) {
                    if let Some(rec) = TriRec::from_pts(name, st[0], st[1], st[2], f, r, v, 0.05) {
                        occluders.push(rec);
                    }
                }
            } else if let Some(rec) = TriRec::from_pts(name, p0, p1, p2, f, r, v, 0.05) {
                occluders.push(rec);
            }
        }
    }

    let occ_grid = OccGrid::new(occluders);
    let mut occ_stamp = vec![0u32; occ_grid.tris.len()];
    let mut occ_cur = 0u32;

    let mut out = Vec::new();

    // 1. Subtle diagonal glazing reflection ticks on visible front-facing Opening glass panes.
    for &(name, kind, mesh, _pal) in elems {
        if kind != "Opening" {
            continue;
        }
        let mut glass_tris: Vec<TriRec<'_>> = Vec::new();
        for p in mesh.parts.iter().filter(|p| p.role == PartRole::Glazing) {
            for ti in p.tri_start as usize..p.tri_end as usize {
                let tri = mesh.triangles[ti];
                let p0 = mesh.positions[tri[0] as usize];
                let p1 = mesh.positions[tri[1] as usize];
                let p2 = mesh.positions[tri[2] as usize];
                let pieces = if c_near.is_some() || far_depth.is_some() {
                    clip_tri_to_slab([p0, p1, p2], f, c_near, far_depth)
                } else {
                    vec![[p0, p1, p2]]
                };
                for st in pieces {
                    if let Some(rec) = TriRec::from_pts(name, st[0], st[1], st[2], f, r, v, 0.7) {
                        glass_tris.push(rec);
                    }
                }
            }
        }
        if glass_tris.is_empty() {
            continue;
        }
        // Group coplanar touching glass triangles into individual window/door panes.
        let mut visited = vec![false; glass_tris.len()];
        let mut tick_segs: Vec<[P2; 2]> = Vec::new();
        for i in 0..glass_tris.len() {
            if visited[i] {
                continue;
            }
            visited[i] = true;
            let mut stack = vec![i];
            let mut pane = vec![i];
            let d_ref = glass_tris[i].d_min;
            while let Some(cur) = stack.pop() {
                let a = glass_tris[cur].bb;
                for j in 0..glass_tris.len() {
                    if visited[j] {
                        continue;
                    }
                    let b = glass_tris[j].bb;
                    let touches = a[2] >= b[0] - 0.005 && b[2] >= a[0] - 0.005 && a[3] >= b[1] - 0.005 && b[3] >= a[1] - 0.005;
                    if touches && (glass_tris[j].d_min - d_ref).abs() < 0.02 {
                        visited[j] = true;
                        stack.push(j);
                        pane.push(j);
                    }
                }
            }
            let (mut u0, mut v0, mut u1, mut v1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
            let mut d_sum = 0.0;
            for &idx in &pane {
                let t = &glass_tris[idx];
                u0 = u0.min(t.bb[0]);
                v0 = v0.min(t.bb[1]);
                u1 = u1.max(t.bb[2]);
                v1 = v1.max(t.bb[3]);
                d_sum += (t.d[0] + t.d[1] + t.d[2]) / 3.0;
            }
            let d_pane = d_sum / pane.len() as f64;
            let (pw, ph) = (u1 - u0, v1 - v0);
            let s = pw.min(ph);
            if s < 0.08 {
                continue;
            }
            let (cu, cv) = (0.5 * (u0 + u1), 0.5 * (v0 + v1));
            let (pad_u, pad_v) = (pw * 0.08, ph * 0.08);
            let specs: &[(f64, f64, f64)] = if s >= 0.24 {
                &[(0.0, 0.0, 0.36 * s), (-0.09 * s, 0.09 * s, 0.20 * s), (0.09 * s, -0.09 * s, 0.16 * s)]
            } else {
                &[(0.0, 0.0, 0.38 * s), (-0.09 * s, 0.09 * s, 0.20 * s)]
            };
            let inv = std::f64::consts::FRAC_1_SQRT_2;
            for &(ou, ov, len) in specs {
                let half = len * 0.5 * inv;
                let a = [
                    (cu + ou - half).clamp(u0 + pad_u, u1 - pad_u),
                    (cv + ov - half).clamp(v0 + pad_v, v1 - pad_v),
                ];
                let b = [
                    (cu + ou + half).clamp(u0 + pad_u, u1 - pad_u),
                    (cv + ov + half).clamp(v0 + pad_v, v1 - pad_v),
                ];
                if (b[0] - a[0]).hypot(b[1] - a[1]) < 0.03 {
                    continue;
                }
                for seg in visible_subsegments(a, d_pane, b, d_pane, &occ_grid, &mut occ_stamp, &mut occ_cur, Some(name), 1e-3) {
                    if (seg[1][0] - seg[0][0]).hypot(seg[1][1] - seg[0][1]) >= 0.03 {
                        tick_segs.push(seg);
                    }
                }
            }
        }
        if !tick_segs.is_empty() {
            out.push(Item {
                layer: Layer::Hatch,
                entity: name.to_string(),
                shape: Shape::Lines(tick_segs),
            });
        }
    }

    // 2. Subtle facade/roof material hatching on elevation views (Walls, Roofs, RoofPlanes, Chimneys).
    if !is_elev {
        return out;
    }
    for &(name, kind, mesh, palette) in elems {
        if !matches!(kind, "Wall" | "Roof" | "RoofPlane" | "Chimney") || mesh.material_ids.is_empty() {
            continue;
        }
        let mut by_pat: std::collections::HashMap<u8, (ElevMatPattern, Vec<(TriRec<'_>, f64)>)> = std::collections::HashMap::new();
        for (ti, tri) in mesh.triangles.iter().enumerate() {
            if let Some(role) = part_role_of_tri(mesh, ti) {
                if matches!(
                    role,
                    PartRole::Glazing
                        | PartRole::Frame
                        | PartRole::Leaf
                        | PartRole::Threshold
                        | PartRole::Handle
                        | PartRole::Fascia
                        | PartRole::Soffit
                        | PartRole::Gutter
                        | PartRole::Railing
                        | PartRole::Footing
                        | PartRole::Terrain
                ) {
                    continue;
                }
            }
            let Some(&mid) = mesh.material_ids.get(ti) else { continue };
            let Some(mat) = palette.get(mid as usize) else { continue };
            let Some(pat) = elev_material_pattern(mat) else { continue };
            let p0 = mesh.positions[tri[0] as usize];
            let p1 = mesh.positions[tri[1] as usize];
            let p2 = mesh.positions[tri[2] as usize];
            let n = (p1 - p0).cross(p2 - p0);
            let nlen = n.norm();
            if !(nlen > 1e-12) {
                continue;
            }
            let nf = -(n.dot(f) / nlen);
            if nf <= 0.15 {
                continue;
            }
            let Some(rec) = TriRec::from_pts(name, p0, p1, p2, f, r, v, 0.15) else { continue };
            let pat_key = pat as u8;
            by_pat.entry(pat_key).or_insert((pat, Vec::new())).1.push((rec, nf));
        }

        let mut segs: Vec<[P2; 2]> = Vec::new();
        let mut keys: Vec<u8> = by_pat.keys().copied().collect();
        keys.sort_unstable();
        for pk in keys {
            let (pat, tris) = &by_pat[&pk];
            if tris.is_empty() {
                continue;
            }
            let (mut u0, mut v0, mut u1, mut v1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
            let mut nf_sum = 0.0;
            for (t, nf) in tris {
                u0 = u0.min(t.bb[0]);
                v0 = v0.min(t.bb[1]);
                u1 = u1.max(t.bb[2]);
                v1 = v1.max(t.bb[3]);
                nf_sum += *nf;
            }
            let nf_avg = (nf_sum / tris.len() as f64).clamp(0.45, 1.0);
            let (dy, stagger_dx, has_joints) = match pat {
                ElevMatPattern::Brick => (0.225, 0.45, true),
                ElevMatPattern::Slate => ((0.30 * nf_avg.max(0.65)).max(0.20), 0.36, true),
                ElevMatPattern::Tile => ((0.26 * nf_avg.max(0.65)).max(0.18), 0.30, true),
                ElevMatPattern::Wood => (0.20, 0.0, false),
                ElevMatPattern::Concrete => (0.60, 0.0, false),
            };
            // Global anchored horizontal course lines so storeys align cleanly.
            let k_start = (v0 / dy).ceil() as i64;
            let k_end = (v1 / dy).floor() as i64;
            if k_end - k_start > 200 {
                continue;
            }
            for k in k_start..=k_end {
                let y = k as f64 * dy;
                if y <= v0 + 0.015 || y >= v1 - 0.015 {
                    continue;
                }
                let line_a = [u0 - 0.01, y];
                let line_b = [u1 + 0.01, y];
                let mut raw: Vec<(f64, f64, f64, f64)> = Vec::new();
                for (t, _) in tris {
                    if t.bb[1] > y || t.bb[3] < y {
                        continue;
                    }
                    if let Some((ta, tb)) = t.clip_seg(line_a, line_b) {
                        let pa = [line_a[0] + ta * (line_b[0] - line_a[0]), y];
                        let pb = [line_a[0] + tb * (line_b[0] - line_a[0]), y];
                        raw.push((pa[0], pb[0], t.depth_at(pa), t.depth_at(pb)));
                    }
                }
                if raw.is_empty() {
                    continue;
                }
                raw.sort_by(|x, y| x.0.total_cmp(&y.0));
                let mut merged: Vec<(f64, f64, f64, f64)> = Vec::new();
                for item in raw {
                    if let Some(last) = merged.last_mut() {
                        if item.0 <= last.1 + 1e-4 && (item.2 - last.3).abs() < 0.02 {
                            if item.1 > last.1 {
                                last.1 = item.1;
                                last.3 = item.3;
                            }
                            continue;
                        }
                    }
                    merged.push(item);
                }
                for (xa, xb, da, db) in merged {
                    if xb - xa < 0.06 {
                        continue;
                    }
                    for seg in visible_subsegments([xa, y], da, [xb, y], db, &occ_grid, &mut occ_stamp, &mut occ_cur, Some(name), 1.5e-3) {
                        if (seg[1][0] - seg[0][0]).hypot(seg[1][1] - seg[0][1]) >= 0.06 {
                            segs.push(seg);
                        }
                    }
                }
            }
            // Subtle staggered vertical joint ticks for brick, slate, and tile courses.
            if has_joints && stagger_dx > 0.05 {
                let row_end = k_end.min(k_start + 120);
                for k in (k_start - 1)..=row_end {
                    let y0 = (k as f64 * dy).max(v0);
                    let y1 = ((k + 1) as f64 * dy).min(v1);
                    if y1 - y0 < dy * 0.6 {
                        continue;
                    }
                    let offset = if k.rem_euclid(2) == 0 { 0.0 } else { stagger_dx * 0.5 };
                    let j_start = ((u0 - offset) / stagger_dx).ceil() as i64;
                    let j_end = ((u1 - offset) / stagger_dx).floor() as i64;
                    if j_end - j_start > 150 {
                        continue;
                    }
                    for j in j_start..=j_end {
                        let x = offset + j as f64 * stagger_dx;
                        if x <= u0 + 0.02 || x >= u1 - 0.02 {
                            continue;
                        }
                        let mid = [x, 0.5 * (y0 + y1)];
                        let Some((t, _)) = tris.iter().find(|(t, _)| {
                            t.bb[0] <= x && x <= t.bb[2] && t.bb[1] <= mid[1] && mid[1] <= t.bb[3] && t.clip_seg([x, y0], [x, y1]).is_some()
                        }) else {
                            continue;
                        };
                        let Some((ta, tb)) = t.clip_seg([x, y0], [x, y1]) else { continue };
                        let pa = [x, y0 + ta * (y1 - y0)];
                        let pb = [x, y0 + tb * (y1 - y0)];
                        if (pb[1] - pa[1]).abs() < dy * 0.5 {
                            continue;
                        }
                        for seg in visible_subsegments(pa, t.depth_at(pa), pb, t.depth_at(pb), &occ_grid, &mut occ_stamp, &mut occ_cur, Some(name), 1.5e-3) {
                            if (seg[1][1] - seg[0][1]).abs() >= dy * 0.45 {
                                segs.push(seg);
                            }
                        }
                    }
                }
            }
        }
        if !segs.is_empty() {
            out.push(Item {
                layer: Layer::Hatch,
                entity: name.to_string(),
                shape: Shape::Lines(segs),
            });
        }
    }
    out
}

fn site_num(e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn site_num_list(e: &Entity, key: &str) -> Option<Vec<f64>> {
    let Value::List(items) = e.props.get(key)? else { return None };
    items
        .iter()
        .map(|v| match v {
            Value::Num(x) if x.is_finite() => Some(*x),
            _ => None,
        })
        .collect()
}

/// Computes the terrain grade profile `[(u, z), ...]` across `[u_lo, u_hi]` from a `Site` entity
/// (exact section-plane triangle intersections for sections, front-most sampling for elevations,
/// or flat `ground_elevation` when no terrain mesh is defined).
fn site_grade_profile(view: &ViewSpec, site: &Entity, u_lo: f64, u_hi: f64) -> Vec<P2> {
    let g_elev = site_num(site, "ground_elevation").unwrap_or(0.0);
    let fallback = || vec![[u_lo, g_elev], [u_hi, g_elev]];
    let (Some(vs), Some(ts)) = (site_num_list(site, "terrain_vertices"), site_num_list(site, "terrain_triangles")) else {
        return fallback();
    };
    if vs.len() < 9 || vs.len() % 3 != 0 || ts.len() < 3 || ts.len() % 3 != 0 {
        return fallback();
    }
    let pts: Vec<Point3> = vs.chunks(3).map(|c| Point3::new(c[0], c[1], c[2])).collect();
    let tris: Vec<[Point3; 3]> = ts
        .chunks(3)
        .filter_map(|c| {
            let (i0, i1, i2) = (c[0], c[1], c[2]);
            if [i0, i1, i2].iter().any(|&x| x.fract() != 0.0 || x < 0.0 || x as usize >= pts.len()) {
                return None;
            }
            Some([pts[i0 as usize], pts[i1 as usize], pts[i2 as usize]])
        })
        .collect();
    if tris.is_empty() {
        return fallback();
    }
    let [f, r, _] = frame(&view.ortho());
    let samples = 24usize;
    let c_sec = view.cut_depth();
    let mut profile: Vec<P2> = Vec::with_capacity(samples + 1);
    for i in 0..=samples {
        let u = u_lo + (u_hi - u_lo) * (i as f64 / samples as f64);
        let mut best: Option<(f64, f64)> = None; // (depth, z)
        for t in &tris {
            // Find triangle intersection with vertical plane p·r = u.
            let ds = [t[0].to_vec().dot(r) - u, t[1].to_vec().dot(r) - u, t[2].to_vec().dot(r) - u];
            let mut hits: Vec<Point3> = Vec::new();
            for e in 0..3 {
                let (a, b) = (t[e], t[(e + 1) % 3]);
                let (da, db) = (ds[e], ds[(e + 1) % 3]);
                if da.abs() <= 1e-9 {
                    hits.push(a);
                } else if (da > 0.0) != (db > 0.0) {
                    let k = da / (da - db);
                    hits.push(a + (b - a) * k);
                }
            }
            if hits.len() < 2 {
                continue;
            }
            if let Some(cs) = c_sec {
                // Section: find exact crossing on cut plane p·f = cs.
                for w in hits.windows(2) {
                    let (fa, fb) = (w[0].to_vec().dot(f) - cs, w[1].to_vec().dot(f) - cs);
                    if fa.abs() <= 1e-9 {
                        best = Some((0.0, w[0].z));
                    } else if (fa > 0.0) != (fb > 0.0) {
                        let k = fa / (fa - fb);
                        let z = w[0].z + (w[1].z - w[0].z) * k;
                        best = Some((0.0, z));
                    }
                }
            } else {
                // Elevation: pick front-most terrain height along viewing ray.
                for h in &hits {
                    let depth = h.to_vec().dot(f);
                    if best.map_or(true, |(bd, _)| depth < bd) {
                        best = Some((depth, h.z));
                    }
                }
            }
        }
        profile.push([u, best.map(|(_, z)| z).unwrap_or(g_elev)]);
    }
    // Simplify collinear interior points while preserving exact profile bends.
    let mut out = Vec::with_capacity(profile.len());
    for p in profile {
        if out.len() >= 2 {
            let a: P2 = out[out.len() - 2];
            let b: P2 = out[out.len() - 1];
            let cross = ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])).abs();
            if cross <= 1e-6 * (p[0] - a[0]).hypot(p[1] - a[1]) {
                out.pop();
            }
        }
        out.push(p);
    }
    out
}

/// Emits classic ISO diagonal earth-cut hatching (alternating 3-line 45° / −45° diagonal clusters)
/// plus the heavy ground grade line for `Site` in elevation and section views, excluding any
/// overlapping cut concrete foundation/slab regions so hatch never scribbles over cut solids.
fn emit_site_earth_cut(
    view: &ViewSpec,
    sites: &[Arc<Entity>],
    geom_u_bounds: Option<(f64, f64)>,
    drawing: &Drawing,
) -> (Vec<Item>, Vec<HatchRegion>) {
    let Some(site) = sites.first() else { return (Vec::new(), Vec::new()) };
    let earth_depth = site_num(site, "earth_depth").unwrap_or(1.5).max(0.0);
    if earth_depth <= 1e-6 {
        return (Vec::new(), Vec::new());
    }
    let (u_lo, u_hi) = match geom_u_bounds {
        Some((mn, mx)) => (mn - 1.5, mx + 1.5),
        None => {
            if let Some(vs) = site_num_list(site, "terrain_vertices") {
                if vs.len() >= 9 && vs.len() % 3 == 0 {
                    let (mut mn, mut mx) = (f64::INFINITY, f64::NEG_INFINITY);
                    for c in vs.chunks(3) {
                        let u = view.project(Point3::new(c[0], c[1], c[2]))[0];
                        mn = mn.min(u);
                        mx = mx.max(u);
                    }
                    if mn.is_finite() && mx > mn + 1e-4 { (mn, mx) } else { (-2.0, 6.0) }
                } else {
                    (-2.0, 6.0)
                }
            } else {
                (-2.0, 6.0)
            }
        }
    };
    if !(u_hi > u_lo + 1e-4) {
        return (Vec::new(), Vec::new());
    }
    let profile = site_grade_profile(view, site, u_lo, u_hi);
    if profile.len() < 2 {
        return (Vec::new(), Vec::new());
    }
    let min_z = profile.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let max_z = profile.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
    let z_bot = min_z - earth_depth;
    let site_name = entity_name(site);

    let mut earth_ring = profile.clone();
    earth_ring.push([u_hi, z_bot]);
    earth_ring.push([u_lo, z_bot]);

    let grade_segs: Vec<[P2; 2]> = profile.windows(2).map(|w| [w[0], w[1]]).collect();

    // Exclude cut concrete/slab regions lying below grade so earth hatch stays strictly in soil.
    let cut_rings: Vec<Vec<P2>> = drawing
        .items
        .iter()
        .filter(|it| it.layer == Layer::Cut)
        .filter_map(|it| match &it.shape {
            Shape::Region(rs) => Some(rs.clone()),
            _ => None,
        })
        .flatten()
        .filter(|r| r.iter().any(|p| p[1] < max_z + 1e-4))
        .collect();

    let clip_rings = [earth_ring.clone()];
    // Generate alternating 3-line ISO 45° / -45° earth-cut diagonal hatch clusters.
    let cluster_dx = 0.85f64.min((earth_depth * 0.9).max(0.35));
    let sub_off = 0.085f64.min(cluster_dx * 0.14);
    let mut hatch_segs: Vec<[P2; 2]> = Vec::new();
    let nx = ((u_hi - u_lo) / cluster_dx).ceil().max(1.0) as i64;
    let ny = ((max_z - z_bot) / cluster_dx).ceil().max(1.0) as i64;
    let inv = std::f64::consts::FRAC_1_SQRT_2;
    let dash_len = cluster_dx * 0.56;
    for iy in 0..ny {
        let cy = z_bot + (iy as f64 + 0.5) * cluster_dx;
        for ix in 0..nx {
            let cx = u_lo + (ix as f64 + 0.5) * cluster_dx;
            let diag_pos = (ix + iy).rem_euclid(2) == 0;
            let (dir, perp) = if diag_pos { ([inv, inv], [-inv, inv]) } else { ([inv, -inv], [inv, inv]) };
            for k in -1..=1 {
                let oc = [cx + perp[0] * (k as f64 * sub_off), cy + perp[1] * (k as f64 * sub_off)];
                let half = dash_len * 0.5;
                let a = [oc[0] - dir[0] * half, oc[1] - dir[1] * half];
                let b = [oc[0] + dir[0] * half, oc[1] + dir[1] * half];
                let n_line = [-dir[1], dir[0]];
                let s_val = oc[0] * n_line[0] + oc[1] * n_line[1];
                let (ta, tb) = (a[0] * dir[0] + a[1] * dir[1], b[0] * dir[0] + b[1] * dir[1]);
                for seg in clip_line(&clip_rings, n_line, dir, s_val) {
                    let s0 = (seg[0][0] * dir[0] + seg[0][1] * dir[1]).max(ta);
                    let s1 = (seg[1][0] * dir[0] + seg[1][1] * dir[1]).min(tb);
                    if s1 - s0 < 0.04 {
                        continue;
                    }
                    let pa = [n_line[0] * s_val + dir[0] * s0, n_line[1] * s_val + dir[1] * s0];
                    let pb = [n_line[0] * s_val + dir[0] * s1, n_line[1] * s_val + dir[1] * s1];
                    // Drop portions landing inside any below-grade CUT region.
                    if cut_rings.is_empty() {
                        hatch_segs.push([pa, pb]);
                    } else {
                        let mid = [0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1])];
                        if !inside(&cut_rings, mid) {
                            hatch_segs.push([pa, pb]);
                        }
                    }
                }
            }
        }
    }

    let mut dxf_rings = vec![earth_ring.clone()];
    for r in &cut_rings {
        if r.len() >= 3 && r.iter().all(|&p| inside(std::slice::from_ref(&earth_ring), p)) {
            dxf_rings.push(r.clone());
        }
    }
    let mut items = vec![Item {
        layer: Layer::Cut,
        entity: site_name.clone(),
        shape: Shape::Lines(grade_segs),
    }];
    if !hatch_segs.is_empty() {
        items.push(Item {
            layer: Layer::Hatch,
            entity: site_name.clone(),
            shape: Shape::Lines(hatch_segs),
        });
    }
    let hatches = vec![HatchRegion {
        entity: site_name,
        pattern: "earth".into(),
        rings: dxf_rings,
    }];
    (items, hatches)
}

/// Eliminates residual `Layer::Projection` edges that skim along coplanar seams between touching
/// exterior solids (such as an interior wall's bottom edge at `z = 0.0` or `z = 3.0` behind a closed
/// exterior wall/slab/door) when `hidden=off`.
fn suppress_seam_occluded_projection(
    view: &ViewSpec,
    drawing: &mut Drawing,
    elems: &[(&str, &str, &Mesh, &[MaterialDef])],
    far_depth: Option<f64>,
) {
    let [f, r, v] = frame(&view.ortho());
    let c_near = view.cut_depth();
    let proj = |p: Point3| -> (P2, f64) {
        let pv = p.to_vec();
        ([pv.dot(r), pv.dot(v)], pv.dot(f))
    };

    struct EdgeRec {
        u_min: f64,
        u_max: f64,
        v_min: f64,
        v_max: f64,
        qa: P2,
        da: f64,
        qb: P2,
        db: f64,
    }
    struct EdgeIndex {
        edges: Vec<EdgeRec>,
        prefix_max_u: Vec<f64>,
    }

    let mut occluders: Vec<TriRec<'_>> = Vec::new();
    let mut raw_edges: std::collections::HashMap<&str, Vec<EdgeRec>> = std::collections::HashMap::new();
    for &(name, _kind, mesh, _pal) in elems {
        let entry = raw_edges.entry(name).or_default();
        for tri in &mesh.triangles {
            let p0 = mesh.positions[tri[0] as usize];
            let p1 = mesh.positions[tri[1] as usize];
            let p2 = mesh.positions[tri[2] as usize];
            let pieces = if c_near.is_some() || far_depth.is_some() {
                clip_tri_to_slab([p0, p1, p2], f, c_near, far_depth)
            } else {
                vec![[p0, p1, p2]]
            };
            for st in pieces {
                if let Some(rec) = TriRec::from_pts(name, st[0], st[1], st[2], f, r, v, 0.05) {
                    occluders.push(rec);
                }
                for e in 0..3 {
                    let (qa, da) = proj(st[e]);
                    let (qb, db) = proj(st[(e + 1) % 3]);
                    if (qb[0] - qa[0]).hypot(qb[1] - qa[1]) > 1e-6 {
                        entry.push(EdgeRec {
                            u_min: qa[0].min(qb[0]),
                            u_max: qa[0].max(qb[0]),
                            v_min: qa[1].min(qb[1]),
                            v_max: qa[1].max(qb[1]),
                            qa,
                            da,
                            qb,
                            db,
                        });
                    }
                }
            }
        }
    }
    let edge_map: std::collections::HashMap<&str, EdgeIndex> = raw_edges
        .into_iter()
        .map(|(name, mut edges)| {
            edges.sort_by(|a, b| a.u_min.total_cmp(&b.u_min));
            let mut prefix_max_u = Vec::with_capacity(edges.len());
            let mut cur_max = f64::NEG_INFINITY;
            for e in &edges {
                cur_max = cur_max.max(e.u_max);
                prefix_max_u.push(cur_max);
            }
            (name, EdgeIndex { edges, prefix_max_u })
        })
        .collect();
    let occ_grid = OccGrid::new(occluders);
    let mut occ_stamp = vec![0u32; occ_grid.tris.len()];
    let mut occ_cur = 0u32;

    let point_in_tri_padded = |t: &TriRec<'_>, p: P2, pad: f64| -> bool {
        if p[0] < t.bb[0] - pad || p[0] > t.bb[2] + pad || p[1] < t.bb[1] - pad || p[1] > t.bb[3] + pad {
            return false;
        }
        let sgn = t.det.signum();
        for i in 0..3 {
            let e0 = t.q[i];
            let e1 = t.q[(i + 1) % 3];
            let (ex, ey) = (e1[0] - e0[0], e1[1] - e0[1]);
            let elen = ex.hypot(ey);
            if elen <= 1e-12 {
                continue;
            }
            let signed_dist = sgn * (ex * (p[1] - e0[1]) - ey * (p[0] - e0[0])) / elen;
            if signed_dist < -pad {
                return false;
            }
        }
        true
    };

    let depth_on_entity = |name: &str, p: P2| -> Option<f64> {
        let idx = edge_map.get(name)?;
        let tol = 1.5e-3;
        let end = idx.edges.partition_point(|e| e.u_min <= p[0] + tol);
        let mut best: Option<f64> = None;
        for i in (0..end).rev() {
            if idx.prefix_max_u[i] < p[0] - tol {
                break;
            }
            let e = &idx.edges[i];
            if e.u_max < p[0] - tol || e.v_max < p[1] - tol || e.v_min > p[1] + tol {
                continue;
            }
            let (qa, da, qb, db) = (e.qa, e.da, e.qb, e.db);
            let (dx, dy) = (qb[0] - qa[0], qb[1] - qa[1]);
            let l2 = dx * dx + dy * dy;
            if l2 <= 1e-12 {
                continue;
            }
            let t = ((p[0] - qa[0]) * dx + (p[1] - qa[1]) * dy) / l2;
            if !(-1e-4..=1.0 + 1e-4).contains(&t) {
                continue;
            }
            let t = t.clamp(0.0, 1.0);
            let dist = (p[0] - (qa[0] + t * dx)).hypot(p[1] - (qa[1] + t * dy));
            if dist <= tol {
                let d = da + t * (db - da);
                best = Some(best.map_or(d, |b| b.min(d)));
            }
        }
        best
    };

    let mut is_occluded_pt = |name: &str, p: P2| -> bool {
        let Some(d_self) = depth_on_entity(name, p) else { return false };
        let pad = 5e-4;
        occ_grid.query_aabb(
            [p[0] - pad, p[1] - pad, p[0] + pad, p[1] + pad],
            &mut occ_stamp,
            &mut occ_cur,
            |tri| {
                if tri.entity == name || tri.d_min > d_self - 0.01 {
                    return false;
                }
                point_in_tri_padded(tri, p, pad) && tri.depth_at(p) < d_self - 0.01
            },
        )
    };

    for item in &mut drawing.items {
        if item.layer != Layer::Projection {
            continue;
        }
        if let Shape::Lines(segs) = &mut item.shape {
            let ent = item.entity.as_str();
            segs.retain(|&[a, b]| {
                let p = |t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
                !(is_occluded_pt(ent, p(0.25)) && is_occluded_pt(ent, p(0.5)) && is_occluded_pt(ent, p(0.75)))
            });
        }
    }
    drawing.items.retain(|it| !matches!(&it.shape, Shape::Lines(segs) if segs.is_empty()));
}

#[cfg(test)]
mod tests;
