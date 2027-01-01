//! Multi-viewport sheet composition (T7.4, spec/cli.md): ISO 216 landscape or custom sizes,
//! strict geometric clipping to viewport frames, paper-mm lineweights at every scale, ISO 128-20
//! type 02 dashed `HIDDEN` linetype, material-based hatch patterns (`CONC_PRECAST`, `INSUL`,
//! `ANSI31`), and a title block across SVG, PDF 1.7, and AutoCAD 2013 DXF.
//!
//! All sheet coordinates are millimetres from the sheet's lower-left corner, `y` up.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use bim_doc::{Document, Entity, EntityId, Value};
use bim_geom::{section, Plane3, Point3, Polygon3, Vec3};
use bim_model::mesh::{clip_half_plane, cut_prism, Mesh, Slot};
use bim_model::{entity_name, Model, JOIN_TOL};

use crate::dxf::{build_dxf, closed_polyline, entity_head, line, line_plain, mtext, xdata, Fixed, Out};
use crate::paper::{dim_marks, num, TEXT};
use crate::pdf::{build_pdf, pdf_string, text_width, PT};
use crate::{draw, hatch_lines, inside, Drawing, Layer, Shape, View, ViewError, P2};

/// Named ISO 216 landscape sheet sizes or custom `(width, height)` in paper millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SheetSize {
    A0,
    A1,
    A2,
    A3,
    A4,
    Custom(f64, f64),
}

impl SheetSize {
    /// Parses an ISO 216 sheet name (case-insensitive `A0`..`A4`).
    pub fn from_name(name: &str) -> Option<SheetSize> {
        match name.to_ascii_uppercase().as_str() {
            "A0" => Some(SheetSize::A0),
            "A1" => Some(SheetSize::A1),
            "A2" => Some(SheetSize::A2),
            "A3" => Some(SheetSize::A3),
            "A4" => Some(SheetSize::A4),
            _ => None,
        }
    }

    /// Landscape `(width, height)` in millimetres.
    pub fn dimensions_mm(self) -> (f64, f64) {
        match self {
            SheetSize::A0 => (1189.0, 841.0),
            SheetSize::A1 => (841.0, 594.0),
            SheetSize::A2 => (594.0, 420.0),
            SheetSize::A3 => (420.0, 297.0),
            SheetSize::A4 => (297.0, 210.0),
            SheetSize::Custom(w, h) => (w, h),
        }
    }

    /// Paper name stored in DXF layout metadata.
    pub fn dxf_name(self) -> &'static str {
        match self {
            SheetSize::A0 => "A0",
            SheetSize::A1 => "A1",
            SheetSize::A2 => "A2",
            SheetSize::A3 => "A3",
            SheetSize::A4 => "A4",
            SheetSize::Custom(_, _) => "Custom",
        }
    }
}

/// One viewport entry from `sheet.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewportSpec {
    pub view: String,
    /// Denominator `n` of scale `1:n` (positive finite number).
    pub scale: f64,
    /// Lower-left corner x in sheet mm.
    pub x: f64,
    /// Lower-left corner y in sheet mm (y up).
    pub y: f64,
    /// Frame width in sheet mm.
    pub w: f64,
    /// Frame height in sheet mm.
    pub h: f64,
}

/// Full specification parsed from `sheet.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetSpec {
    pub size: SheetSize,
    pub viewports: Vec<ViewportSpec>,
    pub title: Vec<(String, String)>,
}

/// Standard hatch patterns mapped from layer or entity material names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HatchPattern {
    Ansi31,
    Concrete,
    Insulation,
}

impl HatchPattern {
    /// Selects a hatch pattern from a material name (`concrete` -> `CONC_PRECAST`,
    /// `insulation` -> `INSUL`, everything else -> `ANSI31`).
    pub fn from_material(material: &str) -> HatchPattern {
        let lower = material.to_ascii_lowercase();
        if lower.contains("conc") {
            HatchPattern::Concrete
        } else if lower.contains("insul") {
            HatchPattern::Insulation
        } else {
            HatchPattern::Ansi31
        }
    }

    /// Standard AutoCAD / ezdxf pattern name.
    pub fn dxf_name(self) -> &'static str {
        match self {
            HatchPattern::Ansi31 => "ANSI31",
            HatchPattern::Concrete => "CONC_PRECAST",
            HatchPattern::Insulation => "INSUL",
        }
    }

    /// Exact ISO_PATTERN line definitions: `(angle_deg, base_xy, offset_xy, dashes)`.
    fn dxf_lines(self) -> &'static [(f64, [f64; 2], [f64; 2], &'static [f64])] {
        match self {
            HatchPattern::Ansi31 => &[(45.0, [0.0, 0.0], [-2.2450640303, 2.2450640303], &[])],
            HatchPattern::Concrete => &[
                (45.0, [0.0, 0.0], [-2.6940768363, 2.6940768363], &[]),
                (-45.0, [0.0, 0.0], [5.3881536726, 5.3881536726], &[]),
            ],
            HatchPattern::Insulation => &[
                (0.0, [0.0, 0.0], [0.0, 9.525], &[]),
                (0.0, [0.0, 3.175], [0.0, 9.525], &[3.175, -3.175]),
                (0.0, [0.0, 6.35], [0.0, 9.525], &[3.175, -3.175]),
            ],
        }
    }
}

/// A clipped hatch region in sheet mm (y up) with its entity id and material pattern.
#[derive(Debug, Clone, PartialEq)]
pub struct HatchRegion {
    pub entity: String,
    pub pattern: HatchPattern,
    pub rings: Vec<Vec<P2>>,
}

/// Dimension marks clipped to a viewport frame in sheet mm (y up).
#[derive(Debug, Clone, PartialEq)]
pub struct ClippedDimension {
    pub entity: String,
    pub segments: Vec<[P2; 2]>,
    pub text: String,
    /// Text anchor in sheet mm (y up), `None` if clipped outside the frame.
    pub text_at: Option<P2>,
}

/// Viewport geometry transformed to sheet mm (y up) and strictly clipped to its frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ComposedViewport {
    pub index: usize,
    pub view: String,
    pub scale: f64,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub cut_regions: Vec<(String, Vec<Vec<P2>>)>,
    pub hatches: Vec<HatchRegion>,
    pub hatch_lines: Vec<(String, Vec<[P2; 2]>)>,
    pub projection_lines: Vec<(String, Vec<[P2; 2]>)>,
    pub hidden_lines: Vec<(String, Vec<[P2; 2]>)>,
    pub dimensions: Vec<ClippedDimension>,
}

/// A composed multi-viewport sheet ready for SVG, PDF, or DXF serialization.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    pub width: f64,
    pub height: f64,
    pub paper_name: &'static str,
    pub viewports: Vec<ComposedViewport>,
    pub title: Vec<(String, String)>,
}

