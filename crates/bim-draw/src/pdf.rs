//! PDF output of a [`Drawing`] (spec/cli.md): PDF 1.7, one page.
//!
//! The page is the drawing's sheet ([`Frame`]) in points (1 mm = 72/25.4 pt), y up, so its
//! coordinates are the SVG's with y up, scaled to points; they are written to 0.0001 pt with an
//! identity CTM. Every drawing layer of spec/cli.md is an optional content group named as the
//! layer (all eight, listed in the catalog's `/OCProperties`); the strokes of a layer are drawn
//! inside `/OC /<LAYER> BDC … EMC`, the key resolving through the page's `/Resources/Properties`,
//! with the layer's line width in points, round caps and joins, HIDDEN dashed (ISO 128: dash
//! 12·d, gap 3·d), and GRID dash-dot. Regions are stroked closed subpaths (`m l … h`), line sets
//! open two-point subpaths, circular arcs and circles smooth cubic Beziers (`c`), and text uses
//! Helvetica with `/WinAnsiEncoding` plus an explicit `/ToUnicode` CMap so `m²`, `°`, `±`, `—`,
//! `–`, and Latin-1 characters extract as exact Unicode in `pypdf` and PDF viewers.

use std::fmt::Write;

use crate::paper::{dim_marks, num, offset_dim_marks, offset_dim_points, Frame, TEXT};
use crate::{Drawing, Layer, Shape, SymbolPrim, TextAnchor, P2};

/// Points per paper millimetre.
pub const PT: f64 = 72.0 / 25.4;

