//! Format-agnostic typed `bim-draw` vector IR and structured JSON serializer (`spec/cli.md`, `spec/web.md`).
//!
//! Captures every primitive of a 2D drawing — `Path` (lines and circular arcs), `Fill` (closed
//! hatched or solid regions), `Text` (Unicode labels), `Dimension` (witness-offset and chain
//! dimensions), and `Symbol` (door swings, windows, stairs, catalogue `plan_symbol`s, datums) —
//! in model metres alongside the shared paper [`Frame`], ready for SVG/DXF/PDF backends and
//! `bim-wasm::Model::drawing2d()`.

use std::fmt::Write;

use super::paper::{dim_marks, num, offset_dim_marks, offset_dim_points, Frame, MARGIN};
use super::{Drawing, HatchRegion, Item, Layer, Shape, SymbolPrim, TextAnchor, P2};
use bim_schema::json::{self, Json};

/// Stroke line style of a drawing layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineStyle {
    Solid,
    Dashed,
    DashDot,
}

impl LineStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            LineStyle::Solid => "solid",
            LineStyle::Dashed => "dashed",
            LineStyle::DashDot => "dashdot",
        }
    }
}

/// Layer metadata entry in a [`VectorDrawing`].
#[derive(Debug, Clone, PartialEq)]
pub struct LayerDef {
    pub name: &'static str,
    pub width_mm: f64,
    pub style: LineStyle,
}

/// One path segment in model `(u, v)` metres: a straight line or a circular arc (CCW angles in radians).
#[derive(Debug, Clone, PartialEq)]
pub enum PathSegment {
    Line { a: P2, b: P2 },
    Arc { center: P2, radius: f64, start_angle: f64, end_angle: f64 },
}

/// One segment of a chain dimension.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorDimensionSegment {
    pub a: P2,
    pub b: P2,
    pub text: String,
}

/// A text element embedded inside a [`VectorPrimitive::Symbol`].
#[derive(Debug, Clone, PartialEq)]
pub struct SymbolText {
    pub at: P2,
    pub text: String,
    pub height_mm: f64,
    pub anchor: TextAnchor,
    pub rotation: f64,
}

/// Format-agnostic typed 2D drawing primitive.
#[derive(Debug, Clone, PartialEq)]
pub enum VectorPrimitive {
    /// Stroked open or closed path made of straight line and circular arc segments.
    Path {
        layer: Layer,
        entity: String,
        segments: Vec<PathSegment>,
        closed: bool,
        stroke_mm: Option<f64>,
        dashed: bool,
    },
    /// Closed even-odd fill or hatch region carrying a material hatch pattern name and optional CSS colour.
    Fill {
        layer: Layer,
        entity: String,
        rings: Vec<Vec<P2>>,
        pattern: String,
        color: Option<String>,
    },
    /// Positioned Unicode text label.
    Text {
        layer: Layer,
        entity: String,
        at: P2,
        text: String,
        height_mm: f64,
        anchor: TextAnchor,
        rotation: f64,
    },
    /// Associative dimension with witness-line perpendicular offset (metres) and optional chain segments.
    Dimension {
        layer: Layer,
        entity: String,
        a: P2,
        b: P2,
        offset: f64,
        text: String,
        label_at: Option<P2>,
        label_rotation: Option<f64>,
        chain: Vec<VectorDimensionSegment>,
    },
    /// Architectural symbol (door swing, window, stair break/arrow, catalogue `plan_symbol`, datum).
    Symbol {
        layer: Layer,
        entity: String,
        symbol_type: String,
        origin: P2,
        rotation: f64,
        paths: Vec<PathSegment>,
        fills: Vec<Vec<P2>>,
        texts: Vec<SymbolText>,
    },
}

/// Complete typed 2D vector IR for one view, serializable to structured JSON for Studio 2D.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorDrawing {
    pub view: String,
    pub scale: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub bounds: [P2; 2],
    pub display_units: String,
    pub layers: Vec<LayerDef>,
    pub primitives: Vec<VectorPrimitive>,
}

/// Formats a length in metres according to `Site.display_units` (`"mm"`, `"m"`, `"ft-in"`).
pub fn format_length(metres: f64, display_units: &str) -> String {
    match display_units {
        "m" => format!("{:.2} m", metres),
        "ft-in" => {
            let neg = metres < 0.0;
            let total_eighths = (metres.abs() / 0.0254 * 8.0 + 0.5).floor() as i64;
            if total_eighths == 0 {
                return "0'-0\"".into();
            }
            let total_in = total_eighths / 8;
            let rem = total_eighths % 8;
            let ft = total_in / 12;
            let inch = total_in % 12;
            let frac = match rem {
                1 => "\u{215b}", // ⅛
                2 => "\u{00bc}", // ¼
                3 => "\u{215c}", // ⅜
                4 => "\u{00bd}", // ½
                5 => "\u{215d}", // ⅝
                6 => "\u{00be}", // ¾
                7 => "\u{215e}", // ⅞
                _ => "",
            };
            if neg {
                format!("-{ft}'-{inch}{frac}\"")
            } else {
                format!("{ft}'-{inch}{frac}\"")
            }
        }
        _ => format!("{}", (metres * 1000.0 + 0.5).floor() as i64),
    }
}