/// Composes `spec` from `doc` and its compiled `model`.
pub fn compose_sheet(doc: &Document, model: &Model, spec: &SheetSpec) -> Result<Sheet, ViewError> {
    let (width, height) = spec.size.dimensions_mm();
    let by_name: HashMap<String, &Entity> = doc.entities().map(|e| (entity_name(e), e)).collect();
    let walls = parse_walls(doc);
    let joins = find_joins(&walls);
    let tmax = walls.iter().map(|w| w.t).fold(0.0_f64, f64::max);
    let openings = collect_openings(doc);
    let wall_idx: HashMap<&str, usize> = walls.iter().enumerate().map(|(i, w)| (w.name.as_str(), i)).collect();

    let mut viewports = Vec::with_capacity(spec.viewports.len());
    for (index, vp) in spec.viewports.iter().enumerate() {
        let view = View::parse(doc, &vp.view)?;
        let drawing = draw(doc, model, &view);
        let mm_per_m = 1000.0 / vp.scale;
        let (lo, hi) = drawing_bounds(&drawing);
        let content_w = (hi[0] - lo[0]) * mm_per_m;
        let content_h = (hi[1] - lo[1]) * mm_per_m;
        let dx = vp.x + (vp.w - content_w) / 2.0 - lo[0] * mm_per_m;
        let dy = vp.y + (vp.h - content_h) / 2.0 - lo[1] * mm_per_m;
        let to_sheet = |p: P2| -> P2 { [p[0] * mm_per_m + dx, p[1] * mm_per_m + dy] };
        let rect = ClipRect { x0: vp.x, y0: vp.y, x1: vp.x + vp.w, y1: vp.y + vp.h };

        let mut cut_regions: Vec<(String, Vec<Vec<P2>>)> = Vec::new();
        let mut hatches: Vec<HatchRegion> = Vec::new();
        let mut cut_entities: BTreeMap<String, bool> = BTreeMap::new();
        let mut raw_hatch_lines: Vec<(String, Vec<[P2; 2]>)> = Vec::new();
        let mut projection_lines: Vec<(String, Vec<[P2; 2]>)> = Vec::new();
        let mut hidden_lines: Vec<(String, Vec<[P2; 2]>)> = Vec::new();
        let mut dimensions: Vec<ClippedDimension> = Vec::new();

        let use_drawing_hatches = !drawing.hatch_regions.is_empty();
        if use_drawing_hatches {
            for hr in &drawing.hatch_regions {
                let sheet_rings: Vec<Vec<P2>> = hr
                    .rings
                    .iter()
                    .filter(|r| r.len() >= 3)
                    .map(|r| r.iter().map(|&p| to_sheet(p)).collect())
                    .collect();
                let clipped = clip_region(&sheet_rings, rect);
                if !clipped.is_empty() {
                    hatches.push(HatchRegion {
                        entity: hr.entity.clone(),
                        pattern: HatchPattern::from_material(&hr.pattern),
                        rings: clipped,
                    });
                }
            }
        }

        for it in &drawing.items {
            match (it.layer, &it.shape) {
                (Layer::Cut, Shape::Region(rings)) => {
                    let sheet_rings: Vec<Vec<P2>> = rings
                        .iter()
                        .filter(|r| r.len() >= 3)
                        .map(|r| r.iter().map(|&p| to_sheet(p)).collect())
                        .collect();
                    let clipped = clip_region(&sheet_rings, rect);
                    if !clipped.is_empty() {
                        cut_regions.push((it.entity.clone(), clipped.clone()));
                        let first = cut_entities.insert(it.entity.clone(), true).is_none();
                        if !use_drawing_hatches && first {
                            let layer_hatches = entity_hatches(
                                &it.entity,
                                &clipped,
                                &view,
                                model,
                                &by_name,
                                &walls,
                                &joins,
                                tmax,
                                &openings,
                                &wall_idx,
                                to_sheet,
                                rect,
                            );
                            hatches.extend(layer_hatches);
                        }
                    }
                }
                (Layer::Hatch, Shape::Lines(segs)) => {
                    let clipped = clip_segments(segs, to_sheet, rect);
                    if !clipped.is_empty() {
                        raw_hatch_lines.push((it.entity.clone(), clipped));
                    }
                }
                (Layer::Projection, Shape::Lines(segs)) => {
                    let clipped = clip_segments(segs, to_sheet, rect);
                    if !clipped.is_empty() {
                        projection_lines.push((it.entity.clone(), clipped));
                    }
                }
                (Layer::Hidden, Shape::Lines(segs)) => {
                    let clipped = clip_segments(segs, to_sheet, rect);
                    if !clipped.is_empty() {
                        hidden_lines.push((it.entity.clone(), clipped));
                    }
                }
                (Layer::Dimension, Shape::Dimension { a, b, text }) => {
                    let sa = to_sheet(*a);
                    let sb = to_sheet(*b);
                    let down = |p: P2| [p[0], height - p[1]];
                    let flip = |p: P2| [p[0], height - p[1]];
                    let marks = dim_marks(down(sa), down(sb));
                    let mut segs = Vec::new();
                    for [p, q] in &marks.segments {
                        if let Some(s) = clip_segment(flip(*p), flip(*q), rect) {
                            segs.push(s);
                        }
                    }
                    let anchor = flip(marks.text_at);
                    let text_at = rect.contains(anchor).then_some(anchor);
                    if !segs.is_empty() || text_at.is_some() {
                        dimensions.push(ClippedDimension {
                            entity: it.entity.clone(),
                            segments: segs,
                            text: text.clone(),
                            text_at,
                        });
                    }
                }
                (Layer::Dimension, Shape::OffsetDimension { a, b, offset, text }) => {
                    let (a_off, b_off) = crate::paper::offset_dim_points(*a, *b, *offset);
                    let down = |p: P2| [p[0], height - p[1]];
                    let flip = |p: P2| [p[0], height - p[1]];
                    let marks = crate::paper::offset_dim_marks(
                        down(to_sheet(*a)),
                        down(to_sheet(*b)),
                        down(to_sheet(a_off)),
                        down(to_sheet(b_off)),
                    );
                    let mut segs = Vec::new();
                    for [p, q] in &marks.segments {
                        if let Some(s) = clip_segment(flip(*p), flip(*q), rect) {
                            segs.push(s);
                        }
                    }
                    let anchor = flip(marks.text_at);
                    let text_at = rect.contains(anchor).then_some(anchor);
                    if !segs.is_empty() || text_at.is_some() {
                        dimensions.push(ClippedDimension {
                            entity: it.entity.clone(),
                            segments: segs,
                            text: text.clone(),
                            text_at,
                        });
                    }
                }
                _ => {}
            }
        }

        let hatch_lines: Vec<(String, Vec<[P2; 2]>)> = raw_hatch_lines
            .into_iter()
            .filter(|(entity, _)| !cut_entities.contains_key(entity))
            .collect();

        viewports.push(ComposedViewport {
            index,
            view: vp.view.clone(),
            scale: vp.scale,
            x: vp.x,
            y: vp.y,
            w: vp.w,
            h: vp.h,
            cut_regions,
            hatches,
            hatch_lines,
            projection_lines,
            hidden_lines,
            dimensions,
        });
    }

    Ok(Sheet { width, height, paper_name: spec.size.dxf_name(), viewports, title: spec.title.clone() })
}

fn drawing_bounds(drawing: &Drawing) -> (P2, P2) {
    let f = crate::paper::Frame::of(drawing);
    (f.lo(), f.hi())
}

// ------------------------------------------------------------------ clipping

#[derive(Debug, Clone, Copy)]
struct ClipRect {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl ClipRect {
    fn contains(self, p: P2) -> bool {
        p[0] >= self.x0 - 1e-9 && p[0] <= self.x1 + 1e-9 && p[1] >= self.y0 - 1e-9 && p[1] <= self.y1 + 1e-9
    }
}

fn clip_segments(segs: &[[P2; 2]], to_sheet: impl Fn(P2) -> P2, rect: ClipRect) -> Vec<[P2; 2]> {
    segs.iter().filter_map(|s| clip_segment(to_sheet(s[0]), to_sheet(s[1]), rect)).collect()
}

/// Liang-Barsky segment clipping against an axis-aligned rectangle.
fn clip_segment(a: P2, b: P2, r: ClipRect) -> Option<[P2; 2]> {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for (p, q) in [(-dx, a[0] - r.x0), (dx, r.x1 - a[0]), (-dy, a[1] - r.y0), (dy, r.y1 - a[1])] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                if t > t1 {
                    return None;
                }
                if t > t0 {
                    t0 = t;
                }
            } else {
                if t < t0 {
                    return None;
                }
                if t < t1 {
                    t1 = t;
                }
            }
        }
    }
    let p0 = [(a[0] + t0 * dx).clamp(r.x0, r.x1), (a[1] + t0 * dy).clamp(r.y0, r.y1)];
    let p1 = [(a[0] + t1 * dx).clamp(r.x0, r.x1), (a[1] + t1 * dy).clamp(r.y0, r.y1)];
    ((p1[0] - p0[0]).hypot(p1[1] - p0[1]) > 1e-9).then_some([p0, p1])
}

