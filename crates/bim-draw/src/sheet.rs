//! Multi-viewport sheet composition (T7.4, spec/cli.md): ISO 216 landscape or custom sizes,
//! strict geometric clipping to viewport frames, paper-mm lineweights at every scale, ISO 128-20
//! type 02 dashed `HIDDEN` linetype, material-based hatch patterns (`CONC_PRECAST`, `INSUL`,
//! `ANSI31`), and a title block across SVG, PDF 1.7, and AutoCAD 2013 DXF.
//!
//! All sheet coordinates are millimetres from the sheet's lower-left corner, `y` up.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

use bim_arch::ArchEngine;
use bim_doc::{Document, Entity, EntityId, Value};
use bim_geom::{section, Plane3, Point3, Polygon3, Vec3};
use bim_mep::MepEngine;
use bim_model::mesh::{clip_half_plane, cut_prism, Mesh, Slot};
use bim_model::{entity_name, Model, JOIN_TOL};
use bim_plugin::{EngineContext, TradeEngine};
use bim_struct::StructEngine;
use serde_json::Value as Json;

use crate::dxf::{
    arc, build_dxf, circle, closed_polyline, entity_head, entity_head_lt, line, line_plain, mtext,
    mtext_item, xdata, Fixed, Out, DASHED,
};
use crate::paper::{dim_marks, num, TEXT};
use crate::pdf::{build_pdf, pdf_string, text_width, write_pdf_arc, write_pdf_circle, write_pdf_text, PT};
use crate::{draw, hatch_lines, inside, Drawing, Layer, Shape, SymbolPrim, TextAnchor, View, ViewError, P2};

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

    /// Human-readable paper label for title blocks (e.g. `"A3"` or `"500x350"`).
    pub fn paper_label(self) -> String {
        match self {
            SheetSize::A0 => "A0".into(),
            SheetSize::A1 => "A1".into(),
            SheetSize::A2 => "A2".into(),
            SheetSize::A3 => "A3".into(),
            SheetSize::A4 => "A4".into(),
            SheetSize::Custom(w, h) => format!("{}x{}", format_scale_denom(w), format_scale_denom(h)),
        }
    }
}

/// Scale specification for a viewport in `sheet.json`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ViewportScale {
    /// Fixed denominator `n` of scale `1:n` (positive finite number).
    Fixed(f64),
    /// Automatically pick a standard scale that fits the view content inside the viewport frame.
    Auto,
}

/// Errors returned by [`compose_sheet`].
#[derive(Debug, Clone, PartialEq)]
pub enum SheetError {
    /// Invalid view specification.
    View(ViewError),
    /// Viewport or table collision with another viewport, table, the title block, or sheet bounds.
    Overlap(String),
}

impl std::fmt::Display for SheetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SheetError::View(e) => write!(f, "{e}"),
            SheetError::Overlap(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for SheetError {}

impl From<ViewError> for SheetError {
    fn from(e: ViewError) -> Self {
        SheetError::View(e)
    }
}

/// One viewport entry from `sheet.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewportSpec {
    pub view: String,
    /// Fixed denominator `n` of scale `1:n`, or [`ViewportScale::Auto`].
    pub scale: ViewportScale,
    /// Optional title shown in the viewport title bar (defaults to `view`).
    pub title: Option<String>,
    /// Lower-left corner x in sheet mm.
    pub x: f64,
    /// Lower-left corner y in sheet mm (y up).
    pub y: f64,
    /// Frame width in sheet mm.
    pub w: f64,
    /// Frame height in sheet mm.
    pub h: f64,
}

/// Embedded schedule table source (`spec/cli.md` `SheetSpec.tables[]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableSource {
    Rooms,
    Openings,
    Boq,
    Struct,
    Mep,
    Keynotes,
}

impl TableSource {
    pub fn from_name(name: &str) -> Option<TableSource> {
        match name.to_ascii_lowercase().as_str() {
            "rooms" => Some(TableSource::Rooms),
            "openings" => Some(TableSource::Openings),
            "boq" => Some(TableSource::Boq),
            "struct" => Some(TableSource::Struct),
            "mep" => Some(TableSource::Mep),
            "keynotes" => Some(TableSource::Keynotes),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            TableSource::Rooms => "rooms",
            TableSource::Openings => "openings",
            TableSource::Boq => "boq",
            TableSource::Struct => "struct",
            TableSource::Mep => "mep",
            TableSource::Keynotes => "keynotes",
        }
    }

    pub fn default_title(self) -> &'static str {
        match self {
            TableSource::Rooms => "ROOM SCHEDULE",
            TableSource::Openings => "OPENING SCHEDULE",
            TableSource::Boq => "BILL OF QUANTITIES",
            TableSource::Struct => "STRUCTURAL SCHEDULE",
            TableSource::Mep => "MEP SCHEDULE",
            TableSource::Keynotes => "KEYNOTES",
        }
    }
}

/// One embedded schedule table entry from `sheet.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct TableSpec {
    pub source: TableSource,
    pub title: Option<String>,
    /// Lower-left corner x in sheet mm.
    pub x: f64,
    /// Lower-left corner y in sheet mm (y up).
    pub y: f64,
    /// Table width in sheet mm.
    pub w: f64,
    /// Table height in sheet mm.
    pub h: f64,
    /// Optional header column overrides (or keynote column headers).
    pub columns: Option<Vec<String>>,
    /// Explicit row content (used directly for `keynotes`, or as override for trade sources).
    pub rows: Option<Vec<Vec<String>>>,
}

/// Full specification parsed from `sheet.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetSpec {
    pub size: SheetSize,
    pub viewports: Vec<ViewportSpec>,
    pub title: Vec<(String, String)>,
    pub tables: Vec<TableSpec>,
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

/// Clipped 2D primitive on `GRID`, `SYMBOL`, or `ANNOTATION` layer in sheet mm (y up).
#[derive(Debug, Clone, PartialEq)]
pub enum ClippedPrim {
    Lines {
        entity: String,
        segments: Vec<[P2; 2]>,
        dashed: bool,
    },
    Arc {
        entity: String,
        center: P2,
        radius: f64,
        start_angle: f64,
        end_angle: f64,
        dashed: bool,
    },
    Circle {
        entity: String,
        center: P2,
        radius: f64,
        fill: Option<String>,
    },
    Polygon {
        entity: String,
        pts: Vec<P2>,
        filled: bool,
    },
    Fill {
        entity: String,
        rings: Vec<Vec<P2>>,
        color: Option<String>,
    },
    Text {
        entity: String,
        at: P2,
        text: String,
        height_mm: f64,
        anchor: TextAnchor,
        rotation: f64,
    },
}

/// Viewport geometry transformed to sheet mm (y up) and strictly clipped to its frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ComposedViewport {
    pub index: usize,
    pub view: String,
    pub title: String,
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
    pub grid_prims: Vec<ClippedPrim>,
    pub symbol_prims: Vec<ClippedPrim>,
    pub annotation_prims: Vec<ClippedPrim>,
}

/// A resolved embedded schedule table ready for SVG, PDF, or DXF rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct ComposedTable {
    pub index: usize,
    pub source: TableSource,
    pub title: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// A composed multi-viewport sheet ready for SVG, PDF, or DXF serialization.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    pub width: f64,
    pub height: f64,
    pub paper_name: &'static str,
    pub viewports: Vec<ComposedViewport>,
    pub tables: Vec<ComposedTable>,
    pub title: Vec<(String, String)>,
    /// True North angle in radians CCW from +y (from `Site.true_north_angle`, default 0).
    pub true_north_angle: f64,
}

/// ISO 5455 preferred reduction scale denominators (`1:n`; no non-standard `1:150`, `1:75`, `1:125`, `1:1250`).
pub const STANDARD_SCALES: &[f64] = &[
    1.0, 2.0, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0, 2000.0, 2500.0, 5000.0, 10000.0,
];

/// ISO 19650 title block grid rows: each entry is `(key, label, width_weight)`.
const ISO_TITLE_ROWS: &[&[(&str, &str, f64)]] = &[
    &[("project", "PROJECT", 0.70), ("project_no", "PROJECT NO", 0.30)],
    &[("client", "CLIENT", 1.0)],
    &[("drawing", "DRAWING", 1.0)],
    &[("number", "NUMBER", 0.45), ("revision", "REVISION", 0.20), ("status", "STATUS", 0.35)],
    &[("scale", "SCALE", 0.45), ("paper", "PAPER", 0.20), ("date", "DATE", 0.35)],
    &[("drawn_by", "DRAWN BY", 0.50), ("checked_by", "CHECKED BY", 0.50)],
];

fn is_iso_title_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    ISO_TITLE_ROWS.iter().any(|row| row.iter().any(|&(k, _, _)| k == lower))
}

fn title_grid_rows(title: &[(String, String)]) -> Vec<Vec<(String, String, f64)>> {
    if title.is_empty() {
        return Vec::new();
    }
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut extras: Vec<(String, String)> = Vec::new();
    for (k, v) in title {
        let lower = k.to_ascii_lowercase();
        if is_iso_title_key(&lower) {
            map.insert(lower, v.clone());
        } else {
            extras.push((k.clone(), v.clone()));
        }
    }
    // Always ensure a `scale` slot exists when a title block is present so "AUTO" / omitted scale resolves cleanly.
    map.entry("scale".to_string()).or_default();

    let mut rows: Vec<Vec<(String, String, f64)>> = Vec::new();
    for template in ISO_TITLE_ROWS {
        let cells: Vec<(String, String, f64)> = template
            .iter()
            .filter_map(|&(k, label, w)| map.get(k).map(|val| (label.to_string(), val.clone(), w)))
            .collect();
        if !cells.is_empty() {
            rows.push(cells);
        }
    }
    for (k, v) in extras {
        let label = k.replace('_', " ").to_ascii_uppercase();
        rows.push(vec![(label, v, 1.0)]);
    }
    rows
}

fn title_block_rect(width: f64, height: f64, title: &[(String, String)]) -> Option<[f64; 4]> {
    let row_count = title_grid_rows(title).len();
    if row_count == 0 {
        return None;
    }
    let m = if width > 30.0 && height > 30.0 { 10.0 } else { 0.0 };
    let inner_w = width - 2.0 * m;
    let inner_h = height - 2.0 * m;
    let tb_w = 160.0_f64.min(inner_w);
    let row_h = 8.0_f64.min(inner_h / row_count as f64);
    let tb_h = row_h * row_count as f64;
    let x0 = width - m - tb_w;
    let y0 = m;
    Some([x0, y0, x0 + tb_w, y0 + tb_h])
}

fn rects_overlap(a: [f64; 4], b: [f64; 4]) -> bool {
    const EPS: f64 = 1e-6;
    a[0] < b[2] - EPS && a[2] > b[0] + EPS && a[1] < b[3] - EPS && a[3] > b[1] + EPS
}

fn validate_layout(width: f64, height: f64, spec: &SheetSpec) -> Result<(), SheetError> {
    const EPS: f64 = 1e-6;
    let tb = title_block_rect(width, height, &spec.title);
    for (i, vp) in spec.viewports.iter().enumerate() {
        if vp.x < -EPS || vp.y < -EPS || vp.x + vp.w > width + EPS || vp.y + vp.h > height + EPS {
            return Err(SheetError::Overlap(format!(
                "viewport {i} ({}) extends outside sheet bounds ({width:.1} x {height:.1} mm)",
                vp.view
            )));
        }
    }
    for (i, tbl) in spec.tables.iter().enumerate() {
        if tbl.x < -EPS || tbl.y < -EPS || tbl.x + tbl.w > width + EPS || tbl.y + tbl.h > height + EPS {
            return Err(SheetError::Overlap(format!(
                "table {i} ({}) extends outside sheet bounds ({width:.1} x {height:.1} mm)",
                tbl.source.as_str()
            )));
        }
    }
    for i in 0..spec.viewports.len() {
        let a = &spec.viewports[i];
        let ra = [a.x, a.y, a.x + a.w, a.y + a.h];
        for j in (i + 1)..spec.viewports.len() {
            let b = &spec.viewports[j];
            let rb = [b.x, b.y, b.x + b.w, b.y + b.h];
            if rects_overlap(ra, rb) {
                return Err(SheetError::Overlap(format!(
                    "viewport {i} ({}) overlaps viewport {j} ({})",
                    a.view, b.view
                )));
            }
        }
        if let Some(tb) = tb {
            if rects_overlap(ra, tb) {
                return Err(SheetError::Overlap(format!(
                    "viewport {i} ({}) overlaps title block [{:.1}, {:.1}, {:.1}, {:.1}]",
                    a.view, tb[0], tb[1], tb[2], tb[3]
                )));
            }
        }
    }
    for (i, tbl) in spec.tables.iter().enumerate() {
        let rt = [tbl.x, tbl.y, tbl.x + tbl.w, tbl.y + tbl.h];
        for (j, other) in spec.tables.iter().enumerate().skip(i + 1) {
            let ro = [other.x, other.y, other.x + other.w, other.y + other.h];
            if rects_overlap(rt, ro) {
                return Err(SheetError::Overlap(format!(
                    "table {i} ({}) overlaps table {j} ({})",
                    tbl.source.as_str(),
                    other.source.as_str()
                )));
            }
        }
        for (j, vp) in spec.viewports.iter().enumerate() {
            let rv = [vp.x, vp.y, vp.x + vp.w, vp.y + vp.h];
            if rects_overlap(rt, rv) {
                return Err(SheetError::Overlap(format!(
                    "table {i} ({}) overlaps viewport {j} ({})",
                    tbl.source.as_str(),
                    vp.view
                )));
            }
        }
        if let Some(tb) = tb {
            if rects_overlap(rt, tb) {
                return Err(SheetError::Overlap(format!(
                    "table {i} ({}) overlaps title block [{:.1}, {:.1}, {:.1}, {:.1}]",
                    tbl.source.as_str(),
                    tb[0],
                    tb[1],
                    tb[2],
                    tb[3]
                )));
            }
        }
    }
    Ok(())
}