/// The drawing as a PDF 1.7 document.
pub fn to_pdf(drawing: &Drawing) -> Vec<u8> {
    let frame = Frame::of(drawing);
    let pt = |p: P2| -> String {
        let q = frame.up(p);
        format!("{} {}", num(q[0] * PT), num(q[1] * PT))
    };
    let pt_xy = |p: P2| -> P2 {
        let q = frame.up(p);
        [q[0] * PT, q[1] * PT]
    };
    // Paper points of the SVG's y-down frame (dimension marks), mirrored to y up.
    let pt_down = |q: P2| -> String { format!("{} {}", num(q[0] * PT), num((frame.height - q[1]) * PT)) };

    let mut c = String::new();
    for layer in Layer::ALL {
        let items: Vec<_> = drawing.items.iter().enumerate().filter(|(_, it)| it.layer == layer).collect();
        let has_legacy_sym = layer == Layer::Symbol && !drawing.symbols.is_empty();
        if items.is_empty() && !has_legacy_sym {
            continue;
        }
        let _ = writeln!(c, "/OC /{} BDC", layer.name());
        let color_setup = match layer {
            Layer::Hatch => "0.38 G 0 g",
            Layer::Grid => "0.5412 0.5804 0.6275 RG 0.5412 0.5804 0.6275 rg",
            _ => "0 G 0 g",
        };
        let _ = writeln!(c, "q {color_setup} 1 J 1 j {} w", num(layer.width() * PT));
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
        for (idx, it) in items {
            match &it.shape {
                Shape::Region(rings) => {
                    let mut any = false;
                    for ring in rings.iter().filter(|r| !r.is_empty()) {
                        for (i, &p) in ring.iter().enumerate() {
                            let _ = writeln!(c, "{} {}", pt(p), if i == 0 { "m" } else { "l" });
                        }
                        c.push_str("h\n");
                        any = true;
                    }
                    if any {
                        c.push_str("S\n");
                    }
                }
                Shape::Lines(segs) => {
                    for seg in segs {
                        let _ = writeln!(c, "{} m {} l", pt(seg[0]), pt(seg[1]));
                    }
                    if !segs.is_empty() {
                        c.push_str("S\n");
                    }
                }
                Shape::Arc { center, radius, start_angle, end_angle, dashed } => {
                    write_pdf_arc(
                        &mut c,
                        pt_xy(*center),
                        radius.abs() * frame.scale * PT,
                        *start_angle,
                        *end_angle,
                        *dashed,
                        layer,
                    );
                }
                Shape::Circle { center, radius, fill } => {
                    let white_fill = fill.as_deref().is_some_and(|col| {
                        matches!(col.trim().to_ascii_lowercase().as_str(), "#fff" | "#ffffff" | "white")
                    });
                    if white_fill {
                        write_pdf_circle_filled(&mut c, pt_xy(*center), radius.abs() * frame.scale * PT, layer.dash_dot(), 1.0);
                    } else {
                        write_pdf_circle(&mut c, pt_xy(*center), radius.abs() * frame.scale * PT, layer.dash_dot());
                    }
                }
                Shape::Fill { rings, .. } => {
                    let mut any = false;
                    for ring in rings.iter().filter(|r| r.len() >= 3) {
                        for (i, &p) in ring.iter().enumerate() {
                            let _ = writeln!(c, "{} {}", pt(p), if i == 0 { "m" } else { "l" });
                        }
                        c.push_str("h\n");
                        any = true;
                    }
                    if any {
                        c.push_str("q 0.85 g f* Q\n");
                    }
                }
                Shape::Text { at, text, height_mm, anchor, rotation } => {
                    write_pdf_text(&mut c, pt_xy(*at), text, *height_mm * PT, *anchor, *rotation);
                }
                Shape::Dimension { a, b, text } => {
                    let marks = dim_marks(frame.down(*a), frame.down(*b));
                    let ov = drawing.dim_label_overrides.get(&idx).map(|&(p, r)| (pt_xy(p), r));
                    write_pdf_dim(&mut c, &marks, text, frame.height, &pt_down, ov);
                }
                Shape::OffsetDimension { a, b, offset, text } => {
                    let (a_off, b_off) = offset_dim_points(*a, *b, *offset);
                    let marks = offset_dim_marks(frame.down(*a), frame.down(*b), frame.down(a_off), frame.down(b_off));
                    let ov = drawing.dim_label_overrides.get(&idx).map(|&(p, r)| (pt_xy(p), r));
                    write_pdf_dim(&mut c, &marks, text, frame.height, &pt_down, ov);
                }
                Shape::Symbol { primitives, .. } => {
                    let mut any_line = false;
                    for sp in primitives {
                        if let SymbolPrim::Line([a, b]) = sp {
                            let _ = writeln!(c, "{} m {} l", pt(*a), pt(*b));
                            any_line = true;
                        }
                    }
                    if any_line {
                        c.push_str("S\n");
                    }
                    for sp in primitives {
                        match sp {
                            SymbolPrim::Line(_) => {}
                            SymbolPrim::Arc { center, radius, start_angle, end_angle, dashed } => {
                                write_pdf_arc(
                                    &mut c,
                                    pt_xy(*center),
                                    radius.abs() * frame.scale * PT,
                                    *start_angle,
                                    *end_angle,
                                    *dashed,
                                    layer,
                                );
                            }
                            SymbolPrim::Circle { center, radius, fill } => {
                                let white_fill = fill.as_deref().is_some_and(|col| {
                                    matches!(col.trim().to_ascii_lowercase().as_str(), "#fff" | "#ffffff" | "white")
                                });
                                if white_fill {
                                    write_pdf_circle_filled(&mut c, pt_xy(*center), radius.abs() * frame.scale * PT, layer.dash_dot(), 1.0);
                                } else {
                                    write_pdf_circle(&mut c, pt_xy(*center), radius.abs() * frame.scale * PT, layer.dash_dot());
                                }
                            }
                            SymbolPrim::Polygon { pts, filled } => {
                                if pts.len() >= 2 {
                                    for (i, &p) in pts.iter().enumerate() {
                                        let _ = writeln!(c, "{} {}", pt(p), if i == 0 { "m" } else { "l" });
                                    }
                                    c.push_str(if *filled { "h B\n" } else { "h S\n" });
                                }
                            }
                            SymbolPrim::Text { at, text, height_mm, anchor, rotation } => {
                                write_pdf_text(&mut c, pt_xy(*at), text, *height_mm * PT, *anchor, *rotation);
                            }
                        }
                    }
                }
            }
        }
        if has_legacy_sym {
            let mut any = false;
            for (_, segs) in &drawing.symbols {
                for seg in segs {
                    let _ = writeln!(c, "{} m {} l", pt(seg[0]), pt(seg[1]));
                    any = true;
                }
            }
            if any {
                c.push_str("S\n");
            }
        }
        c.push_str("Q\nEMC\n");
    }

    build_pdf(frame.width, frame.height, &c)
}