/// Formats a room net area in m² according to `Site.display_units`, using Unicode `²` (U+00B2).
pub fn format_area(area_m2: f64, display_units: &str) -> String {
    match display_units {
        "ft-in" => format!("{:.0} ft\u{00b2}", area_m2 * 10.763_910_416_709_722),
        _ => format!("{:.1} m\u{00b2}", area_m2),
    }
}

/// Formats a level elevation datum in metres (`+0.00`, `+3.00`, `-1.50`), or ft-in when configured.
pub fn format_elevation(z_m: f64, display_units: &str) -> String {
    if display_units == "ft-in" {
        if z_m.abs() < 1e-9 {
            return "+0'-0\"".into();
        }
        let sign = if z_m >= 0.0 { "+" } else { "-" };
        return format!("{sign}{}", format_length(z_m.abs(), "ft-in"));
    }
    if z_m.abs() < 1e-9 {
        "+0.00".into()
    } else if z_m > 0.0 {
        format!("+{z_m:.2}")
    } else {
        format!("{z_m:.2}")
    }
}

/// Formats a level datum elevation in metres to 3 decimal places (`+0.000`, `+3.000`, `-1.500`),
/// or ft-in when configured.
pub fn format_datum_elevation(z_m: f64, display_units: &str) -> String {
    if display_units == "ft-in" {
        return format_elevation(z_m, display_units);
    }
    if z_m.abs() < 1e-9 {
        "+0.000".into()
    } else if z_m > 0.0 {
        format!("+{z_m:.3}")
    } else {
        format!("{z_m:.3}")
    }
}