fn site_true_north_angle(doc: &Document) -> f64 {
    doc.entities()
        .find(|e| e.kind == "Site")
        .and_then(|e| match e.props.get("true_north_angle") {
            Some(Value::Num(x)) if x.is_finite() => Some(*x),
            _ => None,
        })
        .unwrap_or(0.0)
}

fn title_bar_height(vp_h: f64) -> f64 {
    9.0_f64.min(vp_h * 0.25)
}

fn fit_auto_scale(lo: P2, hi: P2, vp_w: f64, vp_h: f64) -> f64 {
    let model_w = (hi[0] - lo[0]).max(1e-6);
    let model_h = (hi[1] - lo[1]).max(1e-6);
    let pad_x = 6.0_f64.min(vp_w * 0.1);
    let bar_h = title_bar_height(vp_h);
    let pad_top = 4.0_f64.min(vp_h * 0.1);
    let avail_w = (vp_w - 2.0 * pad_x).max(1.0);
    let avail_h = (vp_h - bar_h - pad_top).max(1.0);
    let raw_denom = (model_w * 1000.0 / avail_w).max(model_h * 1000.0 / avail_h);
    STANDARD_SCALES.iter().copied().find(|&s| s >= raw_denom).unwrap_or_else(|| raw_denom.ceil().max(1.0))
}

/// Composes `spec` from `doc` and its compiled `model`.
pub fn compose_sheet(doc: &Document, model: &Model, spec: &SheetSpec) -> Result<Sheet, SheetError> {
    let (width, height) = spec.size.dimensions_mm();
    validate_layout(width, height, spec)?;
    let true_north_angle = site_true_north_angle(doc);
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
        let (lo, hi) = drawing_bounds(&drawing);
        let (scale, dy) = match vp.scale {
            ViewportScale::Fixed(s) => {
                let mm_per_m = 1000.0 / s;
                let content_h = (hi[1] - lo[1]) * mm_per_m;
                (s, vp.y + (vp.h - content_h) / 2.0 - lo[1] * mm_per_m)
            }
            ViewportScale::Auto => {
                let s = fit_auto_scale(lo, hi, vp.w, vp.h);
                let mm_per_m = 1000.0 / s;
                let bar_h = title_bar_height(vp.h);
                let pad_top = 4.0_f64.min(vp.h * 0.1);
                let avail_h = (vp.h - bar_h - pad_top).max(1.0);
                let content_h = (hi[1] - lo[1]) * mm_per_m;
                (s, vp.y + bar_h + (avail_h - content_h) / 2.0 - lo[1] * mm_per_m)
            }
        };
        let mm_per_m = 1000.0 / scale;
        let content_w = (hi[0] - lo[0]) * mm_per_m;
        let dx = vp.x + (vp.w - content_w) / 2.0 - lo[0] * mm_per_m;
        let to_sheet = |p: P2| -> P2 { [p[0] * mm_per_m + dx, p[1] * mm_per_m + dy] };
        let rect = ClipRect { x0: vp.x, y0: vp.y, x1: vp.x + vp.w, y1: vp.y + vp.h };

        let mut cut_regions: Vec<(String, Vec<Vec<P2>>)> = Vec::new();
        let mut hatches: Vec<HatchRegion> = Vec::new();
        let mut cut_entities: BTreeMap<String, bool> = BTreeMap::new();
        let mut raw_hatch_lines: Vec<(String, Vec<[P2; 2]>)> = Vec::new();
        let mut projection_lines: Vec<(String, Vec<[P2; 2]>)> = Vec::new();
        let mut hidden_lines: Vec<(String, Vec<[P2; 2]>)> = Vec::new();
        let mut dimensions: Vec<ClippedDimension> = Vec::new();
        let mut grid_prims: Vec<ClippedPrim> = Vec::new();
        let mut symbol_prims: Vec<ClippedPrim> = Vec::new();
        let mut annotation_prims: Vec<ClippedPrim> = Vec::new();
        let text_scale = (mm_per_m / drawing.scale.max(1e-6)).clamp(0.75, 1.25);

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
                (Layer::Grid | Layer::Symbol | Layer::Annotation, shape) => {
                    let target = match it.layer {
                        Layer::Grid => &mut grid_prims,
                        Layer::Symbol => &mut symbol_prims,
                        Layer::Annotation => &mut annotation_prims,
                        _ => unreachable!(),
                    };
                    push_clipped_shape(target, &it.entity, shape, &to_sheet, mm_per_m, text_scale, rect);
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
            title: vp.title.clone().unwrap_or_else(|| vp.view.clone()),
            scale,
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
            grid_prims,
            symbol_prims,
            annotation_prims,
        });
    }

    let title = resolve_title_fields(&spec.title, &viewports, spec.size);
    let tables = resolve_tables(doc, &spec.tables);

    Ok(Sheet {
        width,
        height,
        paper_name: spec.size.dxf_name(),
        viewports,
        tables,
        title,
        true_north_angle,
    })
}

/// Resolves `"AUTO"` (or empty/omitted) `scale` to `"1:<n> @ <paper>"` (single shared scale) or
/// `"As Shown @ <paper>"` (mixed scales), and resolves `"AUTO"`/empty `paper` to the sheet label.
fn resolve_title_fields(raw_title: &[(String, String)], viewports: &[ComposedViewport], size: SheetSize) -> Vec<(String, String)> {
    if raw_title.is_empty() {
        return Vec::new();
    }
    let paper = size.paper_label();
    let unique_scales: BTreeSet<String> = viewports.iter().map(|vp| format_scale_denom(vp.scale)).collect();
    let resolved_scale = if unique_scales.len() == 1 {
        let denom = unique_scales.iter().next().unwrap();
        format!("1:{denom} @ {paper}")
    } else {
        format!("As Shown @ {paper}")
    };

    let mut has_scale = false;
    let mut out = Vec::with_capacity(raw_title.len() + 1);
    for (k, v) in raw_title {
        let lower = k.to_ascii_lowercase();
        if lower == "scale" {
            has_scale = true;
            let trimmed = v.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                out.push((k.clone(), resolved_scale.clone()));
            } else {
                out.push((k.clone(), v.clone()));
            }
        } else if lower == "paper" {
            let trimmed = v.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                out.push((k.clone(), paper.clone()));
            } else {
                out.push((k.clone(), v.clone()));
            }
        } else {
            out.push((k.clone(), v.clone()));
        }
    }
    if !has_scale {
        out.push(("scale".to_string(), resolved_scale));
    }
    out
}

fn fmt_json_num(v: Option<&Json>, decimals: usize) -> String {
    match v.and_then(Json::as_f64).filter(|x| x.is_finite()) {
        Some(x) => format!("{x:.decimals$}"),
        None => "-".to_string(),
    }
}

fn json_str_or(v: Option<&Json>, fallback: &str) -> String {
    match v.and_then(Json::as_str) {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => fallback.to_string(),
    }
}

fn default_table_columns(source: TableSource) -> Vec<String> {
    match source {
        TableSource::Rooms => vec!["ID", "Room", "Level", "Area (m²)", "Vol (m³)", "Glaz %"],
        TableSource::Openings => vec!["Tag", "ID", "Type", "Host", "W×H (m)", "Area (m²)", "U"],
        TableSource::Boq => vec!["Category", "Material", "Unit", "Quantity"],
        TableSource::Struct => vec!["Type", "Element", "Demand / Info", "Util %"],
        TableSource::Mep => vec!["Type", "ID", "Service / Size", "Flow / I", "Loss / Vd"],
        TableSource::Keynotes => vec!["Key", "Note"],
    }
    .into_iter()
    .map(str::to_string)
    .collect()
}