fn write_pdf_dim(
    c: &mut String,
    marks: &crate::paper::DimMarks,
    text: &str,
    frame_height: f64,
    pt_down: &impl Fn(P2) -> String,
    label_override: Option<(P2, f64)>,
) {
    for [p, q] in &marks.segments {
        let _ = writeln!(c, "{} m {} l", pt_down(*p), pt_down(*q));
    }
    c.push_str("S\n");
    let size = TEXT * PT;
    let (at_pt, rot) = label_override
        .unwrap_or(([marks.text_at[0] * PT, (frame_height - marks.text_at[1]) * PT], marks.text_rotation));
    write_pdf_text(c, at_pt, text, size, TextAnchor::Center, rot);
}

pub(crate) fn write_pdf_text(c: &mut String, at: P2, text: &str, size_pt: f64, anchor: TextAnchor, rotation: f64) {
    let w = text_width(text) * size_pt;
    let dx = match anchor {
        TextAnchor::Left => 0.0,
        TextAnchor::Center => -w * 0.5,
        TextAnchor::Right => -w,
    };
    let dy = -size_pt * 0.35;
    // Emit a crisp white filled halo rectangle behind text before drawing glyphs.
    let pad_x = size_pt * 0.14;
    let pad_y = size_pt * 0.10;
    let rw = w + 2.0 * pad_x;
    let rh = size_pt * 1.05 + 2.0 * pad_y;
    let rx = dx - pad_x;
    let ry = -size_pt * 0.525 - pad_y;
    if rotation.abs() > 1e-6 {
        let (sa, ca) = rotation.sin_cos();
        let _ = writeln!(
            c,
            "q 1 g {} {} {} {} {} {} cm {} {} {} {} re f Q",
            num(ca),
            num(sa),
            num(-sa),
            num(ca),
            num(at[0]),
            num(at[1]),
            num(rx),
            num(ry),
            num(rw),
            num(rh)
        );
        let x = at[0] + dx * ca - dy * sa;
        let y = at[1] + dx * sa + dy * ca;
        let _ = writeln!(
            c,
            "BT /F1 {} Tf {} {} {} {} {} {} Tm ({}) Tj ET",
            num(size_pt),
            num(ca),
            num(sa),
            num(-sa),
            num(ca),
            num(x),
            num(y),
            pdf_string(text)
        );
    } else {
        let _ = writeln!(
            c,
            "q 1 g {} {} {} {} re f Q",
            num(at[0] + rx),
            num(at[1] + ry),
            num(rw),
            num(rh)
        );
        let _ = writeln!(
            c,
            "BT /F1 {} Tf {} {} Td ({}) Tj ET",
            num(size_pt),
            num(at[0] + dx),
            num(at[1] + dy),
            pdf_string(text)
        );
    }
}

pub(crate) fn write_pdf_arc(
    c: &mut String,
    center: P2,
    r: f64,
    start_angle: f64,
    end_angle: f64,
    dashed: bool,
    layer: Layer,
) {
    if !(r > 1e-5) {
        return;
    }
    let sweep = end_angle - start_angle;
    if sweep.abs() >= std::f64::consts::TAU - 1e-5 {
        write_pdf_circle(c, center, r, layer.dash_dot());
        return;
    }
    let need_state = (dashed && !layer.dashed()) || (!dashed && layer.dash_dot());
    if need_state {
        c.push_str("q ");
        if dashed {
            let d = layer.width();
            let _ = writeln!(c, "[{} {}] 0 d", num(12.0 * d * PT), num(3.0 * d * PT));
        } else {
            c.push_str("[] 0 d\n");
        }
    }
    let n = ((sweep.abs() / std::f64::consts::FRAC_PI_2).ceil() as usize).max(1);
    let dt = sweep / n as f64;
    let k = (4.0 / 3.0) * (dt / 4.0).tan();
    for i in 0..n {
        let t0 = start_angle + dt * i as f64;
        let t1 = start_angle + dt * (i + 1) as f64;
        let (s0, c0) = t0.sin_cos();
        let (s1, c1) = t1.sin_cos();
        let p0 = [center[0] + r * c0, center[1] + r * s0];
        let p3 = [center[0] + r * c1, center[1] + r * s1];
        let cp1 = [p0[0] - k * r * s0, p0[1] + k * r * c0];
        let cp2 = [p3[0] + k * r * s1, p3[1] - k * r * c1];
        if i == 0 {
            let _ = writeln!(c, "{} {} m", num(p0[0]), num(p0[1]));
        }
        let _ = writeln!(
            c,
            "{} {} {} {} {} {} c",
            num(cp1[0]),
            num(cp1[1]),
            num(cp2[0]),
            num(cp2[1]),
            num(p3[0]),
            num(p3[1])
        );
    }
    c.push_str("S\n");
    if need_state {
        c.push_str("Q\n");
    }
}

