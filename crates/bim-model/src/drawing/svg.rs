//! SVG output of a [`Drawing`] (spec/cli.md).
//!
//! User units are paper millimetres (`width`/`height` in `mm` equal to the `viewBox` size), y
//! down, model up is up on paper, scale 1:100, origin at the drawing's lower-left extent plus a
//! margin. Coordinates are written to 0.0001 mm. One `<g id="<LAYER>">` per layer of spec/cli.md
//! (all six, possibly empty); inside, every element carries its own `data-entity` and
//! `stroke-width` (the layer's lineweight in mm), HIDDEN elements a `stroke-dasharray`. Regions are
//! `<path>`s of closed subpaths (`M … Z`, holes as extra subpaths, `fill-rule="evenodd"`), line
//! sets `<path>`s of open two-point subpaths, dimensions a `<path>` (dimension line and ticks) plus
//! a `<text>` with the value.

use std::fmt::Write;

use super::paper::{dim_marks, num, offset_dim_marks, offset_dim_points, Frame, TEXT};
use super::{Drawing, Layer, Shape, SymbolPrim, TextAnchor, P2};

/// The drawing as an SVG document.
pub fn to_svg(drawing: &Drawing) -> String {
    let frame = Frame::of(drawing);
    let (width, height) = (frame.width, frame.height);
    let paper = |p: P2| frame.down(p);

    let mut s = String::new();
    let _ = writeln!(s, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        s,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}mm\" height=\"{h}mm\" viewBox=\"0 0 {w} {h}\" data-view=\"{v}\">",
        w = num(width),
        h = num(height),
        v = escape(&drawing.view)
    );
    let crop_rect = drawing.crop.map(|[cx, cy, cw, ch]| {
        let p0 = paper([cx, cy + ch]);
        let p1 = paper([cx + cw, cy]);
        (p0[0], p0[1], (p1[0] - p0[0]).max(0.0), (p1[1] - p0[1]).max(0.0))
    });
    if let Some((rx, ry, rw, rh)) = crop_rect {
        let _ = writeln!(
            s,
            "<defs><clipPath id=\"detail-crop\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/></clipPath></defs>",
            num(rx),
            num(ry),
            num(rw),
            num(rh),
        );
        s.push_str("<g clip-path=\"url(#detail-crop)\">\n");
    }
    for layer in Layer::ALL {
        let stroke = match layer {
            Layer::Hatch => "#59636e",
            Layer::Grid => "#8a94a0",
            _ => "#000",
        };
        let _ = writeln!(
            s,
            "<g id=\"{}\" fill=\"none\" stroke=\"{stroke}\" stroke-linecap=\"round\" stroke-linejoin=\"round\">",
            layer.name()
        );
        let sw = num(layer.width());
        let dash = if layer.dashed() {
            " stroke-dasharray=\"2.16 0.54\""
        } else if layer.dash_dot() {
            " stroke-dasharray=\"3.12 0.39 0.13 0.39\""
        } else {
            ""
        };
        let common = format!("stroke-width=\"{sw}\"{dash}");
        let solid_common = format!("stroke-width=\"{sw}\"");
        for (idx, it) in drawing.items.iter().enumerate().filter(|(_, it)| it.layer == layer) {
            let ent = escape(&it.entity);
            let ea = entity_attr(&ent);
            match &it.shape {
                Shape::Region(rings) => {
                    let mut d = String::new();
                    for ring in rings {
                        for (i, &p) in ring.iter().enumerate() {
                            let q = paper(p);
                            let _ = write!(d, "{}{} {} ", if i == 0 { "M" } else { "L" }, num(q[0]), num(q[1]));
                        }
                        d.push_str("Z ");
                    }
                    let _ = writeln!(s, "<path{ea} {common} fill-rule=\"evenodd\" d=\"{}\"/>", d.trim_end());
                }
                Shape::Lines(segs) => {
                    let mut d = String::new();
                    for seg in segs {
                        let (a, b) = (paper(seg[0]), paper(seg[1]));
                        let _ = write!(d, "M{} {} L{} {} ", num(a[0]), num(a[1]), num(b[0]), num(b[1]));
                    }
                    if !d.is_empty() {
                        let _ = writeln!(s, "<path{ea} {common} d=\"{}\"/>", d.trim_end());
                    }
                }
                Shape::Arc { center, radius, start_angle, end_angle, dashed } => {
                    let style = if *dashed {
                        format!("stroke-width=\"{sw}\" stroke-dasharray=\"2.16 0.54\"")
                    } else {
                        solid_common.clone()
                    };
                    write_svg_arc(&mut s, &ent, &style, &frame, *center, *radius, *start_angle, *end_angle);
                }
                Shape::Circle { center, radius, fill } => {
                    let c = paper(*center);
                    let r_mm = radius.abs() * frame.scale;
                    if r_mm > 1e-6 {
                        let fill_attr = match fill {
                            Some(col) => format!(" fill=\"{}\"", escape(col)),
                            None => String::new(),
                        };
                        let _ = writeln!(
                            s,
                            "<circle{ea} {solid_common}{fill_attr} cx=\"{}\" cy=\"{}\" r=\"{}\"/>",
                            num(c[0]),
                            num(c[1]),
                            num(r_mm)
                        );
                    }
                }
                Shape::Fill { rings, color, .. } => {
                    let mut d = String::new();
                    for ring in rings {
                        for (i, &p) in ring.iter().enumerate() {
                            let q = paper(p);
                            let _ = write!(d, "{}{} {} ", if i == 0 { "M" } else { "L" }, num(q[0]), num(q[1]));
                        }
                        d.push_str("Z ");
                    }
                    if !d.is_empty() {
                        let fill_col = color.as_deref().unwrap_or("#d9d9d9");
                        let _ = writeln!(
                            s,
                            "<path{ea} {solid_common} fill=\"{}\" fill-rule=\"evenodd\" d=\"{}\"/>",
                            escape(fill_col),
                            d.trim_end()
                        );
                    }
                }
                Shape::Text { at, text, height_mm, anchor, rotation } => {
                    write_svg_text(&mut s, &ent, paper(*at), text, *height_mm, *anchor, *rotation, true, stroke);
                }
                Shape::Dimension { a, b, text } => {
                    let marks = dim_marks(paper(*a), paper(*b));
                    let ov = drawing.dim_label_overrides.get(&idx).map(|&(p, r)| (paper(p), r));
                    write_svg_dim(&mut s, &ent, &common, &marks, text, ov);
                }
                Shape::OffsetDimension { a, b, offset, text } => {
                    let (a_off, b_off) = offset_dim_points(*a, *b, *offset);
                    let marks = offset_dim_marks(paper(*a), paper(*b), paper(a_off), paper(b_off));
                    let ov = drawing.dim_label_overrides.get(&idx).map(|&(p, r)| (paper(p), r));
                    write_svg_dim(&mut s, &ent, &common, &marks, text, ov);
                }
                Shape::Symbol { primitives, .. } => {
                    let mut line_d = String::new();
                    for sp in primitives {
                        match sp {
                            SymbolPrim::Line([a, b]) => {
                                let (pa, pb) = (paper(*a), paper(*b));
                                let _ = write!(line_d, "M{} {} L{} {} ", num(pa[0]), num(pa[1]), num(pb[0]), num(pb[1]));
                            }
                            SymbolPrim::Arc { center, radius, start_angle, end_angle, dashed } => {
                                let style = if *dashed {
                                    format!("stroke-width=\"{sw}\" stroke-dasharray=\"2.16 0.54\"")
                                } else {
                                    solid_common.clone()
                                };
                                write_svg_arc(&mut s, &ent, &style, &frame, *center, *radius, *start_angle, *end_angle);
                            }
                            SymbolPrim::Circle { center, radius, fill } => {
                                let c = paper(*center);
                                let r_mm = radius.abs() * frame.scale;
                                if r_mm > 1e-6 {
                                    let fill_attr = match fill {
                                        Some(col) => format!(" fill=\"{}\"", escape(col)),
                                        None => String::new(),
                                    };
                                    let _ = writeln!(
                                        s,
                                        "<circle{ea} {solid_common}{fill_attr} cx=\"{}\" cy=\"{}\" r=\"{}\"/>",
                                        num(c[0]),
                                        num(c[1]),
                                        num(r_mm)
                                    );
                                }
                            }
                            SymbolPrim::Polygon { pts, filled } => {
                                if pts.len() >= 2 {
                                    let mut pd = String::new();
                                    for (i, &p) in pts.iter().enumerate() {
                                        let q = paper(p);
                                        let _ = write!(pd, "{}{} {} ", if i == 0 { "M" } else { "L" }, num(q[0]), num(q[1]));
                                    }
                                    pd.push('Z');
                                    let fill_attr = if *filled { " fill=\"#000\"" } else { "" };
                                    let _ = writeln!(
                                        s,
                                        "<path{ea} {solid_common}{fill_attr} d=\"{pd}\"/>"
                                    );
                                }
                            }
                            SymbolPrim::Text { at, text, height_mm, anchor, rotation } => {
                                write_svg_text(&mut s, &ent, paper(*at), text, *height_mm, *anchor, *rotation, true, stroke);
                            }
                        }
                    }
                    if !line_d.is_empty() {
                        let _ = writeln!(s, "<path{ea} {solid_common} d=\"{}\"/>", line_d.trim_end());
                    }
                }
            }
        }
        if layer == Layer::Symbol && !drawing.symbols.is_empty() {
            for (ent_name, segs) in &drawing.symbols {
                let ent = escape(ent_name);
                let ea = entity_attr(&ent);
                let mut d = String::new();
                for seg in segs {
                    let (a, b) = (paper(seg[0]), paper(seg[1]));
                    let _ = write!(d, "M{} {} L{} {} ", num(a[0]), num(a[1]), num(b[0]), num(b[1]));
                }
                if !d.is_empty() {
                    let _ = writeln!(s, "<path{ea} {solid_common} d=\"{}\"/>", d.trim_end());
                }
            }
        }
        s.push_str("</g>\n");
    }
    if let Some((rx, ry, rw, rh)) = crop_rect {
        s.push_str("</g>\n");
        let _ = writeln!(
            s,
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"#000\" stroke-width=\"0.18\" stroke-dasharray=\"2.0 1.0\"/>",
            num(rx),
            num(ry),
            num(rw),
            num(rh),
        );
    }
    s.push_str("</svg>\n");
    s
}

