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

mod clip;
pub mod paper;
pub mod svg;

use std::rc::Rc;

use bim_doc::{Document, Entity, EntityId, Value};
use bim_geom::{hlr, section, OrthoView, Plane3, Point3, Polygon3, Solid, Vec3};
use bim_incr::{Db, Query};

use crate::build::Cx;
use crate::query::{DimensionsForInput, ElementIdsInput, ElementSolid, Record, SolidIdsInput};
use crate::{entity_name, Mesh, Model};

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
}

impl Layer {
    /// Every layer, in drawing order.
    pub const ALL: [Layer; 6] = [Layer::Hatch, Layer::Hidden, Layer::Projection, Layer::Cut, Layer::Dimension, Layer::Annotation];

    /// The layer name (SVG `<g id>`, DXF layer, PDF OCG).
    pub fn name(self) -> &'static str {
        match self {
            Layer::Cut => "CUT",
            Layer::Projection => "PROJECTION",
            Layer::Hidden => "HIDDEN",
            Layer::Hatch => "HATCH",
            Layer::Dimension => "DIMENSION",
            Layer::Annotation => "ANNOTATION",
        }
    }

    /// The lineweight in paper millimetres.
    pub fn width(self) -> f64 {
        match self {
            Layer::Cut => 0.50,
            Layer::Projection => 0.25,
            Layer::Hidden => 0.18,
            Layer::Hatch => 0.13,
            Layer::Dimension | Layer::Annotation => 0.18,
        }
    }

    /// Whether strokes on this layer are dashed (ISO 128 dashed line).
    pub fn dashed(self) -> bool {
        self == Layer::Hidden
    }
}

/// A point of the drawing: `(u, v)` in model metres.
pub type P2 = [f64; 2];

/// The geometry of one drawing item.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// A region bounded by closed rings under the even-odd rule (outer loops and holes).
    Region(Vec<Vec<P2>>),
    /// Separate straight segments.
    Lines(Vec<[P2; 2]>),
    /// A dimension between two points, labelled `text`.
    Dimension { a: P2, b: P2, text: String },
}

/// One item: geometry on a layer, showing one entity.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub layer: Layer,
    /// The id (`_name`) of the entity shown.
    pub entity: String,
    pub shape: Shape,
}

/// A drawing of one view.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawing {
    /// The view string it was drawn for.
    pub view: String,
    pub items: Vec<Item>,
    /// Optional 2D plan symbols: `(entity_name, model_space_line_segments)`.
    pub symbols: Vec<(String, Vec<[P2; 2]>)>,
}

/// The kind of a view, with its resolved parameters.
#[derive(Debug, Clone, PartialEq)]
pub enum ViewKind {
    /// Plan of a level, cut at absolute height `z`.
    Plan { level: EntityId, z: f64 },
    /// Vertical section through the line from `p0` along the unit direction `d`.
    Section { p0: P2, d: P2 },
    /// Elevation looking from the side `side` (`'n'`, `'s'`, `'e'` or `'w'`).
    Elevation { side: char },
}

/// A parsed `--view`.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    /// The view string as given (Dimensions are matched against it).
    pub text: String,
    pub kind: ViewKind,
}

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

impl View {
    /// Parses `plan:<level>@<h>`, `section:<x0>,<y0>,<x1>,<y1>` or `elevation:<n|s|e|w>`. The
    /// level must name a `Level` of `doc` with a numeric elevation; the section line must have
    /// non-zero length; all numbers must be finite.
    pub fn parse(doc: &Document, text: &str) -> Result<View, ViewError> {
        View::parse_with(text, |id| LevelLookup::in_document(doc, id))
    }