pub(crate) fn write_pdf_circle(c: &mut String, center: P2, r: f64, reset_dash: bool) {
    if !(r > 1e-5) {
        return;
    }
    if reset_dash {
        c.push_str("q [] 0 d\n");
    }
    trace_pdf_circle(c, center, r);
    c.push_str("h S\n");
    if reset_dash {
        c.push_str("Q\n");
    }
}

fn write_pdf_circle_filled(c: &mut String, center: P2, r: f64, reset_dash: bool, gray: f64) {
    if !(r > 1e-5) {
        return;
    }
    c.push_str("q ");
    if reset_dash {
        c.push_str("[] 0 d ");
    }
    let _ = writeln!(c, "{} g", num(gray));
    trace_pdf_circle(c, center, r);
    c.push_str("h B\nQ\n");
}

fn trace_pdf_circle(c: &mut String, center: P2, r: f64) {
    let k = 0.552_284_749_830_793_6 * r;
    let (cx, cy) = (center[0], center[1]);
    let _ = writeln!(c, "{} {} m", num(cx + r), num(cy));
    let _ = writeln!(c, "{} {} {} {} {} {} c", num(cx + r), num(cy + k), num(cx + k), num(cy + r), num(cx), num(cy + r));
    let _ = writeln!(c, "{} {} {} {} {} {} c", num(cx - k), num(cy + r), num(cx - r), num(cy + k), num(cx - r), num(cy));
    let _ = writeln!(c, "{} {} {} {} {} {} c", num(cx - r), num(cy - k), num(cx - k), num(cy - r), num(cx), num(cy - r));
    let _ = writeln!(c, "{} {} {} {} {} {} c", num(cx + k), num(cy - r), num(cx + r), num(cy - k), num(cx + r), num(cy));
}

/// Standard `/ToUnicode` CMap for `/WinAnsiEncoding` so every ASCII, Latin-1 (`m²`, `°`, `±`, `³`,
/// `×`, `Ø`), and Windows-1252 (`—`, `–`, `€`, `…`, `•`, `™`) codepoint extracts cleanly in `pypdf`.
const TO_UNICODE_CMAP: &str = "\
/CIDInit /ProcSet findresource begin
12 dict begin
begincmap
/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def
/CMapName /OpenBIM-WinAnsi-UCS def
/CMapType 2 def
1 begincodespacerange
<00> <FF>
endcodespacerange
2 beginbfrange
<20> <7E> <0020>
<A0> <FF> <00A0>
endbfrange
24 beginbfchar
<80> <20AC>
<82> <201A>
<83> <0192>
<84> <201E>
<85> <2026>
<86> <2020>
<87> <2021>
<88> <02C6>
<89> <2030>
<8A> <0160>
<8B> <2039>
<8C> <0152>
<8E> <017D>
<91> <2018>
<92> <2019>
<93> <201C>
<94> <201D>
<95> <2022>
<96> <2013>
<97> <2014>
<98> <02DC>
<99> <2122>
<9A> <0161>
<9B> <203A>
endbfchar
3 beginbfchar
<9C> <0153>
<9E> <017E>
<9F> <0178>
endbfchar
endcmap
CMapName currentdict /CMap defineresource pop
end
end
";