fn write_svg_dim(
    s: &mut String,
    ent: &str,
    common: &str,
    marks: &super::paper::DimMarks,
    text: &str,
    label_override: Option<(P2, f64)>,
) {
    let ea = entity_attr(ent);
    let mut d = String::new();
    for [p, q] in &marks.segments {
        let _ = write!(d, "M{} {} L{} {} ", num(p[0]), num(p[1]), num(q[0]), num(q[1]));
    }
    let _ = writeln!(s, "<path{ea} {common} d=\"{}\"/>", d.trim_end());
    let (m, rot) = label_override.unwrap_or((marks.text_at, marks.text_rotation));
    write_svg_text(s, ent, m, text, TEXT, TextAnchor::Center, rot, true, "#000");
}

fn write_svg_arc(
    s: &mut String,
    ent: &str,
    style: &str,
    frame: &Frame,
    center: P2,
    radius: f64,
    start_angle: f64,
    end_angle: f64,
) {
    let ea = entity_attr(ent);
    let r = radius.abs();
    let r_mm = r * frame.scale;
    if !(r_mm > 1e-6) {
        return;
    }
    let sweep = end_angle - start_angle;
    if sweep.abs() >= std::f64::consts::TAU - 1e-5 {
        let c = frame.down(center);
        let _ = writeln!(
            s,
            "<circle{ea} {style} cx=\"{}\" cy=\"{}\" r=\"{}\"/>",
            num(c[0]),
            num(c[1]),
            num(r_mm)
        );
        return;
    }
    let p0 = frame.down([center[0] + r * start_angle.cos(), center[1] + r * start_angle.sin()]);
    let p1 = frame.down([center[0] + r * end_angle.cos(), center[1] + r * end_angle.sin()]);
    let large_arc = if sweep.abs() > std::f64::consts::PI { 1 } else { 0 };
    // Model y-up CCW (sweep > 0) mirrors to counter-clockwise on y-down SVG paper (sweep_flag = 0).
    let sweep_flag = if sweep >= 0.0 { 0 } else { 1 };
    let _ = writeln!(
        s,
        "<path{ea} {style} d=\"M{} {} A{} {} 0 {large_arc} {sweep_flag} {} {}\"/>",
        num(p0[0]),
        num(p0[1]),
        num(r_mm),
        num(r_mm),
        num(p1[0]),
        num(p1[1])
    );
}

