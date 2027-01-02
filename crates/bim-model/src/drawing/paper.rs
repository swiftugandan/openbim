//! The paper frame shared by every drawing writer ([`super::svg`] here, `bim_draw::dxf` and
//! `bim_draw::pdf` in the `bim-draw` crate): paper millimetres at 1:100, origin at the drawing's
//! lower-left extent minus a margin, and the paper geometry of a dimension (line, ticks, text
//! anchor).
//!
//! The SVG works y down ([`Frame::down`]); DXF and PDF work y up ([`Frame::up`]), which is the
//! SVG's y mirrored inside the sheet (`y_up = height − y_down`), so all formats carry the same
//! coordinates up to the y flip.

use super::{Drawing, Shape, SymbolPrim, P2, SCALE};

/// Margin around the drawing, paper mm.
pub const MARGIN: f64 = 10.0;
/// Dimension text height, paper mm.
pub const TEXT: f64 = 2.5;
/// Tick half-length and text offset of a dimension, paper mm.
pub const TICK: f64 = 1.0;

/// The sheet of a drawing: its extent in model metres and its size in paper mm.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    lo: P2,
    hi: P2,
    /// Paper millimetres per model metre (default `SCALE` = 10.0 for 1:100).
    pub scale: f64,
    /// Sheet width, paper mm.
    pub width: f64,
    /// Sheet height, paper mm.
    pub height: f64,
}

impl Frame {
    /// The lower-left model coordinate bound of the frame.
    pub fn lo(&self) -> P2 {
        self.lo
    }

    /// The upper-right model coordinate bound of the frame.
    pub fn hi(&self) -> P2 {
        self.hi
    }