/// Writes a single-page PDF 1.7 document of size `width_mm` × `height_mm` with the given content stream.
pub(crate) fn build_pdf(width_mm: f64, height_mm: f64, content_stream: &str) -> Vec<u8> {
    // Objects: 1 catalog, 2 pages, 3 page, 4 font, 5 ToUnicode CMap, 6.. the layer OCGs, then the content stream.
    let ocg = |i: usize| 6 + i;
    let content = ocg(Layer::ALL.len());
    let refs = (0..Layer::ALL.len()).map(|i| format!("{} 0 R", ocg(i))).collect::<Vec<_>>().join(" ");
    let props = Layer::ALL.iter().enumerate().map(|(i, l)| format!("/{} {} 0 R", l.name(), ocg(i))).collect::<Vec<_>>().join(" ");
    let mut cmap_obj = format!("<< /Length {} >>\nstream\n", TO_UNICODE_CMAP.len()).into_bytes();
    cmap_obj.extend_from_slice(TO_UNICODE_CMAP.as_bytes());
    cmap_obj.extend_from_slice(b"endstream");

    let mut objs: Vec<Vec<u8>> = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [{refs}] /D << /Name (Layers) /Order [{refs}] /ON [{refs}] >> >> >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /Font << /F1 4 0 R >> /Properties << {props} >> >> /Contents {content} 0 R >>",
            num(width_mm * PT),
            num(height_mm * PT)
        )
        .into_bytes(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding /ToUnicode 5 0 R >>".to_vec(),
        cmap_obj,
    ];
    for layer in Layer::ALL {
        objs.push(format!("<< /Type /OCG /Name ({}) >>", layer.name()).into_bytes());
    }
    let mut stream = format!("<< /Length {} >>\nstream\n", content_stream.len()).into_bytes();
    stream.extend_from_slice(content_stream.as_bytes());
    stream.extend_from_slice(b"endstream");
    objs.push(stream);

    let mut out: Vec<u8> = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::with_capacity(objs.len());
    for (i, body) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    let mut tail = format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1);
    for off in offsets {
        let _ = write!(tail, "{off:010} 00000 n \n");
    }
    let _ = write!(tail, "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1);
    out.extend_from_slice(tail.as_bytes());
    out
}

/// The advance width of `s` in Helvetica, in text space units per unit font size.
pub(crate) fn text_width(s: &str) -> f64 {
    s.chars()
        .map(|ch| match ch {
            ' ' | '.' | ',' | '/' | ':' | ';' | '!' | 'I' | 'f' | 't' => 278,
            'i' | 'j' | 'l' => 222,
            '-' | '(' | ')' | 'r' | '\u{00b2}' | '\u{00b3}' | '\u{00b0}' => 333,
            'm' | 'M' => 833,
            'W' | '\u{2014}' => 944,
            'w' => 722,
            _ => 556,
        })
        .sum::<u32>() as f64
        / 1000.0
}

/// Maps a Unicode scalar to its Windows-1252 (`WinAnsiEncoding`) byte, if representable.
fn to_winansi(ch: char) -> Option<u8> {
    match ch {
        '\u{0020}'..='\u{007e}' => Some(ch as u8),
        '\u{00a0}'..='\u{00ff}' => Some(ch as u8),
        '\u{20ac}' => Some(0x80), // €
        '\u{201a}' => Some(0x82), // ‚
        '\u{0192}' => Some(0x83), // ƒ
        '\u{201e}' => Some(0x84), // „
        '\u{2026}' => Some(0x85), // …
        '\u{2020}' => Some(0x86), // †
        '\u{2021}' => Some(0x87), // ‡
        '\u{02c6}' => Some(0x88), // ˆ
        '\u{2030}' => Some(0x89), // ‰
        '\u{0160}' => Some(0x8a), // Š
        '\u{2039}' => Some(0x8b), // ‹
        '\u{0152}' => Some(0x8c), // Œ
        '\u{017d}' => Some(0x8e), // Ž
        '\u{2018}' => Some(0x91), // ‘
        '\u{2019}' => Some(0x92), // ’
        '\u{201c}' => Some(0x93), // “
        '\u{201d}' => Some(0x94), // ”
        '\u{2022}' => Some(0x95), // •
        '\u{2013}' => Some(0x96), // –
        '\u{2014}' => Some(0x97), // —
        '\u{02dc}' => Some(0x98), // ˜
        '\u{2122}' => Some(0x99), // ™
        '\u{0161}' => Some(0x9a), // š
        '\u{203a}' => Some(0x9b), // ›
        '\u{0153}' => Some(0x9c), // œ
        '\u{017e}' => Some(0x9e), // ž
        '\u{0178}' => Some(0x9f), // Ÿ
        _ => None,
    }
}