impl Drawing {
    /// Converts this [`Drawing`] into the format-agnostic typed [`VectorDrawing`] IR.
    pub fn to_vector_ir(&self) -> VectorDrawing {
        let frame = Frame::of(self);
        let layers: Vec<LayerDef> = Layer::ALL
            .iter()
            .map(|&l| LayerDef {
                name: l.name(),
                width_mm: l.width(),
                style: if l.dashed() {
                    LineStyle::Dashed
                } else if l.dash_dot() {
                    LineStyle::DashDot
                } else {
                    LineStyle::Solid
                },
            })
            .collect();

        let mut primitives: Vec<VectorPrimitive> = Vec::new();
        for hr in &self.hatch_regions {
            if !hr.rings.is_empty() {
                primitives.push(VectorPrimitive::Fill {
                    layer: Layer::Hatch,
                    entity: hr.entity.clone(),
                    rings: hr.rings.clone(),
                    pattern: hr.pattern.clone(),
                    color: None,
                });
            }
        }
        for (idx, it) in self.items.iter().enumerate() {
            match &it.shape {
                Shape::Region(rings) => {
                    let mut segments = Vec::new();
                    for ring in rings {
                        let n = ring.len();
                        for i in 0..n {
                            segments.push(PathSegment::Line { a: ring[i], b: ring[(i + 1) % n] });
                        }
                    }
                    primitives.push(VectorPrimitive::Path {
                        layer: it.layer,
                        entity: it.entity.clone(),
                        segments,
                        closed: true,
                        stroke_mm: None,
                        dashed: it.layer.dashed(),
                    });
                }
                Shape::Lines(segs) => {
                    let segments = segs.iter().map(|&[a, b]| PathSegment::Line { a, b }).collect();
                    primitives.push(VectorPrimitive::Path {
                        layer: it.layer,
                        entity: it.entity.clone(),
                        segments,
                        closed: false,
                        stroke_mm: None,
                        dashed: it.layer.dashed(),
                    });
                }
                Shape::Arc { center, radius, start_angle, end_angle, dashed } => {
                    primitives.push(VectorPrimitive::Path {
                        layer: it.layer,
                        entity: it.entity.clone(),
                        segments: vec![PathSegment::Arc {
                            center: *center,
                            radius: *radius,
                            start_angle: *start_angle,
                            end_angle: *end_angle,
                        }],
                        closed: false,
                        stroke_mm: None,
                        dashed: *dashed || it.layer.dashed(),
                    });
                }
                Shape::Circle { center, radius, fill } => {
                    primitives.push(VectorPrimitive::Path {
                        layer: it.layer,
                        entity: it.entity.clone(),
                        segments: vec![PathSegment::Arc {
                            center: *center,
                            radius: *radius,
                            start_angle: 0.0,
                            end_angle: std::f64::consts::TAU,
                        }],
                        closed: true,
                        stroke_mm: None,
                        dashed: false,
                    });
                    if let Some(col) = fill {
                        let ring: Vec<P2> = (0..16)
                            .map(|i| {
                                let a = (i as f64) * std::f64::consts::TAU / 16.0;
                                [center[0] + radius * a.cos(), center[1] + radius * a.sin()]
                            })
                            .collect();
                        primitives.push(VectorPrimitive::Fill {
                            layer: it.layer,
                            entity: it.entity.clone(),
                            rings: vec![ring],
                            pattern: "solid".into(),
                            color: Some(col.clone()),
                        });
                    }
                }
                Shape::Fill { rings, pattern, color } => {
                    primitives.push(VectorPrimitive::Fill {
                        layer: it.layer,
                        entity: it.entity.clone(),
                        rings: rings.clone(),
                        pattern: pattern.clone(),
                        color: color.clone(),
                    });
                }
                Shape::Text { at, text, height_mm, anchor, rotation } => {
                    primitives.push(VectorPrimitive::Text {
                        layer: it.layer,
                        entity: it.entity.clone(),
                        at: *at,
                        text: text.clone(),
                        height_mm: *height_mm,
                        anchor: *anchor,
                        rotation: *rotation,
                    });
                }
                Shape::Dimension { a, b, text } => {
                    let ov = self.dim_label_overrides.get(&idx).copied();
                    let marks = dim_marks(frame.down(*a), frame.down(*b));
                    let sc = frame.scale.max(1e-6);
                    let default_at = [
                        (marks.text_at[0] - MARGIN) / sc + frame.lo()[0],
                        frame.hi()[1] - (marks.text_at[1] - MARGIN) / sc,
                    ];
                    let (lat, lrot) = ov.unwrap_or((default_at, marks.text_rotation));
                    primitives.push(VectorPrimitive::Dimension {
                        layer: it.layer,
                        entity: it.entity.clone(),
                        a: *a,
                        b: *b,
                        offset: 0.0,
                        text: text.clone(),
                        label_at: Some(lat),
                        label_rotation: Some(lrot),
                        chain: Vec::new(),
                    });
                }
                Shape::OffsetDimension { a, b, offset, text } => {
                    let ov = self.dim_label_overrides.get(&idx).copied();
                    let (ao, bo) = offset_dim_points(*a, *b, *offset);
                    let marks = offset_dim_marks(frame.down(*a), frame.down(*b), frame.down(ao), frame.down(bo));
                    let sc = frame.scale.max(1e-6);
                    let default_at = [
                        (marks.text_at[0] - MARGIN) / sc + frame.lo()[0],
                        frame.hi()[1] - (marks.text_at[1] - MARGIN) / sc,
                    ];
                    let (lat, lrot) = ov.unwrap_or((default_at, marks.text_rotation));
                    primitives.push(VectorPrimitive::Dimension {
                        layer: it.layer,
                        entity: it.entity.clone(),
                        a: *a,
                        b: *b,
                        offset: *offset,
                        text: text.clone(),
                        label_at: Some(lat),
                        label_rotation: Some(lrot),
                        chain: Vec::new(),
                    });
                }
                Shape::Symbol { symbol_type, origin, rotation, primitives: sprims } => {
                    let mut paths = Vec::new();
                    let mut fills = Vec::new();
                    let mut texts = Vec::new();
                    for sp in sprims {
                        match sp {
                            SymbolPrim::Line([a, b]) => paths.push(PathSegment::Line { a: *a, b: *b }),
                            SymbolPrim::Arc { center, radius, start_angle, end_angle, .. } => {
                                paths.push(PathSegment::Arc {
                                    center: *center,
                                    radius: *radius,
                                    start_angle: *start_angle,
                                    end_angle: *end_angle,
                                });
                            }
                            SymbolPrim::Circle { center, radius, .. } => {
                                paths.push(PathSegment::Arc {
                                    center: *center,
                                    radius: *radius,
                                    start_angle: 0.0,
                                    end_angle: std::f64::consts::TAU,
                                });
                            }
                            SymbolPrim::Polygon { pts, filled } => {
                                let n = pts.len();
                                for i in 0..n {
                                    paths.push(PathSegment::Line { a: pts[i], b: pts[(i + 1) % n] });
                                }
                                if *filled && n >= 3 {
                                    fills.push(pts.clone());
                                }
                            }
                            SymbolPrim::Text { at, text, height_mm, anchor, rotation } => {
                                texts.push(SymbolText {
                                    at: *at,
                                    text: text.clone(),
                                    height_mm: *height_mm,
                                    anchor: *anchor,
                                    rotation: *rotation,
                                });
                            }
                        }
                    }
                    primitives.push(VectorPrimitive::Symbol {
                        layer: it.layer,
                        entity: it.entity.clone(),
                        symbol_type: symbol_type.clone(),
                        origin: *origin,
                        rotation: *rotation,
                        paths,
                        fills,
                        texts,
                    });
                }
            }
        }

        VectorDrawing {
            view: self.view.clone(),
            scale: frame.scale,
            width_mm: frame.width,
            height_mm: frame.height,
            bounds: [frame.lo(), frame.hi()],
            display_units: self.display_units.clone(),
            layers,
            primitives,
        }
    }