/// Sutherland-Hodgman polygon clipping against an axis-aligned rectangle.
fn clip_ring(ring: &[P2], r: ClipRect) -> Vec<P2> {
    let mut poly = ring.to_vec();
    for edge in 0..4 {
        if poly.is_empty() {
            return Vec::new();
        }
        let inside_edge = |p: P2| match edge {
            0 => p[0] >= r.x0,
            1 => p[0] <= r.x1,
            2 => p[1] >= r.y0,
            _ => p[1] <= r.y1,
        };
        let intersect = |a: P2, b: P2| -> P2 {
            let t = match edge {
                0 => (r.x0 - a[0]) / (b[0] - a[0]),
                1 => (r.x1 - a[0]) / (b[0] - a[0]),
                2 => (r.y0 - a[1]) / (b[1] - a[1]),
                _ => (r.y1 - a[1]) / (b[1] - a[1]),
            };
            [
                (a[0] + t * (b[0] - a[0])).clamp(r.x0, r.x1),
                (a[1] + t * (b[1] - a[1])).clamp(r.y0, r.y1),
            ]
        };
        let mut out = Vec::with_capacity(poly.len());
        let mut prev = *poly.last().unwrap();
        let mut prev_in = inside_edge(prev);
        for &curr in &poly {
            let curr_in = inside_edge(curr);
            if curr_in {
                if !prev_in {
                    out.push(intersect(prev, curr));
                }
                out.push([curr[0].clamp(r.x0, r.x1), curr[1].clamp(r.y0, r.y1)]);
            } else if prev_in {
                out.push(intersect(prev, curr));
            }
            prev = curr;
            prev_in = curr_in;
        }
        poly = out;
    }
    dedup_ring(poly)
}

fn dedup_ring(pts: Vec<P2>) -> Vec<P2> {
    let mut out: Vec<P2> = Vec::with_capacity(pts.len());
    for p in pts {
        if out.last().is_none_or(|q| (p[0] - q[0]).hypot(p[1] - q[1]) > 1e-9) {
            out.push(p);
        }
    }
    while out.len() > 1 && (out[0][0] - out.last().unwrap()[0]).hypot(out[0][1] - out.last().unwrap()[1]) <= 1e-9 {
        out.pop();
    }
    if out.len() >= 3 && ring_area(&out).abs() > 1e-6 {
        out
    } else {
        Vec::new()
    }
}

fn clip_region(rings: &[Vec<P2>], r: ClipRect) -> Vec<Vec<P2>> {
    rings.iter().map(|ring| clip_ring(ring, r)).filter(|c| !c.is_empty()).collect()
}

fn ring_area(r: &[P2]) -> f64 {
    let mut s = 0.0;
    for i in 0..r.len() {
        let (a, b) = (r[i], r[(i + 1) % r.len()]);
        s += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * s
}

// ------------------------------------------------------------------ wall layer hatches

struct WallSpec {
    id: EntityId,
    name: String,
    a: [f64; 2],
    b: [f64; 2],
    len: f64,
    u: [f64; 2],
    left: [f64; 2],
    layers: Vec<(f64, String)>,
    t: f64,
    z0: f64,
    h: f64,
}

impl WallSpec {
    fn end(&self, k: usize) -> [f64; 2] {
        if k == 0 { self.a } else { self.b }
    }
    fn inward(&self, k: usize) -> [f64; 2] {
        if k == 0 { self.u } else { [-self.u[0], -self.u[1]] }
    }
    fn on_interior(&self, pt: [f64; 2]) -> bool {
        let v = sub(pt, self.a);
        let s = dot(v, self.u);
        dot(v, self.left).abs() <= JOIN_TOL && s > JOIN_TOL && s < self.len - JOIN_TOL
    }
    fn place(&self, s: f64, l: f64) -> [f64; 2] {
        add(self.a, add(scale(self.u, s), scale(self.left, l)))
    }
}

#[derive(Default)]
struct EndJoins {
    t: Option<usize>,
    l: Vec<(usize, usize)>,
}

struct OpeningSpec {
    offset: f64,
    width: f64,
    sill: f64,
    height: f64,
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}
fn add(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] + b[0], a[1] + b[1]]
}
fn scale(a: [f64; 2], k: f64) -> [f64; 2] {
    [a[0] * k, a[1] * k]
}
fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn perp(a: [f64; 2]) -> [f64; 2] {
    [-a[1], a[0]]
}

fn line_intersect(p: [f64; 2], d: [f64; 2], q: [f64; 2], e: [f64; 2]) -> Option<[f64; 2]> {
    let det = -d[0] * e[1] + e[0] * d[1];
    if det.abs() < 1e-12 {
        return None;
    }
    let w = sub(q, p);
    let s = (-w[0] * e[1] + e[0] * w[1]) / det;
    Some(add(p, scale(d, s)))
}

fn prop(doc: &Document, e: &Entity, key: &str) -> Option<Value> {
    e.props.get(key).cloned().or_else(|| match e.props.get("product") {
        Some(Value::Ref(p)) if *p != e.id => doc.get(*p).and_then(|p| p.props.get(key).cloned()),
        _ => None,
    })
}

fn num_prop(doc: &Document, e: &Entity, key: &str) -> Option<f64> {
    match prop(doc, e, key) {
        Some(Value::Num(x)) if x.is_finite() => Some(x),
        _ => None,
    }
}

fn num_or(doc: &Document, e: &Entity, key: &str, default: f64) -> Option<f64> {
    match prop(doc, e, key) {
        None => Some(default),
        Some(Value::Num(x)) if x.is_finite() => Some(x),
        _ => None,
    }
}

fn parse_walls(doc: &Document) -> Vec<WallSpec> {
    let mut walls = Vec::new();
    for e in doc.entities() {
        if e.kind != "Wall" {
            continue;
        }
        let (Some(x1), Some(y1), Some(x2), Some(y2), Some(h)) = (
            num_prop(doc, e, "x1"),
            num_prop(doc, e, "y1"),
            num_prop(doc, e, "x2"),
            num_prop(doc, e, "y2"),
            num_prop(doc, e, "height"),
        ) else {
            continue;
        };
        let Some(Value::Ref(lid)) = e.props.get("level") else { continue };
        let Some(level) = doc.get(*lid).filter(|l| l.kind == "Level") else { continue };
        let Some(elev) = num_prop(doc, level, "elevation") else { continue };
        let Some(base_off) = num_or(doc, e, "base_offset", 0.0) else { continue };
        let z0 = elev + base_off;
        let Some(Value::Ref(wt_id)) = e.props.get("type") else { continue };
        let Some(wt) = doc.get(*wt_id).filter(|t| t.kind == "WallType") else { continue };
        let Some(Value::List(thicks)) = wt.props.get("layer_thickness") else { continue };
        let thick: Option<Vec<f64>> = thicks
            .iter()
            .map(|v| match v {
                Value::Num(x) if x.is_finite() && *x >= 0.0 => Some(*x),
                _ => None,
            })
            .collect();
        let Some(thick) = thick else { continue };
        // `layer_material` is `List[Ref Material]`: the hatch key is the material's
        // `hatch_pattern` when set, otherwise its `name`.
        let mats: Vec<String> = match wt.props.get("layer_material") {
            Some(Value::List(m)) => m.iter().map(|v| layer_hatch_key(doc, v)).collect(),
            _ => Vec::new(),
        };
        let t: f64 = thick.iter().sum();
        let (a, b) = ([x1, y1], [x2, y2]);
        let len = dot(sub(b, a), sub(b, a)).sqrt();
        if !(len > 1e-9) || !(t > 0.0) || !(h > 0.0) || !z0.is_finite() || !t.is_finite() {
            continue;
        }
        let u = scale(sub(b, a), 1.0 / len);
        let layers = thick
            .iter()
            .enumerate()
            .map(|(i, &lt)| (lt, mats.get(i).cloned().unwrap_or_default()))
            .collect();
        walls.push(WallSpec { id: e.id, name: entity_name(e), a, b, len, u, left: perp(u), layers, t, z0, h });
    }
    walls.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    walls
}