/// A PDF literal string body in WinAnsi (`Windows-1252`): `(`, `)` and `\` escaped, WinAnsi bytes
/// `>= 0x80` written as octal escapes (`\262` for `²`, `\260` for `°`, `\261` for `±`, `\227` for
/// `—`), and unrepresentable characters as `?`.
pub(crate) fn pdf_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '(' | ')' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            ' '..='~' => out.push(ch),
            _ => match to_winansi(ch) {
                Some(byte) => {
                    let _ = write!(out, "\\{:03o}", byte);
                }
                None => out.push('?'),
            },
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Item;

    fn sample() -> Drawing {
        Drawing {
            view: "plan:L1@1.2".into(),
            items: vec![
                Item { layer: Layer::Cut, entity: "W".into(), shape: Shape::Region(vec![vec![[0.0, 0.0], [4.0, 0.0], [4.0, 1.0]]]) },
                Item { layer: Layer::Hidden, entity: "S".into(), shape: Shape::Lines(vec![[[0.0, 2.0], [4.0, 2.0]]]) },
                Item { layer: Layer::Dimension, entity: "D".into(), shape: Shape::Dimension { a: [0.0, 0.0], b: [4.0, 0.0], text: "4000".into() } },
            ],
            ..Drawing::default()
        }
    }

    #[test]
    fn xref_offsets_point_at_their_objects() {
        let pdf = to_pdf(&sample());
        assert!(pdf.starts_with(b"%PDF-1.7\n"));
        let text = String::from_utf8_lossy(&pdf).into_owned();
        let n_objs = 6 + Layer::ALL.len();
        let sx: usize = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert!(pdf[sx..].starts_with(format!("xref\n0 {}\n", n_objs + 1).as_bytes()));
        let tail = std::str::from_utf8(&pdf[sx..]).unwrap();
        let entries: Vec<&str> = tail.lines().skip(3).take(n_objs).collect();
        for (i, e) in entries.iter().enumerate() {
            assert_eq!(e.len(), 19, "{e:?}"); // 20 bytes with the end of line
            let off: usize = e[..10].parse().unwrap();
            assert!(pdf[off..].starts_with(format!("{} 0 obj\n", i + 1).as_bytes()), "object {}", i + 1);
        }
        // Check the last object (page content stream) length matches endstream.
        let last_len: usize = text.rsplit("/Length ").next().unwrap().split(' ').next().unwrap().parse().unwrap();
        let last_stream = text.rfind(">>\nstream\n").unwrap() + 10;
        assert_eq!(&text[last_stream + last_len..last_stream + last_len + 9], "endstream");
    }

    #[test]
    fn strokes_sit_in_their_layer_with_the_layer_width_in_points() {
        let pdf = String::from_utf8_lossy(&to_pdf(&sample())).into_owned();
        assert!(pdf.contains("/OC /CUT BDC\nq 0 G 0 g 1 J 1 j 1.4173 w\n28.3465 28.3465 m\n"));
        assert!(pdf.contains("/OC /HIDDEN BDC\nq 0 G 0 g 1 J 1 j 0.5102 w\n[6.1228 1.5307] 0 d\n"));
        assert!(pdf.contains("(4000) Tj ET\nQ\nEMC\n"));
        for l in Layer::ALL {
            assert!(pdf.contains(&format!("/{0} ", l.name())) && pdf.contains(&format!("/Name ({}) ", l.name())));
        }
        assert_eq!(pdf.matches(" BDC").count(), pdf.matches("EMC").count());
        assert_eq!(pdf_string("a(b)\\é€"), "a\\(b\\)\\\\\\351\\200");
        assert_eq!(pdf_string("27.8 m² 90° ±5 — ok"), "27.8 m\\262 90\\260 \\2615 \\227 ok");
    }

    #[test]
    fn an_empty_drawing_is_one_blank_page() {
        let pdf = String::from_utf8_lossy(&to_pdf(&Drawing::default())).into_owned();
        assert!(pdf.contains("/MediaBox [0 0 56.6929 56.6929]") && pdf.contains("/Length 0 >>"));
    }
}