    /// Serializes this drawing's typed vector IR to structured JSON (`bim-wasm::Model::drawing2d`).
    pub fn to_ir_json(&self) -> String {
        self.to_vector_ir().to_json()
    }
}

impl VectorDrawing {
    /// Serializes this [`VectorDrawing`] to deterministic, compact JSON.
    pub fn to_json(&self) -> String {
        let mut s = String::with_capacity(4096);
        s.push('{');
        push_kv_str(&mut s, "view", &self.view, true);
        let _ = write!(s, ",\"scale\":{}", num(self.scale));
        let _ = write!(s, ",\"width_mm\":{}", num(self.width_mm));
        let _ = write!(s, ",\"height_mm\":{}", num(self.height_mm));
        let _ = write!(
            s,
            ",\"bounds\":[[{},{}],[{},{}]]",
            num(self.bounds[0][0]),
            num(self.bounds[0][1]),
            num(self.bounds[1][0]),
            num(self.bounds[1][1])
        );
        push_kv_str(&mut s, "display_units", &self.display_units, false);
        s.push_str(",\"layers\":[");
        for (i, l) in self.layers.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push('{');
            push_kv_str(&mut s, "name", l.name, true);
            let _ = write!(s, ",\"width_mm\":{}", num(l.width_mm));
            push_kv_str(&mut s, "style", l.style.as_str(), false);
            s.push('}');
        }
        s.push_str("],\"primitives\":[");
        for (i, p) in self.primitives.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            write_primitive(&mut s, p);
        }
        s.push_str("]}");
        s
    }
}

fn write_primitive(s: &mut String, p: &VectorPrimitive) {
    s.push('{');
    match p {
        VectorPrimitive::Path { layer, entity, segments, closed, stroke_mm, dashed } => {
            push_kv_str(s, "kind", "path", true);
            push_kv_str(s, "layer", layer.name(), false);
            push_kv_str(s, "entity", entity, false);
            let _ = write!(s, ",\"closed\":{},\"dashed\":{}", closed, dashed);
            if let Some(sw) = stroke_mm {
                let _ = write!(s, ",\"stroke_mm\":{}", num(*sw));
            }
            s.push_str(",\"segments\":[");
            for (i, seg) in segments.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                write_segment(s, seg);
            }
            s.push(']');
        }
        VectorPrimitive::Fill { layer, entity, rings, pattern, color } => {
            push_kv_str(s, "kind", "fill", true);
            push_kv_str(s, "layer", layer.name(), false);
            push_kv_str(s, "entity", entity, false);
            push_kv_str(s, "pattern", pattern, false);
            if let Some(c) = color {
                push_kv_str(s, "color", c, false);
            }
            s.push_str(",\"rings\":[");
            for (i, r) in rings.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                write_ring(s, r);
            }
            s.push(']');
        }
        VectorPrimitive::Text { layer, entity, at, text, height_mm, anchor, rotation } => {
            push_kv_str(s, "kind", "text", true);
            push_kv_str(s, "layer", layer.name(), false);
            push_kv_str(s, "entity", entity, false);
            let _ = write!(s, ",\"at\":[{},{}]", num(at[0]), num(at[1]));
            push_kv_str(s, "text", text, false);
            let _ = write!(s, ",\"height_mm\":{}", num(*height_mm));
            push_kv_str(s, "anchor", anchor.as_str(), false);
            let _ = write!(s, ",\"rotation\":{}", num(*rotation));
        }
        VectorPrimitive::Dimension { layer, entity, a, b, offset, text, label_at, label_rotation, chain } => {
            push_kv_str(s, "kind", "dimension", true);
            push_kv_str(s, "layer", layer.name(), false);
            push_kv_str(s, "entity", entity, false);
            let _ = write!(s, ",\"a\":[{},{}],\"b\":[{},{}],\"offset\":{}", num(a[0]), num(a[1]), num(b[0]), num(b[1]), num(*offset));
            push_kv_str(s, "text", text, false);
            if let Some(p) = label_at {
                let _ = write!(s, ",\"label_at\":[{},{}]", num(p[0]), num(p[1]));
            }
            if let Some(r) = label_rotation {
                let _ = write!(s, ",\"label_rotation\":{}", num(*r));
            }
            if !chain.is_empty() {
                s.push_str(",\"chain\":[");
                for (i, seg) in chain.iter().enumerate() {
                    if i > 0 {
                        s.push(',');
                    }
                    let _ = write!(s, "{{\"a\":[{},{}],\"b\":[{},{}]", num(seg.a[0]), num(seg.a[1]), num(seg.b[0]), num(seg.b[1]));
                    push_kv_str(s, "text", &seg.text, false);
                    s.push('}');
                }
                s.push(']');
            }
        }
        VectorPrimitive::Symbol { layer, entity, symbol_type, origin, rotation, paths, fills, texts } => {
            push_kv_str(s, "kind", "symbol", true);
            push_kv_str(s, "layer", layer.name(), false);
            push_kv_str(s, "entity", entity, false);
            push_kv_str(s, "symbol_type", symbol_type, false);
            let _ = write!(s, ",\"origin\":[{},{}],\"rotation\":{}", num(origin[0]), num(origin[1]), num(*rotation));
            s.push_str(",\"paths\":[");
            for (i, seg) in paths.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                write_segment(s, seg);
            }
            s.push_str("],\"fills\":[");
            for (i, r) in fills.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                write_ring(s, r);
            }
            s.push_str("],\"texts\":[");
            for (i, t) in texts.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                let _ = write!(s, "{{\"at\":[{},{}]", num(t.at[0]), num(t.at[1]));
                push_kv_str(s, "text", &t.text, false);
                let _ = write!(s, ",\"height_mm\":{}", num(t.height_mm));
                push_kv_str(s, "anchor", t.anchor.as_str(), false);
                let _ = write!(s, ",\"rotation\":{}}}", num(t.rotation));
            }
            s.push(']');
        }
    }
    s.push('}');
}