fn resolve_tables(doc: &Document, specs: &[TableSpec]) -> Vec<ComposedTable> {
    if specs.is_empty() {
        return Vec::new();
    }
    let ctx = EngineContext::new(doc);
    let arch_cache: std::cell::OnceCell<Option<Json>> = std::cell::OnceCell::new();
    let struct_cache: std::cell::OnceCell<Option<Json>> = std::cell::OnceCell::new();
    let mep_cache: std::cell::OnceCell<Option<Json>> = std::cell::OnceCell::new();

    let get_arch = || -> Option<&Json> {
        arch_cache.get_or_init(|| ArchEngine::new().solve(&ctx).ok()).as_ref()
    };
    let get_struct = || -> Option<&Json> {
        struct_cache.get_or_init(|| StructEngine::new().solve(&ctx).ok()).as_ref()
    };
    let get_mep = || -> Option<&Json> {
        mep_cache.get_or_init(|| MepEngine::new().solve(&ctx).ok()).as_ref()
    };

    let mut out = Vec::with_capacity(specs.len());
    for (index, ts) in specs.iter().enumerate() {
        let title = ts.title.clone().unwrap_or_else(|| ts.source.default_title().to_string());
        let columns = ts.columns.clone().unwrap_or_else(|| default_table_columns(ts.source));
        let rows = if let Some(explicit) = &ts.rows {
            explicit.clone()
        } else {
            match ts.source {
                TableSource::Rooms => get_arch()
                    .and_then(|j| j.get("rooms"))
                    .and_then(Json::as_array)
                    .map(|arr| {
                        arr.iter()
                            .map(|r| {
                                let id = json_str_or(r.get("id"), "-");
                                let room = r
                                    .get("space_name")
                                    .and_then(Json::as_str)
                                    .filter(|s| !s.is_empty())
                                    .or_else(|| r.get("space").and_then(Json::as_str).filter(|s| !s.is_empty()))
                                    .unwrap_or(&id)
                                    .to_string();
                                let level = json_str_or(r.get("level"), "-");
                                let area = fmt_json_num(r.get("area"), 2);
                                let vol = fmt_json_num(r.get("volume"), 2);
                                let glaz = r
                                    .get("glazing_ratio")
                                    .and_then(Json::as_f64)
                                    .filter(|x| x.is_finite())
                                    .map(|x| format!("{:.1}%", x * 100.0))
                                    .unwrap_or_else(|| "-".to_string());
                                vec![id, room, level, area, vol, glaz]
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                TableSource::Openings => get_arch()
                    .and_then(|j| j.get("openings"))
                    .and_then(Json::as_array)
                    .map(|arr| {
                        arr.iter()
                            .map(|o| {
                                let tag = json_str_or(o.get("tag"), "-");
                                let id = json_str_or(o.get("id"), "-");
                                let kind = json_str_or(o.get("kind"), "-");
                                let host = json_str_or(o.get("host"), "-");
                                let w = o.get("width").and_then(Json::as_f64).unwrap_or(0.0);
                                let h = o.get("height").and_then(Json::as_f64).unwrap_or(0.0);
                                let wh = format!("{w:.2}x{h:.2}");
                                let area = fmt_json_num(o.get("area"), 2);
                                let u = fmt_json_num(o.get("u_value"), 2);
                                vec![tag, id, kind, host, wh, area, u]
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                TableSource::Boq => get_arch()
                    .and_then(|j| j.get("boq"))
                    .and_then(Json::as_array)
                    .map(|arr| {
                        arr.iter()
                            .map(|b| {
                                let cat = json_str_or(b.get("category"), "-");
                                let mat = json_str_or(b.get("material"), "-");
                                let unit = json_str_or(b.get("unit"), "-");
                                let qty = fmt_json_num(b.get("quantity"), 2);
                                vec![cat, mat, unit, qty]
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                TableSource::Struct => {
                    let mut rows = Vec::new();
                    if let Some(j) = get_struct() {
                        if let Some(arr) = j.get("members").and_then(Json::as_array) {
                            for m in arr {
                                let id = json_str_or(m.get("id"), "-");
                                let defl = fmt_json_num(m.get("deflection"), 4);
                                let util = m
                                    .get("utilization")
                                    .and_then(Json::as_f64)
                                    .filter(|x| x.is_finite())
                                    .map(|x| format!("{:.1}%", x * 100.0))
                                    .unwrap_or_else(|| "-".to_string());
                                rows.push(vec!["Member".into(), id, format!("defl {defl} m"), util]);
                            }
                        }
                        if let Some(arr) = j.get("lintels").and_then(Json::as_array) {
                            for l in arr {
                                let id = json_str_or(l.get("opening"), "-");
                                let span = l.get("span").and_then(Json::as_f64).unwrap_or(0.0);
                                let moment = l.get("moment").and_then(Json::as_f64).unwrap_or(0.0) / 1000.0;
                                let util = l
                                    .get("utilization")
                                    .and_then(Json::as_f64)
                                    .filter(|x| x.is_finite())
                                    .map(|x| format!("{:.1}%", x * 100.0))
                                    .unwrap_or_else(|| "-".to_string());
                                rows.push(vec!["Lintel".into(), id, format!("L={span:.2}m M={moment:.1}kNm"), util]);
                            }
                        }
                        if let Some(arr) = j.get("walls").and_then(Json::as_array) {
                            for w in arr {
                                let id = json_str_or(w.get("id"), "-");
                                let axial = w.get("axial_per_m").and_then(Json::as_f64).unwrap_or(0.0) / 1000.0;
                                let slend = w.get("slenderness").and_then(Json::as_f64).unwrap_or(0.0);
                                let util = w
                                    .get("utilization")
                                    .and_then(Json::as_f64)
                                    .filter(|x| x.is_finite())
                                    .map(|x| format!("{:.1}%", x * 100.0))
                                    .unwrap_or_else(|| "-".to_string());
                                rows.push(vec!["Wall".into(), id, format!("N={axial:.1}kN/m sl={slend:.1}"), util]);
                            }
                        }
                        if let Some(arr) = j.get("foundations").and_then(Json::as_array) {
                            for f in arr {
                                let id = json_str_or(f.get("id"), "-");
                                let q = f.get("bearing_pressure_pa").and_then(Json::as_f64).unwrap_or(0.0) / 1000.0;
                                let allow = f.get("allowable_pa").and_then(Json::as_f64).unwrap_or(0.0) / 1000.0;
                                let util = f
                                    .get("utilization")
                                    .and_then(Json::as_f64)
                                    .filter(|x| x.is_finite())
                                    .map(|x| format!("{:.1}%", x * 100.0))
                                    .unwrap_or_else(|| "-".to_string());
                                rows.push(vec!["Foundation".into(), id, format!("q={q:.1}/{allow:.1}kPa"), util]);
                            }
                        }
                    }
                    rows
                }
                TableSource::Mep => {
                    let mut rows = Vec::new();
                    if let Some(j) = get_mep() {
                        if let Some(arr) = j.get("segments").and_then(Json::as_array) {
                            for s in arr {
                                let id = json_str_or(s.get("id"), "-");
                                let svc = json_str_or(s.get("service"), "-");
                                let size = json_str_or(s.get("size"), "-");
                                let flow = fmt_json_num(s.get("flow"), 4);
                                let dp = fmt_json_num(s.get("dp"), 1);
                                rows.push(vec!["Segment".into(), id, format!("{svc} {size}"), format!("{flow} m³/s"), format!("{dp} Pa")]);
                            }
                        }
                        if let Some(arr) = j.get("circuits").and_then(Json::as_array) {
                            for c in arr {
                                let id = json_str_or(c.get("id"), "-");
                                let curr = fmt_json_num(c.get("current"), 2);
                                let vd = fmt_json_num(c.get("voltage_drop"), 2);
                                let vdp = fmt_json_num(c.get("voltage_drop_pct"), 1);
                                rows.push(vec!["Circuit".into(), id, "electrical".into(), format!("{curr} A"), format!("{vd} V ({vdp}%)")]);
                            }
                        }
                    }
                    rows
                }
                TableSource::Keynotes => Vec::new(),
            }
        };
        out.push(ComposedTable {
            index,
            source: ts.source,
            title,
            x: ts.x,
            y: ts.y,
            w: ts.w,
            h: ts.h,
            columns,
            rows,
        });
    }
    out
}

/// Parses a `sheet.json` string into a [`SheetSpec`].
pub fn parse_sheet_spec(raw: &str) -> Result<SheetSpec, String> {
    let root: Json = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    parse_sheet_spec_value(&root)
}

/// Parses a decoded JSON [`serde_json::Value`] into a [`SheetSpec`].
pub fn parse_sheet_spec_value(root: &Json) -> Result<SheetSpec, String> {
    let obj = root
        .as_object()
        .ok_or_else(|| format!("expected a JSON object, got {}", json_type_name(root)))?;

    let size_val = obj.get("size").ok_or("missing `size`")?;
    let size = parse_size_json(size_val)?;

    let vps_val = obj.get("viewports").ok_or("missing `viewports`")?;
    let vp_items = vps_val
        .as_array()
        .ok_or_else(|| format!("`viewports` must be an array, got {}", json_type_name(vps_val)))?;
    let mut viewports = Vec::with_capacity(vp_items.len());
    for (i, item) in vp_items.iter().enumerate() {
        viewports.push(parse_viewport_json(item).map_err(|e| format!("viewports[{i}]: {e}"))?);
    }

    let title = match obj.get("title") {
        None => Vec::new(),
        Some(Json::Object(fields)) => {
            let mut out = Vec::with_capacity(fields.len());
            for (k, v) in fields {
                let s = v
                    .as_str()
                    .ok_or_else(|| format!("title.{k} must be a string, got {}", json_type_name(v)))?;
                out.push((k.clone(), s.to_string()));
            }
            out
        }
        Some(other) => return Err(format!("`title` must be an object, got {}", json_type_name(other))),
    };

    let tables = match obj.get("tables") {
        None => Vec::new(),
        Some(Json::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                out.push(parse_table_json(item).map_err(|e| format!("tables[{i}]: {e}"))?);
            }
            out
        }
        Some(other) => return Err(format!("`tables` must be an array, got {}", json_type_name(other))),
    };

    Ok(SheetSpec { size, viewports, title, tables })
}

fn json_type_name(v: &Json) -> &'static str {
    match v {
        Json::Null => "null",
        Json::Bool(_) => "boolean",
        Json::Number(_) => "number",
        Json::String(_) => "string",
        Json::Array(_) => "array",
        Json::Object(_) => "object",
    }
}

fn parse_size_json(v: &Json) -> Result<SheetSize, String> {
    match v {
        Json::String(name) => SheetSize::from_name(name)
            .ok_or_else(|| format!("unknown sheet size `{name}` (known: A0, A1, A2, A3, A4, or [w, h])")),
        Json::Array(arr) if arr.len() == 2 => {
            let w = as_positive_num_json(&arr[0], "size[0]")?;
            let h = as_positive_num_json(&arr[1], "size[1]")?;
            Ok(SheetSize::Custom(w, h))
        }
        Json::Array(arr) => Err(format!("`size` array must have 2 elements, got {}", arr.len())),
        other => Err(format!("`size` must be a string or [w, h], got {}", json_type_name(other))),
    }
}

fn parse_viewport_json(v: &Json) -> Result<ViewportSpec, String> {
    let obj = v
        .as_object()
        .ok_or_else(|| format!("expected an object, got {}", json_type_name(v)))?;
    let view = match obj.get("view").ok_or("missing `view`")? {
        Json::String(s) => s.clone(),
        other => return Err(format!("`view` must be a string, got {}", json_type_name(other))),
    };
    let scale = match obj.get("scale").ok_or("missing `scale`")? {
        Json::String(s) if s.eq_ignore_ascii_case("auto") => ViewportScale::Auto,
        Json::String(s) => {
            return Err(format!("unknown `scale` string `{s}` (expected positive number or \"auto\")"))
        }
        other => ViewportScale::Fixed(as_positive_num_json(other, "scale")?),
    };
    let title = match obj.get("title") {
        None => None,
        Some(Json::String(s)) => Some(s.clone()),
        Some(other) => return Err(format!("`title` must be a string, got {}", json_type_name(other))),
    };
    let x = as_num_json(obj.get("x").ok_or("missing `x`")?, "x")?;
    let y = as_num_json(obj.get("y").ok_or("missing `y`")?, "y")?;
    let w = as_positive_num_json(obj.get("w").ok_or("missing `w`")?, "w")?;
    let h = as_positive_num_json(obj.get("h").ok_or("missing `h`")?, "h")?;
    Ok(ViewportSpec { view, scale, title, x, y, w, h })
}

fn parse_table_json(v: &Json) -> Result<TableSpec, String> {
    let obj = v
        .as_object()
        .ok_or_else(|| format!("expected an object, got {}", json_type_name(v)))?;
    let src_name = match obj.get("source").ok_or("missing `source`")? {
        Json::String(s) => s.as_str(),
        other => return Err(format!("`source` must be a string, got {}", json_type_name(other))),
    };
    let source = TableSource::from_name(src_name).ok_or_else(|| {
        format!("unknown table source `{src_name}` (known: rooms, openings, boq, struct, mep, keynotes)")
    })?;
    let title = match obj.get("title") {
        None => None,
        Some(Json::String(s)) => Some(s.clone()),
        Some(other) => return Err(format!("`title` must be a string, got {}", json_type_name(other))),
    };
    let x = as_num_json(obj.get("x").ok_or("missing `x`")?, "x")?;
    let y = as_num_json(obj.get("y").ok_or("missing `y`")?, "y")?;
    let w = as_positive_num_json(obj.get("w").ok_or("missing `w`")?, "w")?;
    let h = as_positive_num_json(obj.get("h").ok_or("missing `h`")?, "h")?;
    let columns = match obj.get("columns") {
        None => None,
        Some(Json::Array(arr)) => {
            let mut cols = Vec::with_capacity(arr.len());
            for (i, c) in arr.iter().enumerate() {
                cols.push(cell_to_string(c).map_err(|e| format!("columns[{i}]: {e}"))?);
            }
            Some(cols)
        }
        Some(other) => return Err(format!("`columns` must be an array, got {}", json_type_name(other))),
    };
    let rows = match obj.get("rows") {
        None => None,
        Some(Json::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for (i, row) in arr.iter().enumerate() {
                let r_arr = row
                    .as_array()
                    .ok_or_else(|| format!("rows[{i}] must be an array, got {}", json_type_name(row)))?;
                let mut cells = Vec::with_capacity(r_arr.len());
                for (j, cell) in r_arr.iter().enumerate() {
                    cells.push(cell_to_string(cell).map_err(|e| format!("rows[{i}][{j}]: {e}"))?);
                }
                out.push(cells);
            }
            Some(out)
        }
        Some(other) => return Err(format!("`rows` must be an array, got {}", json_type_name(other))),
    };
    Ok(TableSpec { source, title, x, y, w, h, columns, rows })
}

fn cell_to_string(v: &Json) -> Result<String, String> {
    match v {
        Json::String(s) => Ok(s.clone()),
        Json::Number(n) => Ok(n.to_string()),
        Json::Bool(b) => Ok(b.to_string()),
        Json::Null => Ok(String::new()),
        other => Err(format!("cell must be string, number, bool, or null, got {}", json_type_name(other))),
    }
}

fn as_num_json(v: &Json, field: &str) -> Result<f64, String> {
    v.as_f64()
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("`{field}` must be a finite number, got {}", json_type_name(v)))
}

fn as_positive_num_json(v: &Json, field: &str) -> Result<f64, String> {
    let x = as_num_json(v, field)?;
    if x > 0.0 {
        Ok(x)
    } else {
        Err(format!("`{field}` must be positive, got {x}"))
    }
}

fn push_clipped_shape(
    out: &mut Vec<ClippedPrim>,
    entity: &str,
    shape: &Shape,
    to_sheet: &impl Fn(P2) -> P2,
    mm_per_m: f64,
    text_scale: f64,
    rect: ClipRect,
) {
    match shape {
        Shape::Lines(segs) => {
            let clipped = clip_segments(segs, to_sheet, rect);
            if !clipped.is_empty() {
                out.push(ClippedPrim::Lines {
                    entity: entity.to_string(),
                    segments: clipped,
                    dashed: false,
                });
            }
        }
        Shape::Region(rings) => {
            let sheet_rings: Vec<Vec<P2>> = rings
                .iter()
                .filter(|r| r.len() >= 3)
                .map(|r| r.iter().map(|&p| to_sheet(p)).collect())
                .collect();
            let clipped = clip_region(&sheet_rings, rect);
            let mut segs = Vec::new();
            for r in &clipped {
                for i in 0..r.len() {
                    segs.push([r[i], r[(i + 1) % r.len()]]);
                }
            }
            if !segs.is_empty() {
                out.push(ClippedPrim::Lines {
                    entity: entity.to_string(),
                    segments: segs,
                    dashed: false,
                });
            }
        }
        Shape::Arc { center, radius, start_angle, end_angle, dashed } => {
            push_clipped_arc(
                out,
                entity,
                to_sheet(*center),
                radius.abs() * mm_per_m,
                *start_angle,
                *end_angle,
                *dashed,
                rect,
            );
        }
        Shape::Circle { center, radius, fill } => {
            push_clipped_circle(out, entity, to_sheet(*center), radius.abs() * mm_per_m, fill.clone(), rect);
        }
        Shape::Fill { rings, color, .. } => {
            let sheet_rings: Vec<Vec<P2>> = rings
                .iter()
                .filter(|r| r.len() >= 3)
                .map(|r| r.iter().map(|&p| to_sheet(p)).collect())
                .collect();
            let clipped = clip_region(&sheet_rings, rect);
            if !clipped.is_empty() {
                out.push(ClippedPrim::Fill {
                    entity: entity.to_string(),
                    rings: clipped,
                    color: color.clone(),
                });
            }
        }
        Shape::Text { at, text, height_mm, anchor, rotation } => {
            let p = to_sheet(*at);
            if rect.contains(p) {
                out.push(ClippedPrim::Text {
                    entity: entity.to_string(),
                    at: p,
                    text: text.clone(),
                    height_mm: (*height_mm * text_scale).max(0.8),
                    anchor: *anchor,
                    rotation: *rotation,
                });
            }
        }
        Shape::Symbol { primitives, .. } => {
            let mut solid_segs = Vec::new();
            for sp in primitives {
                match sp {
                    SymbolPrim::Line([a, b]) => {
                        if let Some(s) = clip_segment(to_sheet(*a), to_sheet(*b), rect) {
                            solid_segs.push(s);
                        }
                    }
                    SymbolPrim::Arc { center, radius, start_angle, end_angle, dashed } => {
                        push_clipped_arc(
                            out,
                            entity,
                            to_sheet(*center),
                            radius.abs() * mm_per_m,
                            *start_angle,
                            *end_angle,
                            *dashed,
                            rect,
                        );
                    }
                    SymbolPrim::Circle { center, radius, fill } => {
                        push_clipped_circle(out, entity, to_sheet(*center), radius.abs() * mm_per_m, fill.clone(), rect);
                    }
                    SymbolPrim::Polygon { pts, filled } => {
                        let sheet_pts: Vec<P2> = pts.iter().map(|&p| to_sheet(p)).collect();
                        let clipped = clip_ring(&sheet_pts, rect);
                        if clipped.len() >= 3 {
                            out.push(ClippedPrim::Polygon {
                                entity: entity.to_string(),
                                pts: clipped,
                                filled: *filled,
                            });
                        }
                    }
                    SymbolPrim::Text { at, text, height_mm, anchor, rotation } => {
                        let p = to_sheet(*at);
                        if rect.contains(p) {
                            out.push(ClippedPrim::Text {
                                entity: entity.to_string(),
                                at: p,
                                text: text.clone(),
                                height_mm: (*height_mm * text_scale).max(0.8),
                                anchor: *anchor,
                                rotation: *rotation,
                            });
                        }
                    }
                }
            }
            if !solid_segs.is_empty() {
                out.push(ClippedPrim::Lines {
                    entity: entity.to_string(),
                    segments: solid_segs,
                    dashed: false,
                });
            }
        }
        Shape::Dimension { .. } | Shape::OffsetDimension { .. } => {}
    }
}

fn push_clipped_circle(
    out: &mut Vec<ClippedPrim>,
    entity: &str,
    center: P2,
    r: f64,
    fill: Option<String>,
    rect: ClipRect,
) {
    if !(r > 1e-5) {
        return;
    }
    const EPS: f64 = 1e-6;
    if center[0] - r >= rect.x0 - EPS
        && center[0] + r <= rect.x1 + EPS
        && center[1] - r >= rect.y0 - EPS
        && center[1] + r <= rect.y1 + EPS
    {
        out.push(ClippedPrim::Circle {
            entity: entity.to_string(),
            center,
            radius: r,
            fill,
        });
        return;
    }
    const N: usize = 36;
    let mut segs = Vec::new();
    for i in 0..N {
        let a0 = (i as f64 / N as f64) * std::f64::consts::TAU;
        let a1 = ((i + 1) as f64 / N as f64) * std::f64::consts::TAU;
        let p0 = [center[0] + r * a0.cos(), center[1] + r * a0.sin()];
        let p1 = [center[0] + r * a1.cos(), center[1] + r * a1.sin()];
        if let Some(s) = clip_segment(p0, p1, rect) {
            segs.push(s);
        }
    }
    if !segs.is_empty() {
        out.push(ClippedPrim::Lines {
            entity: entity.to_string(),
            segments: segs,
            dashed: false,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn push_clipped_arc(
    out: &mut Vec<ClippedPrim>,
    entity: &str,
    center: P2,
    r: f64,
    start_angle: f64,
    end_angle: f64,
    dashed: bool,
    rect: ClipRect,
) {
    if !(r > 1e-5) {
        return;
    }
    let sweep = end_angle - start_angle;
    if sweep.abs() >= std::f64::consts::TAU - 1e-5 {
        push_clipped_circle(out, entity, center, r, None, rect);
        return;
    }
    const N: usize = 24;
    let pts: Vec<P2> = (0..=N)
        .map(|i| {
            let a = start_angle + sweep * (i as f64 / N as f64);
            [center[0] + r * a.cos(), center[1] + r * a.sin()]
        })
        .collect();
    if pts.iter().all(|&p| rect.contains(p)) {
        out.push(ClippedPrim::Arc {
            entity: entity.to_string(),
            center,
            radius: r,
            start_angle,
            end_angle,
            dashed,
        });
        return;
    }
    let mut segs = Vec::new();
    for w in pts.windows(2) {
        if let Some(s) = clip_segment(w[0], w[1], rect) {
            segs.push(s);
        }
    }
    if !segs.is_empty() {
        out.push(ClippedPrim::Lines {
            entity: entity.to_string(),
            segments: segs,
            dashed,
        });
    }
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
    let rows = title_grid_rows(&sheet.title);
    if !rows.is_empty() {
        let inner_w = sheet.width - 2.0 * m;
        let inner_h = sheet.height - 2.0 * m;
        let row_count = rows.len();
        let tb_w = 160.0_f64.min(inner_w);
        let row_h = 8.0_f64.min(inner_h / row_count as f64);
        let tb_h = row_h * row_count as f64;
        let x0 = sheet.width - m - tb_w;
        let y0 = m;
        let x1 = x0 + tb_w;
        let y1 = y0 + tb_h;
        lines.push([[x0, y0], [x1, y0]]);
        lines.push([[x1, y0], [x1, y1]]);
        lines.push([[x1, y1], [x0, y1]]);
        lines.push([[x0, y1], [x0, y0]]);
        let key_fs = 1.45_f64.min(row_h * 0.22);
        let base_val_fs = TEXT.min(row_h * 0.40);
        let pad = 2.0_f64.min(tb_w * 0.04);
        for (i, row_cells) in rows.iter().enumerate() {
            let ry0 = y0 + tb_h - (i + 1) as f64 * row_h;
            let ry1 = ry0 + row_h;
            if i > 0 {
                lines.push([[x0, ry1], [x1, ry1]]);
            }
            let total_w: f64 = row_cells.iter().map(|(_, _, w)| *w).sum();
            let mut cx = x0;
            for (ci, (label, val, weight)) in row_cells.iter().enumerate() {
                let cw = if ci + 1 == row_cells.len() {
                    x1 - cx
                } else {
                    tb_w * (*weight / total_w)
                };
                if ci > 0 {
                    lines.push([[cx, ry0], [cx, ry1]]);
                }
                let avail_w = (cw - 2.0 * pad).max(1.0);
                let est_chars = val.chars().count().max(1) as f64;
                let max_fit_fs = avail_w / (est_chars * 0.56);
                let val_fs = base_val_fs.min(max_fit_fs).max(1.2_f64.min(base_val_fs));
                labels.push(([cx + pad, ry1 - key_fs * 1.15], key_fs, label.clone()));
                values.push(([cx + pad, ry0 + (row_h - val_fs) * 0.32], val_fs, val.clone()));
                cx += cw;
            }
        }
    }
    TitleLayout { border, lines, labels, values }
}

fn format_scale_denom(denom: f64) -> String {
    if (denom - denom.round()).abs() < 1e-6 {
        format!("{:.0}", denom.round())
    } else {
        let s = format!("{denom:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn nice_scale_bar_m(max_m: f64) -> f64 {
    const NICE: &[f64] = &[0.5, 1.0, 2.0, 4.0, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 500.0, 1000.0];
    if let Some(&v) = NICE.iter().rev().find(|&&v| v <= max_m) {
        return v;
    }
    if max_m <= 0.0 || !max_m.is_finite() {
        return 1.0;
    }
    let exp = max_m.log10().floor();
    10.0_f64.powf(exp)
}

fn format_bar_len(val: f64) -> String {
    if (val - val.round()).abs() < 1e-6 {
        format!("{:.0}", val.round())
    } else {
        let s = format!("{val:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

struct ViewportChrome {
    divider: [P2; 2],
    title_pos: P2,
    title_fs: f64,
    title_text: String,
    scale_pos: P2,
    scale_fs: f64,
    scale_text: String,
    /// `(rect [x, y, w, h], filled)` segments in sheet mm (y up).
    bar_rects: Vec<([f64; 4], bool)>,
    bar_labels: Vec<(P2, f64, String)>,
}

fn viewport_chrome(vp: &ComposedViewport) -> ViewportChrome {
    let bar_h = title_bar_height(vp.h);
    let pad = 2.5_f64.min(vp.w * 0.04);
    let divider = [[vp.x, vp.y + bar_h], [vp.x + vp.w, vp.y + bar_h]];

    let title_fs = 2.8_f64.min(bar_h * 0.36);
    let scale_fs = 2.1_f64.min(bar_h * 0.28);
    let title_pos = [vp.x + pad, vp.y + bar_h - title_fs * 1.25];
    let scale_pos = [vp.x + pad, vp.y + (bar_h - title_fs * 1.25 - scale_fs).max(0.5) * 0.45 + 0.5];
    let scale_text = format!("1:{}", format_scale_denom(vp.scale));

    let max_bar_mm = (vp.w * 0.35).clamp(12.0, 50.0).min((vp.w - 2.0 * pad).max(4.0));
    let total_m = nice_scale_bar_m(max_bar_mm * vp.scale / 1000.0);
    let bar_w = (total_m * 1000.0 / vp.scale).clamp(4.0, max_bar_mm);
    let seg_w = bar_w / 4.0;
    let bar_t = 1.6_f64.min(bar_h * 0.22);
    let bx0 = vp.x + vp.w - pad - bar_w;
    let by0 = vp.y + (bar_h - bar_t) * 0.62;
    let bar_rects = (0..4)
        .map(|i| ([bx0 + i as f64 * seg_w, by0, seg_w, bar_t], i % 2 == 0))
        .collect();
    let label_fs = 1.6_f64.min(bar_h * 0.22);
    let ly = (by0 - label_fs * 1.15).max(vp.y + 0.6);
    let bar_labels = vec![
        ([bx0, ly], label_fs, "0".into()),
        ([bx0 + bar_w * 0.5, ly], label_fs, format_bar_len(total_m * 0.5)),
        ([bx0 + bar_w, ly], label_fs, format!("{} m", format_bar_len(total_m))),
    ];

    ViewportChrome {
        divider,
        title_pos,
        title_fs,
        title_text: vp.title.clone(),
        scale_pos,
        scale_fs,
        scale_text,
        bar_rects,
        bar_labels,
    }
}

struct NorthArrow {
    center: P2,
    radius: f64,
    arrow_left: [P2; 3],
    arrow_right: [P2; 3],
    axis: [P2; 2],
    label_pos: P2,
    label_fs: f64,
}

fn has_plan_viewport(sheet: &Sheet) -> bool {
    sheet.viewports.iter().any(|vp| {
        let v = vp.view.trim_start();
        v.len() >= 5 && v[..5].eq_ignore_ascii_case("plan:")
    })
}

fn north_arrow(sheet: &Sheet) -> Option<NorthArrow> {
    if !has_plan_viewport(sheet) || sheet.width < 60.0 || sheet.height < 60.0 {
        return None;
    }
    let m = if sheet.width > 30.0 && sheet.height > 30.0 { 10.0 } else { 0.0 };
    let r = 7.5_f64;
    let tb_top = title_block_rect(sheet.width, sheet.height, &sheet.title).map(|tb| tb[3]).unwrap_or(m);
    let mut cx = sheet.width - m - r - 4.0;
    let mut cy = tb_top + r + 8.0;
    if cy + r + 5.0 > sheet.height - m {
        return None;
    }
    let overlaps_table = |px: f64, py: f64| -> bool {
        let bx0 = px - r - 2.0;
        let by0 = py - r - 2.0;
        let bx1 = px + r + 2.0;
        let by1 = py + r + 4.5;
        sheet.tables.iter().any(|t| bx0 < t.x + t.w && bx1 > t.x && by0 < t.y + t.h && by1 > t.y)
    };
    if overlaps_table(cx, cy) {
        if let Some(vp) = sheet
            .viewports
            .iter()
            .filter(|vp| {
                let v = vp.view.trim_start();
                v.len() >= 5 && v[..5].eq_ignore_ascii_case("plan:")
            })
            .max_by(|a, b| (a.x + a.w).total_cmp(&(b.x + b.w)))
        {
            let fx = vp.x + vp.w - r - 6.0;
            let fy = vp.y + vp.h - r - 8.0;
            if !overlaps_table(fx, fy) && fx - r >= m && fy + r + 4.5 <= sheet.height - m {
                cx = fx;
                cy = fy;
            }
        }
    }
    // 0 rad = +y north, rotated CCW by `true_north_angle`.
    let theta = sheet.true_north_angle;
    let n = [-theta.sin(), theta.cos()];
    let e = [theta.cos(), theta.sin()];
    let pt = |dn: f64, de: f64| -> P2 { [cx + n[0] * dn + e[0] * de, cy + n[1] * dn + e[1] * de] };
    let tip = pt(r, 0.0);
    let notch = pt(-r * 0.25, 0.0);
    let left = pt(-r * 0.58, -r * 0.44);
    let right = pt(-r * 0.58, r * 0.44);
    let label_pos = pt(r + 2.6, 0.0);
    Some(NorthArrow {
        center: [cx, cy],
        radius: r,
        arrow_left: [tip, left, notch],
        arrow_right: [tip, right, notch],
        axis: [pt(-r, 0.0), pt(r, 0.0)],
        label_pos,
        label_fs: 2.6,
    })
}

// ------------------------------------------------------------------ schedule table layout

struct TableCell {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    text: String,
    fs: f64,
    align_right: bool,
    is_header: bool,
}

struct TableLayout {
    /// `(rect [x, y, w, h], gray_0_to_1)` background fills drawn before strokes/text.
    fills: Vec<([f64; 4], f64)>,
    /// Border and grid line segments in sheet mm (y up).
    lines: Vec<[P2; 2]>,
    /// Title bar text `(pos, fs, text)`.
    title: (P2, f64, String),
    /// Header and data cell texts.
    cells: Vec<TableCell>,
}

fn is_numeric_cell(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t == "-" {
        return false;
    }
    let first = t.chars().next().unwrap();
    (first.is_ascii_digit() || first == '-' || first == '+') && t.chars().any(|c| c.is_ascii_digit())
}

fn truncate_to_fit(text: &str, max_w: f64, fs: f64) -> String {
    let char_w = (fs * 0.55).max(0.2);
    let max_chars = (max_w / char_w).floor() as usize;
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars <= 2 {
        return text.chars().take(max_chars.max(1)).collect();
    }
    let mut s: String = text.chars().take(max_chars - 1).collect();
    s.push('…');
    s
}

fn build_table_layout(tbl: &ComposedTable) -> TableLayout {
    let (x0, y0, w, h) = (tbl.x, tbl.y, tbl.w, tbl.h);
    let (x1, y1) = (x0 + w, y0 + h);
    let title_h = 6.2_f64.min(h * 0.35);
    let hdr_h = 5.2_f64.min((h - title_h).max(0.0) * 0.45);
    let body_h = (h - title_h - hdr_h).max(0.0);

    let mut fills = Vec::new();
    let mut lines = Vec::new();
    let mut cells = Vec::new();

    // Title & header shading.
    fills.push(([x0, y1 - title_h, w, title_h], 0.90));
    if hdr_h > 0.5 {
        fills.push(([x0, y1 - title_h - hdr_h, w, hdr_h], 0.95));
    }

    // Determine column count and proportional widths.
    let n_cols = tbl
        .columns
        .len()
        .max(tbl.rows.iter().map(Vec::len).max().unwrap_or(0))
        .max(1);
    let headers: Vec<String> = (0..n_cols)
        .map(|ci| tbl.columns.get(ci).cloned().unwrap_or_default())
        .collect();

    let mut col_weights = vec![4.0_f64; n_cols];
    for (ci, hdr) in headers.iter().enumerate() {
        col_weights[ci] = col_weights[ci].max(hdr.chars().count() as f64 * 1.1 + 2.0);
    }
    for row in &tbl.rows {
        for (ci, val) in row.iter().enumerate().take(n_cols) {
            col_weights[ci] = col_weights[ci].max(val.chars().count().min(28) as f64 + 2.0);
        }
    }
    let total_weight: f64 = col_weights.iter().sum::<f64>().max(1.0);
    let col_widths: Vec<f64> = col_weights.iter().map(|cw| w * (cw / total_weight)).collect();
    let mut col_xs = Vec::with_capacity(n_cols + 1);
    let mut acc = x0;
    for cw in &col_widths {
        col_xs.push(acc);
        acc += cw;
    }
    col_xs.push(x1);

    // Determine numeric (right-aligned) columns.
    let col_right: Vec<bool> = (0..n_cols)
        .map(|ci| {
            let mut saw_value = false;
            for row in &tbl.rows {
                if let Some(v) = row.get(ci) {
                    let trimmed = v.trim();
                    if !trimmed.is_empty() && trimmed != "-" {
                        saw_value = true;
                        if !is_numeric_cell(trimmed) {
                            return false;
                        }
                    }
                }
            }
            saw_value
        })
        .collect();

    let pad = 1.4_f64.min(w * 0.02);
    let title_fs = 2.4_f64.min(title_h * 0.45);
    let title_text = truncate_to_fit(&tbl.title, (w - 2.0 * pad).max(1.0), title_fs);
    let title = ([x0 + pad, y1 - title_h + (title_h - title_fs) * 0.35], title_fs, title_text);

    // Header cells.
    let hdr_y0 = y1 - title_h - hdr_h;
    if hdr_h > 0.5 {
        let base_hdr_fs = 1.85_f64.min(hdr_h * 0.40);
        for ci in 0..n_cols {
            let cx = col_xs[ci];
            let cw = col_xs[ci + 1] - cx;
            let avail = (cw - 2.0 * pad).max(1.0);
            let raw = &headers[ci];
            let fit = if raw.is_empty() {
                base_hdr_fs
            } else {
                base_hdr_fs.min(avail / (raw.chars().count() as f64 * 0.56)).max(1.1_f64.min(base_hdr_fs))
            };
            cells.push(TableCell {
                x: cx,
                y: hdr_y0,
                w: cw,
                h: hdr_h,
                text: truncate_to_fit(raw, avail, fit),
                fs: fit,
                align_right: col_right[ci],
                is_header: true,
            });
        }
    }

    // Body rows.
    let row_count = tbl.rows.len();
    let max_fit_rows = if body_h > 0.5 { (body_h / 2.8).floor().max(1.0) as usize } else { 0 };
    let draw_rows = row_count.min(max_fit_rows);
    let row_h = if draw_rows > 0 {
        4.6_f64.min(body_h / draw_rows as f64)
    } else {
        0.0
    };
    let grid_bottom = if draw_rows > 0 {
        (hdr_y0 - draw_rows as f64 * row_h).max(y0)
    } else {
        y0
    };
    for ri in 0..draw_rows {
        let ry1 = hdr_y0 - ri as f64 * row_h;
        let ry0 = ry1 - row_h;
        if ri % 2 == 1 {
            fills.push(([x0, ry0, w, row_h], 0.98));
        }
        let base_fs = 1.75_f64.min(row_h * 0.42);
        let row = &tbl.rows[ri];
        for ci in 0..n_cols {
            let cx = col_xs[ci];
            let cw = col_xs[ci + 1] - cx;
            let avail = (cw - 2.0 * pad).max(1.0);
            let raw = row.get(ci).map(String::as_str).unwrap_or("");
            let fit = if raw.is_empty() {
                base_fs
            } else {
                base_fs.min(avail / (raw.chars().count() as f64 * 0.55)).max(1.1_f64.min(base_fs))
            };
            cells.push(TableCell {
                x: cx,
                y: ry0,
                w: cw,
                h: row_h,
                text: truncate_to_fit(raw, avail, fit),
                fs: fit,
                align_right: col_right[ci],
                is_header: false,
            });
        }
        lines.push([[x0, ry0], [x1, ry0]]);
    }

    // Outer frame and internal borders.
    lines.push([[x0, y0], [x1, y0]]);
    lines.push([[x1, y0], [x1, y1]]);
    lines.push([[x1, y1], [x0, y1]]);
    lines.push([[x0, y1], [x0, y0]]);
    lines.push([[x0, y1 - title_h], [x1, y1 - title_h]]);
    if hdr_h > 0.5 {
        lines.push([[x0, hdr_y0], [x1, hdr_y0]]);
    }
    for ci in 1..n_cols {
        lines.push([[col_xs[ci], y1 - title_h], [col_xs[ci], grid_bottom]]);
    }

    TableLayout { fills, lines, title, cells }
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
            let dash = if layer.dashed() {
                " stroke-dasharray=\"2.16 0.54\""
            } else if layer.dash_dot() {
                " stroke-dasharray=\"3.12 0.39 0.13 0.39\""
            } else {
                ""
            };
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
                Layer::Grid | Layer::Symbol | Layer::Annotation => {
                    let prims = match layer {
                        Layer::Grid => &vp.grid_prims,
                        Layer::Symbol => &vp.symbol_prims,
                        Layer::Annotation => &vp.annotation_prims,
                        _ => unreachable!(),
                    };
                    write_sheet_svg_prims(&mut body, prims, h, &sw, dash);
                }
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
        let ch = viewport_chrome(vp);
        let _ = writeln!(
            s,
            "<path stroke-width=\"{ann_sw}\" d=\"{}\"/>",
            svg_segs(&[ch.divider], h),
        );
        let _ = writeln!(
            s,
            "<text x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" fill=\"#000\" stroke=\"none\">{}</text>",
            num(ch.title_pos[0]),
            num(h - ch.title_pos[1]),
            num(ch.title_fs),
            escape_xml(&ch.title_text),
        );
        let _ = writeln!(
            s,
            "<text x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" fill=\"#000\" stroke=\"none\">{}</text>",
            num(ch.scale_pos[0]),
            num(h - ch.scale_pos[1]),
            num(ch.scale_fs),
            escape_xml(&ch.scale_text),
        );
        for ([bx, by, bw, bh], filled) in &ch.bar_rects {
            let fill = if *filled { "#000" } else { "none" };
            let _ = writeln!(
                s,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{fill}\" stroke-width=\"{ann_sw}\"/>",
                num(*bx),
                num(h - (*by + *bh)),
                num(*bw),
                num(*bh),
            );
        }
        for (i, (p, fs, txt)) in ch.bar_labels.iter().enumerate() {
            let anchor = match i {
                0 => "start",
                1 => "middle",
                _ => "end",
            };
            let _ = writeln!(
                s,
                "<text x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" text-anchor=\"{anchor}\" fill=\"#000\" stroke=\"none\">{}</text>",
                num(p[0]),
                num(h - p[1]),
                num(*fs),
                escape_xml(txt),
            );
        }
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
    for tbl in &sheet.tables {
        let lay = build_table_layout(tbl);
        let pad = 1.4_f64.min(tbl.w * 0.02);
        let _ = writeln!(
            s,
            "<g id=\"table-{}\" data-table-source=\"{}\">",
            tbl.index,
            tbl.source.as_str()
        );
        for ([rx, ry, rw, rh], gray) in &lay.fills {
            let byte = (gray.clamp(0.0, 1.0) * 255.0).round() as u8;
            let _ = writeln!(
                s,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"#{byte:02x}{byte:02x}{byte:02x}\" stroke=\"none\"/>",
                num(*rx),
                num(h - (*ry + *rh)),
                num(*rw),
                num(*rh),
            );
        }
        if !lay.lines.is_empty() {
            let _ = writeln!(s, "<path stroke-width=\"{ann_sw}\" d=\"{}\"/>", svg_segs(&lay.lines, h));
        }
        let (tp, tfs, ttxt) = &lay.title;
        let _ = writeln!(
            s,
            "<text x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" font-weight=\"bold\" fill=\"#000\" stroke=\"none\">{}</text>",
            num(tp[0]),
            num(h - tp[1]),
            num(*tfs),
            escape_xml(ttxt),
        );
        for cell in &lay.cells {
            if cell.text.is_empty() {
                continue;
            }
            let (tx, anchor) = if cell.align_right {
                (cell.x + cell.w - pad, "end")
            } else {
                (cell.x + pad, "start")
            };
            let ty = cell.y + (cell.h - cell.fs) * 0.35;
            let weight = if cell.is_header { " font-weight=\"bold\"" } else { "" };
            let _ = writeln!(
                s,
                "<text x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" text-anchor=\"{anchor}\"{weight} fill=\"#000\" stroke=\"none\">{}</text>",
                num(tx),
                num(h - ty),
                num(cell.fs),
                escape_xml(&cell.text),
            );
        }
        s.push_str("</g>\n");
    }
    s.push_str("</g>\n");
    if let Some(na) = north_arrow(sheet) {
        let sym_sw = num(Layer::Symbol.width());
        let _ = writeln!(
            s,
            "<g id=\"sheet-SYMBOL\" data-layer=\"SYMBOL\" class=\"layer-SYMBOL\" data-north-angle=\"{}\" fill=\"none\" stroke=\"#000\" stroke-linecap=\"round\" stroke-linejoin=\"round\">",
            num(sheet.true_north_angle),
        );
        let _ = writeln!(
            s,
            "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" stroke-width=\"{sym_sw}\"/>",
            num(na.center[0]),
            num(h - na.center[1]),
            num(na.radius),
        );
        let _ = writeln!(s, "<path stroke-width=\"{sym_sw}\" d=\"{}\"/>", svg_segs(&[na.axis], h));
        let pts_l: String = na.arrow_left.iter().map(|p| format!("{},{}", num(p[0]), num(h - p[1]))).collect::<Vec<_>>().join(" ");
        let pts_r: String = na.arrow_right.iter().map(|p| format!("{},{}", num(p[0]), num(h - p[1]))).collect::<Vec<_>>().join(" ");
        let _ = writeln!(s, "<polygon points=\"{pts_l}\" fill=\"#000\" stroke-width=\"{sym_sw}\"/>");
        let _ = writeln!(s, "<polygon points=\"{pts_r}\" fill=\"none\" stroke-width=\"{sym_sw}\"/>");
        let _ = writeln!(
            s,
            "<text x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" text-anchor=\"middle\" dominant-baseline=\"central\" fill=\"#000\" stroke=\"none\">N</text>",
            num(na.label_pos[0]),
            num(h - na.label_pos[1]),
            num(na.label_fs),
        );
        s.push_str("</g>\n");
    }
    s.push_str("</svg>\n");
    s
}

fn write_sheet_svg_prims(body: &mut String, prims: &[ClippedPrim], h: f64, sw: &str, layer_dash: &str) {
    let ea = |ent: &str| {
        if ent.is_empty() {
            String::new()
        } else {
            format!(" data-entity=\"{}\"", escape_xml(ent))
        }
    };
    for p in prims {
        match p {
            ClippedPrim::Lines { entity, segments, dashed } => {
                if segments.is_empty() {
                    continue;
                }
                let dash = if *dashed { " stroke-dasharray=\"2.16 0.54\"" } else { layer_dash };
                let d = svg_segs(segments, h);
                let _ = writeln!(body, "<path{} stroke-width=\"{sw}\"{dash} d=\"{d}\"/>", ea(entity));
            }
            ClippedPrim::Arc { entity, center, radius, start_angle, end_angle, dashed } => {
                let r = radius.abs();
                if !(r > 1e-5) {
                    continue;
                }
                let dash = if *dashed { " stroke-dasharray=\"2.16 0.54\"" } else { "" };
                let sweep = end_angle - start_angle;
                if sweep.abs() >= std::f64::consts::TAU - 1e-5 {
                    let _ = writeln!(
                        body,
                        "<circle{} stroke-width=\"{sw}\" cx=\"{}\" cy=\"{}\" r=\"{}\"/>",
                        ea(entity),
                        num(center[0]),
                        num(h - center[1]),
                        num(r),
                    );
                } else {
                    let p0 = [center[0] + r * start_angle.cos(), center[1] + r * start_angle.sin()];
                    let p1 = [center[0] + r * end_angle.cos(), center[1] + r * end_angle.sin()];
                    let large_arc = if sweep.abs() > std::f64::consts::PI { 1 } else { 0 };
                    let sweep_flag = if sweep >= 0.0 { 0 } else { 1 };
                    let _ = writeln!(
                        body,
                        "<path{} stroke-width=\"{sw}\"{dash} d=\"M{} {} A{} {} 0 {large_arc} {sweep_flag} {} {}\"/>",
                        ea(entity),
                        num(p0[0]),
                        num(h - p0[1]),
                        num(r),
                        num(r),
                        num(p1[0]),
                        num(h - p1[1]),
                    );
                }
            }
            ClippedPrim::Circle { entity, center, radius, fill } => {
                let r = radius.abs();
                if !(r > 1e-5) {
                    continue;
                }
                let fill_attr = match fill {
                    Some(col) => format!(" fill=\"{}\"", escape_xml(col)),
                    None => String::new(),
                };
                let _ = writeln!(
                    body,
                    "<circle{} stroke-width=\"{sw}\"{fill_attr} cx=\"{}\" cy=\"{}\" r=\"{}\"/>",
                    ea(entity),
                    num(center[0]),
                    num(h - center[1]),
                    num(r),
                );
            }
            ClippedPrim::Polygon { entity, pts, filled } => {
                if pts.len() < 3 {
                    continue;
                }
                let mut d = String::new();
                for (i, pt) in pts.iter().enumerate() {
                    let _ = write!(d, "{}{} {} ", if i == 0 { "M" } else { "L" }, num(pt[0]), num(h - pt[1]));
                }
                d.push('Z');
                let fill_attr = if *filled { " fill=\"#000\"" } else { "" };
                let _ = writeln!(body, "<path{} stroke-width=\"{sw}\"{fill_attr} d=\"{d}\"/>", ea(entity));
            }
            ClippedPrim::Fill { entity, rings, color } => {
                let mut d = String::new();
                for ring in rings {
                    if ring.len() < 3 {
                        continue;
                    }
                    for (i, pt) in ring.iter().enumerate() {
                        let _ = write!(d, "{}{} {} ", if i == 0 { "M" } else { "L" }, num(pt[0]), num(h - pt[1]));
                    }
                    d.push_str("Z ");
                }
                if !d.is_empty() {
                    let fill_col = color.as_deref().unwrap_or("#d9d9d9");
                    let _ = writeln!(
                        body,
                        "<path{} stroke-width=\"{sw}\" fill=\"{}\" fill-rule=\"evenodd\" d=\"{}\"/>",
                        ea(entity),
                        escape_xml(fill_col),
                        d.trim_end(),
                    );
                }
            }
            ClippedPrim::Text { entity, at, text, height_mm, anchor, rotation } => {
                let svg_anchor = match anchor {
                    TextAnchor::Left => "start",
                    TextAnchor::Center => "middle",
                    TextAnchor::Right => "end",
                };
                let (x, y) = (at[0], h - at[1]);
                let rot_attr = if rotation.abs() > 1e-6 {
                    format!(" transform=\"rotate({} {} {})\"", num(-rotation.to_degrees()), num(x), num(y))
                } else {
                    String::new()
                };
                let _ = writeln!(
                    body,
                    "<text{} x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" text-anchor=\"{svg_anchor}\" dominant-baseline=\"central\"{rot_attr} fill=\"#000\" stroke=\"none\">{}</text>",
                    ea(entity),
                    num(x),
                    num(y),
                    num(*height_mm),
                    escape_xml(text),
                );
            }
        }
    }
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
                Layer::Grid | Layer::Symbol | Layer::Annotation => {
                    let prims = match layer {
                        Layer::Grid => &vp.grid_prims,
                        Layer::Symbol => &vp.symbol_prims,
                        Layer::Annotation => &vp.annotation_prims,
                        _ => unreachable!(),
                    };
                    write_sheet_pdf_prims(&mut body, prims, layer);
                }
            }
            if !body.is_empty() {
                let _ = writeln!(c, "/OC /{} BDC", layer.name());
                let _ = writeln!(c, "q 0 G 0 g 1 J 1 j {} w", num(layer.width() * PT));
                if layer.dashed() {
                    let d = layer.width();
                    let _ = writeln!(c, "[{} {}] 0 d", num(12.0 * d * PT), num(3.0 * d * PT));
                } else if layer.dash_dot() {
                    let gd = layer.width();
                    let _ = writeln!(
                        c,
                        "[{} {} {} {}] 0 d",
                        num(24.0 * gd * PT),
                        num(4.0 * gd * PT),
                        num(1.0 * gd * PT),
                        num(4.0 * gd * PT)
                    );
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
        let ch = viewport_chrome(vp);
        pdf_segs(&mut c, &[ch.divider]);
        let _ = writeln!(
            c,
            "BT /F1 {} Tf {} {} Td ({}) Tj ET",
            num(ch.title_fs * PT),
            num(ch.title_pos[0] * PT),
            num(ch.title_pos[1] * PT),
            pdf_string(&ch.title_text),
        );
        let _ = writeln!(
            c,
            "BT /F1 {} Tf {} {} Td ({}) Tj ET",
            num(ch.scale_fs * PT),
            num(ch.scale_pos[0] * PT),
            num(ch.scale_pos[1] * PT),
            pdf_string(&ch.scale_text),
        );
        for ([bx, by, bw, bh], filled) in &ch.bar_rects {
            let op = if *filled { "B" } else { "S" };
            let _ = writeln!(c, "{} {} {} {} re {op}", num(*bx * PT), num(*by * PT), num(*bw * PT), num(*bh * PT));
        }
        for (i, (p, fs, txt)) in ch.bar_labels.iter().enumerate() {
            let sz = *fs * PT;
            let tw = text_width(txt) * sz;
            let x = match i {
                0 => p[0] * PT,
                1 => p[0] * PT - tw * 0.5,
                _ => p[0] * PT - tw,
            };
            let _ = writeln!(c, "BT /F1 {} Tf {} {} Td ({}) Tj ET", num(sz), num(x), num(p[1] * PT), pdf_string(txt));
        }
    }
    pdf_segs(&mut c, &tl.lines);
    for (p, fs, txt) in &tl.labels {
        let _ = writeln!(c, "BT /F1 {} Tf {} {} Td ({}) Tj ET", num(*fs * PT), num(p[0] * PT), num(p[1] * PT), pdf_string(txt));
    }
    for (p, fs, txt) in &tl.values {
        let _ = writeln!(c, "BT /F1 {} Tf {} {} Td ({}) Tj ET", num(*fs * PT), num(p[0] * PT), num(p[1] * PT), pdf_string(txt));
    }
    for tbl in &sheet.tables {
        let lay = build_table_layout(tbl);
        let pad = 1.4_f64.min(tbl.w * 0.02);
        for ([rx, ry, rw, rh], gray) in &lay.fills {
            let _ = writeln!(
                c,
                "q {} g {} {} {} {} re f Q",
                num(*gray),
                num(*rx * PT),
                num(*ry * PT),
                num(*rw * PT),
                num(*rh * PT),
            );
        }
        pdf_segs(&mut c, &lay.lines);
        let (tp, tfs, ttxt) = &lay.title;
        let _ = writeln!(
            c,
            "BT /F1 {} Tf {} {} Td ({}) Tj ET",
            num(*tfs * PT),
            num(tp[0] * PT),
            num(tp[1] * PT),
            pdf_string(ttxt),
        );
        for cell in &lay.cells {
            if cell.text.is_empty() {
                continue;
            }
            let sz = cell.fs * PT;
            let x = if cell.align_right {
                (cell.x + cell.w - pad) * PT - text_width(&cell.text) * sz
            } else {
                (cell.x + pad) * PT
            };
            let y = (cell.y + (cell.h - cell.fs) * 0.35) * PT;
            let _ = writeln!(c, "BT /F1 {} Tf {} {} Td ({}) Tj ET", num(sz), num(x), num(y), pdf_string(&cell.text));
        }
    }
    c.push_str("Q\nEMC\n");

    if let Some(na) = north_arrow(sheet) {
        let _ = writeln!(c, "/OC /SYMBOL BDC\nq 0 G 0 g 1 J 1 j {} w", num(Layer::Symbol.width() * PT));
        // Approximate circle with 48 segments.
        const N_SEG: usize = 48;
        for i in 0..N_SEG {
            let a = (i as f64 / N_SEG as f64) * std::f64::consts::TAU;
            let x = (na.center[0] + na.radius * a.cos()) * PT;
            let y = (na.center[1] + na.radius * a.sin()) * PT;
            let _ = writeln!(c, "{} {} {}", num(x), num(y), if i == 0 { "m" } else { "l" });
        }
        c.push_str("h S\n");
        pdf_segs(&mut c, &[na.axis]);
        // Filled left half of arrow.
        for (i, p) in na.arrow_left.iter().enumerate() {
            let _ = writeln!(c, "{} {} {}", num(p[0] * PT), num(p[1] * PT), if i == 0 { "m" } else { "l" });
        }
        c.push_str("h B\n");
        // Stroked right half of arrow.
        for (i, p) in na.arrow_right.iter().enumerate() {
            let _ = writeln!(c, "{} {} {}", num(p[0] * PT), num(p[1] * PT), if i == 0 { "m" } else { "l" });
        }
        c.push_str("h S\n");
        let sz = na.label_fs * PT;
        let x = na.label_pos[0] * PT - text_width("N") * sz * 0.5;
        let y = na.label_pos[1] * PT - sz * 0.35;
        let _ = writeln!(c, "BT /F1 {} Tf {} {} Td (N) Tj ET", num(sz), num(x), num(y));
        c.push_str("Q\nEMC\n");
    }

    build_pdf(sheet.width, sheet.height, &c)
}

fn write_sheet_pdf_prims(body: &mut String, prims: &[ClippedPrim], layer: Layer) {
    for p in prims {
        match p {
            ClippedPrim::Lines { segments, dashed, .. } => {
                if *dashed && !layer.dashed() {
                    let d = layer.width();
                    let _ = writeln!(body, "q [{} {}] 0 d", num(12.0 * d * PT), num(3.0 * d * PT));
                    pdf_segs(body, segments);
                    body.push_str("Q\n");
                } else {
                    pdf_segs(body, segments);
                }
            }
            ClippedPrim::Arc { center, radius, start_angle, end_angle, dashed, .. } => {
                write_pdf_arc(body, [center[0] * PT, center[1] * PT], radius.abs() * PT, *start_angle, *end_angle, *dashed, layer);
            }
            ClippedPrim::Circle { center, radius, .. } => {
                write_pdf_circle(body, [center[0] * PT, center[1] * PT], radius.abs() * PT, layer.dash_dot());
            }
            ClippedPrim::Polygon { pts, filled, .. } => {
                if pts.len() < 3 {
                    continue;
                }
                if layer.dash_dot() {
                    body.push_str("q [] 0 d\n");
                }
                for (i, pt) in pts.iter().enumerate() {
                    let _ = writeln!(body, "{} {} {}", num(pt[0] * PT), num(pt[1] * PT), if i == 0 { "m" } else { "l" });
                }
                body.push_str(if *filled { "h B\n" } else { "h S\n" });
                if layer.dash_dot() {
                    body.push_str("Q\n");
                }
            }
            ClippedPrim::Fill { rings, .. } => {
                let mut any = false;
                for ring in rings {
                    if ring.len() < 3 {
                        continue;
                    }
                    for (i, pt) in ring.iter().enumerate() {
                        let _ = writeln!(body, "{} {} {}", num(pt[0] * PT), num(pt[1] * PT), if i == 0 { "m" } else { "l" });
                    }
                    body.push_str("h\n");
                    any = true;
                }
                if any {
                    body.push_str("q 0.85 g f* Q\n");
                }
            }
            ClippedPrim::Text { at, text, height_mm, anchor, rotation, .. } => {
                write_pdf_text(body, [at[0] * PT, at[1] * PT], text, *height_mm * PT, *anchor, *rotation);
            }
        }
    }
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
            emit_sheet_dxf_prims(body, fx, Layer::Grid, &vp.grid_prims);
            emit_sheet_dxf_prims(body, fx, Layer::Symbol, &vp.symbol_prims);
            emit_sheet_dxf_prims(body, fx, Layer::Annotation, &vp.annotation_prims);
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
            let ch = viewport_chrome(vp);
            line_plain(body, fx, Layer::Annotation, ch.divider[0], ch.divider[1]);
            for (p, fs, txt) in [(&ch.title_pos, ch.title_fs, &ch.title_text), (&ch.scale_pos, ch.scale_fs, &ch.scale_text)] {
                entity_head(body, fx, "MTEXT", Layer::Annotation, "AcDbMText");
                body.point(10, *p);
                body.f(40, fs);
                body.f(41, 0.0);
                body.g(71, 7); // bottom left
                body.g(72, 1);
                body.g(1, mtext(txt));
                body.g(7, "Standard");
            }
            for ([bx, by, bw, bh], filled) in &ch.bar_rects {
                let rpts = [[*bx, *by], [*bx + *bw, *by], [*bx + *bw, *by + *bh], [*bx, *by + *bh]];
                for i in 0..4 {
                    line_plain(body, fx, Layer::Annotation, rpts[i], rpts[(i + 1) % 4]);
                }
                if *filled {
                    entity_head(body, fx, "SOLID", Layer::Annotation, "AcDbTrace");
                    body.point(10, rpts[0]);
                    body.point(11, rpts[1]);
                    body.point(12, rpts[3]);
                    body.point(13, rpts[2]);
                }
            }
            for (i, (p, fs, txt)) in ch.bar_labels.iter().enumerate() {
                let attach = match i {
                    0 => 7, // bottom left
                    1 => 8, // bottom center
                    _ => 9, // bottom right
                };
                entity_head(body, fx, "MTEXT", Layer::Annotation, "AcDbMText");
                body.point(10, *p);
                body.f(40, *fs);
                body.f(41, 0.0);
                body.g(71, attach);
                body.g(72, 1);
                body.g(1, mtext(txt));
                body.g(7, "Standard");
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
        for tbl in &sheet.tables {
            let lay = build_table_layout(tbl);
            let pad = 1.4_f64.min(tbl.w * 0.02);
            for [a, b] in &lay.lines {
                line_plain(body, fx, Layer::Annotation, *a, *b);
            }
            let (tp, tfs, ttxt) = &lay.title;
            entity_head(body, fx, "MTEXT", Layer::Annotation, "AcDbMText");
            body.point(10, *tp);
            body.f(40, *tfs);
            body.f(41, 0.0);
            body.g(71, 7); // bottom left
            body.g(72, 1);
            body.g(1, mtext(ttxt));
            body.g(7, "Standard");
            for cell in &lay.cells {
                if cell.text.is_empty() {
                    continue;
                }
                let (pos, attach) = if cell.align_right {
                    ([cell.x + cell.w - pad, cell.y + (cell.h - cell.fs) * 0.35], 9) // bottom right
                } else {
                    ([cell.x + pad, cell.y + (cell.h - cell.fs) * 0.35], 7) // bottom left
                };
                entity_head(body, fx, "MTEXT", Layer::Annotation, "AcDbMText");
                body.point(10, pos);
                body.f(40, cell.fs);
                body.f(41, 0.0);
                body.g(71, attach);
                body.g(72, 1);
                body.g(1, mtext(&cell.text));
                body.g(7, "Standard");
            }
        }
        if let Some(na) = north_arrow(sheet) {
            entity_head(body, fx, "CIRCLE", Layer::Symbol, "AcDbCircle");
            body.point(10, na.center);
            body.f(40, na.radius);
            line_plain(body, fx, Layer::Symbol, na.axis[0], na.axis[1]);
            for tri in [na.arrow_left, na.arrow_right] {
                for i in 0..3 {
                    line_plain(body, fx, Layer::Symbol, tri[i], tri[(i + 1) % 3]);
                }
            }
            entity_head(body, fx, "SOLID", Layer::Symbol, "AcDbTrace");
            body.point(10, na.arrow_left[0]);
            body.point(11, na.arrow_left[1]);
            body.point(12, na.arrow_left[2]);
            body.point(13, na.arrow_left[2]);
            entity_head(body, fx, "MTEXT", Layer::Symbol, "AcDbMText");
            body.point(10, na.label_pos);
            body.f(40, na.label_fs);
            body.f(41, 0.0);
            body.g(71, 5); // middle center
            body.g(72, 1);
            body.g(1, mtext("N"));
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

fn emit_sheet_dxf_prims(body: &mut Out, fx: &Fixed, layer: Layer, prims: &[ClippedPrim]) {
    for p in prims {
        match p {
            ClippedPrim::Lines { entity, segments, dashed } => {
                if *dashed && !layer.dashed() {
                    for &[a, b] in segments {
                        entity_head_lt(body, fx, "LINE", layer, Some(DASHED), "AcDbLine");
                        body.point(10, a);
                        body.point(11, b);
                        xdata(body, entity);
                    }
                } else {
                    for &[a, b] in segments {
                        line(body, fx, layer, entity, a, b);
                    }
                }
            }
            ClippedPrim::Arc { entity, center, radius, start_angle, end_angle, dashed } => {
                arc(body, fx, layer, entity, *center, *radius, *start_angle, *end_angle, *dashed);
            }
            ClippedPrim::Circle { entity, center, radius, .. } => {
                circle(body, fx, layer, entity, *center, *radius);
            }
            ClippedPrim::Polygon { entity, pts, filled } => {
                if pts.len() < 3 {
                    continue;
                }
                closed_polyline(body, fx, layer, entity, pts);
                if *filled {
                    for i in 1..(pts.len() - 1) {
                        entity_head(body, fx, "SOLID", layer, "AcDbTrace");
                        body.point(10, pts[0]);
                        body.point(11, pts[i]);
                        body.point(12, pts[i + 1]);
                        body.point(13, pts[i + 1]);
                        xdata(body, entity);
                    }
                }
            }
            ClippedPrim::Fill { entity, rings, .. } => {
                for ring in rings {
                    if ring.len() >= 3 {
                        closed_polyline(body, fx, layer, entity, ring);
                    }
                }
            }
            ClippedPrim::Text { entity, at, text, height_mm, anchor, rotation } => {
                mtext_item(body, fx, layer, entity, *at, text, *height_mm, *anchor, *rotation);
            }
        }
    }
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
                ViewportSpec {
                    view: "plan:L0@1.2".into(),
                    scale: ViewportScale::Fixed(100.0),
                    title: Some("Plan".into()),
                    x: 15.0,
                    y: 150.0,
                    w: 180.0,
                    h: 120.0,
                },
                ViewportSpec {
                    view: "elevation:s".into(),
                    scale: ViewportScale::Fixed(50.0),
                    title: None,
                    x: 15.0,
                    y: 15.0,
                    w: 150.0,
                    h: 100.0,
                },
            ],
            title: vec![("project".into(), "Test <A&B>".into())],
            tables: Vec::new(),
        };
        let sheet = compose_sheet(&doc, &model, &spec).unwrap();
        assert_eq!(sheet.viewports[0].hatches.len(), 2);
        let svg = to_svg(&sheet);
        assert!(svg.contains("width=\"420mm\" height=\"297mm\""));
        assert!(svg.contains("id=\"vp0-CUT\"") && svg.contains("id=\"vp1-PROJECTION\""));
        assert!(svg.contains("Test &lt;A&amp;B&gt;"));
        assert!(svg.contains("1:100") && svg.contains("1:50") && svg.contains("As Shown @ A3") && svg.contains("id=\"sheet-SYMBOL\""));
        let pdf = String::from_utf8_lossy(&to_pdf(&sheet)).into_owned();
        assert!(pdf.contains("/OC /CUT BDC") && pdf.contains("Test <A&B>") && pdf.contains("/OC /SYMBOL BDC"));
        let dxf = to_dxf(&sheet);
        assert!(dxf.contains("CONC_PRECAST") && dxf.contains("INSUL") && dxf.contains("Test <A&B>") && dxf.contains("1:100"));
    }

    #[test]
    fn auto_scale_north_arrow_and_overlap_validation() {
        let mut ops = Vec::new();
        create(&mut ops, "S0", "Site", &[("name", Value::Text("Site".into())), ("true_north_angle", n(0.0))]);
        create(&mut ops, "L0", "Level", &[("elevation", n(0.0))]);
        create(&mut ops, "M_CONC", "Material", &[("name", Value::Text("concrete".into()))]);
        create(&mut ops, "WT1", "WallType", &[("layer_thickness", Value::List(vec![n(0.2)])), ("layer_material", Value::List(vec![r("M_CONC")]))]);
        create(
            &mut ops,
            "W1",
            "Wall",
            &[("level", r("L0")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(0.0)), ("height", n(3.0)), ("type", r("WT1"))],
        );
        let mut doc = Document::new();
        for op in ops {
            doc.apply(op).unwrap();
        }
        let model = Model::compile(&doc);

        // Auto-scale picks an ISO 5455 standard scale (never 1:150).
        let spec = SheetSpec {
            size: SheetSize::A3,
            viewports: vec![ViewportSpec {
                view: "plan:L0@1.2".into(),
                scale: ViewportScale::Auto,
                title: Some("Ground Floor".into()),
                x: 15.0,
                y: 145.0,
                w: 170.0,
                h: 130.0,
            }],
            title: vec![("project".into(), "Demo".into())],
            tables: Vec::new(),
        };
        let s0 = compose_sheet(&doc, &model, &spec).unwrap();
        assert!(STANDARD_SCALES.contains(&s0.viewports[0].scale));
        assert!(!STANDARD_SCALES.contains(&150.0));
        assert!(s0.viewports[0].scale <= 100.0);
        let svg0 = to_svg(&s0);

        // Rotating Site.true_north_angle updates the North arrow in SVG.
        doc.apply(Op::Set { id: EntityId::derive("S0"), key: "true_north_angle".into(), value: n(std::f64::consts::FRAC_PI_6) }).unwrap();
        let s1 = compose_sheet(&doc, &model, &spec).unwrap();
        let svg1 = to_svg(&s1);
        assert_ne!(svg0, svg1);

        // Viewport-to-viewport overlap is rejected.
        let vp_overlap = SheetSpec {
            size: SheetSize::A3,
            viewports: vec![
                ViewportSpec { view: "plan:L0@1.2".into(), scale: ViewportScale::Fixed(100.0), title: None, x: 20.0, y: 20.0, w: 150.0, h: 120.0 },
                ViewportSpec { view: "elevation:s".into(), scale: ViewportScale::Fixed(100.0), title: None, x: 50.0, y: 30.0, w: 150.0, h: 120.0 },
            ],
            title: vec![],
            tables: Vec::new(),
        };
        assert!(matches!(compose_sheet(&doc, &model, &vp_overlap), Err(SheetError::Overlap(m)) if m.contains("overlaps viewport")));

        // Viewport-to-title-block overlap is rejected.
        let tb_overlap = SheetSpec {
            size: SheetSize::A3,
            viewports: vec![ViewportSpec {
                view: "plan:L0@1.2".into(),
                scale: ViewportScale::Fixed(100.0),
                title: None,
                x: 240.0,
                y: 12.0,
                w: 160.0,
                h: 100.0,
            }],
            title: vec![("project".into(), "Demo".into())],
            tables: Vec::new(),
        };
        assert!(matches!(compose_sheet(&doc, &model, &tb_overlap), Err(SheetError::Overlap(m)) if m.contains("title block")));

        // Out-of-bounds viewport is rejected.
        let oob = SheetSpec {
            size: SheetSize::A3,
            viewports: vec![ViewportSpec {
                view: "plan:L0@1.2".into(),
                scale: ViewportScale::Fixed(100.0),
                title: None,
                x: 350.0,
                y: 200.0,
                w: 100.0,
                h: 80.0,
            }],
            title: vec![],
            tables: Vec::new(),
        };
        assert!(matches!(compose_sheet(&doc, &model, &oob), Err(SheetError::Overlap(m)) if m.contains("outside sheet bounds")));
    }

    #[test]
    fn forwards_grid_symbol_and_annotation_layers_in_sheet() {
        let mut ops = Vec::new();
        create(&mut ops, "S0", "Site", &[("name", Value::Text("Plot".into())), ("display_units", Value::Text("mm".into()))]);
        create(&mut ops, "L0", "Level", &[("elevation", n(0.0))]);
        create(&mut ops, "M_CONC", "Material", &[("name", Value::Text("concrete".into()))]);
        create(&mut ops, "WT", "WallType", &[("layer_thickness", Value::List(vec![n(0.2)])), ("layer_material", Value::List(vec![r("M_CONC")]))]);
        create(&mut ops, "W_S", "Wall", &[("level", r("L0")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(6.0)), ("y2", n(0.0)), ("height", n(3.0)), ("type", r("WT"))]);
        create(&mut ops, "W_E", "Wall", &[("level", r("L0")), ("x1", n(6.0)), ("y1", n(0.0)), ("x2", n(6.0)), ("y2", n(5.0)), ("height", n(3.0)), ("type", r("WT"))]);
        create(&mut ops, "W_N", "Wall", &[("level", r("L0")), ("x1", n(6.0)), ("y1", n(5.0)), ("x2", n(0.0)), ("y2", n(5.0)), ("height", n(3.0)), ("type", r("WT"))]);
        create(&mut ops, "W_W", "Wall", &[("level", r("L0")), ("x1", n(0.0)), ("y1", n(5.0)), ("x2", n(0.0)), ("y2", n(0.0)), ("height", n(3.0)), ("type", r("WT"))]);
        create(
            &mut ops,
            "D1",
            "Opening",
            &[
                ("host", r("W_S")),
                ("kind", Value::Text("door".into())),
                ("offset", n(1.0)),
                ("sill", n(0.0)),
                ("width", n(0.9)),
                ("height", n(2.1)),
                ("swing", Value::Text("left_in".into())),
            ],
        );
        create(&mut ops, "SP1", "Space", &[("level", r("L0")), ("x", n(2.5)), ("y", n(2.5)), ("name", Value::Text("Living Room".into())), ("use", Value::Text("living".into()))]);
        create(&mut ops, "G_A", "Grid", &[("label", Value::Text("A".into())), ("x1", n(0.0)), ("y1", n(-1.0)), ("x2", n(0.0)), ("y2", n(6.0))]);
        let mut doc = Document::new();
        for op in ops {
            doc.apply(op).unwrap();
        }
        let model = Model::compile(&doc);
        let spec = SheetSpec {
            size: SheetSize::A3,
            viewports: vec![ViewportSpec {
                view: "plan:L0@1.2".into(),
                scale: ViewportScale::Fixed(50.0),
                title: Some("Plan".into()),
                x: 15.0,
                y: 50.0,
                w: 220.0,
                h: 220.0,
            }],
            title: vec![("project".into(), "V2 Sheet".into())],
            tables: Vec::new(),
        };
        let sheet = compose_sheet(&doc, &model, &spec).unwrap();
        assert!(!sheet.viewports[0].grid_prims.is_empty());
        assert!(!sheet.viewports[0].symbol_prims.is_empty());
        assert!(!sheet.viewports[0].annotation_prims.is_empty());

        let svg = to_svg(&sheet);
        assert!(svg.contains("id=\"vp0-GRID\"") && svg.contains("id=\"vp0-SYMBOL\"") && svg.contains("id=\"vp0-ANNOTATION\""));
        assert!(svg.contains("Living Room") && svg.contains("m²") && svg.contains("A"));

        let pdf = String::from_utf8_lossy(&to_pdf(&sheet)).into_owned();
        assert!(pdf.contains("/OC /GRID BDC") && pdf.contains("/OC /SYMBOL BDC") && pdf.contains("Living Room"));

        let dxf = to_dxf(&sheet);
        assert!(dxf.contains("\nGRID\n") && dxf.contains("\nSYMBOL\n") && dxf.contains("\nARC\n") && dxf.contains("Living Room"));
    }

    #[test]
    fn iso_19650_north_arrow_scales_title_and_tables() {
        assert!(!STANDARD_SCALES.contains(&150.0));
        assert!(!STANDARD_SCALES.contains(&75.0));
        assert!(!STANDARD_SCALES.contains(&125.0));
        assert!(!STANDARD_SCALES.contains(&1250.0));
        for req in [1.0, 2.0, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0] {
            assert!(STANDARD_SCALES.contains(&req), "missing ISO 5455 scale {req}");
        }

        let mut ops = Vec::new();
        create(&mut ops, "S0", "Site", &[("name", Value::Text("Oakridge".into()))]);
        create(&mut ops, "L1", "Level", &[("elevation", n(0.0)), ("name", Value::Text("Ground Floor".into()))]);
        create(&mut ops, "M_CONC", "Material", &[("name", Value::Text("concrete".into()))]);
        create(&mut ops, "WT", "WallType", &[("layer_thickness", Value::List(vec![n(0.2)])), ("layer_material", Value::List(vec![r("M_CONC")]))]);
        create(&mut ops, "W_S", "Wall", &[("level", r("L1")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(6.0)), ("y2", n(0.0)), ("height", n(3.0)), ("type", r("WT"))]);
        create(&mut ops, "W_E", "Wall", &[("level", r("L1")), ("x1", n(6.0)), ("y1", n(0.0)), ("x2", n(6.0)), ("y2", n(4.0)), ("height", n(3.0)), ("type", r("WT"))]);
        create(&mut ops, "W_N", "Wall", &[("level", r("L1")), ("x1", n(6.0)), ("y1", n(4.0)), ("x2", n(0.0)), ("y2", n(4.0)), ("height", n(3.0)), ("type", r("WT"))]);
        create(&mut ops, "W_W", "Wall", &[("level", r("L1")), ("x1", n(0.0)), ("y1", n(4.0)), ("x2", n(0.0)), ("y2", n(0.0)), ("height", n(3.0)), ("type", r("WT"))]);
        create(
            &mut ops,
            "D1",
            "Opening",
            &[("host", r("W_S")), ("kind", Value::Text("door".into())), ("offset", n(1.0)), ("sill", n(0.0)), ("width", n(0.9)), ("height", n(2.1))],
        );
        create(&mut ops, "SP1", "Space", &[("level", r("L1")), ("x", n(3.0)), ("y", n(2.0)), ("name", Value::Text("Kitchen".into())), ("use", Value::Text("kitchen".into()))]);
        let mut doc = Document::new();
        for op in ops {
            doc.apply(op).unwrap();
        }
        let model = Model::compile(&doc);

        // Elevation-only sheet A201: North arrow MUST be absent.
        let elev_spec = parse_sheet_spec(
            r#"{
                "size": "A3",
                "viewports": [{"view": "elevation:s", "scale": 100, "x": 15, "y": 110, "w": 180, "h": 120}],
                "title": {
                    "project": "Oakridge",
                    "project_no": "PRJ-042",
                    "client": "Acme Homes",
                    "drawing": "South Elevation",
                    "number": "A201",
                    "revision": "P02",
                    "status": "S2",
                    "date": "2027-01-02",
                    "drawn_by": "AL",
                    "checked_by": "BK",
                    "scale": "AUTO",
                    "paper": "A3"
                }
            }"#,
        )
        .unwrap();
        let elev_sheet = compose_sheet(&doc, &model, &elev_spec).unwrap();
        let elev_svg = to_svg(&elev_sheet);
        let elev_pdf = String::from_utf8_lossy(&to_pdf(&elev_sheet)).into_owned();
        let elev_dxf = to_dxf(&elev_sheet);
        assert!(!elev_svg.contains("id=\"sheet-SYMBOL\""), "elevation-only sheet must omit North arrow in SVG");
        assert!(!elev_pdf.contains("data-north-angle"), "unexpected north marker");
        assert!(!elev_dxf.contains("data-north-angle"), "unexpected north marker");
        for field in ["Oakridge", "PRJ-042", "Acme Homes", "South Elevation", "A201", "P02", "S2", "2027-01-02", "AL", "BK", "1:100 @ A3", "A3"] {
            assert!(elev_svg.contains(field), "SVG missing ISO 19650 field {field}");
            assert!(elev_pdf.contains(field), "PDF missing ISO 19650 field {field}");
            assert!(elev_dxf.contains(field), "DXF missing ISO 19650 field {field}");
        }

        // Plan sheet A101 with auto_dims=on and live rooms/openings/boq/keynotes tables: North arrow PRESENT.
        let plan_spec = parse_sheet_spec(
            r#"{
                "size": "A3",
                "viewports": [{"view": "plan:L1@1.2,auto_dims=on", "scale": 100, "x": 15, "y": 140, "w": 180, "h": 140}],
                "tables": [
                    {"source": "rooms", "x": 205, "y": 210, "w": 195, "h": 70},
                    {"source": "openings", "x": 205, "y": 135, "w": 195, "h": 65},
                    {"source": "boq", "x": 15, "y": 75, "w": 180, "h": 55},
                    {"source": "keynotes", "title": "NOTES", "x": 15, "y": 15, "w": 180, "h": 50, "columns": ["ID", "Note"], "rows": [["KN1", "Brick cavity wall"]]}
                ],
                "title": {"project": "Oakridge", "number": "A101", "scale": "AUTO"}
            }"#,
        )
        .unwrap();
        let plan_sheet = compose_sheet(&doc, &model, &plan_spec).unwrap();
        assert_eq!(plan_sheet.tables.len(), 4);
        assert!(!plan_sheet.tables[0].rows.is_empty());
        assert!(!plan_sheet.tables[1].rows.is_empty());
        assert!(!plan_sheet.tables[2].rows.is_empty());
        assert!(!plan_sheet.viewports[0].dimensions.is_empty(), "auto_dims=on should flow through");
        let plan_svg = to_svg(&plan_sheet);
        assert!(plan_svg.contains("id=\"sheet-SYMBOL\""));
        assert!(plan_svg.contains("Kitchen") && plan_svg.contains("D01") && plan_svg.contains("Brick cavity wall"));
        assert!(plan_svg.contains("1:100 @ A3"));

        // Table-on-viewport overlap MUST fail with SheetError::Overlap.
        let bad_spec = parse_sheet_spec(
            r#"{
                "size": "A3",
                "viewports": [{"view": "plan:L1@1.2", "scale": 100, "x": 15, "y": 140, "w": 180, "h": 140}],
                "tables": [{"source": "rooms", "x": 100, "y": 160, "w": 120, "h": 60}]
            }"#,
        )
        .unwrap();
        assert!(matches!(compose_sheet(&doc, &model, &bad_spec), Err(SheetError::Overlap(m)) if m.contains("table 0")));

        // Custom paper size resolves cleanly in AUTO scale.
        let custom_spec = parse_sheet_spec(
            r#"{
                "size": [500, 350],
                "viewports": [{"view": "elevation:s", "scale": 50, "x": 20, "y": 100, "w": 250, "h": 180}],
                "title": {"project": "Custom", "scale": "AUTO"}
            }"#,
        )
        .unwrap();
        let custom_sheet = compose_sheet(&doc, &model, &custom_spec).unwrap();
        assert!(to_svg(&custom_sheet).contains("1:50 @ 500x350"));
    }
}