/// Hatch key of one `WallType.layer_material` entry (a `Ref Material`): the material's
/// `hatch_pattern`, else its `name`, else empty (-> `ANSI31`).
fn layer_hatch_key(doc: &Document, v: &Value) -> String {
    let Value::Ref(id) = v else { return String::new() };
    let Some(m) = doc.get(*id).filter(|m| m.kind == "Material") else { return String::new() };
    for key in ["hatch_pattern", "name"] {
        if let Some(Value::Text(s)) = m.props.get(key) {
            if !s.is_empty() {
                return s.clone();
            }
        }
    }
    String::new()
}

fn collect_openings(doc: &Document) -> HashMap<EntityId, Vec<OpeningSpec>> {
    let mut map: HashMap<EntityId, Vec<OpeningSpec>> = HashMap::new();
    for e in doc.entities() {
        if e.kind != "Opening" {
            continue;
        }
        let Some(Value::Ref(host)) = e.props.get("host") else { continue };
        let (Some(offset), Some(width), Some(sill), Some(height)) = (
            num_prop(doc, e, "offset"),
            num_prop(doc, e, "width"),
            num_prop(doc, e, "sill"),
            num_prop(doc, e, "height"),
        ) else {
            continue;
        };
        if width > 0.0 && height > 0.0 {
            map.entry(*host).or_default().push(OpeningSpec { offset, width, sill, height });
        }
    }
    map
}

fn find_joins(walls: &[WallSpec]) -> Vec<[EndJoins; 2]> {
    walls
        .iter()
        .enumerate()
        .map(|(wi, w)| {
            [0, 1].map(|k| {
                let p = w.end(k);
                let mut j = EndJoins::default();
                for (oi, o) in walls.iter().enumerate() {
                    if oi == wi {
                        continue;
                    }
                    for ko in 0..2 {
                        let d = sub(o.end(ko), p);
                        if dot(d, d).sqrt() <= JOIN_TOL {
                            j.l.push((oi, ko));
                        }
                    }
                    if j.t.is_none() && o.on_interior(p) {
                        j.t = Some(oi);
                    }
                }
                j
            })
        })
        .collect()
}

fn side_of(o: &WallSpec, d: [f64; 2]) -> f64 {
    if dot(o.left, d) > 0.0 { 1.0 } else { -1.0 }
}

fn mitre_cut(w: &WallSpec, k: usize, o: &WallSpec, ko: usize) -> ([f64; 2], [f64; 2]) {
    let p = w.end(k);
    let d1 = w.inward(k);
    let square = (d1, p);
    let d2 = o.inward(ko);
    let (n1, n2) = (perp(d1), perp(d2));
    let s1 = if dot(n1, d2) > 0.0 { 1.0 } else { -1.0 };
    let s2 = if dot(n2, d1) > 0.0 { 1.0 } else { -1.0 };
    let inner = line_intersect(add(p, scale(n1, s1 * w.t / 2.0)), d1, add(p, scale(n2, s2 * o.t / 2.0)), d2);
    let outer = line_intersect(add(p, scale(n1, -s1 * w.t / 2.0)), d1, add(p, scale(n2, -s2 * o.t / 2.0)), d2);
    let (Some(inner), Some(outer)) = (inner, outer) else { return square };
    let m = sub(outer, inner);
    let mut nm = perp(m);
    if !(dot(nm, nm) > 1e-24) {
        return square;
    }
    if dot(nm, d1) < 0.0 {
        nm = scale(nm, -1.0);
    }
    (nm, inner)
}

fn end_cuts(w: &WallSpec, k: usize, j: &EndJoins, walls: &[WallSpec]) -> Vec<([f64; 2], [f64; 2])> {
    let d1 = w.inward(k);
    let Some(ti) = j.t else {
        return j.l.last().map(|&(oi, ko)| mitre_cut(w, k, &walls[oi], ko)).into_iter().collect();
    };
    let tw = &walls[ti];
    let side = side_of(tw, d1);
    let n = scale(tw.left, side);
    let mut cuts = vec![(n, add(w.end(k), scale(n, tw.t / 2.0)))];
    for &(oi, ko) in &j.l {
        if side_of(tw, walls[oi].inward(ko)) == side {
            cuts.push(mitre_cut(w, k, &walls[oi], ko));
        }
    }
    cuts
}

fn wall_plan(w: &WallSpec, lo: f64, hi: f64, ext: [f64; 2], cuts: &[([f64; 2], [f64; 2])]) -> Vec<[f64; 2]> {
    let (s0, s1) = (-ext[0], w.len + ext[1]);
    let mut poly = vec![[s0, lo], [s1, lo], [s1, hi], [s0, hi]];
    for &(n, origin) in cuts {
        let c = dot(n, sub(w.a, origin));
        poly = clip_half_plane(&poly, c, dot(n, w.u), dot(n, w.left));
        if poly.len() < 3 {
            return Vec::new();
        }
    }
    poly
}

fn place_wall_mesh(w: &WallSpec, mut mesh: Mesh) -> Mesh {
    for p in &mut mesh.positions {
        let g = w.place(p.x, p.y);
        *p = Point3::new(g[0], g[1], p.z);
    }
    mesh
}

fn cut_depth_for(mesh: &Mesh, f: Vec3, c: f64) -> (f64, f64) {
    let Some((lo, hi)) = mesh.bounds() else { return (c, 0.0) };
    let extent = (hi - lo).norm();
    let tol = 1e-9 * (extent + c.abs()).max(1e-3);
    let window = 100.0 * tol;
    let on = mesh.positions.iter().any(|p| (p.to_vec().dot(f) - c).abs() <= window);
    if on {
        let shift = (1e-6_f64).max(10.0 * window);
        (c - shift, shift)
    } else {
        (c, 0.0)
    }
}