fn write_segment(s: &mut String, seg: &PathSegment) {
    match seg {
        PathSegment::Line { a, b } => {
            let _ = write!(s, "{{\"type\":\"line\",\"a\":[{},{}],\"b\":[{},{}]}}", num(a[0]), num(a[1]), num(b[0]), num(b[1]));
        }
        PathSegment::Arc { center, radius, start_angle, end_angle } => {
            let _ = write!(
                s,
                "{{\"type\":\"arc\",\"center\":[{},{}],\"radius\":{},\"start_angle\":{},\"end_angle\":{}}}",
                num(center[0]),
                num(center[1]),
                num(*radius),
                num(*start_angle),
                num(*end_angle)
            );
        }
    }
}

fn write_ring(s: &mut String, ring: &[P2]) {
    s.push('[');
    for (i, p) in ring.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, "[{},{}]", num(p[0]), num(p[1]));
    }
    s.push(']');
}

fn push_kv_str(s: &mut String, k: &str, v: &str, first: bool) {
    if !first {
        s.push(',');
    }
    s.push('"');
    s.push_str(k);
    s.push_str("\":");
    push_json_str(s, v);
}

fn push_json_str(s: &mut String, v: &str) {
    s.push('"');
    for ch in v.chars() {
        match ch {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            '\r' => s.push_str("\\r"),
            '\t' => s.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(s, "\\u{:04x}", c as u32);
            }
            c => s.push(c),
        }
    }
    s.push('"');
}

/// Parses typed `bim-draw` vector IR primitives JSON returned by a `geometry-provider` plugin's
/// `draw-2d` export. Accepts either a full IR object (`{"primitives":[...]}`) or a bare JSON array
/// (`[...]`) of [`VectorPrimitive`] objects.
pub fn parse_primitives_json(input: &str) -> Result<Vec<VectorPrimitive>, String> {
    let root = json::parse(input).map_err(|e| format!("invalid draw-2d IR JSON: {e}"))?;
    let items = match root {
        Json::Array(arr) => arr,
        Json::Object(ref members) => match find_field(members, "primitives") {
            Some(Json::Array(arr)) => arr.clone(),
            Some(other) => {
                return Err(format!("`primitives` must be an array, got {}", other.type_name()))
            }
            None => return Err("IR object must contain a `primitives` array".to_string()),
        },
        other => {
            return Err(format!(
                "draw-2d IR must be an array or object with `primitives`, got {}",
                other.type_name()
            ))
        }
    };
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        out.push(parse_primitive(item).map_err(|e| format!("primitives[{idx}]: {e}"))?);
    }
    Ok(out)
}