fn write_svg_text(
    s: &mut String,
    ent: &str,
    at: P2,
    text: &str,
    height_mm: f64,
    anchor: TextAnchor,
    rotation: f64,
    middle_baseline: bool,
    text_fill: &str,
) {
    let ea = entity_attr(ent);
    let svg_anchor = match anchor {
        TextAnchor::Left => "start",
        TextAnchor::Center => "middle",
        TextAnchor::Right => "end",
    };
    let baseline = if middle_baseline { " dominant-baseline=\"central\"" } else { "" };
    let rot_attr = if rotation.abs() > 1e-6 {
        format!(" transform=\"rotate({} {} {})\"", num(-rotation.to_degrees()), num(at[0]), num(at[1]))
    } else {
        String::new()
    };
    let halo_w = num((height_mm * 0.35).clamp(0.55, 1.1));
    let _ = writeln!(
        s,
        "<text{ea} x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" text-anchor=\"{svg_anchor}\"{baseline}{rot_attr} fill=\"{text_fill}\" stroke=\"#ffffff\" stroke-width=\"{halo_w}\" stroke-linejoin=\"round\" paint-order=\"stroke\">{}</text>",
        num(at[0]),
        num(at[1]),
        num(height_mm),
        escape(text)
    );
}

fn entity_attr(ent: &str) -> String {
    if ent.is_empty() {
        String::new()
    } else {
        format!(" data-entity=\"{ent}\"")
    }
}

fn escape(s: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_text_is_escaped() {
        assert_eq!(escape("a<\"&"), "a&lt;&quot;&amp;");
    }
}
