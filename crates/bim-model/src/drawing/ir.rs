//! Format-agnostic typed `bim-draw` vector IR and structured JSON serializer (`spec/cli.md`, `spec/web.md`).
//!
//! Captures every primitive of a 2D drawing — `Path` (lines and circular arcs), `Fill` (closed
//! hatched or solid regions), `Text` (Unicode labels), `Dimension` (witness-offset and chain
//! dimensions), and `Symbol` (door swings, windows, stairs, catalogue `plan_symbol`s, datums) —
//! in model metres alongside the shared paper [`Frame`], ready for SVG/DXF/PDF backends and
//! `bim-wasm::Model::drawing2d()`.

use std::fmt::Write;

use super::paper::{dim_marks, num, offset_dim_marks, offset_dim_points, Frame, MARGIN};
use super::{Drawing, Layer, Shape, SymbolPrim, TextAnchor, P2};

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