/// Converts parsed [`VectorPrimitive`]s into [`Item`]s and [`HatchRegion`]s ready to append to a
/// [`Drawing`]. Empty `entity` fields default to `fallback_entity`.
pub fn primitives_to_drawing_items(
    primitives: &[VectorPrimitive],
    fallback_entity: &str,
) -> (Vec<Item>, Vec<HatchRegion>) {
    let mut items = Vec::new();
    let mut hatches = Vec::new();
    for prim in primitives {
        match prim {
            VectorPrimitive::Path { layer, entity, segments, .. } => {
                let ent = if entity.is_empty() { fallback_entity } else { entity.as_str() };
                let mut lines = Vec::new();
                for seg in segments {
                    match seg {
                        PathSegment::Line { a, b } => lines.push([*a, *b]),
                        PathSegment::Arc { center, radius, start_angle, end_angle } => {
                            items.push(Item {
                                layer: *layer,
                                entity: ent.to_string(),
                                shape: Shape::Arc {
                                    center: *center,
                                    radius: *radius,
                                    start_angle: *start_angle,
                                    end_angle: *end_angle,
                                    dashed: *layer == Layer::Hidden,
                                },
                            });
                        }
                    }
                }
                if !lines.is_empty() {
                    items.push(Item {
                        layer: *layer,
                        entity: ent.to_string(),
                        shape: Shape::Lines(lines),
                    });
                }
            }
            VectorPrimitive::Fill { layer, entity, rings, pattern, color } => {
                let ent = if entity.is_empty() { fallback_entity } else { entity.as_str() };
                if !rings.is_empty() {
                    if *layer == Layer::Hatch && color.is_none() {
                        hatches.push(HatchRegion {
                            entity: ent.to_string(),
                            pattern: pattern.clone(),
                            rings: rings.clone(),
                        });
                    } else {
                        items.push(Item {
                            layer: *layer,
                            entity: ent.to_string(),
                            shape: Shape::Fill {
                                rings: rings.clone(),
                                pattern: pattern.clone(),
                                color: color.clone(),
                            },
                        });
                    }
                }
            }
            VectorPrimitive::Text { layer, entity, at, text, height_mm, anchor, rotation } => {
                let ent = if entity.is_empty() { fallback_entity } else { entity.as_str() };
                items.push(Item {
                    layer: *layer,
                    entity: ent.to_string(),
                    shape: Shape::Text {
                        at: *at,
                        text: text.clone(),
                        height_mm: *height_mm,
                        anchor: *anchor,
                        rotation: *rotation,
                    },
                });
            }
            VectorPrimitive::Dimension { layer, entity, a, b, offset, text, .. } => {
                let ent = if entity.is_empty() { fallback_entity } else { entity.as_str() };
                let shape = if offset.abs() > 1e-9 {
                    Shape::OffsetDimension { a: *a, b: *b, offset: *offset, text: text.clone() }
                } else {
                    Shape::Dimension { a: *a, b: *b, text: text.clone() }
                };
                items.push(Item { layer: *layer, entity: ent.to_string(), shape });
            }
            VectorPrimitive::Symbol { layer, entity, symbol_type, origin, rotation, paths, fills, texts } => {
                let ent = if entity.is_empty() { fallback_entity } else { entity.as_str() };
                let mut sprims = Vec::new();
                for seg in paths {
                    match seg {
                        PathSegment::Line { a, b } => sprims.push(SymbolPrim::Line([*a, *b])),
                        PathSegment::Arc { center, radius, start_angle, end_angle } => {
                            sprims.push(SymbolPrim::Arc {
                                center: *center,
                                radius: *radius,
                                start_angle: *start_angle,
                                end_angle: *end_angle,
                                dashed: false,
                            });
                        }
                    }
                }
                for ring in fills {
                    if ring.len() >= 3 {
                        sprims.push(SymbolPrim::Polygon { pts: ring.clone(), filled: true });
                    }
                }
                for t in texts {
                    sprims.push(SymbolPrim::Text {
                        at: t.at,
                        text: t.text.clone(),
                        height_mm: t.height_mm,
                        anchor: t.anchor,
                        rotation: t.rotation,
                    });
                }
                items.push(Item {
                    layer: *layer,
                    entity: ent.to_string(),
                    shape: Shape::Symbol {
                        symbol_type: symbol_type.clone(),
                        origin: *origin,
                        rotation: *rotation,
                        primitives: sprims,
                    },
                });
            }
        }
    }
    (items, hatches)
}

fn find_field<'a>(members: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    members.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn parse_layer(s: &str) -> Result<Layer, String> {
    Layer::ALL
        .iter()
        .copied()
        .find(|l| l.name().eq_ignore_ascii_case(s))
        .ok_or_else(|| format!("unknown layer `{s}`"))
}

fn parse_anchor(s: &str) -> Result<TextAnchor, String> {
    match s {
        "left" => Ok(TextAnchor::Left),
        "center" | "middle" => Ok(TextAnchor::Center),
        "right" => Ok(TextAnchor::Right),
        _ => Err(format!("unknown text anchor `{s}`")),
    }
}

fn as_str<'a>(members: &'a [(String, Json)], key: &str) -> Result<&'a str, String> {
    match find_field(members, key) {
        Some(Json::Str(s)) => Ok(s.as_str()),
        Some(other) => Err(format!("`{key}` must be a string, got {}", other.type_name())),
        None => Err(format!("missing `{key}`")),
    }
}