    /// The frame of `drawing`: its bounding box plus [`MARGIN`] (an empty drawing is a
    /// `2·MARGIN` square).
    pub fn of(drawing: &Drawing) -> Frame {
        let scale = if drawing.scale > 0.0 && drawing.scale.is_finite() { drawing.scale } else { SCALE };
        if let Some([cx, cy, cw, ch]) = drawing.crop {
            let lo = [cx, cy];
            let hi = [cx + cw.max(1e-6), cy + ch.max(1e-6)];
            return Frame {
                lo,
                hi,
                scale,
                width: (hi[0] - lo[0]) * scale + 2.0 * MARGIN,
                height: (hi[1] - lo[1]) * scale + 2.0 * MARGIN,
            };
        }
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        fn grow(lo: &mut P2, hi: &mut P2, p: P2) {
            if p[0].is_finite() && p[1].is_finite() {
                for k in 0..2 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        fn grow_arc(lo: &mut P2, hi: &mut P2, center: P2, r: f64, a0: f64, a1: f64) {
            let r = r.abs();
            grow(lo, hi, [center[0] + r * a0.cos(), center[1] + r * a0.sin()]);
            grow(lo, hi, [center[0] + r * a1.cos(), center[1] + r * a1.sin()]);
            let sweep = a1 - a0;
            for k in 1..4 {
                let a = a0 + sweep * (k as f64) / 4.0;
                grow(lo, hi, [center[0] + r * a.cos(), center[1] + r * a.sin()]);
            }
        }
        for it in &drawing.items {
            match &it.shape {
                Shape::Region(rings) => rings.iter().flatten().for_each(|&p| grow(&mut lo, &mut hi, p)),
                Shape::Lines(segs) => segs.iter().flatten().for_each(|&p| grow(&mut lo, &mut hi, p)),
                Shape::Arc { center, radius, start_angle, end_angle, .. } => {
                    grow_arc(&mut lo, &mut hi, *center, *radius, *start_angle, *end_angle);
                }
                Shape::Circle { center, radius, .. } => {
                    let r = radius.abs();
                    grow(&mut lo, &mut hi, [center[0] - r, center[1] - r]);
                    grow(&mut lo, &mut hi, [center[0] + r, center[1] + r]);
                }
                Shape::Fill { rings, .. } => rings.iter().flatten().for_each(|&p| grow(&mut lo, &mut hi, p)),
                Shape::Text { at, .. } => grow(&mut lo, &mut hi, *at),
                Shape::Dimension { a, b, .. } => {
                    grow(&mut lo, &mut hi, *a);
                    grow(&mut lo, &mut hi, *b);
                }
                Shape::OffsetDimension { a, b, offset, .. } => {
                    grow(&mut lo, &mut hi, *a);
                    grow(&mut lo, &mut hi, *b);
                    let (ao, bo) = offset_dim_points(*a, *b, *offset);
                    grow(&mut lo, &mut hi, ao);
                    grow(&mut lo, &mut hi, bo);
                }
                Shape::Symbol { primitives, .. } => {
                    for sp in primitives {
                        match sp {
                            SymbolPrim::Line([a, b]) => {
                                grow(&mut lo, &mut hi, *a);
                                grow(&mut lo, &mut hi, *b);
                            }
                            SymbolPrim::Arc { center, radius, start_angle, end_angle, .. } => {
                                grow_arc(&mut lo, &mut hi, *center, *radius, *start_angle, *end_angle);
                            }
                            SymbolPrim::Circle { center, radius, .. } => {
                                let r = radius.abs();
                                grow(&mut lo, &mut hi, [center[0] - r, center[1] - r]);
                                grow(&mut lo, &mut hi, [center[0] + r, center[1] + r]);
                            }
                            SymbolPrim::Polygon { pts, .. } => pts.iter().for_each(|&p| grow(&mut lo, &mut hi, p)),
                            SymbolPrim::Text { at, .. } => grow(&mut lo, &mut hi, *at),
                        }
                    }
                }
            }
        }
        for &(p, _) in drawing.dim_label_overrides.values() {
            grow(&mut lo, &mut hi, p);
        }
        for (_, segs) in &drawing.symbols {
            segs.iter().flatten().for_each(|&p| grow(&mut lo, &mut hi, p));
        }
        if !(lo[0].is_finite() && hi[0].is_finite()) {
            lo = [0.0, 0.0];
            hi = [0.0, 0.0];
        }
        Frame {
            lo,
            hi,
            scale,
            width: (hi[0] - lo[0]) * scale + 2.0 * MARGIN,
            height: (hi[1] - lo[1]) * scale + 2.0 * MARGIN,
        }
    }

    /// A model point on paper, y down (SVG).
    pub fn down(&self, p: P2) -> P2 {
        [(p[0] - self.lo[0]) * self.scale + MARGIN, (self.hi[1] - p[1]) * self.scale + MARGIN]
    }

    /// A model point on paper, y up (DXF, PDF).
    pub fn up(&self, p: P2) -> P2 {
        [(p[0] - self.lo[0]) * self.scale + MARGIN, (p[1] - self.lo[1]) * self.scale + MARGIN]
    }
}

/// Approximate advance width of `s` in Helvetica/sans-serif, per unit font size.
/// Shared by the layout solver (`layout.rs`) and PDF writer (`bim-draw::pdf`).
pub fn text_advance_ratio(s: &str) -> f64 {
    s.chars()
        .map(|ch| match ch {
            ' ' | '.' | ',' | '/' | ':' | ';' | '!' | 'I' | 'f' | 't' | '\'' => 278,
            'i' | 'j' | 'l' => 222,
            '-' | '(' | ')' | 'r' | '"' | '\u{00b2}' | '\u{00b3}' | '\u{00b0}' => 333,
            '\u{00bc}' | '\u{00bd}' | '\u{00be}' | '\u{215b}' | '\u{215c}' | '\u{215d}' | '\u{215e}' => 833,
            'm' | 'M' => 833,
            'W' | '\u{2014}' => 944,
            'w' => 722,
            _ => 556,
        })
        .sum::<u32>() as f64
        / 1000.0
}

/// Computes the offset dimension line endpoints in model `(u, v)` metres by shifting `a` and `b`
/// by `offset` metres along the left normal of `a -> b`.
pub fn offset_dim_points(a: P2, b: P2, offset: f64) -> (P2, P2) {
    if offset.abs() <= 1e-9 {
        return (a, b);
    }
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy);
    let (nx, ny) = if len > 1e-9 { (-dy / len, dx / len) } else { (0.0, 1.0) };
    ([a[0] + nx * offset, a[1] + ny * offset], [b[0] + nx * offset, b[1] + ny * offset])
}

/// The paper geometry of a dimension, in the y-down paper frame of [`Frame::down`].
#[derive(Debug, Clone, PartialEq)]
pub struct DimMarks {
    /// The dimension line (absent when both ends coincide), optional witness lines, and 45° ticks.
    pub segments: Vec<[P2; 2]>,
    /// The text anchor: the middle of the label, offset perpendicular to the line on paper.
    pub text_at: P2,
    /// Upright text rotation in model radians (CCW positive; `0.0` horizontal, `+PI/2` vertical).
    pub text_rotation: f64,
}

/// The marks of a dimension between paper points `a` and `b` (y down).
pub fn dim_marks(a: P2, b: P2) -> DimMarks {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy);
    // Unit direction along the line and its normal pointing up/left on paper (y down).
    // For vertical lines (ny == 0), keep nx < 0 so 90° CCW text sits left of the line and
    // reads upward from the right with the baseline facing the line (ISO 129-1).
    let (ux, uy) = if len > 1e-9 { (dx / len, dy / len) } else { (1.0, 0.0) };
    let (mut nx, mut ny) = (uy, -ux);
    if ny > 1e-9 || (ny.abs() <= 1e-9 && nx > 0.0) {
        nx = -nx;
        ny = -ny;
    }
    let mut segments = Vec::new();
    if len > 1e-9 {
        segments.push([a, b]);
    }
    // 45° architectural ticks at both ends.
    let (tx, ty) = ((ux + nx) * TICK * std::f64::consts::FRAC_1_SQRT_2, (uy + ny) * TICK * std::f64::consts::FRAC_1_SQRT_2);
    for p in [a, b] {
        segments.push([[p[0] - tx, p[1] - ty], [p[0] + tx, p[1] + ty]]);
    }
    // Upright reading angle in model space (flip y from y-down paper back to y-up model).
    let mut text_rotation = (-uy).atan2(ux);
    if text_rotation <= -std::f64::consts::FRAC_PI_2 + 1e-6 {
        text_rotation += std::f64::consts::PI;
    } else if text_rotation > std::f64::consts::FRAC_PI_2 + 1e-6 {
        text_rotation -= std::f64::consts::PI;
    }
    if text_rotation.abs() < 1e-4 {
        text_rotation = 0.0;
    }
    let text_off = TICK + 0.52 * TEXT;
    DimMarks {
        segments,
        text_at: [(a[0] + b[0]) / 2.0 + nx * text_off, (a[1] + b[1]) / 2.0 + ny * text_off],
        text_rotation,
    }
}