#[allow(clippy::too_many_arguments)]
fn entity_hatches(
    entity: &str,
    clipped_cut: &[Vec<P2>],
    view: &View,
    model: &Model,
    by_name: &HashMap<String, &Entity>,
    walls: &[WallSpec],
    joins: &[[EndJoins; 2]],
    tmax: f64,
    openings: &HashMap<EntityId, Vec<OpeningSpec>>,
    wall_idx: &HashMap<&str, usize>,
    to_sheet: impl Fn(P2) -> P2,
    rect: ClipRect,
) -> Vec<HatchRegion> {
    if let Some(&wi) = wall_idx.get(entity) {
        let w = &walls[wi];
        let active_layers: Vec<(f64, HatchPattern)> = w
            .layers
            .iter()
            .filter(|(lt, _)| *lt > 0.0)
            .map(|(lt, mat)| (*lt, HatchPattern::from_material(mat)))
            .collect();
        if let Some(&(_, first_pat)) = active_layers.first() {
            if active_layers.iter().all(|&(_, p)| p == first_pat) {
                return vec![HatchRegion { entity: entity.to_string(), pattern: first_pat, rings: clipped_cut.to_vec() }];
            }
            if let Some(c0) = view.cut_depth() {
                let ortho = view.ortho();
                let [f, r, v] = ortho.frame().unwrap_or([Vec3::Y, Vec3::X, Vec3::Z]);
                let (c, shift) = model
                    .element(w.id)
                    .map(|el| cut_depth_for(&el.mesh, f, c0))
                    .unwrap_or((c0, 0.0));
                let plane = Plane3 { normal: -f, offset: -c };
                let proj = |p: Point3| -> P2 { [p.to_vec().dot(r), p.to_vec().dot(v)] };
                let mut cuts = Vec::new();
                let mut ext = [0.0, 0.0];
                for k in 0..2 {
                    if joins[wi][k].t.is_some() || !joins[wi][k].l.is_empty() {
                        cuts.extend(end_cuts(w, k, &joins[wi][k], walls));
                        ext[k] = 4.0 * tmax + 1.0;
                    }
                }
                let slots: Vec<Slot> = openings
                    .get(&w.id)
                    .map(|list| {
                        list.iter()
                            .map(|o| Slot { s0: o.offset, s1: o.offset + o.width, z0: w.z0 + o.sill, z1: w.z0 + o.sill + o.height })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut out = Vec::new();
                let mut top = w.t / 2.0;
                for &(lt, ref mat) in &w.layers {
                    if lt <= 0.0 {
                        continue;
                    }
                    let lp = wall_plan(w, top - lt, top, ext, &cuts);
                    top -= lt;
                    if lp.len() < 3 {
                        continue;
                    }
                    let (_, local) = cut_prism(&lp, w.z0, w.h, &slots, true);
                    let mesh = place_wall_mesh(w, local);
                    if mesh.triangles.is_empty() {
                        continue;
                    }
                    let polys = section(&mesh.to_solid(), &plane);
                    let pat = HatchPattern::from_material(mat);
                    for poly in &polys {
                        let rs = polygon_rings(poly, &proj, -f, shift);
                        let sheet_rs: Vec<Vec<P2>> = rs.iter().map(|ring| ring.iter().map(|&p| to_sheet(p)).collect()).collect();
                        let clipped = clip_region(&sheet_rs, rect);
                        if !clipped.is_empty() {
                            out.push(HatchRegion { entity: entity.to_string(), pattern: pat, rings: clipped });
                        }
                    }
                }
                if !out.is_empty() {
                    return out;
                }
            }
        }
    }
    let pat = by_name
        .get(entity)
        .and_then(|e| match e.props.get("material") {
            Some(Value::Text(m)) => Some(HatchPattern::from_material(m)),
            _ => None,
        })
        .unwrap_or(HatchPattern::Ansi31);
    vec![HatchRegion { entity: entity.to_string(), pattern: pat, rings: clipped_cut.to_vec() }]
}

fn polygon_rings(p: &Polygon3, proj: &impl Fn(Point3) -> P2, normal: Vec3, shift: f64) -> Vec<Vec<P2>> {
    let rs: Vec<Vec<P2>> = std::iter::once(&p.outer)
        .chain(p.holes.iter())
        .filter(|r| r.len() >= 3)
        .map(|r| r.iter().map(|&q| proj(q)).collect())
        .collect();
    if rs.is_empty() {
        return rs;
    }
    let a = p.area(normal).abs();
    let perim: f64 = rs
        .iter()
        .map(|r| (0..r.len()).map(|i| (r[(i + 1) % r.len()][0] - r[i][0]).hypot(r[(i + 1) % r.len()][1] - r[i][1])).sum::<f64>())
        .sum();
    if shift > 0.0 && a < 10.0 * shift * perim {
        Vec::new()
    } else {
        rs
    }
}

/// Generates clipped pattern strokes in paper mm for SVG and PDF rendering.
fn pattern_strokes(pattern: HatchPattern, rings: &[Vec<P2>]) -> Vec<[P2; 2]> {
    match pattern {
        HatchPattern::Ansi31 => hatch_lines(rings, 1.5),
        HatchPattern::Concrete => {
            let mut segs = hatch_lines(rings, 1.5);
            let rot: Vec<Vec<P2>> = rings.iter().map(|r| r.iter().map(|&p| [p[1], -p[0]]).collect()).collect();
            segs.extend(hatch_lines(&rot, 1.5).into_iter().map(|[a, b]| [[-a[1], a[0]], [-b[1], b[0]]]));
            segs
        }
        HatchPattern::Insulation => dashed_horizontal_lines(rings, 0.5, 1.5, 1.0),
    }
}

fn dashed_horizontal_lines(rings: &[Vec<P2>], spacing: f64, dash: f64, gap: f64) -> Vec<[P2; 2]> {
    let (mut ymin, mut ymax) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in rings.iter().flatten() {
        ymin = ymin.min(p[1]);
        ymax = ymax.max(p[1]);
    }
    if !(ymax > ymin) {
        return Vec::new();
    }
    let build = |anchor: f64, sp: f64| -> Vec<[P2; 2]> {
        let mut out = Vec::new();
        let mut k = ((ymin - anchor) / sp).ceil();
        let period = dash + gap;
        let mut row = 0_i64;
        loop {
            let y = anchor + k * sp;
            if y >= ymax {
                break;
            }
            if y > ymin {
                let mut xs = Vec::new();
                for r in rings {
                    let n = r.len();
                    for i in 0..n {
                        let (a, b) = (r[i], r[(i + 1) % n]);
                        if (a[1] > y) != (b[1] > y) {
                            let x = a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                            xs.push(x);
                        }
                    }
                }
                xs.sort_by(f64::total_cmp);
                for pair in xs.chunks(2) {
                    if let [x0, x1] = *pair {
                        if x1 - x0 <= 1e-9 || !inside(rings, [0.5 * (x0 + x1), y]) {
                            continue;
                        }
                        let offset = if row % 2 == 0 { 0.0 } else { 0.5 * period };
                        let mut x = ((x0 - offset) / period).floor() * period + offset;
                        while x < x1 {
                            let s0 = x.max(x0);
                            let s1 = (x + dash).min(x1);
                            if s1 - s0 > 1e-6 {
                                out.push([[s0, y], [s1, y]]);
                            }
                            x += period;
                        }
                    }
                }
                row += 1;
            }
            k += 1.0;
        }
        out
    };
    let out = if (ymax - ymin) / spacing < 1e5 { build(0.0, spacing) } else { Vec::new() };
    if !out.is_empty() {
        return out;
    }
    let sp = (ymax - ymin) / 4.0;
    build(ymin + sp / 2.0, sp)
}

// ------------------------------------------------------------------ title block layout

struct TitleLayout {
    border: Option<[f64; 4]>,
    lines: Vec<[P2; 2]>,
    labels: Vec<(P2, f64, String)>,
    values: Vec<(P2, f64, String)>,
}

fn title_layout(sheet: &Sheet) -> TitleLayout {
    let m = if sheet.width > 30.0 && sheet.height > 30.0 { 10.0 } else { 0.0 };
    let border = (m > 0.0).then_some([m, m, sheet.width - 2.0 * m, sheet.height - 2.0 * m]);
    let mut lines = Vec::new();
    let mut labels = Vec::new();
    let mut values = Vec::new();
    if !sheet.title.is_empty() {
        let inner_w = sheet.width - 2.0 * m;
        let inner_h = sheet.height - 2.0 * m;
        let n = sheet.title.len();
        let tb_w = 160.0_f64.min(inner_w);
        let row_h = 8.0_f64.min(inner_h / n as f64);
        let tb_h = row_h * n as f64;
        let x0 = sheet.width - m - tb_w;
        let y0 = m;
        let x1 = x0 + tb_w;
        let y1 = y0 + tb_h;
        lines.push([[x0, y0], [x1, y0]]);
        lines.push([[x1, y0], [x1, y1]]);
        lines.push([[x1, y1], [x0, y1]]);
        lines.push([[x0, y1], [x0, y0]]);
        let key_fs = 1.6_f64.min(row_h * 0.25);
        let val_fs = TEXT.min(row_h * 0.42);
        let pad = 2.0_f64.min(tb_w * 0.05);
        for (i, (k, v)) in sheet.title.iter().enumerate() {
            let ry0 = y0 + tb_h - (i + 1) as f64 * row_h;
            let ry1 = ry0 + row_h;
            if i > 0 {
                lines.push([[x0, ry1], [x1, ry1]]);
            }
            labels.push(([x0 + pad, ry1 - key_fs * 1.15], key_fs, k.to_ascii_uppercase()));
            values.push(([x0 + pad, ry0 + (row_h - val_fs) * 0.35], val_fs, v.clone()));
        }
    }
    TitleLayout { border, lines, labels, values }
}

// ------------------------------------------------------------------ SVG output

/// Renders `sheet` as an SVG document with absolute `mm` dimensions, unique per-viewport layer
/// group ids, clip paths, paper-mm lineweights, ISO 128-20 dashed `HIDDEN`, material hatch lines,
/// and the title block.
pub fn to_svg(sheet: &Sheet) -> String {
    let h = sheet.height;
    let mut s = String::new();
    let _ = writeln!(s, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        s,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}mm\" height=\"{h}mm\" viewBox=\"0 0 {w} {h}\">",
        w = num(sheet.width),
        h = num(h),
    );
    if !sheet.viewports.is_empty() {
        s.push_str("<defs>\n");
        for vp in &sheet.viewports {
            let _ = writeln!(
                s,
                "<clipPath id=\"clip-vp-{i}\"><rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\"/></clipPath>",
                i = vp.index,
                x = num(vp.x),
                y = num(h - (vp.y + vp.h)),
                w = num(vp.w),
                h = num(vp.h),
            );
        }
        s.push_str("</defs>\n");
    }

    for vp in &sheet.viewports {
        let _ = writeln!(
            s,
            "<g id=\"vp{i}\" clip-path=\"url(#clip-vp-{i})\" data-view=\"{v}\" data-scale=\"{sc}\">",
            i = vp.index,
            v = escape_xml(&vp.view),
            sc = num(vp.scale),
        );
        for layer in Layer::ALL {
            let sw = num(layer.width());
            let dash = if layer.dashed() { " stroke-dasharray=\"2.16 0.54\"" } else { "" };
            let group_head = format!(
                "<g id=\"vp{i}-{ln}\" data-layer=\"{ln}\" class=\"layer-{ln}\" fill=\"none\" stroke=\"#000\" stroke-linecap=\"round\" stroke-linejoin=\"round\">\n",
                i = vp.index,
                ln = layer.name(),
            );
            let mut body = String::new();
            match layer {
                Layer::Hatch => {
                    for hr in &vp.hatches {
                        let segs = pattern_strokes(hr.pattern, &hr.rings);
                        if !segs.is_empty() {
                            let d = svg_segs(&segs, h);
                            let _ = writeln!(
                                body,
                                "<path data-entity=\"{}\" data-pattern=\"{}\" stroke-width=\"{sw}\" d=\"{d}\"/>",
                                escape_xml(&hr.entity),
                                hr.pattern.dxf_name(),
                            );
                        }
                    }
                    for (ent, segs) in &vp.hatch_lines {
                        let d = svg_segs(segs, h);
                        let _ = writeln!(body, "<path data-entity=\"{}\" stroke-width=\"{sw}\" d=\"{d}\"/>", escape_xml(ent));
                    }
                }
                Layer::Cut => {
                    for (ent, rings) in &vp.cut_regions {
                        let mut d = String::new();
                        for ring in rings {
                            for (k, p) in ring.iter().enumerate() {
                                let _ = write!(d, "{}{} {} ", if k == 0 { "M" } else { "L" }, num(p[0]), num(h - p[1]));
                            }
                            d.push_str("Z ");
                        }
                        let _ = writeln!(
                            body,
                            "<path data-entity=\"{}\" stroke-width=\"{sw}\" fill-rule=\"evenodd\" d=\"{}\"/>",
                            escape_xml(ent),
                            d.trim_end(),
                        );
                    }
                }
                Layer::Projection => {
                    for (ent, segs) in &vp.projection_lines {
                        let d = svg_segs(segs, h);
                        let _ = writeln!(body, "<path data-entity=\"{}\" stroke-width=\"{sw}\" d=\"{d}\"/>", escape_xml(ent));
                    }
                }
                Layer::Hidden => {
                    for (ent, segs) in &vp.hidden_lines {
                        let d = svg_segs(segs, h);
                        let _ = writeln!(body, "<path data-entity=\"{}\" stroke-width=\"{sw}\"{dash} d=\"{d}\"/>", escape_xml(ent));
                    }
                }
                Layer::Dimension => {
                    for dim in &vp.dimensions {
                        let ent = escape_xml(&dim.entity);
                        if !dim.segments.is_empty() {
                            let d = svg_segs(&dim.segments, h);
                            let _ = writeln!(body, "<path data-entity=\"{ent}\" stroke-width=\"{sw}\" d=\"{d}\"/>");
                        }
                        if let Some(m) = dim.text_at {
                            let _ = writeln!(
                                body,
                                "<text data-entity=\"{ent}\" x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" text-anchor=\"middle\" fill=\"#000\" stroke=\"none\">{}</text>",
                                num(m[0]),
                                num(h - m[1]),
                                num(TEXT),
                                escape_xml(&dim.text),
                            );
                        }
                    }
                }
                Layer::Annotation | Layer::Grid | Layer::Symbol => {}
            }
            if !body.is_empty() {
                s.push_str(&group_head);
                s.push_str(&body);
                s.push_str("</g>\n");
            }
        }
        s.push_str("</g>\n");
    }

    // Sheet border, viewport frames, and title block on ANNOTATION.
    let ann_sw = num(Layer::Annotation.width());
    let tl = title_layout(sheet);
    s.push_str("<g id=\"sheet-ANNOTATION\" data-layer=\"ANNOTATION\" class=\"layer-ANNOTATION\" fill=\"none\" stroke=\"#000\" stroke-linecap=\"round\" stroke-linejoin=\"round\">\n");
    if let Some([bx, by, bw, bh]) = tl.border {
        let _ = writeln!(
            s,
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" stroke-width=\"{ann_sw}\"/>",
            num(bx),
            num(h - (by + bh)),
            num(bw),
            num(bh),
        );
    }
    for vp in &sheet.viewports {
        let _ = writeln!(
            s,
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" stroke-width=\"{ann_sw}\"/>",
            num(vp.x),
            num(h - (vp.y + vp.h)),
            num(vp.w),
            num(vp.h),
        );
    }
    if !tl.lines.is_empty() {
        let _ = writeln!(s, "<path stroke-width=\"{ann_sw}\" d=\"{}\"/>", svg_segs(&tl.lines, h));
    }
    for (p, fs, txt) in &tl.labels {
        let _ = writeln!(
            s,
            "<text x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" fill=\"#000\" stroke=\"none\">{}</text>",
            num(p[0]),
            num(h - p[1]),
            num(*fs),
            escape_xml(txt),
        );
    }
    for (p, fs, txt) in &tl.values {
        let _ = writeln!(
            s,
            "<text x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" fill=\"#000\" stroke=\"none\">{}</text>",
            num(p[0]),
            num(h - p[1]),
            num(*fs),
            escape_xml(txt),
        );
    }
    s.push_str("</g>\n</svg>\n");
    s
}

fn svg_segs(segs: &[[P2; 2]], h: f64) -> String {
    let mut d = String::new();
    for [a, b] in segs {
        let _ = write!(d, "M{} {} L{} {} ", num(a[0]), num(h - a[1]), num(b[0]), num(h - b[1]));
    }
    d.trim_end().to_string()
}

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

// ------------------------------------------------------------------ PDF output

/// Renders `sheet` as a single-page PDF 1.7 document whose MediaBox equals the sheet size in
/// points (`1 mm = 72/25.4 pt`), with layer OCGs, clipped viewports, paper-mm line widths, and
/// extractable title block text.
pub fn to_pdf(sheet: &Sheet) -> Vec<u8> {
    let mut c = String::new();
    for vp in &sheet.viewports {
        let _ = writeln!(
            c,
            "q\n{} {} {} {} re W n",
            num(vp.x * PT),
            num(vp.y * PT),
            num(vp.w * PT),
            num(vp.h * PT),
        );
        for layer in Layer::ALL {
            let mut body = String::new();
            match layer {
                Layer::Hatch => {
                    for hr in &vp.hatches {
                        let segs = pattern_strokes(hr.pattern, &hr.rings);
                        pdf_segs(&mut body, &segs);
                    }
                    for (_, segs) in &vp.hatch_lines {
                        pdf_segs(&mut body, segs);
                    }
                }
                Layer::Cut => {
                    for (_, rings) in &vp.cut_regions {
                        let mut any = false;
                        for ring in rings {
                            for (i, p) in ring.iter().enumerate() {
                                let _ = writeln!(body, "{} {} {}", num(p[0] * PT), num(p[1] * PT), if i == 0 { "m" } else { "l" });
                            }
                            body.push_str("h\n");
                            any = true;
                        }
                        if any {
                            body.push_str("S\n");
                        }
                    }
                }
                Layer::Projection => {
                    for (_, segs) in &vp.projection_lines {
                        pdf_segs(&mut body, segs);
                    }
                }
                Layer::Hidden => {
                    for (_, segs) in &vp.hidden_lines {
                        pdf_segs(&mut body, segs);
                    }
                }
                Layer::Dimension => {
                    for dim in &vp.dimensions {
                        pdf_segs(&mut body, &dim.segments);
                        if let Some(at) = dim.text_at {
                            let size = TEXT * PT;
                            let x = at[0] * PT - text_width(&dim.text) * size / 2.0;
                            let y = at[1] * PT;
                            let _ = writeln!(body, "BT /F1 {} Tf {} {} Td ({}) Tj ET", num(size), num(x), num(y), pdf_string(&dim.text));
                        }
                    }
                }
                Layer::Annotation | Layer::Grid | Layer::Symbol => {}
            }
            if !body.is_empty() {
                let _ = writeln!(c, "/OC /{} BDC", layer.name());
                let _ = writeln!(c, "q 0 G 0 g 1 J 1 j {} w", num(layer.width() * PT));
                if layer.dashed() {
                    let d = layer.width();
                    let _ = writeln!(c, "[{} {}] 0 d", num(12.0 * d * PT), num(3.0 * d * PT));
                }
                c.push_str(&body);
                c.push_str("Q\nEMC\n");
            }
        }
        c.push_str("Q\n");
    }

    // Border, viewport frames, and title block on ANNOTATION.
    let tl = title_layout(sheet);
    let _ = writeln!(c, "/OC /ANNOTATION BDC\nq 0 G 0 g 1 J 1 j {} w", num(Layer::Annotation.width() * PT));
    if let Some([bx, by, bw, bh]) = tl.border {
        let _ = writeln!(c, "{} {} {} {} re S", num(bx * PT), num(by * PT), num(bw * PT), num(bh * PT));
    }
    for vp in &sheet.viewports {
        let _ = writeln!(c, "{} {} {} {} re S", num(vp.x * PT), num(vp.y * PT), num(vp.w * PT), num(vp.h * PT));
    }
    pdf_segs(&mut c, &tl.lines);
    for (p, fs, txt) in &tl.labels {
        let _ = writeln!(c, "BT /F1 {} Tf {} {} Td ({}) Tj ET", num(*fs * PT), num(p[0] * PT), num(p[1] * PT), pdf_string(txt));
    }
    for (p, fs, txt) in &tl.values {
        let _ = writeln!(c, "BT /F1 {} Tf {} {} Td ({}) Tj ET", num(*fs * PT), num(p[0] * PT), num(p[1] * PT), pdf_string(txt));
    }
    c.push_str("Q\nEMC\n");

    build_pdf(sheet.width, sheet.height, &c)
}

fn pdf_segs(out: &mut String, segs: &[[P2; 2]]) {
    if segs.is_empty() {
        return;
    }
    for [a, b] in segs {
        let _ = writeln!(out, "{} {} m {} {} l", num(a[0] * PT), num(a[1] * PT), num(b[0] * PT), num(b[1] * PT));
    }
    out.push_str("S\n");
}

// ------------------------------------------------------------------ DXF output

/// Renders `sheet` as an AutoCAD 2013 (`AC1027`) DXF document in 1:1 paper mm (`$INSUNITS` = 4,
/// `$LIMMIN` = `(0, 0)`, `$LIMMAX` = `(width, height)`), with geometrically clipped viewports,
/// predefined ISO hatch patterns per material, and title block text on `ANNOTATION`.
pub fn to_dxf(sheet: &Sheet) -> String {
    build_dxf(sheet.width, sheet.height, sheet.paper_name, |body, fx| {
        for vp in &sheet.viewports {
            for hr in &vp.hatches {
                emit_dxf_hatch(body, fx, hr);
            }
            for (ent, segs) in &vp.hatch_lines {
                for [a, b] in segs {
                    line(body, fx, Layer::Hatch, ent, *a, *b);
                }
            }
            for (ent, segs) in &vp.hidden_lines {
                for [a, b] in segs {
                    line(body, fx, Layer::Hidden, ent, *a, *b);
                }
            }
            for (ent, segs) in &vp.projection_lines {
                for [a, b] in segs {
                    line(body, fx, Layer::Projection, ent, *a, *b);
                }
            }
            for (ent, rings) in &vp.cut_regions {
                for ring in rings {
                    closed_polyline(body, fx, Layer::Cut, ent, ring);
                }
            }
            for dim in &vp.dimensions {
                for [a, b] in &dim.segments {
                    line(body, fx, Layer::Dimension, &dim.entity, *a, *b);
                }
                if let Some(at) = dim.text_at {
                    entity_head(body, fx, "MTEXT", Layer::Dimension, "AcDbMText");
                    body.point(10, at);
                    body.f(40, TEXT);
                    body.f(41, 0.0);
                    body.g(71, 8);
                    body.g(72, 1);
                    body.g(1, mtext(&dim.text));
                    body.g(7, "Standard");
                    xdata(body, &dim.entity);
                }
            }
        }

        let tl = title_layout(sheet);
        if let Some([bx, by, bw, bh]) = tl.border {
            let pts = [[bx, by], [bx + bw, by], [bx + bw, by + bh], [bx, by + bh]];
            for i in 0..4 {
                line_plain(body, fx, Layer::Annotation, pts[i], pts[(i + 1) % 4]);
            }
        }
        for vp in &sheet.viewports {
            let pts = [[vp.x, vp.y], [vp.x + vp.w, vp.y], [vp.x + vp.w, vp.y + vp.h], [vp.x, vp.y + vp.h]];
            for i in 0..4 {
                line_plain(body, fx, Layer::Annotation, pts[i], pts[(i + 1) % 4]);
            }
        }
        for [a, b] in &tl.lines {
            line_plain(body, fx, Layer::Annotation, *a, *b);
        }
        for (p, fs, txt) in tl.labels.iter().chain(tl.values.iter()) {
            entity_head(body, fx, "MTEXT", Layer::Annotation, "AcDbMText");
            body.point(10, *p);
            body.f(40, *fs);
            body.f(41, 0.0);
            body.g(71, 7); // bottom left
            body.g(72, 1);
            body.g(1, mtext(txt));
            body.g(7, "Standard");
        }
    })
}

fn emit_dxf_hatch(o: &mut Out, fx: &Fixed, hr: &HatchRegion) {
    if hr.rings.is_empty() {
        return;
    }
    entity_head(o, fx, "HATCH", Layer::Hatch, "AcDbHatch");
    o.point(10, [0.0, 0.0]);
    o.f(210, 0.0);
    o.f(220, 0.0);
    o.f(230, 1.0);
    o.g(2, hr.pattern.dxf_name());
    o.g(70, 0); // pattern fill
    o.g(71, 0); // not associative
    o.g(91, hr.rings.len());
    for (i, ring) in hr.rings.iter().enumerate() {
        o.g(92, if i == 0 { 2 | 1 } else { 2 });
        o.g(72, 0);
        o.g(73, 1);
        o.g(93, ring.len());
        for &p in ring {
            o.xy(10, p);
        }
        o.g(97, 0);
    }
    let lines = hr.pattern.dxf_lines();
    o.g(75, 0); // odd parity
    o.g(76, 1); // predefined pattern
    o.f(52, 0.0);
    o.f(41, 1.0);
    o.g(77, 0);
    o.g(78, lines.len());
    for &(angle, base, off, dashes) in lines {
        o.f(53, angle);
        o.g(43, format_args!("{:.10}", base[0]));
        o.g(44, format_args!("{:.10}", base[1]));
        o.g(45, format_args!("{:.10}", off[0]));
        o.g(46, format_args!("{:.10}", off[1]));
        o.g(79, dashes.len());
        for &d in dashes {
            o.g(49, format_args!("{:.10}", d));
        }
    }
    o.g(98, 0);
    xdata(o, &hr.entity);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::{Document, EntityId, Op, Value};

    fn n(x: f64) -> Value {
        Value::Num(x)
    }
    fn r(name: &str) -> Value {
        Value::Ref(EntityId::derive(name))
    }
    fn create(ops: &mut Vec<Op>, name: &str, kind: &str, props: &[(&str, Value)]) {
        let id = EntityId::derive(name);
        ops.push(Op::Create { id, kind: kind.into() });
        ops.push(Op::Set { id, key: "_name".into(), value: Value::Text(name.into()) });
        for (k, v) in props {
            ops.push(Op::Set { id, key: (*k).into(), value: v.clone() });
        }
    }

    #[test]
    fn sheet_sizes_and_hatch_mapping() {
        assert_eq!(SheetSize::from_name("A3").unwrap().dimensions_mm(), (420.0, 297.0));
        assert_eq!(SheetSize::from_name("a1").unwrap().dimensions_mm(), (841.0, 594.0));
        assert_eq!(SheetSize::from_name("A0").unwrap().dimensions_mm(), (1189.0, 841.0));
        assert_eq!(SheetSize::from_name("A2").unwrap().dimensions_mm(), (594.0, 420.0));
        assert_eq!(SheetSize::from_name("A4").unwrap().dimensions_mm(), (297.0, 210.0));
        assert!(SheetSize::from_name("Letter").is_none());
        assert_eq!(HatchPattern::from_material("concrete"), HatchPattern::Concrete);
        assert_eq!(HatchPattern::from_material("Reinforced Concrete"), HatchPattern::Concrete);
        assert_eq!(HatchPattern::from_material("insulation"), HatchPattern::Insulation);
        assert_eq!(HatchPattern::from_material("brick"), HatchPattern::Ansi31);
    }

    #[test]
    fn liang_barsky_and_sutherland_hodgman_clip_strictly() {
        let rect = ClipRect { x0: 10.0, y0: 20.0, x1: 50.0, y1: 40.0 };
        let s = clip_segment([0.0, 30.0], [60.0, 30.0], rect).unwrap();
        assert_eq!(s, [[10.0, 30.0], [50.0, 30.0]]);
        assert!(clip_segment([0.0, 10.0], [60.0, 10.0], rect).is_none());
        let big = [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let clipped = clip_ring(&big, rect);
        assert_eq!(clipped.len(), 4);
        assert!((ring_area(&clipped).abs() - 800.0).abs() < 1e-6);
    }

    #[test]
    fn composes_multi_viewport_sheet_with_material_hatches() {
        let mut ops = Vec::new();
        create(&mut ops, "L0", "Level", &[("elevation", n(0.0))]);
        create(&mut ops, "M_CONC", "Material", &[("name", Value::Text("concrete".into()))]);
        create(&mut ops, "M_INS", "Material", &[("name", Value::Text("insulation".into()))]);
        create(
            &mut ops,
            "WT1",
            "WallType",
            &[
                ("layer_thickness", Value::List(vec![n(0.2), n(0.1)])),
                ("layer_material", Value::List(vec![r("M_CONC"), r("M_INS")])),
            ],
        );
        create(
            &mut ops,
            "W1",
            "Wall",
            &[("level", r("L0")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(10.0)), ("y2", n(0.0)), ("height", n(3.0)), ("type", r("WT1"))],
        );
        let mut doc = Document::new();
        for op in ops {
            doc.apply(op).unwrap();
        }
        let model = Model::compile(&doc);
        let spec = SheetSpec {
            size: SheetSize::A3,
            viewports: vec![
                ViewportSpec { view: "plan:L0@1.2".into(), scale: 100.0, x: 15.0, y: 150.0, w: 180.0, h: 120.0 },
                ViewportSpec { view: "elevation:s".into(), scale: 50.0, x: 15.0, y: 15.0, w: 150.0, h: 100.0 },
            ],
            title: vec![("project".into(), "Test <A&B>".into())],
        };
        let sheet = compose_sheet(&doc, &model, &spec).unwrap();
        assert_eq!(sheet.viewports[0].hatches.len(), 2);
        let svg = to_svg(&sheet);
        assert!(svg.contains("width=\"420mm\" height=\"297mm\""));
        assert!(svg.contains("id=\"vp0-CUT\"") && svg.contains("id=\"vp1-PROJECTION\""));
        assert!(svg.contains("Test &lt;A&amp;B&gt;"));
        let pdf = String::from_utf8_lossy(&to_pdf(&sheet)).into_owned();
        assert!(pdf.contains("/OC /CUT BDC") && pdf.contains("Test <A&B>"));
        let dxf = to_dxf(&sheet);
        assert!(dxf.contains("CONC_PRECAST") && dxf.contains("INSUL") && dxf.contains("Test <A&B>"));
    }
}