fn as_f64(members: &[(String, Json)], key: &str) -> Result<f64, String> {
    match find_field(members, key) {
        Some(Json::Num(x)) if x.is_finite() => Ok(*x),
        Some(other) => Err(format!("`{key}` must be a finite number, got {}", other.type_name())),
        None => Err(format!("missing `{key}`")),
    }
}

fn as_p2_val(v: &Json, what: &str) -> Result<P2, String> {
    let Json::Array(arr) = v else {
        return Err(format!("{what} must be [x, y], got {}", v.type_name()));
    };
    let [Json::Num(x), Json::Num(y)] = arr.as_slice() else {
        return Err(format!("{what} must be two finite numbers"));
    };
    if !x.is_finite() || !y.is_finite() {
        return Err(format!("{what} must be finite"));
    }
    Ok([*x, *y])
}

fn as_p2(members: &[(String, Json)], key: &str) -> Result<P2, String> {
    let v = find_field(members, key).ok_or_else(|| format!("missing `{key}`"))?;
    as_p2_val(v, key)
}

fn parse_segment(v: &Json) -> Result<PathSegment, String> {
    let Json::Object(members) = v else {
        return Err(format!("path segment must be an object, got {}", v.type_name()));
    };
    match as_str(members, "type")? {
        "line" => Ok(PathSegment::Line { a: as_p2(members, "a")?, b: as_p2(members, "b")? }),
        "arc" => Ok(PathSegment::Arc {
            center: as_p2(members, "center")?,
            radius: as_f64(members, "radius")?,
            start_angle: as_f64(members, "start_angle")?,
            end_angle: as_f64(members, "end_angle")?,
        }),
        other => Err(format!("unknown segment type `{other}`")),
    }
}

fn parse_ring(v: &Json) -> Result<Vec<P2>, String> {
    let Json::Array(pts) = v else {
        return Err(format!("ring must be an array of points, got {}", v.type_name()));
    };
    pts.iter().map(|p| as_p2_val(p, "ring point")).collect()
}