    /// [`View::parse`] with the level looked up by `level` (the id is the level name as written,
    /// [`EntityId::parse`]).
    pub fn parse_with(text: &str, level: impl Fn(EntityId) -> LevelLookup) -> Result<View, ViewError> {
        let err = |m: String| Err(ViewError(format!("invalid view `{text}`: {m}")));
        let Some((kind, arg)) = text.split_once(':') else {
            return err("expected plan:<level>@<h>, section:<x0>,<y0>,<x1>,<y1> or elevation:<n|s|e|w>".into());
        };
        let kind = match kind {
            "plan" => {
                let Some((name, h)) = arg.rsplit_once('@') else {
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
                ViewKind::Plan { level: level_id, z: elevation + h }
            }
            "section" => {
                let parts: Vec<&str> = arg.split(',').collect();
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
                ViewKind::Section { p0: [n[0], n[1]], d: [dx / len, dy / len] }
            }
            "elevation" => match arg {
                "n" | "s" | "e" | "w" => ViewKind::Elevation { side: arg.chars().next().unwrap_or('s') },
                _ => return err("an elevation view is elevation:<n|s|e|w>".into()),
            },
            _ => return err(format!("unknown view kind `{kind}`")),
        };
        Ok(View { text: text.to_string(), kind })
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

    /// The depth `c` of the cut plane `p·f = c` (`f` the unit viewing direction), if the view
    /// cuts.
    pub fn cut_depth(&self) -> Option<f64> {
        match self.kind {
            ViewKind::Plan { z, .. } => Some(-z),
            ViewKind::Section { p0, d } => Some(-d[1] * p0[0] + d[0] * p0[1]),
            ViewKind::Elevation { .. } => None,
        }
    }

    /// The paper coordinates `(u, v)` of a model point, in metres.
    pub fn project(&self, p: Point3) -> P2 {
        let [_, r, v] = frame(&self.ortho());
        [p.to_vec().dot(r), p.to_vec().dot(v)]
    }
}

fn frame(o: &OrthoView) -> [Vec3; 3] {
    // Every view built by `View::ortho` has a unit direction perpendicular to its up hint.
    o.frame().unwrap_or([Vec3::Y, Vec3::X, Vec3::Z])
}

/// Hatch line spacing in model metres (1.5 mm on paper at 1:100).
pub const HATCH_SPACING: f64 = 0.15;

/// Builds the drawing of `view` from `doc` and its compiled `model` (see the module docs).
pub fn draw(doc: &Document, model: &Model, view: &View) -> Drawing {
    let parts: Vec<Rc<Cut>> = model
        .elements
        .iter()
        .filter(|e| e.kind != "Opening" && e.kind != "Site")
        .filter_map(|e| element_cut(view, &e.name, &e.mesh, &e.mesh.to_solid()).map(Rc::new))
        .collect();
    let mut dims: Vec<(String, EntityId)> = doc
        .entities()
        .filter(|e| e.kind == "Dimension" && matches!(e.props.get("view"), Some(Value::Text(t)) if *t == view.text))
        .map(|e| (entity_name(e), e.id))
        .collect();
    dims.sort();
    let items = dimension_items(view, dims.iter().map(|(_, id)| *id), |id| doc.get(id).cloned().map(Rc::new));
    let mut drawing = compose(view, &parts, items);
    if matches!(view.kind, ViewKind::Plan { .. }) {
        let mut ents: Vec<Rc<Entity>> = doc
            .entities()
            .filter(|e| e.kind == "Furniture" || e.kind == "Opening")
            .cloned()
            .map(Rc::new)
            .collect();
        ents.sort_by(|a, b| entity_name(a).cmp(&entity_name(b)).then_with(|| a.id.cmp(&b.id)));
        drawing.symbols = collect_plan_symbols_with(&ents, |id| doc.get(id).cloned().map(Rc::new));
    }
    drawing
}

fn collect_plan_symbols_with(
    ents: &[Rc<Entity>],
    get: impl Fn(EntityId) -> Option<Rc<Entity>>,
) -> Vec<(String, Vec<[P2; 2]>)> {
    let eff_prop = |e: &Entity, key: &str| -> Option<Value> {
        e.props.get(key).cloned().or_else(|| match e.props.get("product") {
            Some(Value::Ref(pid)) => get(*pid).and_then(|p| p.props.get(key).cloned()),
            _ => None,
        })
    };
    let eff_num = |e: &Entity, key: &str| -> Option<f64> {
        match eff_prop(e, key)? {
            Value::Num(x) if x.is_finite() => Some(x),
            _ => None,
        }
    };
    let mut out = Vec::new();
    for e in ents {
        let name = entity_name(e);
        match e.kind.as_str() {
            "Furniture" => {
                let (Some(x), Some(y), Some(angle)) = (eff_num(e, "x"), eff_num(e, "y"), eff_num(e, "angle")) else {
                    continue;
                };
                let prod = match e.props.get("product") {
                    Some(Value::Ref(pid)) => get(*pid),
                    _ => None,
                };
                let (ca, sa) = (angle.cos(), angle.sin());
                let xform = |lx: f64, ly: f64| -> P2 { [x + lx * ca - ly * sa, y + lx * sa + ly * ca] };
                let mut segs: Vec<[P2; 2]> = Vec::new();
                if let Some(Value::Text(sym_json)) = prod.as_ref().and_then(|p| p.props.get("plan_symbol")) {
                    if let Ok(syms) = bim_catalog::parse_plan_symbols_json(sym_json) {
                        for sym in syms {
                            rasterize_symbol(&sym, xform, &mut segs);
                        }
                    }
                } else if let Some(Value::Text(tpl)) = prod.as_ref().and_then(|p| p.props.get("geometry_template")) {
                    if tpl != "luminaire" {
                        if let Some(Value::List(items)) = eff_prop(e, "size") {
                            if items.len() == 3 {
                                if let (Value::Num(w), Value::Num(d)) = (&items[0], &items[1]) {
                                    if w.is_finite() && *w > 0.0 && d.is_finite() && *d > 0.0 {
                                        template_symbol(tpl, *w, *d, xform, &mut segs);
                                    }
                                }
                            }
                        }
                    }
                }
                if !segs.is_empty() {
                    out.push((name, segs));
                }
            }
            "Opening" => {
                let Some(Value::Ref(host_id)) = e.props.get("host") else { continue };
                let Some(host) = get(*host_id).filter(|h| h.kind == "Wall") else { continue };
                let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                    (eff_num(&host, "x1"), eff_num(&host, "y1"), eff_num(&host, "x2"), eff_num(&host, "y2"))
                else {
                    continue;
                };
                let len = (x2 - x1).hypot(y2 - y1);
                if !(len > 1e-9) {
                    continue;
                }
                let (ux, uy) = ((x2 - x1) / len, (y2 - y1) / len);
                let (lx, ly) = (-uy, ux);
                let (Some(offset), Some(width)) = (eff_num(e, "offset"), eff_num(e, "width")) else { continue };
                if !(width > 1e-6) {
                    continue;
                }
                let xform = |s: f64, l: f64| -> P2 { [x1 + ux * s + lx * l, y1 + uy * s + ly * l] };
                let is_window = matches!(e.props.get("kind"), Some(Value::Text(k)) if k == "window");
                let mut segs = Vec::new();
                if is_window {
                    // Double frame sill lines and central glazing line.
                    segs.push([xform(offset, -0.05), xform(offset + width, -0.05)]);
                    segs.push([xform(offset, 0.0), xform(offset + width, 0.0)]);
                    segs.push([xform(offset, 0.05), xform(offset + width, 0.05)]);
                    segs.push([xform(offset, -0.05), xform(offset, 0.05)]);
                    segs.push([xform(offset + width, -0.05), xform(offset + width, 0.05)]);
                } else {
                    // Door leaf line + 90-degree swing arc.
                    segs.push([xform(offset, 0.0), xform(offset, width)]);
                    const N: usize = 12;
                    for i in 0..N {
                        let a0 = (i as f64) * std::f64::consts::FRAC_PI_2 / N as f64;
                        let a1 = ((i + 1) as f64) * std::f64::consts::FRAC_PI_2 / N as f64;
                        segs.push([
                            xform(offset + width * a0.cos(), width * a0.sin()),
                            xform(offset + width * a1.cos(), width * a1.sin()),
                        ]);
                    }
                }
                out.push((name, segs));
            }
            _ => {}
        }
    }
    out
}

fn rasterize_symbol(sym: &bim_catalog::PlanSymbol, xform: impl Fn(f64, f64) -> P2, out: &mut Vec<[P2; 2]>) {
    match *sym {
        bim_catalog::PlanSymbol::Line { x1, y1, x2, y2 } => {
            out.push([xform(x1, y1), xform(x2, y2)]);
        }
        bim_catalog::PlanSymbol::Rect { x, y, width, height } => {
            let (x1, y1) = (x + width, y + height);
            let p0 = xform(x, y);
            let p1 = xform(x1, y);
            let p2 = xform(x1, y1);
            let p3 = xform(x, y1);
            out.push([p0, p1]);
            out.push([p1, p2]);
            out.push([p2, p3]);
            out.push([p3, p0]);
        }
        bim_catalog::PlanSymbol::Circle { cx, cy, r } => {
            const N: usize = 16;
            for i in 0..N {
                let a0 = (i as f64) * std::f64::consts::TAU / N as f64;
                let a1 = ((i + 1) as f64) * std::f64::consts::TAU / N as f64;
                out.push([xform(cx + r * a0.cos(), cy + r * a0.sin()), xform(cx + r * a1.cos(), cy + r * a1.sin())]);
            }
        }
        bim_catalog::PlanSymbol::Arc { cx, cy, r, start, end } => {
            const N: usize = 12;
            for i in 0..N {
                let a0 = start + (end - start) * (i as f64) / N as f64;
                let a1 = start + (end - start) * ((i + 1) as f64) / N as f64;
                out.push([xform(cx + r * a0.cos(), cy + r * a0.sin()), xform(cx + r * a1.cos(), cy + r * a1.sin())]);
            }
        }
    }
}

fn template_symbol(tpl: &str, w: f64, d: f64, xform: impl Fn(f64, f64) -> P2, out: &mut Vec<[P2; 2]>) {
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

/// What one element contributes to a view: in a plan or section its cut (region and hatch), the
/// rings of its section (slivers included, they still hide coincident projected edges) and the
/// part beyond the cut plane; in an elevation the whole solid.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    /// The id (`_name`) of the element.
    pub entity: String,
    /// The CUT region and its HATCH lines, when the section has area.
    pub region: Option<(Vec<Vec<P2>>, Vec<[P2; 2]>)>,
    /// Every ring of the section, projected (the CUT outlines PROJECTION/HIDDEN edges must not
    /// repeat).
    pub rings: Vec<Vec<P2>>,
    /// The part of the solid beyond the cut plane, capped (the whole solid in an elevation).
    pub far: Option<Solid>,
}

/// The contribution of one element's solid to `view`; `None` when it has none (an empty mesh, or
/// a solid entirely on the viewer's side of the cut plane), so that a drawing composed of the
/// `Some` parts equals one composed of every element.
pub fn element_cut(view: &View, entity: &str, mesh: &Mesh, solid: &Solid) -> Option<Cut> {
    if mesh.triangles.is_empty() {
        return None;
    }
    let ortho = view.ortho();
    let [f, r, v] = frame(&ortho);
    let proj = |p: Point3| -> P2 { [p.to_vec().dot(r), p.to_vec().dot(v)] };
    let Some(c) = view.cut_depth() else {
        return Some(Cut { entity: entity.to_string(), region: None, rings: Vec::new(), far: Some(solid.clone()) });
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
    let region = if area > 1e-12 && !rings.is_empty() { Some((rings.clone(), hatch_lines(&rings, HATCH_SPACING))) } else { None };
    all_rings.extend(rings);
    let far = clip::clip_far(mesh, f, c, &polys);
    if region.is_none() && all_rings.is_empty() && far.is_none() {
        return None;
    }
    Some(Cut { entity: entity.to_string(), region, rings: all_rings, far })
}

/// Assembles the drawing of `view` from its elements' contributions (in element order: by name
/// then id) and its dimension items: CUT and HATCH per part, then the visible and hidden edges of
/// the hidden-line removal over the far parts, then the dimensions.
pub fn compose(view: &View, parts: &[Rc<Cut>], dims: Vec<Item>) -> Drawing {
    let ortho = view.ortho();
    let mut drawing = Drawing { view: view.text.clone(), items: Vec::new(), symbols: Vec::new() };
    let mut scene: Vec<(&str, &Solid)> = Vec::new();
    let mut cut_rings: Vec<&Vec<P2>> = Vec::new();
    for part in parts {
        if let Some((rings, hatch)) = &part.region {
            drawing.items.push(Item { layer: Layer::Cut, entity: part.entity.clone(), shape: Shape::Region(rings.clone()) });
            if !hatch.is_empty() {
                drawing.items.push(Item { layer: Layer::Hatch, entity: part.entity.clone(), shape: Shape::Lines(hatch.clone()) });
            }
        }
        cut_rings.extend(part.rings.iter());
        if let Some(s) = &part.far {
            scene.push((&part.entity, s));
        }
    }

    let bodies: Vec<Solid> = scene.iter().map(|(_, s)| (*s).clone()).collect();
    let res = hlr(&bodies, &ortho);
    for (layer, segs) in [(Layer::Projection, &res.visible), (Layer::Hidden, &res.hidden)] {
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
            if !lines.is_empty() {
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
pub fn dimension_items(view: &View, dims: impl Iterator<Item = EntityId>, get: impl Fn(EntityId) -> Option<Rc<Entity>>) -> Vec<Item> {
    let mut out = Vec::new();
    for id in dims {
        let Some(e) = get(id) else { continue };
        if e.kind != "Dimension" || !matches!(e.props.get("view"), Some(Value::Text(t)) if *t == view.text) {
            continue;
        }
        let point = |key: &str| -> Option<Point3> {
            let Some(Value::Ref(id)) = e.props.get(key) else { return None };
            let t = get(*id)?;
            let n = |k: &str, default: Option<f64>| match t.props.get(k) {
                Some(Value::Num(x)) if x.is_finite() => Some(*x),
                None => default,
                _ => None,
            };
            Some(Point3::new(n("x", None)?, n("y", None)?, n("z", Some(0.0))?))
        };
        let (Some(a), Some(b)) = (point("a"), point("b")) else { continue };
        let d = (b - a).norm();
        let text = format!("{}", (d * 1000.0 + 0.5).floor() as i64);
        out.push(Item { layer: Layer::Dimension, entity: entity_name(&e), shape: Shape::Dimension { a: view.project(a), b: view.project(b), text } });
    }
    out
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

/// What one element contributes to one view ([`element_cut`]); reads the view's geometry and
/// that element's solid only, so an edit elsewhere never reaches it, and an edit to the element
/// that leaves its contribution unchanged (still nothing, typically) stops here.
pub struct ElementCut;
impl Query for ElementCut {
    type Key = (String, EntityId);
    type Value = Option<Rc<Cut>>;
    fn execute(db: &Db, (view, id): &(String, EntityId)) -> Self::Value {
        let view = db.get::<ViewGeometry>(view).as_ref().clone()?;
        let built = db.get::<ElementSolid>(id).as_ref().clone()?;
        element_cut(&view, &built.name, &built.mesh, built.solid()).map(Rc::new)
    }
}

/// The drawing of a view string over the session's current solids (`None` when the view is
/// invalid): [`compose`] over the [`ElementCut`] of every element, in element order, plus the
/// Dimensions of the view.
pub struct ViewQuery;
impl Query for ViewQuery {
    type Key = String;
    type Value = Option<Rc<Drawing>>;
    fn execute(db: &Db, text: &String) -> Self::Value {
        let view = db.get::<ViewGeometry>(text).as_ref().clone()?;
        let elem_ids = db.input::<ElementIdsInput>(&()).unwrap_or_default();
        let parts: Vec<Rc<Cut>> =
            elem_ids.iter().filter_map(|(_, id)| db.get::<ElementCut>(&(text.clone(), *id)).as_ref().clone()).collect();
        let cx = Cx { db };
        let dim_ids = db.input::<DimensionsForInput>(text).unwrap_or_default();
        let dims = dimension_items(&view, dim_ids.iter().copied(), |id| cx.get(id));
        let mut drawing = compose(&view, &parts, dims);
        if matches!(view.kind, ViewKind::Plan { .. }) {
            let solid_ids = db.input::<SolidIdsInput>(&()).unwrap_or_default();
            let mut ents: Vec<Rc<Entity>> = solid_ids
                .iter()
                .filter_map(|(_, id)| cx.get(*id))
                .filter(|e| e.kind == "Furniture" || e.kind == "Opening")
                .collect();
            ents.sort_by(|a, b| entity_name(a).cmp(&entity_name(b)).then_with(|| a.id.cmp(&b.id)));
            drawing.symbols = collect_plan_symbols_with(&ents, |id| cx.get(id));
        }
        Some(Rc::new(drawing))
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
    let h = std::f64::consts::FRAC_1_SQRT_2;
    let n = [-h, h];
    let t = [h, h];
    let dot = |a: P2, b: P2| a[0] * b[0] + a[1] * b[1];
    let (mut smin, mut smax) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in rings.iter().flatten() {
        let s = dot(*p, n);
        smin = smin.min(s);
        smax = smax.max(s);
    }
    if !(smax > smin) {
        return Vec::new();
    }
    let lines = |anchor: f64, sp: f64| -> Vec<[P2; 2]> {
        let mut out = Vec::new();
        let mut k = ((smin - anchor) / sp).ceil();
        loop {
            let s = anchor + k * sp;
            if s >= smax {
                break;
            }
            if s > smin {
                out.extend(clip_line(rings, n, t, s));
            }
            k += 1.0;
        }
        out
    };
    let out = if (smax - smin) / spacing < 1e5 { lines(0.0, spacing) } else { Vec::new() };
    if !out.is_empty() {
        return out;
    }
    let sp = (smax - smin) / 4.0;
    lines(smin + sp / 2.0, sp)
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

#[cfg(test)]
mod tests;