/// The marks of an offset dimension whose measured points on paper (y down) are `a`, `b` and whose
/// offset dimension-line endpoints on paper (y down) are `a_off`, `b_off`.
pub fn offset_dim_marks(a: P2, b: P2, a_off: P2, b_off: P2) -> DimMarks {
    let mut marks = dim_marks(a_off, b_off);
    for (p0, p1) in [(a, a_off), (b, b_off)] {
        let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
        let dist = dx.hypot(dy);
        if dist > 0.5 {
            let (wx, wy) = (dx / dist, dy / dist);
            let gap = 1.5f64.min(dist * 0.25);
            let over = 1.5f64;
            marks.segments.push([
                [p0[0] + wx * gap, p0[1] + wy * gap],
                [p1[0] + wx * over, p1[1] + wy * over],
            ]);
        }
    }
    marks
}

/// A number with at most four decimals, without trailing zeros (never in exponent notation).
pub fn num(x: f64) -> String {
    let mut t = format!("{:.4}", x);
    if t.contains('.') {
        while t.ends_with('0') {
            t.pop();
        }
        if t.ends_with('.') {
            t.pop();
        }
    }
    if t == "-0" {
        t = "0".into();
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawing::{Item, Layer};

    #[test]
    fn numbers_are_short_and_exact_to_a_tenth_of_a_micron() {
        assert_eq!(num(1.0), "1");
        assert_eq!(num(0.25), "0.25");
        assert_eq!(num(-0.00001), "0");
        assert_eq!(num(12.34567), "12.3457");
        assert_eq!(num(1e20), "100000000000000000000");
    }

    #[test]
    fn up_is_down_mirrored_in_the_sheet() {
        let d = Drawing {
            view: "v".into(),
            items: vec![Item { layer: Layer::Cut, entity: "W".into(), shape: Shape::Lines(vec![[[1.0, 2.0], [3.0, 7.0]]]) }],
            ..Drawing::default()
        };
        let f = Frame::of(&d);
        assert_eq!((f.width, f.height), (40.0, 70.0));
        for p in [[1.0, 2.0], [3.0, 7.0], [2.5, 4.0]] {
            let (u, w) = (f.up(p), f.down(p));
            assert!((u[0] - w[0]).abs() < 1e-12 && (u[1] - (f.height - w[1])).abs() < 1e-9);
        }
        assert_eq!(f.up([1.0, 2.0]), [MARGIN, MARGIN]);
        let e = Frame::of(&Drawing::default());
        assert_eq!((e.width, e.height), (2.0 * MARGIN, 2.0 * MARGIN));
    }
}