fn parse_primitive(v: &Json) -> Result<VectorPrimitive, String> {
    let Json::Object(members) = v else {
        return Err(format!("primitive must be an object, got {}", v.type_name()));
    };
    let kind = as_str(members, "kind")?;
    let layer = match find_field(members, "layer") {
        Some(Json::Str(s)) => parse_layer(s)?,
        None => Layer::Symbol,
        Some(other) => return Err(format!("`layer` must be a string, got {}", other.type_name())),
    };
    let entity = match find_field(members, "entity") {
        Some(Json::Str(s)) => s.clone(),
        None => String::new(),
        Some(other) => return Err(format!("`entity` must be a string, got {}", other.type_name())),
    };
    match kind {
        "path" => {
            let closed = match find_field(members, "closed") {
                Some(Json::Bool(b)) => *b,
                None => false,
                Some(other) => return Err(format!("`closed` must be a bool, got {}", other.type_name())),
            };
            let dashed = match find_field(members, "dashed") {
                Some(Json::Bool(b)) => *b,
                None => false,
                Some(other) => return Err(format!("`dashed` must be a bool, got {}", other.type_name())),
            };
            let stroke_mm = match find_field(members, "stroke_mm") {
                Some(Json::Num(x)) if x.is_finite() => Some(*x),
                None => None,
                Some(other) => return Err(format!("`stroke_mm` must be a finite number, got {}", other.type_name())),
            };
            let segs = match find_field(members, "segments") {
                Some(Json::Array(arr)) => arr.iter().map(parse_segment).collect::<Result<Vec<_>, _>>()?,
                Some(other) => return Err(format!("`segments` must be an array, got {}", other.type_name())),
                None => return Err("missing `segments`".to_string()),
            };
            Ok(VectorPrimitive::Path { layer, entity, segments: segs, closed, stroke_mm, dashed })
        }
        "fill" => {
            let pattern = match find_field(members, "pattern") {
                Some(Json::Str(s)) => s.clone(),
                None => "solid".to_string(),
                Some(other) => return Err(format!("`pattern` must be a string, got {}", other.type_name())),
            };
            let color = match find_field(members, "color") {
                Some(Json::Str(s)) => Some(s.clone()),
                Some(Json::Null) | None => None,
                Some(other) => return Err(format!("`color` must be a string, got {}", other.type_name())),
            };
            let rings = match find_field(members, "rings") {
                Some(Json::Array(arr)) => arr.iter().map(parse_ring).collect::<Result<Vec<_>, _>>()?,
                Some(other) => return Err(format!("`rings` must be an array, got {}", other.type_name())),
                None => return Err("missing `rings`".to_string()),
            };
            Ok(VectorPrimitive::Fill { layer, entity, rings, pattern, color })
        }
        "text" => Ok(VectorPrimitive::Text {
            layer,
            entity,
            at: as_p2(members, "at")?,
            text: as_str(members, "text")?.to_string(),
            height_mm: match find_field(members, "height_mm") {
                Some(Json::Num(x)) if x.is_finite() => *x,
                None => 2.5,
                Some(other) => return Err(format!("`height_mm` must be a finite number, got {}", other.type_name())),
            },
            anchor: match find_field(members, "anchor") {
                Some(Json::Str(s)) => parse_anchor(s)?,
                None => TextAnchor::Center,
                Some(other) => return Err(format!("`anchor` must be a string, got {}", other.type_name())),
            },
            rotation: match find_field(members, "rotation") {
                Some(Json::Num(x)) if x.is_finite() => *x,
                None => 0.0,
                Some(other) => return Err(format!("`rotation` must be a finite number, got {}", other.type_name())),
            },
        }),
        "dimension" => Ok(VectorPrimitive::Dimension {
            layer,
            entity,
            a: as_p2(members, "a")?,
            b: as_p2(members, "b")?,
            offset: match find_field(members, "offset") {
                Some(Json::Num(x)) if x.is_finite() => *x,
                None => 0.0,
                Some(other) => return Err(format!("`offset` must be a finite number, got {}", other.type_name())),
            },
            text: as_str(members, "text")?.to_string(),
            label_at: None,
            label_rotation: None,
            chain: Vec::new(),
        }),
        "symbol" => {
            let symbol_type = as_str(members, "symbol_type")?.to_string();
            let origin = as_p2(members, "origin")?;
            let rotation = match find_field(members, "rotation") {
                Some(Json::Num(x)) if x.is_finite() => *x,
                None => 0.0,
                Some(other) => return Err(format!("`rotation` must be a finite number, got {}", other.type_name())),
            };
            let paths = match find_field(members, "paths") {
                Some(Json::Array(arr)) => arr.iter().map(parse_segment).collect::<Result<Vec<_>, _>>()?,
                None => Vec::new(),
                Some(other) => return Err(format!("`paths` must be an array, got {}", other.type_name())),
            };
            let fills = match find_field(members, "fills") {
                Some(Json::Array(arr)) => arr.iter().map(parse_ring).collect::<Result<Vec<_>, _>>()?,
                None => Vec::new(),
                Some(other) => return Err(format!("`fills` must be an array, got {}", other.type_name())),
            };
            let texts = match find_field(members, "texts") {
                Some(Json::Array(arr)) => arr
                    .iter()
                    .map(|tv| {
                        let Json::Object(tm) = tv else {
                            return Err("symbol text must be an object".to_string());
                        };
                        Ok(SymbolText {
                            at: as_p2(tm, "at")?,
                            text: as_str(tm, "text")?.to_string(),
                            height_mm: match find_field(tm, "height_mm") {
                                Some(Json::Num(x)) if x.is_finite() => *x,
                                None => 2.0,
                                Some(other) => {
                                    return Err(format!("`height_mm` must be a finite number, got {}", other.type_name()))
                                }
                            },
                            anchor: match find_field(tm, "anchor") {
                                Some(Json::Str(s)) => parse_anchor(s)?,
                                None => TextAnchor::Center,
                                Some(other) => return Err(format!("`anchor` must be a string, got {}", other.type_name())),
                            },
                            rotation: match find_field(tm, "rotation") {
                                Some(Json::Num(x)) if x.is_finite() => *x,
                                None => 0.0,
                                Some(other) => {
                                    return Err(format!("`rotation` must be a finite number, got {}", other.type_name()))
                                }
                            },
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                None => Vec::new(),
                Some(other) => return Err(format!("`texts` must be an array, got {}", other.type_name())),
            };
            Ok(VectorPrimitive::Symbol { layer, entity, symbol_type, origin, rotation, paths, fills, texts })
        }
        other => Err(format!("unknown primitive kind `{other}`")),
    }
}

#[cfg(test)]
mod ir_parse_tests {
    use super::*;

    #[test]
    fn parses_symbol_and_converts_to_drawing_items() {
        let json = r#"{"primitives":[
            {"kind":"symbol","layer":"SYMBOL","entity":"W1","symbol_type":"custom:Beacon","origin":[2,3],"rotation":0,
             "paths":[{"type":"arc","center":[2,3],"radius":0.5,"start_angle":0,"end_angle":3.14159}],
             "fills":[[[1.8,2.8],[2.2,2.8],[2.2,3.2],[1.8,3.2]]],
             "texts":[{"at":[2,3.8],"text":"BCN","height_mm":2.5,"anchor":"center","rotation":0}]}
        ]}"#;
        let prims = parse_primitives_json(json).unwrap();
        assert_eq!(prims.len(), 1);
        let (items, hatches) = primitives_to_drawing_items(&prims, "FALLBACK");
        assert!(hatches.is_empty());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].entity, "W1");
        assert!(matches!(items[0].shape, Shape::Symbol { .. }));
        assert!(parse_primitives_json(r#"{"primitives":[{"kind":"bogus"}]}"#).is_err());
    }
}
